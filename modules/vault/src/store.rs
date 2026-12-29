//! SQLite-backed vault storage: the schema and its migration, the PIN and
//! its lockout, the key's life in memory (zeroized on lock/drop), folders
//! and templates. Entries live in entries.rs, the recovery code and backups
//! in recovery.rs, import/export in transfer.rs, the audit in audit.rs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::access::Action;
use crate::crypto::{self, KdfParams, KEY_LEN};

pub(crate) const DEFAULT_TEMPLATES: &[(&str, &[(&str, bool)])] = &[
    ("Login", &[("Nazwa użytkownika", false), ("Hasło", true), ("URL", false)]),
    ("Karta kredytowa", &[("Imię i nazwisko na karcie", false), ("Numer karty", true), ("Data ważności (MM/RR)", true), ("Kod CVC/CVV", true)]),
    ("Licencja na oprogramowanie", &[("Nazwa produktu", false), ("Klucz licencyjny", true), ("Email licencji", false)]),
    ("Bezpieczna notatka", &[]),
    ("Klucz SSH", &[("Klucz prywatny", true), ("Klucz publiczny", false), ("Odcisk", false)]),
    IDENTITY_TEMPLATE,
];

const IDENTITY_TEMPLATE: (&str, &[(&str, bool)]) = (
    "Tożsamość",
    &[
        ("Imię i nazwisko", false),
        ("Data urodzenia", false),
        ("PESEL", true),
        ("Numer dowodu osobistego", true),
        ("Numer paszportu", true),
        ("Adres", false),
        ("Telefon", false),
        ("E-mail", false),
    ],
);

/// The vault file's format (PRAGMA user_version) this build writes.
const SCHEMA: i64 = 8;
/// Encrypted under the vault key in vault_meta.key_check: tells which key
/// the rows are under, so a stale key is caught before it reads anything.
const KEY_CHECK: &[u8] = b"posma-vault-key";

pub(crate) fn key_check(key: &[u8; KEY_LEN]) -> Vec<u8> {
    crypto::encrypt(key, KEY_CHECK)
}

/// The folder every vault starts with; it cannot be deleted.
pub(crate) const ROOT_FOLDER: i64 = 1;
const NAME_MAX: usize = 200;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TemplateField {
    pub name: String,
    pub secret: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TemplateInfo {
    pub id: i64,
    pub name: String,
    pub fields: Vec<TemplateField>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct FolderInfo {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
}

pub struct Vault {
    pub(crate) conn: Connection,
    pub(crate) encryption_key: Option<[u8; KEY_LEN]>,
    /// SHA-1 → times seen in breaches, from this session's breach check.
    /// Kept in memory only and dropped on lock — see audit.rs.
    pub(crate) breached: HashMap<String, u64>,
    pub(crate) breaches_checked: bool,
    /// Whether this process's session passed the 2FA code (two_factor.rs);
    /// forgotten when the screen locks, the computer sleeps or an alarm goes off.
    pub(crate) second_factor: bool,
    /// A 2FA secret shown for scanning, until a code from it turns 2FA on.
    pub(crate) totp_pending: Option<zeroize::Zeroizing<Vec<u8>>>,
    /// Who made the request being handled (access.rs).
    pub(crate) source: crate::access::Source,
    pub(crate) guard: crate::access::Guard,
}

/// Every unlock attempt when the vault is already initialized returns one
/// of these — distinct from a hard error, since "wrong PIN" and "locked
/// out, try later" are both normal outcomes the frontend needs to show
/// differently (remaining attempts vs. a countdown), not exceptions.
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UnlockResult {
    Success,
    WrongPin { attempts_remaining: u32 },
    /// The PIN was right, the 2FA code was not: counted like a wrong PIN.
    WrongCode { attempts_remaining: u32 },
    /// The PIN was right and a 2FA code is needed but none came: not counted,
    /// since the screen may have locked while the unlock form was up.
    CodeNeeded,
    LockedOut { retry_after_secs: u64 },
    /// The PIN is right, but the system's store no longer has the key —
    /// a reinstall keeps vault.db and loses the wallet. See `reset` and
    /// `recovery_unlock`.
    KeyMissing,
}

/// The outcome of checking a PIN against its hash, lockout included.
pub(crate) enum PinCheck {
    Right,
    Wrong { remaining: u32 },
    LockedOut { secs: u64 },
}

impl PinCheck {
    /// For actions that need the PIN again (export): anything but Right is an error.
    pub(crate) fn require(self) -> Result<(), String> {
        match self {
            PinCheck::Right => Ok(()),
            PinCheck::Wrong { remaining } => Err(format!("nieprawidłowy PIN — zostało prób: {remaining}")),
            PinCheck::LockedOut { secs } => Err(format!("zbyt wiele prób — spróbuj ponownie za {secs} s")),
        }
    }
}

const MAX_ATTEMPTS_BEFORE_LOCKOUT: u32 = 5;
const LOCKOUT_BASE_SECS: u64 = 30;
const LOCKOUT_MAX_SECS: u64 = 300;

pub(crate) fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// The error a new vault gets when the keychain still holds a vault key.
/// The UI recognises it by this text.
pub const KEY_EXISTS: &str = "key_exists";

/// The keychain slot is one per user, vault.db is not (another data
/// folder, a file deleted by hand): a new vault taking the slot would leave
/// the other one openable only with its recovery code.
pub(crate) fn ensure_key_slot_free() -> Result<(), String> {
    match crate::os_keychain::load_key()? {
        Some(mut key) => {
            key.zeroize();
            Err(KEY_EXISTS.into())
        }
        None => Ok(()),
    }
}

/// A PIN is 6 to 128 characters of any kind. The apps hand it over in
/// Unicode NFC, so "ą" typed on another system is the same PIN.
pub(crate) const PIN_MIN: usize = 6;
pub(crate) const PIN_MAX: usize = 128;

pub(crate) fn validate_pin(pin: &str) -> Result<(), String> {
    if !(PIN_MIN..=PIN_MAX).contains(&pin.chars().count()) {
        return Err(format!("PIN musi mieć od {PIN_MIN} do {PIN_MAX} znaków"));
    }
    Ok(())
}

/// A trimmed, non-empty name of sane length.
pub(crate) fn clean_name(name: &str, what: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("{what}: nazwa nie może być pusta"));
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("{what}: nazwa jest dłuższa niż {NAME_MAX} znaków"));
    }
    Ok(name.to_string())
}

