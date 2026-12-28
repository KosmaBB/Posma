//! A second factor for unlocking: a 6-digit code from an authenticator app
//! (TOTP, RFC 6238: HMAC-SHA1, 30-second steps). The vault asks for it on
//! the first unlock of this process, after the screen locked or the
//! computer slept, and after an alarm; a plain lock (leaving the vault's
//! page, the idle lock) needs the PIN alone.
//!
//! Checking a code needs the secret on this computer, sealed with the vault
//! key in vault_meta. So this is a second gate like the PIN, against someone
//! at the keyboard who knows the PIN, not against a program that reads the
//! system's key store. The secret is shown once, when 2FA is turned on, and
//! a wrong code counts toward the same lockout as a wrong PIN (store.rs).

use hmac::{Hmac, Mac};
use rand::RngCore;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use sha1::Sha1;
use zeroize::Zeroizing;

use crate::crypto::{self, KEY_LEN};
use crate::store::{err, now_unix, Vault};

const STEP_SECS: u64 = 30;
const DIGITS: usize = 6;
/// One step either way, so a phone whose clock is a little off still gets in.
const DRIFT_STEPS: u64 = 1;
/// 160 bits, the length RFC 4226 recommends and every authenticator app takes.
const SECRET_LEN: usize = 20;

/// What turning 2FA on shows, once: a QR code for the app and the same key to type in by hand.
#[derive(Serialize)]
pub struct Setup {
    /// Base32 in groups of four.
    secret: String,
    /// The QR code of `uri`: `size` rows of `size` cells, '1' for a dark one.
    size: usize,
    cells: String,
}

fn code_at(secret: &[u8], step: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC takes a key of any length");
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = (hash[19] & 0x0f) as usize;
    let value = u32::from_be_bytes([hash[at] & 0x7f, hash[at + 1], hash[at + 2], hash[at + 3]]);
    value % 10u32.pow(DIGITS as u32)
}

/// The step `code` belongs to, when it is right for `now` (give or take a
/// step) and newer than `last`, the step of the last code let in: a code works once.
fn matching_step(secret: &[u8], code: &str, now: u64, last: Option<i64>) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let wanted: u32 = code.parse().ok()?;
    let current = now / STEP_SECS;
    (current.saturating_sub(DRIFT_STEPS)..=current + DRIFT_STEPS)
        .map(|step| step as i64)
        .filter(|&step| last.is_none_or(|last| step > last))
        .find(|&step| code_at(secret, step as u64) == wanted)
}

/// RFC 4648 base32 without padding, the form authenticator apps read.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut out, mut buffer, mut bits) = (String::new(), 0u32, 0u32);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

impl Vault {
    pub(crate) fn two_factor_on(&self) -> Result<bool, String> {
        let on = self.conn.query_row("SELECT totp_secret IS NOT NULL FROM vault_meta WHERE id = 1", [], |r| r.get(0)).optional().map_err(err)?;
        Ok(on.unwrap_or(false))
    }

    /// Whether the next unlock asks for a code as well as the PIN.
    pub(crate) fn code_needed(&self) -> Result<bool, String> {
        Ok(!self.second_factor && self.two_factor_on()?)
    }

