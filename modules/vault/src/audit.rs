//! The security audit: weak, reused, common, old and breached passwords,
//! and one score for the whole vault. Read-only; only the findings leave
//! the sidecar, never a password.
//!
//! Breaches are checked with Have I Been Pwned's k-anonymity range API:
//! this process hands out only the first 5 hex characters of each
//! password's SHA-1 (`breach_prefixes`); the app fetches the list of
//! suffixes under each prefix and hands it back (`breach_match`), and the
//! comparison happens here. Matches are kept in memory until the vault
//! locks, so the audit can count them.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;

use crate::crypto;
use crate::entries::{is_password_like, EntryData, Field};
use crate::store::{now_unix, Vault};

/// A password unchanged for longer than this is flagged as old.
const OLD_AFTER_DAYS: u64 = 365;
const DAY: u64 = 86_400;
/// Below this on estimate_strength's 0–4 scale a password counts as weak.
const WEAK_BELOW: u8 = 3;

/// About ten thousand of the most used passwords, lower-cased.
fn common_passwords() -> &'static HashSet<&'static str> {
    static LIST: OnceLock<HashSet<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| include_str!("../data/common-passwords.txt").lines().filter(|l| !l.is_empty()).collect())
}

#[derive(Serialize, Clone)]
pub struct Hit {
    pub entry_id: i64,
    pub entry_title: String,
    pub field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

#[derive(Serialize)]
pub struct ReusedGroup {
    pub entries: Vec<Hit>,
}

#[derive(Serialize)]
pub struct AuditResult {
    /// 0–100: the share of passwords with no finding.
    pub score: u8,
    /// How many passwords were looked at.
    pub checked: usize,
    pub weak: Vec<Hit>,
    pub reused: Vec<ReusedGroup>,
    pub common: Vec<Hit>,
    pub old: Vec<Hit>,
    pub breached: Vec<Hit>,
    /// Whether this session has checked for breaches yet.
    pub breaches_checked: bool,
}

/// A password field with the entry it belongs to: id, title, created.
type Password = (i64, String, Option<i64>, Field);

fn hit(id: i64, title: &str, field: &Field) -> Hit {
    Hit { entry_id: id, entry_title: title.to_string(), field: field.name.clone(), score: None, days: None, count: None }
}

impl Vault {
    fn passwords(&self) -> Result<Vec<Password>, String> {
        let mut out = Vec::new();
        // A damaged entry has no password to judge; the list shows it as damaged.
        for (row, data) in self.live_entries()?.into_iter().filter_map(|(row, data)| Some((row, data.ok()?))) {
            let EntryData { fields, .. } = data;
            for f in fields.into_iter().filter(is_password_like) {
                out.push((row.id, row.title.clone(), row.created, f));
            }
        }
        Ok(out)
    }

    pub fn security_audit(&self) -> Result<AuditResult, String> {
        let passwords = self.passwords()?;
        let now = now_unix();
        let (mut weak, mut common, mut old, mut breached) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut by_value: HashMap<&str, Vec<Hit>> = HashMap::new();
        let mut flagged: HashSet<(i64, String)> = HashSet::new();

        for (id, title, created, f) in &passwords {
            let key = (*id, f.name.clone());
            let score = crypto::estimate_strength(&f.value);
            if score < WEAK_BELOW {
                weak.push(Hit { score: Some(score), ..hit(*id, title, f) });
                flagged.insert(key.clone());
            }
            if common_passwords().contains(f.value.to_lowercase().as_str()) {
                common.push(hit(*id, title, f));
                flagged.insert(key.clone());
            }
            let since = f.changed.or(created.map(|c| c.max(0) as u64));
            if let Some(days) = since.map(|s| now.saturating_sub(s) / DAY).filter(|d| *d > OLD_AFTER_DAYS) {
                old.push(Hit { days: Some(days), ..hit(*id, title, f) });
                flagged.insert(key.clone());
            }
            if let Some(count) = self.breached.get(&crypto::sha1_hex(&f.value)) {
                breached.push(Hit { count: Some(*count), ..hit(*id, title, f) });
                flagged.insert(key);
            }
            by_value.entry(f.value.as_str()).or_default().push(hit(*id, title, f));
        }

        let mut reused: Vec<ReusedGroup> = by_value.into_values().filter(|hits| hits.len() > 1).map(|entries| ReusedGroup { entries }).collect();
        reused.sort_by(|a, b| a.entries[0].entry_title.cmp(&b.entries[0].entry_title));
        flagged.extend(reused.iter().flat_map(|g| g.entries.iter().map(|h| (h.entry_id, h.field.clone()))));
        let checked = passwords.len();
        let score = (100 * (checked - flagged.len().min(checked))).checked_div(checked).map_or(100, |s| s as u8);
        Ok(AuditResult { score, checked, weak, reused, common, old, breached, breaches_checked: self.breaches_checked })
    }

    /// The distinct 5-character SHA-1 prefixes of every password — all the
    /// breach check ever sends out.
    pub fn breach_prefixes(&self) -> Result<Vec<String>, String> {
        let mut prefixes: Vec<String> = self.passwords()?.iter().map(|p| crypto::sha1_hex(&p.3.value)[..5].to_string()).collect();
        prefixes.sort();
        prefixes.dedup();
        Ok(prefixes)
    }

