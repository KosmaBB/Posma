//! Stores the vault's real encryption key in the OS's own secure credential
//! store — Secret Service (GNOME Keyring / KWallet) on Linux via D-Bus,
//! Keychain on macOS, Credential Manager on Windows — via the cross-platform
//! `keyring` crate. This is the actual security boundary: the key is never
//! written into vault.db or any file this app controls directly, so copying
//! vault.db off the disk yields ciphertext and nothing else.

use base64::{engine::general_purpose::STANDARD as B64, Engine};

use crate::crypto::KEY_LEN;

const SERVICE: &str = "posma-vault";
const ACCOUNT: &str = "encryption-key";

/// Override hook for isolated testing (or, later, multiple vault
/// profiles) — unset in normal operation, so production always resolves
/// to the fixed `ACCOUNT` above and this has no effect.
fn account_name() -> String {
    std::env::var("POSMA_VAULT_KEYCHAIN_ACCOUNT").unwrap_or_else(|_| ACCOUNT.to_string())
}

fn entry_for(service: &str, account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(service, account).map_err(|e| e.to_string())
}

/// The key is stored as base64 text because credential stores hold strings,
/// not arbitrary bytes.
fn encode_key(key: &[u8; KEY_LEN]) -> String {
    B64.encode(key)
}

/// Rejects anything that is not exactly one key's worth of bytes, so a
/// truncated or foreign entry surfaces as an error instead of a key of the
/// wrong size reaching the cipher.
fn decode_key(encoded: &str) -> Result<[u8; KEY_LEN], String> {
    let bytes = B64.decode(encoded.trim()).map_err(|e| e.to_string())?;
    bytes.try_into().map_err(|_| "klucz w magazynie systemowym ma nieprawidłową długość".to_string())
}

/// The error when no credential store answers on Linux: no Secret Service
/// is running (a bare i3 or sway has none). The UI recognises it by this
/// text and says what to start, instead of showing D-Bus's words.
pub const NO_KEYSTORE: &str = "no_keystore";

fn failed(what: &str, e: keyring::Error) -> String {
    match e {
        keyring::Error::PlatformFailure(_) if cfg!(target_os = "linux") => NO_KEYSTORE.into(),
        e => format!("{what}: {e}"),
    }
}

fn store_key_at(service: &str, account: &str, key: &[u8; KEY_LEN]) -> Result<(), String> {
    entry_for(service, account)?.set_password(&encode_key(key)).map_err(|e| failed("nie udało się zapisać klucza w magazynie systemowym", e))
}

/// `None` only when the store answers that it holds no such key — after a
/// reinstall, say. A store that cannot answer (a closed wallet, no Secret
/// Service running) is an error, never "no key".
fn load_key_at(service: &str, account: &str) -> Result<Option<[u8; KEY_LEN]>, String> {
    match entry_for(service, account)?.get_password() {
        Ok(encoded) => decode_key(&encoded).map(Some),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(failed("nie udało się odczytać klucza z magazynu systemowego", e)),
    }
}

pub fn store_key(key: &[u8; KEY_LEN]) -> Result<(), String> {
    store_key_at(SERVICE, &account_name(), key)
}

pub fn load_key() -> Result<Option<[u8; KEY_LEN]>, String> {
    load_key_at(SERVICE, &account_name())
}

/// A key that is already gone counts as deleted.
fn delete_key_at(service: &str, account: &str) -> Result<(), String> {
    match entry_for(service, account)?.delete_password() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(failed("nie udało się usunąć klucza z magazynu systemowego", e)),
    }
}

/// The vault's key and any key a change left parked.
pub fn delete_key() -> Result<(), String> {
    delete_key_at(SERVICE, &account_name())?;
    delete_next()
}

/// Where a key change parks the new key until every row is under it, so a
/// crash halfway still leaves a key that opens the vault (Vault::current_key).
fn next_account() -> String {
    format!("{}-next", account_name())
}

pub fn store_next(key: &[u8; KEY_LEN]) -> Result<(), String> {
    store_key_at(SERVICE, &next_account(), key)
}

pub fn load_next() -> Result<Option<[u8; KEY_LEN]>, String> {
    load_key_at(SERVICE, &next_account())
}

pub fn delete_next() -> Result<(), String> {
    delete_key_at(SERVICE, &next_account())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_key_round_trips() {
        let key = crate::crypto::generate_key();
        assert_eq!(decode_key(&encode_key(&key)).expect("decode"), key);
    }

    #[test]
    fn surrounding_whitespace_is_tolerated() {
        let key = crate::crypto::generate_key();
        let padded = format!("  {}\n", encode_key(&key));
        assert_eq!(decode_key(&padded).expect("decode"), key);
    }

    #[test]
    fn a_key_of_the_wrong_length_is_rejected() {
        assert!(decode_key(&B64.encode([0u8; 8])).is_err());
        assert!(decode_key(&B64.encode([0u8; KEY_LEN + 1])).is_err());
    }

    #[test]
    fn a_store_that_is_not_there_is_named_and_a_refusal_keeps_its_words() {
        let absent = failed("zapis", keyring::Error::PlatformFailure("org.freedesktop.secrets was not provided".into()));
        if cfg!(target_os = "linux") {
            assert_eq!(absent, NO_KEYSTORE);
        } else {
            assert!(absent.starts_with("zapis: "), "{absent}");
        }
        let closed = failed("zapis", keyring::Error::NoStorageAccess("prompt dismissed".into()));
        assert!(closed.starts_with("zapis: ") && closed.contains("prompt dismissed"), "{closed}");
    }

    #[test]
    fn malformed_base64_is_rejected() {
        assert!(decode_key("this is not base64!!").is_err());
        assert!(decode_key("").is_err());
    }

    /// Exercises the real OS Secret Service backend (this crate's whole
    /// point is that it's NOT a file this app controls), under a distinct,
    /// obviously-disposable service/account name — never the production
    /// `SERVICE`/`ACCOUNT` pair — so it can never collide with or overwrite
    /// a real vault's key. Cleans up after itself either way.
    ///
    /// Ignored by default: it needs a running credential store (Secret
    /// Service, Keychain, Credential Manager), which the Linux CI runner
    /// does not have; CI runs it on Windows and macOS. Run it on a desktop
    /// session with `cargo test -p vault -- --ignored`.
    #[test]
    #[ignore = "requires a real OS credential store; run on a desktop session"]
    fn store_and_load_roundtrip_via_real_os_keychain() {
        let service = "posma-vault-TEST-DISPOSABLE";
        let account = "test-key-delete-me";
        let key = crate::crypto::generate_key();

        store_key_at(service, account, &key).expect("store into OS keychain");
        let loaded = load_key_at(service, account).expect("load from OS keychain");
        assert_eq!(Some(key), loaded);

        entry_for(service, account).unwrap().delete_password().expect("clean up disposable test entry");
        // Gone is an answer, not an error: it is what lets a vault start over.
        assert_eq!(load_key_at(service, account).expect("ask again"), None);
    }
}
