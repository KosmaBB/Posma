//! The access log and the theft guard. Every secret that leaves this
//! process (shown, copied, filled into a page, written to a file, opened
//! for editing) goes through `release`, which logs it and watches the pace:
//! secrets of SPREE different entries within WINDOW is faster than anyone
//! copies by hand, so the vault locks and keeps an alarm for the next unlock.
//!
//! Who asked comes from the core (`source` on every request): the main
//! window, the quick window or the browser extension. The core overwrites
//! it, so neither a window nor the extension can choose it.
//!
//! The log's titles and field names are encrypted like the entries, so
//! reading it needs the vault open; a wrong PIN is logged while locked,
//! with no entry to name.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::store::{err, now_unix, Vault};

/// The error a request gets when it set the alarm off; the core and the UI know it by this text.
pub const ALARM: &str = "alarm";
const WINDOW: Duration = Duration::from_secs(10);
/// Entries within WINDOW that set the alarm off: by hand, one takes a few seconds.
const SPREE: usize = 6;
/// Rows the log keeps; older ones drop off.
const KEEP: i64 = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    App,
    Quick,
    Extension,
    /// The SSH agent socket (core/src-tauri/src/agent.rs).
    Agent,
}

impl Source {
    /// The core's `source`; anything else counts as the main window.
    pub fn parse(source: Option<&str>) -> Self {
        match source {
            Some("quick") => Source::Quick,
            Some("extension") => Source::Extension,
            Some("agent") => Source::Agent,
            _ => Source::App,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Show,
    Copy,
    Edit,
    History,
    Fill,
    File,
    /// A signature made for a program through the SSH agent: the key never leaves.
    Sign,
    Unlock,
    WrongPin,
    /// The right PIN with a wrong or missing 2FA code (two_factor.rs).
    WrongCode,
    Export,
    Backup,
    Alarm,
}

fn name(value: impl Serialize) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// What a row names, encrypted: the entry's title then, and the field ("" for the notes, a file's name for an attachment).
#[derive(Serialize, Deserialize)]
struct Detail {
    title: String,
    field: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LogItem {
    pub at: i64,
    pub action: String,
    pub source: String,
    pub entry_id: Option<i64>,
    /// None when the row names no entry, or no longer decrypts.
    pub title: Option<String>,
    pub field: Option<String>,
}

#[derive(Serialize)]
pub struct Alarm {
    pub at: i64,
    pub source: String,
    /// Every secret let out since the unlock before the alarm, oldest first.
    pub taken: Vec<LogItem>,
}

/// The entries let out lately, in memory only and emptied on lock.
#[derive(Default)]
pub struct Guard {
    recent: VecDeque<(Instant, i64)>,
}

impl Guard {
    /// Notes `entry` let out at `now`; true when that makes a spree.
    fn note(&mut self, now: Instant, entry: i64) -> bool {
        while self.recent.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) > WINDOW) {
            self.recent.pop_front();
        }
        self.recent.push_back((now, entry));
        let mut ids: Vec<i64> = self.recent.iter().map(|(_, id)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len() >= SPREE
    }

    pub fn clear(&mut self) {
        self.recent.clear();
    }
}

impl Vault {
    /// One row in the log, from whoever made this request.
    pub(crate) fn log(&self, action: Action, entry: Option<(i64, &str, &str)>) -> Result<(), String> {
        let id = self.next_id("access_log")?;
        let detail = match (entry, self.encryption_key) {
            (Some((_, title, field)), Some(key)) => {
                let plain = serde_json::to_vec(&Detail { title: title.into(), field: field.into() }).map_err(err)?;
                Some(crypto::seal(&key, &crypto::row_aad("access_log", "detail", id), &plain))
            }
            _ => None,
        };
        self.conn
            .execute(
                "INSERT INTO access_log (id, at, action, source, entry_id, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, now_unix() as i64, name(action), name(self.source), entry.map(|e| e.0), detail],
            )
            .map_err(err)?;
        self.conn.execute("DELETE FROM access_log WHERE id <= last_insert_rowid() - ?1", params![KEEP]).map_err(err)?;
        Ok(())
    }

    /// Logs a secret about to leave. One that makes a spree does not leave:
    /// the vault locks and the alarm waits for the next unlock.
    pub(crate) fn release(&mut self, entry: i64, title: &str, field: &str, action: Action) -> Result<(), String> {
        self.log(action, Some((entry, title, field)))?;
        if self.guard.note(Instant::now(), entry) {
            let raised = self.raise_alarm();
            // Locked even if writing the alarm failed: the key must not stay with whoever is draining it.
            self.lock();
            // And the next unlock asks for the 2FA code again.
            self.second_factor = false;
            raised?;
            return Err(ALARM.into());
        }
        Ok(())
    }

    fn raise_alarm(&self) -> Result<(), String> {
        let key = self.require_key()?;
        let since: i64 = self.conn.query_row("SELECT COALESCE(MAX(id), 0) FROM access_log WHERE action = 'unlock'", [], |r| r.get(0)).map_err(err)?;
        let taken = self.items("id > ?1 AND entry_id IS NOT NULL ORDER BY id", params![since])?;
        let id = self.next_id("access_log")?;
        let detail = crypto::seal(&key, &crypto::row_aad("access_log", "detail", id), &serde_json::to_vec(&taken).map_err(err)?);
        let now = now_unix() as i64;
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute("INSERT INTO access_log (id, at, action, source, detail) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, now, name(Action::Alarm), name(self.source), detail])
            .map_err(err)?;
        tx.execute("UPDATE vault_meta SET alarm_at = ?1 WHERE id = 1", params![now]).map_err(err)?;
        tx.commit().map_err(err)
    }

    fn items(&self, where_sql: &str, args: impl rusqlite::Params) -> Result<Vec<LogItem>, String> {
        let key = self.require_key()?;
        let mut stmt = self.conn.prepare(&format!("SELECT at, action, source, entry_id, detail, id FROM access_log WHERE {where_sql}")).map_err(err)?;
        let rows = stmt
            .query_map(args, |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, Option<Vec<u8>>>(4)?, r.get::<_, i64>(5)?)))
            .map_err(err)?;
        let mut out = Vec::new();
        for row in rows {
            let (at, action, source, entry_id, detail, id) = row.map_err(err)?;
            // An alarm's detail is its list, not a title: `alarm` reads it.
            let detail: Option<Detail> = detail.and_then(|blob| crypto::open(&key, &crypto::row_aad("access_log", "detail", id), &blob).ok()).and_then(|plain| serde_json::from_slice(&plain).ok());
            let (title, field) = detail.map_or((None, None), |d| (Some(d.title), Some(d.field)));
            out.push(LogItem { at, action, source, entry_id, title, field });
        }
        Ok(out)
    }

    /// The newest `limit` rows, newest first.
    pub fn access_log(&self, limit: u32) -> Result<Vec<LogItem>, String> {
        self.items("1 = 1 ORDER BY id DESC LIMIT ?1", params![limit.min(KEEP as u32)])
    }

    pub(crate) fn alarm_pending(&self) -> Result<bool, String> {
        let at: Option<Option<i64>> = self.conn.query_row("SELECT alarm_at FROM vault_meta WHERE id = 1", [], |r| r.get(0)).optional().map_err(err)?;
        Ok(at.flatten().is_some())
    }

    /// The alarm the user has not seen yet, with what was taken.
    pub fn alarm(&self) -> Result<Option<Alarm>, String> {
        let key = self.require_key()?;
        if !self.alarm_pending()? {
            return Ok(None);
        }
        let row: Option<(i64, String, Option<Vec<u8>>, i64)> = self
            .conn
            .query_row("SELECT at, source, detail, id FROM access_log WHERE action = 'alarm' ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()
            .map_err(err)?;
        Ok(row.map(|(at, source, detail, id)| {
            let taken = detail.and_then(|blob| crypto::open(&key, &crypto::row_aad("access_log", "detail", id), &blob).ok()).and_then(|plain| serde_json::from_slice(&plain).ok()).unwrap_or_default();
            Alarm { at, source, taken }
        }))
    }

    pub fn alarm_ack(&self) -> Result<(), String> {
        self.require_key()?;
        self.conn.execute("UPDATE vault_meta SET alarm_at = NULL WHERE id = 1", []).map_err(err)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KEY_LEN;
    use crate::entries::tests::add;
    use crate::entries::Part;
    use crate::store::tests::vault;
    use crate::store::ROOT_FOLDER;

    /// What an unlock does, without the system's keychain.
    fn reopen(vault: &mut Vault) {
        vault.encryption_key = Some([7u8; KEY_LEN]);
        vault.log(Action::Unlock, None).unwrap();
    }

    #[test]
    fn only_entries_within_the_window_make_a_spree() {
        let mut guard = Guard::default();
        let start = Instant::now();
        for id in 0..5 {
            assert!(!guard.note(start, id));
        }
        assert!(!guard.note(start, 4), "the same entry again is not another one");
        let later = start + WINDOW + Duration::from_secs(1);
        assert!(!guard.note(later, 5), "the first five are older than the window");
        for id in 6..10 {
            assert!(!guard.note(later, id));
        }
        assert!(guard.note(later, 10), "six different entries within the window");
    }

    #[test]
    fn a_spree_locks_the_vault_and_leaves_an_alarm_naming_what_left() {
        let mut vault = vault();
        let ids: Vec<i64> = (0..SPREE).map(|i| add(&vault, ROOT_FOLDER, &format!("Bank {i}"), &format!("haslo-{i}"))).collect();
        vault.source = Source::Extension;
        for &id in &ids[..SPREE - 1] {
            assert!(vault.reveal(id, &Part::Password, true).is_ok());
        }
        assert_eq!(vault.reveal(ids[SPREE - 1], &Part::Password, true).unwrap_err(), ALARM);
        assert!(!vault.is_unlocked(), "the key is gone");
        assert!(vault.alarm_pending().unwrap(), "status can tell while locked");
        assert!(vault.alarm().is_err(), "what was taken is for the vault's owner, after the PIN");

        reopen(&mut vault);
        let alarm = vault.alarm().unwrap().expect("the alarm waits");
        assert_eq!(alarm.source, "extension");
        assert_eq!(alarm.taken.len(), SPREE);
        assert_eq!(alarm.taken[0].title.as_deref(), Some("Bank 0"));
        assert_eq!(alarm.taken[0].field.as_deref(), Some("Hasło"));
        vault.alarm_ack().unwrap();
        assert!(!vault.alarm_pending().unwrap());
        assert!(vault.reveal(ids[0], &Part::Password, false).is_ok(), "the lock emptied the count");
    }

    #[test]
    fn the_log_names_entries_only_encrypted_and_keeps_wrong_pins() {
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Poczta Tajna", "haslo");
        vault.source = Source::Quick;
        assert_eq!(vault.reveal(id, &Part::Main, true).unwrap(), "haslo");
        vault.lock();
        // A wrong PIN never reaches the keychain.
        vault.unlock("000000", None).unwrap();
        let raw: Vec<u8> = vault.conn.query_row("SELECT detail FROM access_log WHERE entry_id = ?1", params![id], |r| r.get(0)).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"Tajna"));
        reopen(&mut vault);
        let log = vault.access_log(10).unwrap();
        assert_eq!(log[1].action, "wrong_pin");
        assert_eq!((log[2].action.as_str(), log[2].source.as_str(), log[2].title.as_deref()), ("copy", "quick", Some("Poczta Tajna")));
    }
}