fn clean_template_fields(fields: &[TemplateField]) -> Result<Vec<TemplateField>, String> {
    let mut out: Vec<TemplateField> = Vec::new();
    for f in fields {
        let name = clean_name(&f.name, "pole szablonu")?;
        if out.iter().any(|o| o.name.to_lowercase() == name.to_lowercase()) {
            return Err(format!("pole „{name}” powtarza się w szablonie"));
        }
        out.push(TemplateField { name, secret: f.secret });
    }
    Ok(out)
}

impl Vault {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(err)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
        if version > SCHEMA {
            return Err(format!("ten sejf zapisała nowsza wersja modułu sejfu (format {version}, ta zna {SCHEMA}), więc ta go nie otworzy, żeby go nie uszkodzić — zaktualizuj moduł sejfu"));
        }
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS vault_meta (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 pin_salt BLOB NOT NULL,
                 pin_hash BLOB NOT NULL,
                 kdf_m_cost INTEGER NOT NULL,
                 kdf_t_cost INTEGER NOT NULL,
                 kdf_p_cost INTEGER NOT NULL,
                 failed_attempts INTEGER NOT NULL DEFAULT 0,
                 locked_until_unix INTEGER
             );
             CREATE TABLE IF NOT EXISTS folders (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 parent_id INTEGER,
                 name TEXT NOT NULL,
                 FOREIGN KEY (parent_id) REFERENCES folders(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS templates (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL UNIQUE,
                 fields TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS entries (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 folder_id INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 template_id INTEGER,
                 encrypted_fields BLOB NOT NULL,
                 last_modified TEXT DEFAULT CURRENT_TIMESTAMP,
                 FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE,
                 FOREIGN KEY (template_id) REFERENCES templates(id)
             );",
        )
        .map_err(err)?;
        let has_vault = conn.query_row("SELECT 1 FROM vault_meta WHERE id = 1", [], |_| Ok(())).optional().map_err(err)?.is_some();
        let copy = if version < SCHEMA && has_vault { Some(keep_copy(&conn, path, version)?) } else { None };
        migrate(&conn).map_err(|e| match &copy {
            Some(copy) => format!("{e} — sejf sprzed aktualizacji jest w {}", copy.display()),
            None => e,
        })?;
        Ok(Vault {
            conn,
            encryption_key: None,
            breached: HashMap::new(),
            breaches_checked: false,
            second_factor: false,
            totp_pending: None,
            source: Default::default(),
            guard: Default::default(),
        })
    }

    pub fn is_initialized(&self) -> Result<bool, String> {
        self.conn.query_row("SELECT 1 FROM vault_meta WHERE id = 1", [], |_| Ok(())).optional().map(|row| row.is_some()).map_err(err)
    }

    pub fn is_unlocked(&self) -> bool {
        self.encryption_key.is_some()
    }

    pub fn lock(&mut self) {
        if let Some(mut key) = self.encryption_key.take() {
            key.zeroize();
        }
        self.breached.clear();
        self.breaches_checked = false;
        self.guard.clear();
        self.totp_pending = None;
    }

    /// Generates a brand-new random AES-256-GCM key (never derived from the
    /// PIN) and hands it to the OS keychain — see os_keychain.rs. The PIN
    /// only ever gates *retrieving* that key, never derives it.
    pub fn create(&mut self, pin: &str) -> Result<(), String> {
        if self.is_initialized()? {
            return Err("sejf już istnieje".into());
        }
        validate_pin(pin)?;
        ensure_key_slot_free()?;
        let key = crypto::generate_key();
        self.init(pin, key)?;
        self.keep_key(&key)
    }

    /// Hands the key of a vault just written to the keychain. Done last, so
    /// a failure anywhere before leaves no key behind; a failure here
    /// leaves no vault behind.
    pub(crate) fn keep_key(&mut self, key: &[u8; KEY_LEN]) -> Result<(), String> {
        if let Err(e) = crate::os_keychain::store_key(key) {
            let _ = self.clear();
            return Err(e);
        }
        Ok(())
    }

    /// Writes a new vault's rows around `key` and leaves it unlocked. The
    /// caller has already put the key where it belongs.
    pub(crate) fn init(&mut self, pin: &str, key: [u8; KEY_LEN]) -> Result<(), String> {
        validate_pin(pin)?;
        let params_kdf = KdfParams::default();
        let salt = crypto::random_salt();
        let pin_hash = crypto::hash_pin(pin, &salt, &params_kdf)?;
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute(
            "INSERT INTO vault_meta (id, pin_salt, pin_hash, kdf_m_cost, kdf_t_cost, kdf_p_cost, failed_attempts, locked_until_unix, key_check, rows_bound)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, 1)",
            params![salt.to_vec(), pin_hash.to_vec(), params_kdf.m_cost_kib, params_kdf.t_cost, params_kdf.p_cost, key_check(&key)],
        )
        .map_err(err)?;
        tx.execute("INSERT INTO folders (id, parent_id, name) VALUES (?1, NULL, 'Główny folder')", params![ROOT_FOLDER]).map_err(err)?;
        for (name, fields) in DEFAULT_TEMPLATES {
            let fields: Vec<TemplateField> = fields.iter().map(|(n, s)| TemplateField { name: n.to_string(), secret: *s }).collect();
            tx.execute("INSERT OR IGNORE INTO templates (name, fields) VALUES (?1, ?2)", params![name, serde_json::to_string(&fields).map_err(err)?])
                .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        self.encryption_key = Some(key);
        Ok(())
    }

    /// Checks the PIN against its stored hash. Five wrong attempts trigger
    /// an exponentially growing lockout (persisted in vault_meta, so it
    /// survives a process restart) rather than letting a script hammer all
    /// million 6-digit combinations.
    pub(crate) fn check_pin(&mut self, pin: &str) -> Result<PinCheck, String> {
        let check = self.verify_pin(pin)?;
        if matches!(check, PinCheck::Right) {
            self.clear_failures()?;
        }
        Ok(check)
    }

    /// The PIN alone: a wrong one is counted, a right one does not yet clear
    /// the count, since unlock clears it only once the 2FA code is right too.
    pub(crate) fn verify_pin(&mut self, pin: &str) -> Result<PinCheck, String> {
        let (salt, stored_hash, m_cost, t_cost, p_cost, locked_until): (Vec<u8>, Vec<u8>, u32, u32, u32, Option<i64>) = self
            .conn
            .query_row("SELECT pin_salt, pin_hash, kdf_m_cost, kdf_t_cost, kdf_p_cost, locked_until_unix FROM vault_meta WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .map_err(err)?;

        let now = now_unix();
        if let Some(until) = locked_until {
            if until as u64 > now {
                return Ok(PinCheck::LockedOut { secs: until as u64 - now });
            }
        }

        let params_kdf = KdfParams { m_cost_kib: m_cost, t_cost, p_cost };
        let attempt_hash = crypto::hash_pin(pin, &salt, &params_kdf)?;
        if attempt_hash.as_slice() == stored_hash.as_slice() {
            return Ok(PinCheck::Right);
        }
        self.count_failure()
    }

    fn clear_failures(&self) -> Result<(), String> {
        self.conn.execute("UPDATE vault_meta SET failed_attempts = 0, locked_until_unix = NULL WHERE id = 1", []).map_err(err)?;
        Ok(())
    }

    /// One more wrong PIN or 2FA code, and the lockout it brings.
    pub(crate) fn count_failure(&self) -> Result<PinCheck, String> {
        let failed_attempts: u32 = self.conn.query_row("SELECT failed_attempts FROM vault_meta WHERE id = 1", [], |r| r.get(0)).map_err(err)?;
        let now = now_unix();
        let new_failed = failed_attempts + 1;
        let locked_until_new = if new_failed >= MAX_ATTEMPTS_BEFORE_LOCKOUT {
            let backoff = LOCKOUT_BASE_SECS.saturating_mul(1u64 << (new_failed - MAX_ATTEMPTS_BEFORE_LOCKOUT).min(10)).min(LOCKOUT_MAX_SECS);
            Some((now + backoff) as i64)
        } else {
            None
        };
        self.conn
            .execute("UPDATE vault_meta SET failed_attempts = ?1, locked_until_unix = ?2 WHERE id = 1", params![new_failed, locked_until_new])
            .map_err(err)?;
        Ok(match locked_until_new {
            Some(until) => PinCheck::LockedOut { secs: until as u64 - now },
            None => PinCheck::Wrong { remaining: MAX_ATTEMPTS_BEFORE_LOCKOUT - new_failed },
        })
    }

    /// On the right PIN, fetches the real key from the OS keychain — the
    /// PIN itself never touches the key — and empties the trash of what
    /// has sat there too long.
    pub fn unlock(&mut self, pin: &str, code: Option<&str>) -> Result<UnlockResult, String> {
        match self.verify_pin(pin)? {
            PinCheck::Wrong { remaining } => {
                self.log(Action::WrongPin, None)?;
                Ok(UnlockResult::WrongPin { attempts_remaining: remaining })
            }
            PinCheck::LockedOut { secs } => Ok(UnlockResult::LockedOut { retry_after_secs: secs }),
            PinCheck::Right => match self.current_key()? {
                Some(key) => self.admit(key, code),
                None => {
                    self.clear_failures()?;
                    Ok(UnlockResult::KeyMissing)
                }
            },
        }
    }

    /// After the right PIN, with the key it fetched: the 2FA code when one
    /// is needed (two_factor.rs), then the vault opens.
    pub(crate) fn admit(&mut self, key: [u8; KEY_LEN], code: Option<&str>) -> Result<UnlockResult, String> {
        // Before the 2FA secret is read: an older vault has it sealed without its id.
        self.bind_rows(&key)?;
        let code = code.filter(|c| !c.trim().is_empty());
        if !self.code_passes(&key, code)? {
            if code.is_none() {
                return Ok(UnlockResult::CodeNeeded);
            }
            self.log(Action::WrongCode, None)?;
            return Ok(match self.count_failure()? {
                PinCheck::LockedOut { secs } => UnlockResult::LockedOut { retry_after_secs: secs },
                PinCheck::Wrong { remaining } => UnlockResult::WrongCode { attempts_remaining: remaining },
                PinCheck::Right => unreachable!("a failure counted is never right"),
            });
        }
        self.clear_failures()?;
        self.encryption_key = Some(key);
        self.log(Action::Unlock, None)?;
        self.purge_expired_trash()?;
        Ok(UnlockResult::Success)
    }

    /// The id a row inserted now gets, so it can be sealed to it in the same
    /// statement. AUTOINCREMENT tables never reuse an id; the log's ids only
    /// ever drop from the old end.
    pub(crate) fn next_id(&self, table: &str) -> Result<i64, String> {
        let sql = if table == "access_log" {
            "SELECT COALESCE(MAX(id), 0) + 1 FROM access_log".to_string()
        } else {
            format!("SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = '{table}'), 0) + 1")
        };
        self.conn.query_row(&sql, [], |r| r.get(0)).map_err(err)
    }

    /// Seals the rows of a vault made before format 8 to their ids, once,
    /// at the first unlock: one transaction, so it is all of them or none.
    /// The copy made when the file was updated holds the old form.
    pub(crate) fn bind_rows(&self, key: &[u8; KEY_LEN]) -> Result<(), String> {
        let bound: Option<i64> = self.conn.query_row("SELECT rows_bound FROM vault_meta WHERE id = 1", [], |r| r.get(0)).optional().map_err(err)?;
        if bound != Some(0) {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        reseal_rows(&tx, |table, column, id, blob| {
            let aad = crypto::row_aad(table, column, id);
            if crypto::open(key, &aad, &blob).is_ok() {
                return None;
            }
            crypto::decrypt(key, &blob).ok().map(|plain| crypto::seal(key, &aad, &plain))
        })?;
        tx.execute("UPDATE vault_meta SET rows_bound = 1 WHERE id = 1", []).map_err(err)?;
        tx.commit().map_err(err)
    }

    /// The key the rows are under: the keychain's, or the one a key change
    /// parked before it could finish (moved into place here). `None` when
    /// neither fits; the recovery code is the way back then.
    fn current_key(&self) -> Result<Option<[u8; KEY_LEN]>, String> {
        let check: Option<Vec<u8>> = self.conn.query_row("SELECT key_check FROM vault_meta WHERE id = 1", [], |r| r.get(0)).map_err(err)?;
        let fits = |key: &[u8; KEY_LEN]| check.as_ref().is_none_or(|c| crypto::decrypt(key, c).is_ok());
        if let Some(key) = crate::os_keychain::load_key()?.filter(|k| fits(k)) {
            if check.is_none() {
                // A vault from before the check: the key that opens it now is the one to remember.
                self.conn.execute("UPDATE vault_meta SET key_check = ?1 WHERE id = 1", params![key_check(&key)]).map_err(err)?;
            }
            let _ = crate::os_keychain::delete_next();
            return Ok(Some(key));
        }
        let Some(next) = crate::os_keychain::load_next()?.filter(|k| fits(k)) else { return Ok(None) };
        crate::os_keychain::store_key(&next)?;
        let _ = crate::os_keychain::delete_next();
        Ok(Some(next))
    }

    /// Just swaps the stored PIN hash — the encryption key in the OS
    /// keychain is untouched, so this never re-encrypts any entry.
    pub fn change_pin(&mut self, old_pin: &str, new_pin: &str) -> Result<(), String> {
        match self.check_pin(old_pin)? {
            PinCheck::Right => {}
            PinCheck::Wrong { .. } => return Err("obecny kod PIN jest nieprawidłowy".into()),
            PinCheck::LockedOut { secs } => return Err(format!("zbyt wiele prób — spróbuj ponownie za {secs} s")),
        }
        self.set_pin(new_pin)
    }

    /// Replaces the PIN outright and clears any lockout — for change_pin
    /// once the old one checked out, and for the recovery code.
    pub(crate) fn set_pin(&self, pin: &str) -> Result<(), String> {
        validate_pin(pin)?;
        let params_kdf = KdfParams::default();
        let salt = crypto::random_salt();
        let new_hash = crypto::hash_pin(pin, &salt, &params_kdf)?;
        self.conn
            .execute(
                "UPDATE vault_meta SET pin_salt = ?1, pin_hash = ?2, kdf_m_cost = ?3, kdf_t_cost = ?4, kdf_p_cost = ?5, failed_attempts = 0, locked_until_unix = NULL WHERE id = 1",
                params![salt.to_vec(), new_hash.to_vec(), params_kdf.m_cost_kib, params_kdf.t_cost, params_kdf.p_cost],
            )
            .map_err(err)?;
        Ok(())
    }

    /// Starts over once the key is gone from the system's store. Without
    /// the key nothing in here can be decrypted, so the wipe loses nothing
    /// still readable; while the store holds the key — or cannot say
    /// whether it does — this refuses.
    pub(crate) fn clear_quietly(&mut self) {
        let _ = self.clear();
    }

    pub fn reset(&mut self) -> Result<(), String> {
        if let Some(mut key) = crate::os_keychain::load_key()? {
            key.zeroize();
            return Err("klucz sejfu wciąż jest w magazynie systemowym — sejf da się odblokować, więc nie zostanie usunięty".into());
        }
        self.clear()
    }

    /// Destroys the vault on purpose, for someone who still has the PIN: the
    /// PIN twice, then the key, the rows and every copy of the file kept
    /// next to it (`vault-format*.db`). Backups the user made are theirs and
    /// stay. The key goes first: should clearing the file then fail, what
    /// remains is a vault without its key, which `reset` starts over from.
    /// Returns how many copies went.
    pub fn nuke(&mut self, pin: &str, again: &str) -> Result<usize, String> {
        if pin != again {
            return Err("oba kody PIN muszą być takie same".into());
        }
        match self.check_pin(pin)? {
            PinCheck::Right => {}
            PinCheck::Wrong { .. } => return Err("kod PIN jest nieprawidłowy".into()),
            PinCheck::LockedOut { secs } => return Err(format!("zbyt wiele prób — spróbuj ponownie za {secs} s")),
        }
        crate::os_keychain::delete_key()?;
        let _ = crate::os_keychain::delete_next();
        self.forget_everything()
    }

    /// Removes a key left in the system's store when there is no vault for it,
    /// so a new vault can be made. With a vault there, the PIN decides (`nuke`).
    pub fn drop_key(&mut self) -> Result<(), String> {
        if self.is_initialized()? {
            return Err("sejf istnieje — usuń go z kodem PIN".into());
        }
        crate::os_keychain::delete_key()?;
        let _ = crate::os_keychain::delete_next();
        Ok(())
    }

    /// The rows, and the copies of the file made before its format changed.
    fn forget_everything(&mut self) -> Result<usize, String> {
        self.clear()?;
        let Some(dir) = self.conn.path().and_then(|p| Path::new(p).parent().map(Path::to_path_buf)) else { return Ok(0) };
        let mut gone = 0;
        for entry in std::fs::read_dir(&dir).map_err(err)?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("vault-format") && name.ends_with(".db") {
                std::fs::remove_file(entry.path()).map_err(err)?;
                gone += 1;
            }
        }
        Ok(gone)
    }

    fn clear(&mut self) -> Result<(), String> {
        self.lock();
        self.conn
            .execute_batch("DELETE FROM access_log; DELETE FROM history; DELETE FROM attachments; DELETE FROM entries; DELETE FROM folders; DELETE FROM templates; DELETE FROM vault_meta; VACUUM;")
            .map_err(err)
    }

    pub(crate) fn require_key(&self) -> Result<[u8; KEY_LEN], String> {
        self.encryption_key.ok_or_else(|| "sejf zablokowany".to_string())
    }

    // ------------------------------------------------------------ folders

    pub fn list_folders(&self) -> Result<Vec<FolderInfo>, String> {
        let mut stmt = self.conn.prepare("SELECT id, parent_id, name FROM folders ORDER BY id != 1, name COLLATE NOCASE").map_err(err)?;
        let rows = stmt.query_map([], |r| Ok(FolderInfo { id: r.get(0)?, parent_id: r.get(1)?, name: r.get(2)? })).map_err(err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(err)
    }

    pub fn add_folder(&self, name: &str, parent_id: i64) -> Result<i64, String> {
        let name = clean_name(name, "folder")?;
        self.conn.execute("INSERT INTO folders (parent_id, name) VALUES (?1, ?2)", params![parent_id, name]).map_err(err)?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_folder(&self, id: i64, name: &str) -> Result<(), String> {
        let name = clean_name(name, "folder")?;
        self.conn.execute("UPDATE folders SET name = ?1 WHERE id = ?2", params![name, id]).map_err(err)?;
        Ok(())
    }

    /// Deletes a folder and its subfolders. Their entries are not lost with
    /// them: they go to the trash, filed under the main folder so a restore
    /// has somewhere to put them.
    pub fn delete_folder(&self, id: i64) -> Result<(), String> {
        if id == ROOT_FOLDER {
            return Err("nie można usunąć głównego folderu".into());
        }
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute(
            "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION ALL SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id)
             UPDATE entries SET folder_id = ?2, deleted_at = COALESCE(deleted_at, ?3) WHERE folder_id IN (SELECT id FROM sub)",
            params![id, ROOT_FOLDER, now_unix() as i64],
        )
        .map_err(err)?;
        tx.execute("DELETE FROM folders WHERE id = ?1", params![id]).map_err(err)?;
        tx.commit().map_err(err)
    }

    // ---------------------------------------------------------- templates

    pub fn list_templates(&self) -> Result<Vec<TemplateInfo>, String> {
        let mut stmt = self.conn.prepare("SELECT id, name, fields FROM templates ORDER BY name COLLATE NOCASE").map_err(err)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(err)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, fields_json) = row.map_err(err)?;
            let fields: Vec<TemplateField> = serde_json::from_str(&fields_json).map_err(err)?;
            out.push(TemplateInfo { id, name, fields });
        }
        Ok(out)
    }

    pub(crate) fn template_fields(&self) -> Result<HashMap<i64, Vec<TemplateField>>, String> {
        Ok(self.list_templates()?.into_iter().map(|t| (t.id, t.fields)).collect())
    }

    pub(crate) fn template_id_by_name(&self, name: &str) -> Result<Option<i64>, String> {
        self.conn.query_row("SELECT id FROM templates WHERE name = ?1", params![name], |r| r.get(0)).optional().map_err(err)
    }

    pub fn add_template(&self, name: &str, fields: &[TemplateField]) -> Result<i64, String> {
        let name = clean_name(name, "szablon")?;
        if self.template_id_by_name(&name)?.is_some() {
            return Err(format!("szablon „{name}” już istnieje"));
        }
        let fields = serde_json::to_string(&clean_template_fields(fields)?).map_err(err)?;
        self.conn.execute("INSERT INTO templates (name, fields) VALUES (?1, ?2)", params![name, fields]).map_err(err)?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Changes what new entries of this template get. Existing entries keep
    /// their fields: an entry's data never depends on its template.
    pub fn update_template(&self, id: i64, name: &str, fields: &[TemplateField]) -> Result<(), String> {
        let name = clean_name(name, "szablon")?;
        if self.template_id_by_name(&name)?.is_some_and(|other| other != id) {
            return Err(format!("szablon „{name}” już istnieje"));
        }
        let fields = serde_json::to_string(&clean_template_fields(fields)?).map_err(err)?;
        self.conn.execute("UPDATE templates SET name = ?1, fields = ?2 WHERE id = ?3", params![name, fields, id]).map_err(err)?;
        Ok(())
    }

    pub fn delete_template(&self, id: i64) -> Result<(), String> {
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute("UPDATE entries SET template_id = NULL WHERE template_id = ?1", params![id]).map_err(err)?;
        tx.execute("DELETE FROM templates WHERE id = ?1", params![id]).map_err(err)?;
        tx.commit().map_err(err)
    }
}

/// Brings an older vault.db up to the current schema, one transaction per
/// version. Version 2 adds favourites, last use, creation time, the trash,
/// the password history, the recovery code and the secure-note template;
/// version 3 the attachments; version 4 the key check and the SSH key
/// template; version 5 the access log and the theft alarm; version 8 the
/// flag that the rows are bound to their ids (`bind_rows`).
fn migrate(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
    if version < 2 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE entries ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE entries ADD COLUMN last_used INTEGER;
             ALTER TABLE entries ADD COLUMN created INTEGER;
             ALTER TABLE entries ADD COLUMN deleted_at INTEGER;
             UPDATE entries SET created = CAST(strftime('%s', last_modified) AS INTEGER);
             ALTER TABLE vault_meta ADD COLUMN recovery TEXT;
             CREATE TABLE IF NOT EXISTS history (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 entry_id INTEGER NOT NULL,
                 field TEXT NOT NULL,
                 value_enc BLOB NOT NULL,
                 replaced_at INTEGER NOT NULL,
                 FOREIGN KEY (entry_id) REFERENCES entries(id) ON DELETE CASCADE
             );
             INSERT OR IGNORE INTO templates (name, fields) SELECT 'Bezpieczna notatka', '[]' WHERE EXISTS (SELECT 1 FROM vault_meta);
             PRAGMA user_version = 2;
             COMMIT;",
        )
        .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    if version < 3 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS attachments (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 entry_id INTEGER NOT NULL,
                 name_enc BLOB NOT NULL,
                 size INTEGER NOT NULL,
                 added INTEGER NOT NULL,
                 data_enc BLOB NOT NULL,
                 FOREIGN KEY (entry_id) REFERENCES entries(id) ON DELETE CASCADE
             );
             PRAGMA user_version = 3;
             COMMIT;",
        )
        .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    if version < 4 {
        conn.execute_batch(
            r#"BEGIN;
               ALTER TABLE vault_meta ADD COLUMN key_check BLOB;
               INSERT OR IGNORE INTO templates (name, fields) SELECT 'Klucz SSH',
                   '[{"name":"Klucz prywatny","secret":true},{"name":"Klucz publiczny","secret":false},{"name":"Odcisk","secret":false}]'
                   WHERE EXISTS (SELECT 1 FROM vault_meta);
               PRAGMA user_version = 4;
               COMMIT;"#,
        )
            .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    if version < 5 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS access_log (
                 id INTEGER PRIMARY KEY,
                 at INTEGER NOT NULL,
                 action TEXT NOT NULL,
                 source TEXT NOT NULL,
                 entry_id INTEGER,
                 detail BLOB
             );
             ALTER TABLE vault_meta ADD COLUMN alarm_at INTEGER;
             PRAGMA user_version = 5;
             COMMIT;",
        )
        .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    if version < 6 {
        // The 2FA secret, sealed with the vault key, and the step of the last code let in (two_factor.rs).
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE vault_meta ADD COLUMN totp_secret BLOB;
             ALTER TABLE vault_meta ADD COLUMN totp_step INTEGER;
             PRAGMA user_version = 6;
             COMMIT;",
        )
        .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    if version < 7 {
        // The identity template, for a vault made before it (a new vault gets it from DEFAULT_TEMPLATES).
        let (name, fields) = IDENTITY_TEMPLATE;
        let fields: Vec<TemplateField> = fields.iter().map(|(n, s)| TemplateField { name: n.to_string(), secret: *s }).collect();
        let fields = serde_json::to_string(&fields).map_err(err)?;
        let tx = conn.unchecked_transaction().map_err(err)?;
        tx.execute("INSERT OR IGNORE INTO templates (name, fields) SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM vault_meta)", params![name, fields])
            .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
        tx.execute_batch("PRAGMA user_version = 7;").map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
        tx.commit().map_err(err)?;
    }
    if version < 8 {
        // Rows sealed before this carry no id; `bind_rows` rewrites them at the first unlock.
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE vault_meta ADD COLUMN rows_bound INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version = 8;
             COMMIT;",
        )
        .map_err(|e| format!("nie udało się zaktualizować pliku sejfu: {e}"))?;
    }
    Ok(())
}

/// Every column that holds a ciphertext tied to its row.
pub(crate) const SEALED_COLUMNS: [(&str, &str); 6] = [
    ("entries", "encrypted_fields"),
    ("history", "value_enc"),
    ("attachments", "name_enc"),
    ("attachments", "data_enc"),
    ("access_log", "detail"),
    ("vault_meta", "totp_secret"),
];

/// Hands every sealed blob to `convert` (table, column, row id, blob) and
/// writes back what it returns; `None` leaves a row as it is.
pub(crate) fn reseal_rows(tx: &rusqlite::Transaction, mut convert: impl FnMut(&str, &str, i64, Vec<u8>) -> Option<Vec<u8>>) -> Result<(), String> {
    for (table, column) in SEALED_COLUMNS {
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare(&format!("SELECT id FROM {table} WHERE {column} IS NOT NULL")).map_err(err)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)?
        };
        for id in ids {
            let blob: Vec<u8> = tx.query_row(&format!("SELECT {column} FROM {table} WHERE id = ?1"), params![id], |r| r.get(0)).map_err(err)?;
            if let Some(new) = convert(table, column, id, blob) {
                tx.execute(&format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"), params![new, id]).map_err(err)?;
            }
        }
    }
    Ok(())
}