    /// After the right PIN, with the key it opened: whether `code` lets this unlock through.
    pub(crate) fn code_passes(&mut self, key: &[u8; KEY_LEN], code: Option<&str>) -> Result<bool, String> {
        if self.second_factor {
            return Ok(true);
        }
        let stored: Option<(Vec<u8>, Option<i64>)> = self
            .conn
            .query_row("SELECT totp_secret, totp_step FROM vault_meta WHERE id = 1 AND totp_secret IS NOT NULL", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(err)?;
        let Some((sealed, last)) = stored else { return Ok(true) };
        let secret = Zeroizing::new(crypto::open(key, &crypto::row_aad("vault_meta", "totp_secret", 1), &sealed)?);
        let Some(step) = code.and_then(|code| matching_step(&secret, code, now_unix(), last)) else { return Ok(false) };
        self.conn.execute("UPDATE vault_meta SET totp_step = ?1 WHERE id = 1", params![step]).map_err(err)?;
        self.second_factor = true;
        Ok(true)
    }

    /// A new secret for the app to scan. It stays in memory until a code
    /// made from it proves the app has it (`two_factor_enable`).
    pub fn two_factor_begin(&mut self) -> Result<Setup, String> {
        self.require_key()?;
        let mut secret = Zeroizing::new(vec![0u8; SECRET_LEN]);
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let key = Zeroizing::new(base32(&secret));
        let uri = format!("otpauth://totp/POSMA:Sejf?secret={}&issuer=POSMA", key.as_str());
        let qr = qrcode::QrCode::new(uri.as_bytes()).map_err(err)?;
        let cells = qr.to_colors().iter().map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' }).collect();
        let grouped = key.as_bytes().chunks(4).map(|group| String::from_utf8_lossy(group).into_owned()).collect::<Vec<_>>().join(" ");
        self.totp_pending = Some(secret);
        Ok(Setup { secret: grouped, size: qr.width(), cells })
    }

    /// Turns 2FA on once a code from the new secret checks out; false for a wrong code.
    pub fn two_factor_enable(&mut self, code: &str) -> Result<bool, String> {
        let key = self.require_key()?;
        let secret = self.totp_pending.as_ref().ok_or("najpierw wygeneruj kod QR")?;
        let Some(step) = matching_step(secret, code, now_unix(), None) else { return Ok(false) };
        self.conn.execute("UPDATE vault_meta SET totp_secret = ?1, totp_step = ?2 WHERE id = 1", params![crypto::seal(&key, &crypto::row_aad("vault_meta", "totp_secret", 1), secret), step]).map_err(err)?;
        self.totp_pending = None;
        self.second_factor = true;
        Ok(true)
    }

    /// Turns 2FA off with the PIN. A lost phone goes through the recovery code, which turns it off too.
    pub fn two_factor_disable(&mut self, pin: &str) -> Result<(), String> {
        self.require_key()?;
        self.check_pin(pin)?.require()?;
        self.two_factor_off()
    }

    pub(crate) fn two_factor_off(&self) -> Result<(), String> {
        self.conn.execute("UPDATE vault_meta SET totp_secret = NULL, totp_step = NULL WHERE id = 1", []).map_err(err)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::vault;
    use crate::store::{PinCheck, UnlockResult};

    /// RFC 6238 appendix B, SHA-1, cut to 6 digits.
    #[test]
    fn codes_match_the_rfc() {
        let secret = b"12345678901234567890";
        for (time, code) in [(59, 287082), (1111111109, 81804), (1111111111, 50471), (1234567890, 5924), (2000000000, 279037)] {
            assert_eq!(code_at(secret, time / STEP_SECS), code, "at {time}");
        }
        assert_eq!(base32(secret), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn a_code_works_once_and_only_near_its_time() {
        let secret = b"12345678901234567890";
        let now = 1_111_111_111;
        let code = format!("{:06}", code_at(secret, now / STEP_SECS));
        let step = matching_step(secret, &code, now, None).expect("the current code");
        assert_eq!(matching_step(secret, &code, now, Some(step)), None, "used once already");
        assert!(matching_step(secret, &code, now + STEP_SECS, None).is_some(), "a step late still works");
        assert_eq!(matching_step(secret, &code, now + 3 * STEP_SECS, None), None, "too late");
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert!(matching_step(secret, &spaced, now, None).is_some(), "spaces, as an app shows it");
        assert_eq!(matching_step(secret, "12345", now, None), None);
        assert_eq!(matching_step(secret, "abcdef", now, None), None);
    }

    fn current_code(secret: &[u8]) -> String {
        format!("{:06}", code_at(secret, now_unix() / STEP_SECS))
    }

    /// A code that is not the current one (nor a step either side).
    fn wrong_code(secret: &[u8]) -> String {
        let step = now_unix() / STEP_SECS;
        let near: Vec<u32> = (step - 1..=step + 1).map(|s| code_at(secret, s)).collect();
        format!("{:06}", (0..).find(|n| !near.contains(n)).unwrap())
    }

    fn with_two_factor() -> (Vault, Vec<u8>) {
        let mut vault = vault();
        vault.two_factor_begin().unwrap();
        let secret = vault.totp_pending.as_ref().unwrap().to_vec();
        assert!(!vault.two_factor_enable(&wrong_code(&secret)).unwrap());
        assert!(vault.two_factor_enable(&current_code(&secret)).unwrap());
        (vault, secret)
    }

    #[test]
    fn after_the_screen_locked_the_pin_alone_does_not_open_the_vault() {
        let key = [7u8; KEY_LEN];
        let (mut vault, secret) = with_two_factor();
        assert!(vault.two_factor_on().unwrap() && !vault.code_needed().unwrap(), "this session passed it");

        // A plain lock (leaving the page): the PIN alone.
        vault.lock();
        assert!(!vault.code_needed().unwrap());
        assert!(matches!(vault.admit(key, None).unwrap(), UnlockResult::Success));

        // Away (screen lock, sleep): the code again. A wrong one counts toward the lockout although the PIN was right.
        vault.lock();
        vault.second_factor = false;
        assert!(vault.code_needed().unwrap());
        for left in (1..5).rev() {
            assert!(matches!(vault.verify_pin("123456").unwrap(), PinCheck::Right));
            match vault.admit(key, Some(&wrong_code(&secret))).unwrap() {
                UnlockResult::WrongCode { attempts_remaining } => assert_eq!(attempts_remaining, left),
                _ => panic!("a wrong code is a wrong code"),
            }
            assert!(!vault.is_unlocked());
        }
        assert!(matches!(vault.admit(key, None).unwrap(), UnlockResult::CodeNeeded), "no code yet: asked for, not counted");
        assert!(matches!(vault.admit(key, Some(&wrong_code(&secret))).unwrap(), UnlockResult::LockedOut { .. }));
        assert!(matches!(vault.verify_pin("123456").unwrap(), PinCheck::LockedOut { .. }), "the right PIN waits out the lockout too");
    }

    #[test]
    fn the_right_code_opens_and_clears_the_count() {
        let key = [7u8; KEY_LEN];
        let (mut vault, secret) = with_two_factor();
        vault.lock();
        vault.second_factor = false;
        assert!(matches!(vault.admit(key, Some(&wrong_code(&secret))).unwrap(), UnlockResult::WrongCode { attempts_remaining: 4 }));
        // Turning it on used up this step's code; forget that, as 30 seconds would.
        vault.conn.execute("UPDATE vault_meta SET totp_step = NULL", []).unwrap();
        assert!(matches!(vault.admit(key, Some(&current_code(&secret))).unwrap(), UnlockResult::Success));
        assert!(vault.is_unlocked());
        assert!(matches!(vault.admit(key, Some(&current_code(&secret))).unwrap(), UnlockResult::Success), "passed: no code until the next time away");
        let failed: u32 = vault.conn.query_row("SELECT failed_attempts FROM vault_meta", [], |r| r.get(0)).unwrap();
        assert_eq!(failed, 0);
    }

    #[test]
    fn the_pin_turns_it_off() {
        let (mut vault, _) = with_two_factor();
        assert!(vault.two_factor_disable("654321").is_err(), "the PIN is checked");
        vault.two_factor_disable("123456").unwrap();
        assert!(!vault.two_factor_on().unwrap());
    }
}
