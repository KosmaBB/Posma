//! Pure crypto primitives for the vault, kept isolated from SQLite/protocol
//! code and unit tested on their own.
//!
//! Design (v2 — revised from the first pass after clarifying the actual
//! threat model): the AES-256-GCM encryption key is pure random data,
//! generated once by this code via the OS CSPRNG, never derived from
//! anything the user types. It is stored in the OS's own secure credential
//! store (see os_keychain.rs — Secret Service on Linux, Keychain on macOS,
//! Credential Manager on Windows), physically separate from vault.db. The
//! point: copying vault.db off the disk gets an attacker ciphertext and
//! nothing else — the key isn't in that file, or derivable from it, at all.
//!
//! The user-facing gate is a 6-digit PIN, checked against an Argon2id hash
//! stored in vault.db. The PIN is NOT the encryption key and doesn't derive
//! it — a 6-digit code (1M combinations) isn't trying to be
//! cryptographically strong on its own. It's a fast local "is this really
//! you" check layered in front of retrieving the real key from OS storage,
//! same relationship a phone's lock-screen PIN has to its actual disk
//! encryption key. Because the PIN's job is that much narrower, changing it
//! no longer requires touching any encrypted entry (see store.rs's
//! `change_pin` vs. the old `change_master_password`, which had to decrypt
//! and re-encrypt everything).
//!
//! The one copy of the key that does sit in vault.db is wrapped by the
//! recovery code: 150 random bits shown to the user once, stretched with
//! Argon2id. It is what gets the vault back when the keystore loses the key
//! or the user forgets the PIN, and what opens a backup on another machine.
//!
//! (For context: an earlier version of this file derived the encryption key
//! from a user-chosen master password via Argon2id + HKDF-separated
//! subkeys. That was a real improvement over the legacy Python vault it was
//! replacing — which stored a verification hash that WAS the encryption
//! key — but the design was changed again to this one: a password a human
//! can remember is still, structurally, "the user creating the key," which
//! is exactly what this revision moves away from.)

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::rngs::OsRng;
use rand::{Rng, RngCore};

pub const SALT_LEN: usize = 16;
pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

#[derive(Clone, Copy)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// Params for hashing the 6-digit PIN. Deliberately much lighter than
    /// a master-password KDF would need — a 6-digit code has at most 1e6
    /// possibilities, so no amount of Argon2id cost makes offline brute
    /// force of the hash alone infeasible. What actually stops guessing is
    /// the lockout in store.rs and the fact the real key isn't derivable
    /// from the PIN or its hash at all; this cost just avoids the hash
    /// being instant to compute in a tight loop.
    fn default() -> Self {
        KdfParams { m_cost_kib: 19456, t_cost: 2, p_cost: 1 }
    }
}

pub fn random_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    salt
}

/// The actual AES-256-GCM key — pure random, generated once at vault
/// creation, then stored in the OS keychain and never touched again except
/// to read it back on unlock.
pub fn generate_key() -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    OsRng.fill_bytes(&mut key);
    key
}