/// A copy of the file as it was, made before its format changes: an update
/// that goes wrong cannot take the vault with it. It is the vault as it was,
/// so it opens with the key and recovery code of that day.
fn keep_copy(conn: &Connection, path: &Path, version: i64) -> Result<PathBuf, String> {
    let copy = path.with_file_name(format!("vault-format{version}-{}.db", now_unix()));
    conn.execute("VACUUM INTO ?1", params![copy.to_string_lossy()])
        .map_err(|e| format!("nie udało się zrobić kopii sejfu przed aktualizacją, więc nic w nim nie zmieniono: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).map_err(err)?;
    }
    Ok(copy)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An unlocked vault in memory with a fixed key and PIN 123456 — no OS keychain involved.
    pub(crate) fn vault() -> Vault {
        let mut vault = Vault::open(Path::new(":memory:")).unwrap();
        vault.init("123456", [7u8; KEY_LEN]).unwrap();
        vault
    }

    #[test]
    fn a_version_1_vault_keeps_its_entries_through_the_migration() {
        let dir = std::env::temp_dir().join(format!("posma-vault-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE vault_meta (id INTEGER PRIMARY KEY CHECK (id = 1), pin_salt BLOB NOT NULL, pin_hash BLOB NOT NULL,
                     kdf_m_cost INTEGER NOT NULL, kdf_t_cost INTEGER NOT NULL, kdf_p_cost INTEGER NOT NULL,
                     failed_attempts INTEGER NOT NULL DEFAULT 0, locked_until_unix INTEGER);
                 CREATE TABLE folders (id INTEGER PRIMARY KEY AUTOINCREMENT, parent_id INTEGER, name TEXT NOT NULL);
                 CREATE TABLE templates (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, fields TEXT NOT NULL);
                 CREATE TABLE entries (id INTEGER PRIMARY KEY AUTOINCREMENT, folder_id INTEGER NOT NULL, title TEXT NOT NULL,
                     template_id INTEGER, encrypted_fields BLOB NOT NULL, last_modified TEXT DEFAULT CURRENT_TIMESTAMP);
                 INSERT INTO vault_meta VALUES (1, x'00', x'00', 1, 1, 1, 0, NULL);
                 INSERT INTO folders VALUES (1, NULL, 'Główny folder');
                 INSERT INTO templates (name, fields) VALUES ('Login', '[]');
                 INSERT INTO entries (folder_id, title, encrypted_fields, last_modified) VALUES (1, 'Poczta', x'00', '2024-01-02 03:04:05');",
            )
            .unwrap();
        }
        let vault = Vault::open(&path).unwrap();
        let (title, created): (String, i64) = vault.conn.query_row("SELECT title, created FROM entries", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(title, "Poczta");
        assert_eq!(created, 1704164645);
        assert!(vault.template_id_by_name("Bezpieczna notatka").unwrap().is_some());
        assert!(vault.template_id_by_name("Tożsamość").unwrap().is_some(), "v7 adds the identity template");
        let ssh: String = vault.conn.query_row("SELECT fields FROM templates WHERE name = 'Klucz SSH'", [], |r| r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Vec<TemplateField>>(&ssh).unwrap().len(), 3, "an old vault gets the SSH template too");
        drop(vault);
        let copies: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.starts_with("vault-format0-")).collect();
        assert_eq!(copies.len(), 1, "the vault as it was is kept next to it");
        let old = Connection::open(dir.join(&copies[0])).unwrap();
        assert_eq!(old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(old.query_row("SELECT title FROM entries", [], |r| r.get::<_, String>(0)).unwrap(), "Poczta");
        drop(old);
        // A second open finds the schema current, changes nothing and copies nothing.
        Vault::open(&path).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // A file from a newer module is left alone rather than misread.
        Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(Vault::open(&path).is_err());
        assert_eq!(Connection::open(&path).unwrap().query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 99);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_blob_moved_to_another_row_does_not_open() {
        use crate::entries::tests::add;
        let vault = vault();
        let a = add(&vault, ROOT_FOLDER, "Bank", "Zq8#vT!r2Lm@9wXk");
        let b = add(&vault, ROOT_FOLDER, "Poczta", "inne-haslo-123");
        let blob_of = |id: i64| vault.conn.query_row("SELECT encrypted_fields FROM entries WHERE id = ?1", params![id], |r| r.get::<_, Vec<u8>>(0)).unwrap();
        let (blob_a, blob_b) = (blob_of(a), blob_of(b));
        vault.conn.execute("UPDATE entries SET encrypted_fields = ?1 WHERE id = ?2", params![blob_b, a]).unwrap();
        vault.conn.execute("UPDATE entries SET encrypted_fields = ?1 WHERE id = ?2", params![blob_a, b]).unwrap();
        assert!(vault.entry_detail(a, true).is_err(), "the other entry's secret is not read as this one's");
        assert!(vault.entry_detail(b, true).is_err());
    }

    #[test]
    fn a_vault_from_before_format_8_is_bound_at_its_first_unlock() {
        use crate::entries::tests::{add, login};
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Bank", "Zq8#vT!r2Lm@9wXk");
        vault.update_entry(id, login("Bank", "ja", "Nowe!haslo#2025xY")).unwrap();
        vault.insert_attachment(id, "skan.txt", b"tresc", 1).unwrap();
        vault.log(crate::access::Action::Show, Some((id, "Bank", "Hasło"))).unwrap();
        let key = [7u8; KEY_LEN];
        // Take the file back to how a version 7 vault held its rows: sealed without an id.
        let tx = vault.conn.unchecked_transaction().unwrap();
        reseal_rows(&tx, |table, column, row, blob| crypto::open(&key, &crypto::row_aad(table, column, row), &blob).ok().map(|plain| crypto::encrypt(&key, &plain))).unwrap();
        tx.execute("UPDATE vault_meta SET rows_bound = 0", []).unwrap();
        tx.commit().unwrap();
        vault.lock();

        assert!(matches!(vault.admit(key, None).unwrap(), UnlockResult::Success));
        assert_eq!(vault.entry_detail(id, true).unwrap().data.fields[1].value, "Nowe!haslo#2025xY");
        assert_eq!(vault.history_of(id).unwrap().len(), 1, "the old password is still there");
        assert_eq!(vault.attachments_of(id).unwrap()[0].name, "skan.txt");
        assert!(vault.access_log(10).unwrap().iter().any(|l| l.title.as_deref() == Some("Bank")));
        assert_eq!(vault.conn.query_row("SELECT rows_bound FROM vault_meta", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        // Once is enough: a second unlock leaves the blobs as they are.
        let before: Vec<u8> = vault.conn.query_row("SELECT encrypted_fields FROM entries WHERE id = ?1", params![id], |r| r.get(0)).unwrap();
        vault.lock();
        vault.admit(key, None).unwrap();
        let after: Vec<u8> = vault.conn.query_row("SELECT encrypted_fields FROM entries WHERE id = ?1", params![id], |r| r.get(0)).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn a_nuke_needs_the_pin_twice_and_takes_the_copies_with_it() {
        let dir = std::env::temp_dir().join(format!("posma-vault-nuke-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut vault = Vault::open(&dir.join("vault.db")).unwrap();
        vault.init("123456", [7u8; KEY_LEN]).unwrap();
        crate::entries::tests::add(&vault, ROOT_FOLDER, "Bank", "Zq8#vT!r2Lm@9wXk");
        std::fs::write(dir.join("vault-format7-1.db"), b"old").unwrap();
        std::fs::write(dir.join("kopia-reczna.posmavault"), b"mine").unwrap();

        assert!(vault.nuke("123456", "654321").is_err(), "the two PINs differ");
        assert!(vault.nuke("000000", "000000").is_err(), "the PIN is wrong");
        assert!(vault.is_initialized().unwrap(), "refused, nothing touched");
        assert!(dir.join("vault-format7-1.db").exists());

        // The part after the checks, without the system's key store.
        assert_eq!(vault.forget_everything().unwrap(), 1);
        assert!(!vault.is_initialized().unwrap());
        assert_eq!(vault.conn.query_row("SELECT COUNT(*) FROM entries", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(!dir.join("vault-format7-1.db").exists());
        assert!(dir.join("kopia-reczna.posmavault").exists(), "a backup the user made stays");
        drop(vault); // Windows cannot delete an open file.
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wrong_pin_counts_down_and_then_locks_out() {
        let mut vault = vault();
        for remaining in (1..5).rev() {
            assert!(matches!(vault.check_pin("000000").unwrap(), PinCheck::Wrong { remaining: r } if r == remaining));
        }
        assert!(matches!(vault.check_pin("000000").unwrap(), PinCheck::LockedOut { .. }));
        assert!(matches!(vault.check_pin("123456").unwrap(), PinCheck::LockedOut { .. }), "even the right PIN waits");
        vault.set_pin("654321").unwrap();
        assert!(matches!(vault.check_pin("654321").unwrap(), PinCheck::Right), "a new PIN clears the lockout");
    }

    #[test]
    fn deleting_a_folder_sends_its_entries_to_the_trash() {
        let vault = vault();
        let work = vault.add_folder("Praca", ROOT_FOLDER).unwrap();
        let inner = vault.add_folder("Klienci", work).unwrap();
        let entry = crate::entries::tests::add(&vault, inner, "Klient A", "hasło-klienta-A");
        vault.delete_folder(work).unwrap();
        let structure = vault.list_structure().unwrap();
        assert_eq!(structure.folders.len(), 1);
        assert!(structure.entries.is_empty());
        assert_eq!(structure.trash.len(), 1);
        vault.restore_entry(entry).unwrap();
        assert_eq!(vault.list_structure().unwrap().entries[0].folder_id, ROOT_FOLDER);
        assert!(vault.delete_folder(ROOT_FOLDER).is_err());
    }

    #[test]
    fn templates_can_be_made_renamed_and_removed_without_touching_entries() {
        let vault = vault();
        let fields = vec![TemplateField { name: "Login".into(), secret: false }, TemplateField { name: "Token".into(), secret: true }];
        let id = vault.add_template("API", &fields).unwrap();
        assert!(vault.add_template("API", &fields).is_err(), "names are unique");
        let twice = vec![TemplateField { name: "A".into(), secret: false }, TemplateField { name: "a".into(), secret: true }];
        assert!(vault.add_template("Inny", &twice).is_err(), "field names are unique");
        vault.update_template(id, "Klucz API", &fields).unwrap();
        let entry = crate::entries::tests::add_with_template(&vault, ROOT_FOLDER, "Serwis", Some(id));
        vault.delete_template(id).unwrap();
        let detail = vault.entry_detail(entry, true).unwrap();
        assert_eq!(detail.template_id, None);
        assert_eq!(detail.data.fields.len(), 1, "the entry's data stays");
    }

    /// A reinstall keeps vault.db and loses the wallet: the right PIN then
    /// says so, reset is refused while the key exists and allowed once it
    /// is gone, and a new vault can be made in the same file. Uses a
    /// disposable keychain account, never the real one.
    #[test]
    #[ignore = "requires a real OS credential store; run on a desktop session"]
    fn a_vault_whose_key_is_gone_starts_over() {
        std::env::set_var("POSMA_VAULT_KEYCHAIN_ACCOUNT", "posma-vault-TEST-reset-delete-me");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-vault-reset.db");
        let _ = std::fs::remove_file(&path);
        let mut vault = Vault::open(&path).unwrap();
        vault.create("123456").unwrap();
        vault.lock();

        assert!(vault.reset().is_err(), "the key is still there");
        crate::os_keychain::delete_key().unwrap();
        assert!(matches!(vault.unlock("123456", None).unwrap(), UnlockResult::KeyMissing));
        vault.reset().unwrap();
        assert!(!vault.is_initialized().unwrap());
        vault.create("654321").unwrap();

        // A deliberate nuke needs no missing key, and leaves room for a new vault.
        vault.nuke("654321", "654321").unwrap();
        assert!(!vault.is_initialized().unwrap());
        assert!(crate::os_keychain::load_key().unwrap().is_none());
        vault.create("111111").unwrap();

        crate::os_keychain::delete_key().unwrap();
        drop(vault); // Windows cannot delete an open file.
        std::fs::remove_file(&path).unwrap();
    }
}
