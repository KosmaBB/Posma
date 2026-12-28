//! The recovery code and encrypted backups.
//!
//! The vault's key lives in the OS keychain. Lose that (a reinstall, a new
//! computer) and the vault is ciphertext forever — unless the key was also
//! sealed under something the user keeps. That is the recovery code: 150
//! random bits shown once, which Argon2id turns into a key-encryption key
//! that wraps the vault key. The wrapped key sits in vault_meta and in
//! every backup, so the code alone brings a vault back: on this computer
//! after the keychain lost it or the PIN was forgotten, or on another one
//! from a backup file.
//!
//! A backup is the whole vault (a `Dump`, the same shape the JSON export
//! and the importers use), deflated and encrypted in chunks (sealed.rs)
//! under a key of its own, which the header holds sealed with the vault
//! key, next to the wrapped vault key. Without the code it is ciphertext
//! and nothing else.

use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::attachments::DumpAttachment;
use crate::crypto::{self, KdfParams, KEY_LEN, RECOVERY_KDF};
use crate::entries::{EntryData, HistoryItem};
use crate::store::{err, key_check, now_unix, reseal_rows, validate_pin, FolderInfo, TemplateInfo, Vault, ROOT_FOLDER};
use crate::sealed::{self, OpenReader, SealWriter, NONCE_PREFIX};
use crate::transfer::write_private_with;

/// The vault key sealed under the recovery code, as stored in vault_meta and in backups.
#[derive(Serialize, Deserialize, Clone)]
pub struct Recovery {
    salt: String,
    wrapped: String,
    m: u32,
    t: u32,
    p: u32,
    created: u64,
}

impl Recovery {
    fn seal(code: &str, key: &[u8; KEY_LEN]) -> Result<Self, String> {
        let salt = crypto::random_salt();
        let mut kek = crypto::hash_pin(code, &salt, &RECOVERY_KDF)?;
        let wrapped = crypto::encrypt(&kek, key);
        kek.zeroize();
        Ok(Recovery {
            salt: B64.encode(salt),
            wrapped: B64.encode(wrapped),
            m: RECOVERY_KDF.m_cost_kib,
            t: RECOVERY_KDF.t_cost,
            p: RECOVERY_KDF.p_cost,
            created: now_unix(),
        })
    }

    /// The vault key, if `code` is the one this was sealed with.
    fn open(&self, code: &str) -> Result<[u8; KEY_LEN], String> {
        // The parameters come from a file: a crafted one must not make Argon2 eat the machine before the code is even checked.
        if self.m > MAX_KDF_M_KIB || self.t > MAX_KDF_T || self.p > MAX_KDF_P {
            return Err("uszkodzone dane odzyskiwania".into());
        }
        let salt = B64.decode(&self.salt).map_err(err)?;
        let wrapped = B64.decode(&self.wrapped).map_err(err)?;
        let mut kek = crypto::hash_pin(code, &salt, &KdfParams { m_cost_kib: self.m, t_cost: self.t, p_cost: self.p })?;
        let opened = crypto::decrypt(&kek, &wrapped);
        kek.zeroize();
        let mut plain = opened.map_err(|_| "kod odzyskiwania nie pasuje do tego sejfu".to_string())?;
        let key: [u8; KEY_LEN] = plain.as_slice().try_into().map_err(|_| "uszkodzony klucz w danych odzyskiwania".to_string())?;
        plain.zeroize();
        Ok(key)
    }
}

/// Far above what POSMA writes (64 MiB, t=3, p=1), far below what hurts.
const MAX_KDF_M_KIB: u32 = 1024 * 1024;
const MAX_KDF_T: u32 = 10;
const MAX_KDF_P: u32 = 4;

fn parse_code(input: &str) -> Result<String, String> {
    crypto::normalize_code(input).ok_or_else(|| "to nie jest kod odzyskiwania — ma 30 znaków w sześciu grupach".to_string())
}

#[derive(Serialize)]
pub struct RecoveryStatus {
    pub set: bool,
    pub created: Option<u64>,
}

/// The whole vault in the clear: folders, templates and live entries with
/// their history. Backups encrypt it; the JSON export writes it as it is;
/// importers build one and merge it in.
#[derive(Serialize, Deserialize, Default)]
pub struct Dump {
    pub folders: Vec<FolderInfo>,
    pub templates: Vec<TemplateInfo>,
    pub entries: Vec<DumpEntry>,
    /// Entries, old values and attachments left out because they no longer
    /// decrypt: one damaged row does not stop a backup of everything else.
    #[serde(skip)]
    pub skipped: usize,
}

