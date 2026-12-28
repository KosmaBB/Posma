//! Files attached to entries. Name and content are encrypted with the vault
//! key like the entry itself; only the size and the date are not. They live
//! in vault.db, travel in backups and the JSON export, and go with their
//! entry when it leaves the trash for good.

use std::collections::HashMap;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::access::Action;
use crate::crypto;
use crate::store::{clean_name, err, now_unix, Vault};
use crate::transfer::write_private;

const MB: u64 = 1024 * 1024;
/// Scans, key files and PDFs fit; a film does not belong in a password vault.
pub const MAX_FILE: u64 = 10 * MB;
/// Every backup carries all of them, base64 inside base64, and has to stay
/// under what a restore reads (transfer.rs MAX_READ).
pub const MAX_TOTAL: u64 = 100 * MB;
/// Empty files cost nothing against MAX_TOTAL, so their number has a cap of its own.
pub const MAX_COUNT: i64 = 1000;

#[derive(Serialize, Debug)]
pub struct AttachmentInfo {
    /// Its name no longer decrypts: it can only be removed.
    pub damaged: bool,
    pub id: i64,
    pub name: String,
    pub size: u64,
    pub added: i64,
}

/// An attachment inside a backup or a JSON export: the file in base64.
#[derive(Serialize, Deserialize, Clone)]
pub struct DumpAttachment {
    pub name: String,
    pub added: i64,
    pub data: String,
}

impl Vault {
    /// Reads the file at `path` into the entry. The entry must not be in the trash.
    pub fn add_attachment(&self, entry_id: i64, path: &Path) -> Result<AttachmentInfo, String> {
        let live: Option<()> = self.conn.query_row("SELECT 1 FROM entries WHERE id = ?1 AND deleted_at IS NULL", params![entry_id], |_| Ok(())).optional().map_err(err)?;
        live.ok_or("nie ma takiego wpisu albo jest w koszu")?;
        let meta = std::fs::metadata(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?;
        if !meta.is_file() {
            return Err("to nie jest plik".into());
        }
        // Checked before reading, so a huge file is refused without filling memory.
        if meta.len() > MAX_FILE {
            return Err(format!("plik jest większy niż {} MB", MAX_FILE / MB));
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut bytes = std::fs::read(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?;
        let added = now_unix() as i64;
        let id = self.insert_attachment(entry_id, &name, &bytes, added);
        let size = bytes.len() as u64;
        bytes.zeroize();
        Ok(AttachmentInfo { id: id?, damaged: false, name, size, added })
    }

    /// Writes an attachment as given — for new files, imports and restores alike.
    pub(crate) fn insert_attachment(&self, entry_id: i64, name: &str, bytes: &[u8], added: i64) -> Result<i64, String> {
        let key = self.require_key()?;
        let name = clean_name(name, "załącznik")?;
        let size = bytes.len() as u64;
        if size > MAX_FILE {
            return Err(format!("plik „{name}” jest większy niż {} MB", MAX_FILE / MB));
        }
        let (used, count): (i64, i64) = self.conn.query_row("SELECT COALESCE(SUM(size), 0), COUNT(*) FROM attachments", [], |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?;
        if count >= MAX_COUNT {
            return Err(format!("sejf ma już {MAX_COUNT} załączników"));
        }
        if used as u64 + size > MAX_TOTAL {
            return Err(format!("załączniki w sejfie zajęłyby ponad {} MB", MAX_TOTAL / MB));
        }
        let id = self.next_id("attachments")?;
        self.conn
            .execute(
                "INSERT INTO attachments (id, entry_id, name_enc, size, added, data_enc) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    entry_id,
                    crypto::seal(&key, &crypto::row_aad("attachments", "name_enc", id), name.as_bytes()),
                    size as i64,
                    added,
                    crypto::seal(&key, &crypto::row_aad("attachments", "data_enc", id), bytes)
                ],
            )
            .map_err(err)?;
        Ok(id)
    }

    /// The entry's attachments without their content, oldest first.
    pub(crate) fn attachments_of(&self, entry_id: i64) -> Result<Vec<AttachmentInfo>, String> {
        let key = self.require_key()?;
        let mut stmt = self.conn.prepare("SELECT id, name_enc, size, added FROM attachments WHERE entry_id = ?1 ORDER BY added, id").map_err(err)?;
        let rows = stmt.query_map(params![entry_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))).map_err(err)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name_enc, size, added) = row.map_err(err)?;
            let name = crypto::open(&key, &crypto::row_aad("attachments", "name_enc", id), &name_enc).ok().and_then(|plain| String::from_utf8(plain).ok());
            out.push(AttachmentInfo { id, damaged: name.is_none(), name: name.unwrap_or_default(), size: size as u64, added });
        }
        Ok(out)
    }