pub fn hash_pin(pin: &str, salt: &[u8], params: &KdfParams) -> Result<[u8; 32], String> {
    let argon2_params = Params::new(params.m_cost_kib, params.t_cost, params.p_cost, Some(32)).map_err(|e| e.to_string())?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon2_params);
    let mut out = [0u8; 32];
    argon2.hash_password_into(pin.as_bytes(), salt, &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// For what has no row of its own to be tied to: wrapped keys, the key check.
pub fn encrypt(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Vec<u8> {
    seal(key, b"", plaintext)
}

pub fn decrypt(key: &[u8; KEY_LEN], blob: &[u8]) -> Result<Vec<u8>, String> {
    open(key, b"", blob)
}

/// Where a ciphertext lives, as the extra data AES-GCM authenticates with it:
/// a blob copied into another row, column or table no longer opens, so
/// whoever can write the file cannot swap one secret for another.
pub fn row_aad(table: &str, column: &str, id: i64) -> Vec<u8> {
    format!("posma-vault/{table}.{column}#{id}").into_bytes()
}

pub fn seal(key: &[u8; KEY_LEN], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher.encrypt(nonce, Payload { msg: plaintext, aad }).expect("AES-256-GCM encryption cannot fail for valid key/nonce lengths");

    let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    out
}

pub fn open(key: &[u8; KEY_LEN], aad: &[u8], blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < NONCE_LEN {
        return Err("zaszyfrowane dane są uszkodzone (za krótkie)".into());
    }
    let (nonce_bytes, ciphertext) = blob.split_at(NONCE_LEN);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher.decrypt(nonce, Payload { msg: ciphertext, aad }).map_err(|_| "nie udało się odszyfrować (błędny klucz lub uszkodzone dane)".to_string())
}

/// The recovery code's alphabet: no I, O, 0 or 1, so nothing on paper reads two ways.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// 30 characters of a 32-letter alphabet: 150 bits, out of reach of guessing.
const CODE_LEN: usize = 30;
const CODE_GROUP: usize = 5;

/// Argon2id for the recovery code. It guards a blob anyone holding vault.db
/// or a backup can attack offline, so it is heavier than the PIN's.
pub const RECOVERY_KDF: KdfParams = KdfParams { m_cost_kib: 65536, t_cost: 3, p_cost: 1 };

/// A fresh recovery code, grouped for writing down: `ABCDE-FGH23-…`.
pub fn recovery_code() -> String {
    let mut rng = OsRng;
    let raw: Vec<u8> = (0..CODE_LEN).map(|_| CODE_ALPHABET[rng.gen_range(0..CODE_ALPHABET.len())]).collect();
    raw.chunks(CODE_GROUP).map(|g| String::from_utf8_lossy(g).into_owned()).collect::<Vec<_>>().join("-")
}

/// The code as typed, without dashes, spaces or case; None if it cannot be one.
pub fn normalize_code(input: &str) -> Option<String> {
    let code: String = input.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

/// Upper-case hex SHA-1, the form Have I Been Pwned lists passwords in.
pub fn sha1_hex(text: &str) -> String {
    use sha1::{Digest, Sha1};
    Sha1::digest(text.as_bytes()).iter().map(|b| format!("{b:02X}")).collect()
}

/// Simple heuristic strength score (0-4, same scale as zxcvbn's, but a much
/// lighter length+character-class-diversity estimate rather than zxcvbn's
/// full dictionary/pattern analysis). Documented as approximate — good
/// enough to flag obviously weak entries, not a replacement for a real
/// crack-time estimator.
pub fn estimate_strength(password: &str) -> u8 {
    if password.is_empty() {
        return 0;
    }
    let len = password.chars().count();
    let has_upper = password.chars().any(|c| c.is_uppercase());
    let has_lower = password.chars().any(|c| c.is_lowercase());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    let has_symbol = password.chars().any(|c| !c.is_alphanumeric());
    let class_count = [has_upper, has_lower, has_digit, has_symbol].iter().filter(|b| **b).count();

    let score = match (len, class_count) {
        (l, _) if l < 8 => 0,
        (l, c) if l < 10 && c < 3 => 1,
        (l, c) if l < 12 && c < 3 => 2,
        (l, c) if l >= 16 && c >= 3 => 4,
        (l, c) if l >= 12 && c >= 2 => 3,
        _ => 1,
    };
    score.min(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_opens_only_where_it_was_sealed() {
        let key = [3u8; KEY_LEN];
        let blob = seal(&key, &row_aad("entries", "encrypted_fields", 1), b"haslo");
        assert_eq!(open(&key, &row_aad("entries", "encrypted_fields", 1), &blob).unwrap(), b"haslo");
        assert!(open(&key, &row_aad("entries", "encrypted_fields", 2), &blob).is_err(), "another row");
        assert!(open(&key, &row_aad("history", "value_enc", 1), &blob).is_err(), "another table");
        assert!(decrypt(&key, &blob).is_err(), "no AAD at all");
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let key = [7u8; KEY_LEN];
        let plaintext = b"tajne dane wpisu";
        let blob = encrypt(&key, plaintext);
        let decrypted = decrypt(&key, &blob).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn decrypt_fails_with_wrong_key() {
        let key_a = [1u8; KEY_LEN];
        let key_b = [2u8; KEY_LEN];
        let blob = encrypt(&key_a, b"secret");
        assert!(decrypt(&key_b, &blob).is_err());
    }

    #[test]
    fn decrypt_fails_on_tampered_ciphertext() {
        let key = [3u8; KEY_LEN];
        let mut blob = encrypt(&key, b"secret payload");
        let last = blob.len() - 1;
        blob[last] ^= 0xFF;
        assert!(decrypt(&key, &blob).is_err());
    }

    #[test]
    fn same_plaintext_encrypts_differently_each_time() {
        let key = [9u8; KEY_LEN];
        let a = encrypt(&key, b"same input");
        let b = encrypt(&key, b"same input");
        assert_ne!(a, b, "nonce must be fresh per call");
    }

    #[test]
    fn generated_keys_are_random_and_full_length() {
        let a = generate_key();
        let b = generate_key();
        assert_ne!(a, b);
        assert_eq!(a.len(), KEY_LEN);
    }

    #[test]
    fn pin_hash_is_deterministic_for_same_pin_and_salt() {
        let params = KdfParams { m_cost_kib: 8192, t_cost: 1, p_cost: 1 };
        let salt = [5u8; SALT_LEN];
        let a = hash_pin("123456", &salt, &params).unwrap();
        let b = hash_pin("123456", &salt, &params).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn pin_hash_differs_for_different_pins() {
        let params = KdfParams { m_cost_kib: 8192, t_cost: 1, p_cost: 1 };
        let salt = [5u8; SALT_LEN];
        let a = hash_pin("111111", &salt, &params).unwrap();
        let b = hash_pin("222222", &salt, &params).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn a_recovery_code_reads_back_however_it_is_typed() {
        let code = recovery_code();
        assert_eq!(code.len(), 35, "six groups of five with dashes");
        let typed = code.to_lowercase().replace('-', " ");
        assert_eq!(normalize_code(&typed).unwrap(), code.replace('-', ""));
        assert_ne!(recovery_code(), code);
        assert!(normalize_code("ABCDE").is_none());
        assert!(normalize_code(&"O".repeat(30)).is_none(), "O is not in the alphabet");
    }

    #[test]
    fn sha1_matches_the_known_digest() {
        assert_eq!(sha1_hex("password"), "5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8");
    }

    #[test]
    fn strength_scores_are_ordered_sensibly() {
        assert_eq!(estimate_strength(""), 0);
        assert!(estimate_strength("short1") <= estimate_strength("LongerPassword123"));
        assert!(estimate_strength("LongerPassword123") <= estimate_strength("Tr0ub4dor&3xtraLong!"));
    }
}