#[derive(Serialize, Deserialize)]
pub struct DumpEntry {
    pub folder_id: i64,
    pub title: String,
    #[serde(default)]
    pub template_id: Option<i64>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub created: Option<i64>,
    #[serde(default)]
    pub last_used: Option<i64>,
    #[serde(flatten)]
    pub data: EntryData,
    #[serde(default)]
    pub history: Vec<HistoryItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<DumpAttachment>,
}

/// What a backup says before its encrypted part: readable without the
/// code, and authenticated by every encrypted chunk after it.
#[derive(Serialize, Deserialize)]
struct BackupHeader {
    created: u64,
    entries: usize,
    recovery: Recovery,
    /// This file's own key, sealed with the vault key.
    key: String,
    nonce: String,
}

fn damaged() -> String {
    "kopia jest uszkodzona albo niekompletna".into()
}

/// Opens a backup with its recovery code: the vault key, the recovery data to keep, and the vault.
fn read_backup(path: &Path, code: &str) -> Result<([u8; KEY_LEN], Recovery, Dump), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?;
    let size = file.metadata().map_err(err)?.len();
    let mut input = BufReader::new(file);
    let (start, header) = sealed::read_start(&mut input)?;
    let header: BackupHeader = serde_json::from_slice(&header).map_err(|_| "to nie jest kopia sejfu POSMA".to_string())?;
    let key = header.recovery.open(&parse_code(code)?)?;
    let mut raw = crypto::decrypt(&key, &B64.decode(&header.key).map_err(|_| damaged())?).map_err(|_| damaged())?;
    let file_key: Option<[u8; KEY_LEN]> = raw.as_slice().try_into().ok();
    raw.zeroize();
    let file_key = Zeroizing::new(file_key.ok_or_else(damaged)?);
    let nonce: [u8; NONCE_PREFIX] = B64.decode(&header.nonce).ok().and_then(|n| n.try_into().ok()).ok_or_else(damaged)?;
    let remaining = size.saturating_sub(start.len() as u64);
    let mut reader = OpenReader::new(input, start, &file_key, &nonce, remaining);
    let dump: Dump = serde_json::from_reader(BufReader::new(DeflateDecoder::new(&mut reader))).map_err(|_| damaged())?;
    // The vault is all read; whatever follows it must still authenticate.
    std::io::copy(&mut reader, &mut std::io::sink()).map_err(|_| damaged())?;
    Ok((key, header.recovery, dump))
}

#[derive(Serialize)]
pub struct BackupInfo {
    pub entries: usize,
    pub created: u64,
    pub skipped: usize,
}

impl Vault {
    fn recovery(&self) -> Result<Option<Recovery>, String> {
        let json: Option<String> = self.conn.query_row("SELECT recovery FROM vault_meta WHERE id = 1", [], |r| r.get(0)).optional().map_err(err)?.flatten();
        json.map(|j| serde_json::from_str(&j).map_err(err)).transpose()
    }

    fn save_recovery(&self, recovery: &Recovery) -> Result<(), String> {
        self.conn.execute("UPDATE vault_meta SET recovery = ?1 WHERE id = 1", params![serde_json::to_string(recovery).map_err(err)?]).map_err(err)?;
        Ok(())
    }

    pub fn recovery_status(&self) -> Result<RecoveryStatus, String> {
        let recovery = if self.is_initialized()? { self.recovery()? } else { None };
        Ok(RecoveryStatus { set: recovery.is_some(), created: recovery.map(|r| r.created) })
    }

    /// A new recovery code, replacing any earlier one, under a new vault
    /// key: an old code, with an old copy of vault.db, opens nothing written
    /// from now on. Shown once and never stored: only the key sealed under
    /// it is. Backups made before still open with the code they were made under.
    pub fn recovery_create(&mut self) -> Result<String, String> {
        let mut old = self.require_key()?;
        let mut new = crypto::generate_key();
        let code = crypto::recovery_code();
        let recovery = Recovery::seal(&parse_code(&code)?, &new)?;
        // Parked before the rows change, so a crash between them and the keychain leaves a key that fits (Vault::current_key).
        crate::os_keychain::store_next(&new)?;
        let rekeyed = self.rekey(&old, &new, &recovery);
        old.zeroize();
        if let Err(e) = rekeyed {
            let _ = crate::os_keychain::delete_next();
            new.zeroize();
            return Err(e);
        }
        self.encryption_key = Some(new);
        // Failing here is not fatal: the parked key still fits and moves into place at the next unlock. The code must reach the user either way.
        if crate::os_keychain::store_key(&new).is_ok() {
            let _ = crate::os_keychain::delete_next();
        }
        new.zeroize();
        Ok(code)
    }