    /// Takes HIBP's answer for one prefix (`SUFFIX:COUNT` lines) and
    /// remembers which of the vault's passwords it lists. Returns how many.
    pub fn breach_match(&mut self, prefix: &str, body: &str) -> Result<usize, String> {
        if prefix.len() != 5 || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("nieprawidłowy prefiks skrótu".into());
        }
        let prefix = prefix.to_ascii_uppercase();
        let listed: HashMap<&str, u64> = body
            .lines()
            .filter_map(|l| l.trim().split_once(':'))
            .filter_map(|(suffix, count)| count.trim().parse::<u64>().ok().filter(|c| *c > 0).map(|c| (suffix, c)))
            .collect();
        let mut found = 0;
        for p in self.passwords()? {
            let hash = crypto::sha1_hex(&p.3.value);
            if hash.starts_with(&prefix) {
                if let Some(count) = listed.get(&hash[5..]) {
                    self.breached.insert(hash, *count);
                    found += 1;
                }
            }
        }
        self.breaches_checked = true;
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::tests::{add, login};
    use crate::store::tests::vault;
    use crate::store::ROOT_FOLDER;

    #[test]
    fn the_audit_finds_weak_common_reused_and_old_passwords() {
        let vault = vault();
        let strong = "Xk9#mPq2$vLw8!nRtY4z";
        add(&vault, ROOT_FOLDER, "Silne", strong);
        add(&vault, ROOT_FOLDER, "Krótkie", "abc");
        add(&vault, ROOT_FOLDER, "Popularne", "1qaz2wsx3EDC");
        add(&vault, ROOT_FOLDER, "Kopia A", "Zq7!rT5#wE3$yU1%pO9&");
        add(&vault, ROOT_FOLDER, "Kopia B", "Zq7!rT5#wE3$yU1%pO9&");
        let old = add(&vault, ROOT_FOLDER, "Stare", "Mn8@bV6^cX4*zL2(kJ0)");
        let mut data = vault.entry_detail(old, true).unwrap().data;
        data.fields[1].changed = Some(now_unix() - 400 * DAY);
        let blob = crypto::seal(&vault.require_key().unwrap(), &crypto::row_aad("entries", "encrypted_fields", old), &data.encode());
        vault.conn.execute("UPDATE entries SET encrypted_fields = ?1 WHERE id = ?2", rusqlite::params![blob, old]).unwrap();

        let audit = vault.security_audit().unwrap();
        assert_eq!(audit.checked, 6);
        assert_eq!(audit.weak.iter().map(|h| h.entry_title.as_str()).collect::<Vec<_>>(), ["Krótkie"]);
        assert_eq!(audit.common.iter().map(|h| h.entry_title.as_str()).collect::<Vec<_>>(), ["Popularne"], "on the list, whatever the case");
        assert_eq!(audit.reused.len(), 1);
        assert_eq!(audit.reused[0].entries.len(), 2);
        assert_eq!(audit.old[0].entry_title, "Stare");
        assert!(audit.old[0].days.unwrap() >= 400);
        assert_eq!(audit.score, 16, "only one of six is clean");
        assert!(!audit.breaches_checked);
    }

    #[test]
    fn card_codes_are_not_audited_and_an_empty_vault_scores_full() {
        let vault = vault();
        assert_eq!(vault.security_audit().unwrap().score, 100);
        let mut card = login("Karta", "Jan", "");
        card.fields = vec![crate::entries::Field { name: "Kod CVC/CVV".into(), value: "123".into(), secret: true, changed: None }];
        vault.add_entry(ROOT_FOLDER, card).unwrap();
        assert_eq!(vault.security_audit().unwrap().checked, 0);
    }

    #[test]
    fn only_the_prefix_leaves_and_a_listed_suffix_counts_as_breached() {
        let mut vault = vault();
        add(&vault, ROOT_FOLDER, "Wyciek", "password");
        add(&vault, ROOT_FOLDER, "Czyste", "Xk9#mPq2$vLw8!nRtY4z");
        let prefixes = vault.breach_prefixes().unwrap();
        assert_eq!(prefixes.len(), 2);
        assert!(prefixes.contains(&"5BAA6".to_string()));
        assert!(prefixes.iter().all(|p| p.len() == 5));

        // SHA-1("password") = 5BAA6 1E4C9B93F3F0682250B6CF8331B7EE68FD8; padding lines have count 0.
        let body = "0018A45C4D1DEF81644B54AB7F969B88D65:0\r\n1E4C9B93F3F0682250B6CF8331B7EE68FD8:9659365\r\n";
        assert_eq!(vault.breach_match("5baa6", body).unwrap(), 1);
        let audit = vault.security_audit().unwrap();
        assert!(audit.breaches_checked);
        assert_eq!(audit.breached.len(), 1);
        assert_eq!(audit.breached[0].count, Some(9659365));
        assert!(vault.breach_match("5BAA", body).is_err());
        vault.lock();
        assert!(vault.breached.is_empty() && !vault.breaches_checked, "forgotten on lock");
    }
}
