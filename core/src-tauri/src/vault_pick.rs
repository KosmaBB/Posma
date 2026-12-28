//! Where the vault reads and writes files: only places the user chose in a
//! system dialog that this side opened.
//!
//! A vault request that names a file (backup, export, import, attachment,
//! SSH key) used to carry whatever path the page sent, so a page that went
//! wrong could make the vault write a private key or an attachment over any
//! file the user can write. Now the page asks `vault_pick` for a dialog; the
//! dialog is shown from here, the answer stays here, and the page gets only
//! a one-off name for it (`pick:…`) plus the path to show. `vault_request`
//! swaps the name back for the path (`resolve`), and a path that is not
//! such a name is refused.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::vault::{VaultState, QUICK_WINDOW};

/// A chosen file stays usable this long: a wrong recovery code can be retried on the same file.
const PICK_SECS: u64 = 10 * 60;
const PREFIX: &str = "pick:";

/// Requests that read a file the user chose, and those that write one.
const READS: &[&str] = &["backup_restore", "import_preview", "import_file", "add_attachment", "ssh_import"];
const WRITES: &[&str] = &["backup_write", "export_plain", "save_attachment", "ssh_save"];

pub struct Pick {
    path: PathBuf,
    write: bool,
    at: u64,
}

#[derive(Deserialize)]
pub struct Filter {
    name: String,
    extensions: Vec<String>,
}

#[derive(Serialize)]
pub struct Picked {
    /// What goes into the request's `path`.
    token: String,
    /// For showing to the user.
    path: String,
}

/// 128 bits from the system's random keys: unguessable, and no new dependency.
fn token() -> String {
    let word = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{PREFIX}{:016x}{:016x}", word(), word())
}

/// Replaces the `pick:…` name in a request's `path` with the file it stands
/// for. A request that names a file and has no such name is refused.
pub fn resolve(picks: &mut HashMap<String, Pick>, payload: &mut serde_json::Value, now: u64) -> Result<(), String> {
    picks.retain(|_, p| now.saturating_sub(p.at) < PICK_SECS);
    let cmd = payload.get("cmd").and_then(|c| c.as_str()).unwrap_or_default();
    let write = if WRITES.contains(&cmd) {
        true
    } else if READS.contains(&cmd) {
        false
    } else {
        return Ok(());
    };
    let refused = || "plik wybiera się w oknie wyboru pliku, nie w samym żądaniu".to_string();
    let name = payload.get("path").and_then(|p| p.as_str()).ok_or_else(refused)?;
    let pick = picks.get(name).filter(|p| p.write == write).ok_or_else(refused)?;
    let path = pick.path.to_string_lossy().into_owned();
    payload["path"] = path.into();
    Ok(())
}

/// Shows the system's open or save dialog; `None` when the user cancelled.
#[tauri::command]
pub async fn vault_pick(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, VaultState>,
    write: bool,
    title: String,
    file_name: Option<String>,
    filters: Option<Vec<Filter>>,
) -> Result<Option<Picked>, String> {
    if window.label() == QUICK_WINDOW {
        return Err("to okno nie wybiera plików".into());
    }
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file().set_title(title);
        if let Some(name) = file_name {
            dialog = dialog.set_file_name(name);
        }
        for filter in filters.iter().flatten() {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(&filter.name, &extensions);
        }
        if write { dialog.blocking_save_file() } else { dialog.blocking_pick_file() }
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else { return Ok(None) };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    let token = token();
    let shown = path.to_string_lossy().into_owned();
    state.picks.lock().map_err(|_| "okno wyboru plików jest zablokowane".to_string())?.insert(token.clone(), Pick { path, write, at: crate::vault::now() });
    Ok(Some(Picked { token, path: shown }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn picks(write: bool) -> HashMap<String, Pick> {
        HashMap::from([("pick:abc".to_string(), Pick { path: PathBuf::from("/home/u/kopia.posmavault"), write, at: 100 })])
    }

    #[test]
    fn a_chosen_file_replaces_its_name_and_a_raw_path_is_refused() {
        let mut request = json!({ "cmd": "backup_write", "path": "pick:abc" });
        resolve(&mut picks(true), &mut request, 200).unwrap();
        assert_eq!(request["path"], "/home/u/kopia.posmavault");

        for path in [json!("/home/u/.bashrc"), json!("pick:zzz"), json!(null)] {
            let mut request = json!({ "cmd": "ssh_save", "id": 1, "path": path });
            assert!(resolve(&mut picks(true), &mut request, 200).is_err(), "{request}");
        }
        assert!(resolve(&mut picks(true), &mut json!({ "cmd": "ssh_save", "id": 1 }), 200).is_err(), "no path at all");
    }

    #[test]
    fn a_file_chosen_to_read_cannot_be_written_and_the_other_way_round() {
        assert!(resolve(&mut picks(false), &mut json!({ "cmd": "save_attachment", "path": "pick:abc" }), 200).is_err());
        assert!(resolve(&mut picks(true), &mut json!({ "cmd": "import_file", "path": "pick:abc" }), 200).is_err());
        assert!(resolve(&mut picks(false), &mut json!({ "cmd": "import_file", "path": "pick:abc" }), 200).is_ok());
    }

    #[test]
    fn a_choice_expires_and_requests_without_files_pass_untouched() {
        assert!(resolve(&mut picks(true), &mut json!({ "cmd": "backup_write", "path": "pick:abc" }), 100 + PICK_SECS).is_err());
        let mut request = json!({ "cmd": "get_entry", "id": 3, "path": "/anything" });
        resolve(&mut picks(true), &mut request, 200).unwrap();
        assert_eq!(request["path"], "/anything", "only the commands that touch files are checked");
    }

    #[test]
    fn tokens_are_long_and_differ() {
        let (a, b) = (token(), token());
        assert_ne!(a, b);
        assert_eq!(a.len(), PREFIX.len() + 32);
    }
}