    /// Every encrypted row from `old` to `new`, with the new recovery seal and
    /// key check: one transaction, so the file is under one key or the other.
    fn rekey(&self, old: &[u8; KEY_LEN], new: &[u8; KEY_LEN], recovery: &Recovery) -> Result<(), String> {
        self.bind_rows(old)?;
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        // A row that no longer opens stays as it is: it was unreadable before and stays the only damaged one.
        reseal_rows(&tx, |table, column, id, blob| {
            let aad = crypto::row_aad(table, column, id);
            let mut plain = crypto::open(old, &aad, &blob).ok()?;
            let sealed = crypto::seal(new, &aad, &plain);
            plain.zeroize();
            Some(sealed)
        })?;
        tx.execute(
            "UPDATE vault_meta SET recovery = ?1, key_check = ?2 WHERE id = 1",
            params![serde_json::to_string(recovery).map_err(err)?, key_check(new)],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    /// Opens the vault with the recovery code and sets a new PIN: for a
    /// forgotten PIN, and for a key the system's store lost. The key goes
    /// back into the store, so the next unlock is the usual one. 2FA goes
    /// off: the code is also the way back for a lost phone.
    pub fn recovery_unlock(&mut self, code: &str, new_pin: &str) -> Result<(), String> {
        validate_pin(new_pin)?;
        let recovery = self.recovery()?.ok_or("ten sejf nie ma kodu odzyskiwania")?;
        let key = recovery.open(&parse_code(code)?)?;
        self.bind_rows(&key)?;
        crate::os_keychain::store_key(&key)?;
        self.set_pin(new_pin)?;
        self.two_factor_off()?;
        self.encryption_key = Some(key);
        self.log(crate::access::Action::Unlock, None)?;
        self.purge_expired_trash()
    }

    pub(crate) fn dump(&self) -> Result<Dump, String> {
        let key = self.require_key()?;
        let mut skipped = 0;
        let mut history: HashMap<i64, Vec<HistoryItem>> = HashMap::new();
        {
            let mut stmt = self.conn.prepare("SELECT entry_id, field, value_enc, replaced_at, id FROM history ORDER BY replaced_at DESC, id DESC").map_err(err)?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))).map_err(err)?;
            for row in rows {
                let (entry_id, field, blob, replaced_at, id) = row.map_err(err)?;
                match crypto::open(&key, &crypto::row_aad("history", "value_enc", id), &blob).ok().and_then(|plain| String::from_utf8(plain).ok()) {
                    Some(value) => history.entry(entry_id).or_default().push(HistoryItem { field, value, replaced_at }),
                    None => skipped += 1,
                }
            }
        }
        let (mut attachments, damaged_files) = self.dump_attachments()?;
        skipped += damaged_files;
        let all = self.live_entries()?;
        let total = all.len();
        let entries: Vec<DumpEntry> = all
            .into_iter()
            .filter_map(|(row, data)| Some((row, data.ok()?)))
            .map(|(row, data)| DumpEntry {
                folder_id: row.folder_id,
                title: row.title,
                template_id: row.template_id,
                favorite: row.favorite,
                created: row.created,
                last_used: row.last_used,
                data,
                history: history.remove(&row.id).unwrap_or_default(),
                attachments: attachments.remove(&row.id).unwrap_or_default(),
            })
            .collect();
        skipped += total - entries.len();
        Ok(Dump { folders: self.list_folders()?, templates: self.list_templates()?, entries, skipped })
    }

    /// Adds everything in `dump` under `root`: its top folder becomes
    /// `root`, the rest is rebuilt beneath; templates are matched by name
    /// and made where missing. A folder already in the vault under the same
    /// name and parent takes the dump's entries instead of getting a twin.
    /// `moves` sends single entries (by position) to other folders; one of
    /// the dump's folders that this empties is not made. One transaction —
    /// all of it or none.
    pub(crate) fn merge_dump(&self, dump: &Dump, root: i64, moves: &HashMap<usize, i64>) -> Result<usize, String> {
        let key = self.require_key()?;
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        let mut folders: Vec<&FolderInfo> = dump.folders.iter().collect();
        folders.sort_by_key(|f| f.id);
        let mut folder_map: HashMap<i64, i64> = HashMap::new();
        let before = self.list_folders()?;
        let emptied = |id: i64| {
            let mut inside = dump.entries.iter().enumerate().filter(|(_, e)| e.folder_id == id).peekable();
            inside.peek().is_some() && inside.all(|(i, _)| moves.contains_key(&i)) && !dump.folders.iter().any(|f| f.parent_id == Some(id))
        };
        for f in folders {
            let target = match f.parent_id {
                None => root,
                Some(_) if emptied(f.id) => continue,
                Some(parent) => {
                    let parent = folder_map.get(&parent).copied().unwrap_or(root);
                    match before.iter().find(|b| b.parent_id == Some(parent) && b.name == f.name.trim()) {
                        Some(there) => there.id,
                        None => self.add_folder(&f.name, parent)?,
                    }
                }
            };
            folder_map.insert(f.id, target);
        }
        let mut template_map: HashMap<i64, i64> = HashMap::new();
        for t in &dump.templates {
            let id = match self.template_id_by_name(&t.name)? {
                Some(id) => id,
                None => self.add_template(&t.name, &t.fields)?,
            };
            template_map.insert(t.id, id);
        }
        for (i, e) in dump.entries.iter().enumerate() {
            let folder = moves.get(&i).or_else(|| folder_map.get(&e.folder_id)).copied().unwrap_or(root);
            let template = e.template_id.and_then(|t| template_map.get(&t).copied());
            let title = if e.title.trim().is_empty() { "Bez nazwy" } else { e.title.trim() };
            let id = self.insert_entry(folder, title, template, &e.data, e.favorite, e.created, e.last_used)?;
            for h in &e.history {
                self.insert_history(&key, id, &h.field, &h.value, h.replaced_at)?;
            }
            self.restore_attachments(id, &e.attachments)?;
        }
        tx.commit().map_err(err)?;
        Ok(dump.entries.len())
    }

    /// Writes an encrypted backup of the whole vault to `path`. Needs a
    /// recovery code: a backup nothing can open would only look like one.
    pub fn backup_write(&self, path: &Path) -> Result<BackupInfo, String> {
        let key = self.require_key()?;
        let recovery = self.recovery()?.ok_or("najpierw utwórz kod odzyskiwania — bez niego kopii nie da się otworzyć")?;
        let dump = self.dump()?;
        let created = now_unix();
        // A key of its own per file: stream nonces never meet the vault key's other uses.
        let file_key = Zeroizing::new(crypto::generate_key());
        let nonce: [u8; NONCE_PREFIX] = rand::random();
        let header = BackupHeader { created, entries: dump.entries.len(), recovery, key: B64.encode(crypto::encrypt(&key, &*file_key)), nonce: B64.encode(nonce) };
        let header = serde_json::to_vec(&header).map_err(err)?;
        write_private_with(path, |file| {
            let mut sealed = SealWriter::new(BufWriter::new(file), &header, &file_key, &nonce)?;
            // Deflate wins back base64's third on attachments and shrinks the text several times.
            let mut json = BufWriter::new(DeflateEncoder::new(&mut sealed, Compression::default()));
            serde_json::to_writer(&mut json, &dump)?;
            json.into_inner().map_err(|e| e.into_error())?.finish()?;
            sealed.finish()?.flush()
        })?;
        self.log(crate::access::Action::Backup, None)?;
        Ok(BackupInfo { entries: dump.entries.len(), created, skipped: dump.skipped })
    }

    /// Makes a new vault on this computer from a backup and its recovery
    /// code, with a new PIN. Only into an empty vault: restoring over one
    /// would mix two vaults or lose one.
    pub fn backup_restore(&mut self, path: &Path, code: &str, pin: &str) -> Result<usize, String> {
        if self.is_initialized()? {
            return Err("sejf już istnieje — kopię można przywrócić tylko zamiast pustego sejfu".into());
        }
        validate_pin(pin)?;
        crate::store::ensure_key_slot_free()?;
        let (key, recovery, dump) = read_backup(path, code)?;
        let restored = self.restore_into_new(key, pin, &recovery, &dump)?;
        self.keep_key(&key)?;
        Ok(restored)
    }

    /// The keychain-free part of a restore, so tests can run it. All or
    /// nothing: a restore that fails halfway leaves an empty vault, not a
    /// half-filled one that refuses the next try.
    fn restore_into_new(&mut self, key: [u8; KEY_LEN], pin: &str, recovery: &Recovery, dump: &Dump) -> Result<usize, String> {
        // init is one transaction and fails on an existing vault before touching it; only what follows it is undone.
        self.init(pin, key)?;
        let restored = self.save_recovery(recovery).and_then(|_| self.merge_dump(dump, ROOT_FOLDER, &HashMap::new()));
        if restored.is_err() {
            self.clear_quietly();
        }
        restored
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::tests::{add, login};
    use crate::store::tests::vault;

    const FAST: KdfParams = KdfParams { m_cost_kib: 8, t_cost: 1, p_cost: 1 };

    fn fast_seal(code: &str, key: &[u8; KEY_LEN]) -> Recovery {
        let salt = crypto::random_salt();
        let kek = crypto::hash_pin(code, &salt, &FAST).unwrap();
        Recovery { salt: B64.encode(salt), wrapped: B64.encode(crypto::encrypt(&kek, key)), m: FAST.m_cost_kib, t: FAST.t_cost, p: FAST.p_cost, created: 1 }
    }

    #[test]
    fn the_code_opens_the_key_and_nothing_else_does() {
        let key = [42u8; KEY_LEN];
        let code = parse_code(&crypto::recovery_code()).unwrap();
        let sealed = fast_seal(&code, &key);
        assert_eq!(sealed.open(&code).unwrap(), key);
        let other = parse_code(&crypto::recovery_code()).unwrap();
        assert!(sealed.open(&other).is_err());
        assert!(parse_code("to nie kod").is_err());
    }

    #[test]
    fn a_new_key_reads_everything_and_the_old_one_nothing() {
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Bank", "pierwsze");
        vault.update_entry(id, login("Bank", "ja", "drugie")).unwrap();
        vault.insert_attachment(id, "umowa.pdf", b"tresc", 0).unwrap();
        let (old, new) = ([7u8; KEY_LEN], [9u8; KEY_LEN]);
        let code = parse_code(&crypto::recovery_code()).unwrap();
        vault.rekey(&old, &new, &fast_seal(&code, &new)).unwrap();

        vault.encryption_key = Some(new);
        assert_eq!(vault.entry_detail(id, true).unwrap().data.fields[1].value, "drugie");
        let dump = vault.dump().unwrap();
        assert_eq!((dump.skipped, dump.entries[0].history.len(), dump.entries[0].attachments[0].name.as_str()), (0, 1, "umowa.pdf"));
        assert_eq!(vault.recovery().unwrap().unwrap().open(&code).unwrap(), new);
        let check: Vec<u8> = vault.conn.query_row("SELECT key_check FROM vault_meta", [], |r| r.get(0)).unwrap();
        assert!(crypto::decrypt(&new, &check).is_ok() && crypto::decrypt(&old, &check).is_err());

        vault.encryption_key = Some(old);
        assert!(vault.entry_detail(id, true).is_err(), "the old key opens nothing");
    }

    #[test]
    fn a_crafted_backup_cannot_make_argon2_eat_the_machine() {
        let code = parse_code(&crypto::recovery_code()).unwrap();
        let mut sealed = fast_seal(&code, &[1u8; KEY_LEN]);
        sealed.m = u32::MAX;
        assert!(sealed.open(&code).is_err(), "refused before hashing");
    }

    #[test]
    fn a_restore_that_fails_halfway_leaves_no_vault_behind() {
        let source = vault();
        add(&source, ROOT_FOLDER, "Poczta", "haslo");
        let mut dump = source.dump().unwrap();
        dump.folders.push(FolderInfo { id: 99, parent_id: Some(ROOT_FOLDER), name: "x".repeat(300) });
        let code = parse_code(&crypto::recovery_code()).unwrap();
        let recovery = fast_seal(&code, &[9u8; KEY_LEN]);

        let mut target = Vault::open(Path::new(":memory:")).unwrap();
        assert!(target.restore_into_new([9u8; KEY_LEN], "111111", &recovery, &dump).is_err());
        assert!(!target.is_initialized().unwrap(), "nothing half-restored blocks the next try");
        dump.folders.pop();
        assert_eq!(target.restore_into_new([9u8; KEY_LEN], "111111", &recovery, &dump).unwrap(), 1);
    }

    #[test]
    fn a_dump_moves_a_whole_vault_with_folders_templates_and_history() {
        let source = vault();
        let work = source.add_folder("Praca", ROOT_FOLDER).unwrap();
        let inner = source.add_folder("Serwery", work).unwrap();
        let tmpl = source.add_template("Serwer", &[crate::store::TemplateField { name: "Host".into(), secret: false }]).unwrap();
        let id = add(&source, inner, "VPS", "pierwsze");
        source.update_entry(id, login("VPS", "root", "drugie")).unwrap();
        source.set_favorite(id, true).unwrap();
        crate::entries::tests::add_with_template(&source, ROOT_FOLDER, "Inny", Some(tmpl));
        let gone = add(&source, ROOT_FOLDER, "Usunięty", "x");
        source.delete_entry(gone).unwrap();

        let dump = source.dump().unwrap();
        assert_eq!(dump.entries.len(), 2, "the trash stays behind");

        let mut target = Vault::open(Path::new(":memory:")).unwrap();
        let code = parse_code(&crypto::recovery_code()).unwrap();
        let recovery = fast_seal(&code, &[9u8; KEY_LEN]);
        assert_eq!(target.restore_into_new([9u8; KEY_LEN], "111111", &recovery, &dump).unwrap(), 2);

        let structure = target.list_structure().unwrap();
        let names: Vec<&str> = structure.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Główny folder", "Praca", "Serwery"]);
        let vps = structure.entries.iter().find(|e| e.title == "VPS").unwrap();
        let serwery = structure.folders.iter().find(|f| f.name == "Serwery").unwrap();
        assert_eq!(vps.folder_id, serwery.id);
        assert!(vps.favorite);
        let history = target.entry_history(vps.id).unwrap();
        assert_eq!(history[0].value, "pierwsze");
        let other = structure.entries.iter().find(|e| e.title == "Inny").unwrap();
        assert_eq!(target.list_templates().unwrap().iter().find(|t| Some(t.id) == other.template_id).unwrap().name, "Serwer");
        assert!(target.recovery_status().unwrap().set);
        assert!(target.restore_into_new([9u8; KEY_LEN], "111111", &recovery, &dump).is_err(), "not over an existing vault");
        assert_eq!(target.list_structure().unwrap().entries.len(), 2, "and the existing vault is untouched");
    }

    #[test]
    fn a_backup_file_holds_no_plaintext() {
        let vault = vault();
        add(&vault, ROOT_FOLDER, "Bank Tajny", "super-tajne-hasło");
        let path = std::env::temp_dir().join(format!("posma-backup-{}.posmavault", std::process::id()));
        assert!(vault.backup_write(&path).is_err(), "no recovery code yet");
        vault.save_recovery(&fast_seal(&parse_code(&crypto::recovery_code()).unwrap(), &[7u8; KEY_LEN])).unwrap();
        let info = vault.backup_write(&path).unwrap();
        assert_eq!(info.entries, 1);
        let bytes = std::fs::read(&path).unwrap();
        let holds = |needle: &str| bytes.windows(needle.len()).any(|w| w == needle.as_bytes());
        assert!(!holds("super-tajne-hasło") && !holds("Bank Tajny"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_backup_opens_with_its_code_only_and_is_about_the_size_of_its_files() {
        let vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Bank", "tajne-haslo");
        // A scan or a PDF: as good as incompressible.
        let scan: Vec<u8> = (0..1_000_000).map(|_| rand::random::<u8>()).collect();
        vault.insert_attachment(id, "skan.pdf", &scan, 0).unwrap();
        let key = vault.encryption_key.unwrap();
        let code = parse_code(&crypto::recovery_code()).unwrap();
        vault.save_recovery(&fast_seal(&code, &key)).unwrap();
        let path = std::env::temp_dir().join(format!("posma-backup-size-{}.posmavault", std::process::id()));
        vault.backup_write(&path).unwrap();

        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size < 1_050_000, "1 MB of attachment, about 1 MB of backup, not 1.8 MB ({size})");
        let (opened, _, dump) = read_backup(&path, &code).unwrap();
        assert_eq!(opened, key);
        assert_eq!(dump.entries[0].attachments[0].data, B64.encode(&scan));
        assert_eq!(dump.entries[0].data.fields[1].value, "tajne-haslo");
        assert!(read_backup(&path, &parse_code(&crypto::recovery_code()).unwrap()).is_err(), "another code opens nothing");
        std::fs::remove_file(&path).unwrap();
    }
}
