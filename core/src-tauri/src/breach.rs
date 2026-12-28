//! Have I Been Pwned's k-anonymity range lookup for the vault's breach
//! check. Only the first 5 hex characters of a password's SHA-1 ever leave
//! the computer; the vault sidecar computes them and does the matching
//! (modules/vault/src/audit.rs). Padding makes every answer about the same
//! size, so its length tells an observer nothing either.

use std::io::Read;

const RANGE_URL: &str = "https://api.pwnedpasswords.com/range/";
/// A padded answer is about 40 KB; this is far above it.
const LIMIT: u64 = 2 * 1024 * 1024;

fn valid_prefix(prefix: &str) -> bool {
    prefix.len() == 5 && prefix.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The `SUFFIX:COUNT` lines HIBP lists under `prefix`.
#[tauri::command]
pub async fn hibp_range(prefix: String) -> Result<String, String> {
    if !valid_prefix(&prefix) {
        return Err("nieprawidłowy prefiks skrótu".into());
    }
    let url = format!("{RANGE_URL}{}", prefix.to_ascii_uppercase());
    tauri::async_runtime::spawn_blocking(move || {
        let res = crate::index::agent()
            .get(&url)
            .set("User-Agent", "POSMA")
            .set("Add-Padding", "true")
            .call()
            .map_err(|e| format!("nie udało się połączyć z Have I Been Pwned: {e}"))?;
        let mut body = String::new();
        res.into_reader().take(LIMIT).read_to_string(&mut body).map_err(|e| e.to_string())?;
        Ok(body)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_five_hex_characters_pass() {
        assert!(valid_prefix("5BAA6") && valid_prefix("5baa6"));
        assert!(!valid_prefix("5BAA") && !valid_prefix("5BAA61") && !valid_prefix("5BAG6") && !valid_prefix("../x"));
    }
}
