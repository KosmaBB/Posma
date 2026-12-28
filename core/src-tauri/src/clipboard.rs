//! Copying secrets out of the vault. The text is marked so clipboard
//! managers leave it out of their history (KDE's Klipper and most Linux
//! ones, Windows' clipboard history and cloud sync, macOS history apps),
//! and it is cleared after CLEAR_AFTER, on lock and when the app exits —
//! unless something else was copied since, which stays.

use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Manager};

const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// One clipboard handle for the app's life: on Linux the copied text lives
/// only as long as the handle that serves it.
#[derive(Default)]
pub struct SecretClipboard(Mutex<Held>);

#[derive(Default)]
struct Held {
    clipboard: Option<arboard::Clipboard>,
    /// The secret copied last, until it is cleared.
    pending: Option<String>,
}

/// Clears the secret copied last if the clipboard still holds it. With
/// `only`, just when that is the secret: an older timer leaves a newer
/// secret to its own timer.
pub fn clear_pending(state: &SecretClipboard, only: Option<&str>) {
    let Ok(mut held) = state.0.lock() else { return };
    let Some(text) = held.pending.clone() else { return };
    if only.is_some_and(|o| o != text) {
        return;
    }
    held.pending = None;
    if let Some(clipboard) = held.clipboard.as_mut() {
        if clipboard.get_text().is_ok_and(|now| now == text) {
            let _ = clipboard.clear();
        }
    }
}

fn set_secret(clipboard: &mut arboard::Clipboard, text: &str) -> Result<(), arboard::Error> {
    let set = clipboard.set();
    #[cfg(target_os = "linux")]
    let set = arboard::SetExtLinux::exclude_from_history(set);
    #[cfg(windows)]
    let set = arboard::SetExtWindows::exclude_from_monitoring(set);
    #[cfg(target_os = "macos")]
    let set = arboard::SetExtApple::exclude_from_history(set);
    set.text(text.to_owned())
}

/// Copies `text` and returns after how many seconds it will be cleared.
#[tauri::command]
pub async fn copy_secret(app: AppHandle, text: String) -> Result<u64, String> {
    copy(&app, text)
}

/// Copies a secret the way `copy_secret` does; the vault's own copy (vault.rs) comes here without the page.
pub fn copy(app: &AppHandle, text: String) -> Result<u64, String> {
    let state = app.state::<SecretClipboard>();
    {
        let mut held = state.0.lock().map_err(|_| "schowek jest zajęty".to_string())?;
        if held.clipboard.is_none() {
            held.clipboard = Some(arboard::Clipboard::new().map_err(|e| format!("brak dostępu do schowka: {e}"))?);
        }
        let clipboard = held.clipboard.as_mut().ok_or("brak dostępu do schowka")?;
        set_secret(clipboard, &text).map_err(|e| format!("nie udało się skopiować: {e}"))?;
        held.pending = Some(text.clone());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLEAR_AFTER).await;
        clear_pending(&app.state::<SecretClipboard>(), Some(&text));
    });
    Ok(CLEAR_AFTER.as_secs())
}