    /// Decrypts an attachment to `path`, readable only by the user.
    pub fn save_attachment(&mut self, id: i64, path: &Path) -> Result<(), String> {
        let key = self.require_key()?;
        let (entry, title, name, blob): (i64, String, Vec<u8>, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT a.entry_id, e.title, a.name_enc, a.data_enc FROM attachments a JOIN entries e ON e.id = a.entry_id WHERE a.id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(err)?
            .ok_or("nie ma takiego załącznika")?;
        let name = crypto::open(&key, &crypto::row_aad("attachments", "name_enc", id), &name).ok().and_then(|n| String::from_utf8(n).ok()).unwrap_or_default();
        self.release(entry, &title, &name, Action::File)?;
        let mut bytes = crypto::open(&key, &crypto::row_aad("attachments", "data_enc", id), &blob).map_err(|_| "ten załącznik jest uszkodzony i nie da się go odczytać — możesz go usunąć".to_string())?;
        let written = write_private(path, &bytes);
        bytes.zeroize();
        written
    }

    pub fn delete_attachment(&self, id: i64) -> Result<(), String> {
        self.require_key()?;
        self.conn.execute("DELETE FROM attachments WHERE id = ?1", params![id]).map_err(err)?;
        Ok(())
    }

    /// Every attachment in the clear, by entry — for backups and the JSON
    /// export — and how many were left out because they no longer decrypt.
    pub(crate) fn dump_attachments(&self) -> Result<(HashMap<i64, Vec<DumpAttachment>>, usize), String> {
        let key = self.require_key()?;
        let mut stmt = self.conn.prepare("SELECT entry_id, name_enc, added, data_enc, id FROM attachments ORDER BY added, id").map_err(err)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, i64>(4)?))).map_err(err)?;
        let mut out: HashMap<i64, Vec<DumpAttachment>> = HashMap::new();
        let mut skipped = 0;
        for row in rows {
            let (entry_id, name_enc, added, data_enc, id) = row.map_err(err)?;
            let name = crypto::open(&key, &crypto::row_aad("attachments", "name_enc", id), &name_enc).ok().and_then(|plain| String::from_utf8(plain).ok());
            let (Some(name), Ok(mut bytes)) = (name, crypto::open(&key, &crypto::row_aad("attachments", "data_enc", id), &data_enc)) else {
                skipped += 1;
                continue;
            };
            out.entry(entry_id).or_default().push(DumpAttachment { name, added, data: B64.encode(&bytes) });
            bytes.zeroize();
        }
        Ok((out, skipped))
    }

    /// Puts attachments from a backup or an export back onto a new entry.
    pub(crate) fn restore_attachments(&self, entry_id: i64, attachments: &[DumpAttachment]) -> Result<(), String> {
        for a in attachments {
            let mut bytes = B64.decode(&a.data).map_err(|_| format!("załącznik „{}” w pliku jest uszkodzony", a.name))?;
            let inserted = self.insert_attachment(entry_id, &a.name, &bytes, a.added);
            bytes.zeroize();
            inserted?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::tests::add;
    use crate::store::tests::vault;
    use crate::store::ROOT_FOLDER;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("posma-attach-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_file_goes_in_encrypted_and_comes_out_the_same() {
        let mut vault = vault();
        let entry = add(&vault, ROOT_FOLDER, "Bank", "hasło");
        let source = temp_file("skan-dowodu.pdf", b"%PDF tajna tresc dokumentu");
        let info = vault.add_attachment(entry, &source).unwrap();
        assert_eq!((info.name.as_str(), info.size), ("skan-dowodu.pdf", 26));

        let detail = vault.entry_detail(entry, true).unwrap();
        assert_eq!(detail.attachments.len(), 1);
        assert_eq!(detail.attachments[0].name, "skan-dowodu.pdf");

        let raw: (Vec<u8>, Vec<u8>) = vault.conn.query_row("SELECT name_enc, data_enc FROM attachments", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let raw = [raw.0, raw.1].concat();
        assert!(!raw.windows(5).any(|w| w == b"tajna" || w == b"skan-"), "neither name nor content in the clear");

        let target = source.with_file_name("zapisany.pdf");
        vault.save_attachment(info.id, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"%PDF tajna tresc dokumentu");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        }

        vault.delete_attachment(info.id).unwrap();
        assert!(vault.entry_detail(entry, true).unwrap().attachments.is_empty());
        std::fs::remove_dir_all(source.parent().unwrap()).unwrap();
    }

    #[test]
    fn too_big_files_and_trashed_entries_are_refused() {
        let vault = vault();
        let entry = add(&vault, ROOT_FOLDER, "Bank", "hasło");
        assert!(vault.insert_attachment(entry, "duzy.bin", &vec![0u8; MAX_FILE as usize + 1], 0).is_err());
        let full = vec![1u8; MAX_FILE as usize];
        for i in 0..(MAX_TOTAL / MAX_FILE) {
            vault.insert_attachment(entry, &format!("plik-{i}"), &full, 0).unwrap();
        }
        assert!(vault.insert_attachment(entry, "jeszcze-jeden", b"x", 0).is_err(), "the vault-wide limit holds");
        vault.conn.execute("DELETE FROM attachments", []).unwrap();
        vault.conn.execute_batch("BEGIN").unwrap();
        for i in 0..MAX_COUNT {
            vault.insert_attachment(entry, &format!("pusty-{i}"), b"", 0).unwrap();
        }
        vault.conn.execute_batch("COMMIT").unwrap();
        assert!(vault.insert_attachment(entry, "pusty", b"", 0).is_err(), "so does the count of empty files");

        let other = add(&vault, ROOT_FOLDER, "Inny", "hasło");
        vault.delete_entry(other).unwrap();
        let file = temp_file("a.txt", b"a");
        assert!(vault.add_attachment(other, &file).is_err(), "not onto an entry in the trash");
        assert!(vault.add_attachment(entry, file.parent().unwrap()).is_err(), "not a folder");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn attachments_leave_with_their_entry_and_travel_in_a_dump() {
        let vault = vault();
        let entry = add(&vault, ROOT_FOLDER, "Serwer", "hasło");
        vault.insert_attachment(entry, "klucz.pem", b"-----BEGIN KEY-----", 42).unwrap();

        let dump = vault.dump().unwrap();
        let mut target = crate::store::tests::vault();
        target.merge_dump(&dump, ROOT_FOLDER, &Default::default()).unwrap();
        let copied = target.list_structure().unwrap().entries[0].id;
        let detail = target.entry_detail(copied, true).unwrap();
        assert_eq!((detail.attachments[0].name.as_str(), detail.attachments[0].added), ("klucz.pem", 42));
        let out = std::env::temp_dir().join(format!("posma-attach-{}-out.pem", std::process::id()));
        target.save_attachment(detail.attachments[0].id, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"-----BEGIN KEY-----");
        std::fs::remove_file(&out).unwrap();

        vault.delete_entry(entry).unwrap();
        vault.purge_entry(entry).unwrap();
        let left: i64 = vault.conn.query_row("SELECT COUNT(*) FROM attachments", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }
}
