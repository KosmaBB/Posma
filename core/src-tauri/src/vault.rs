//! The vault sidecar's session, its idle lock, and the quick window that
//! searches it from a shortcut.
//!
//! The vault sidecar is the one exception to "spawn fresh per request":
//! unlike every other module, it holds the key in memory across many
//! actions without re-asking for the PIN each time. So it is a single
//! long-lived process, started once and kept alive (its stdin/stdout pipes
//! held open here) until stopped or the app exits — see
//! modules/vault/src/main.rs for the protocol it talks. The main window and
//! the quick window share it, so the lock lives here too: whichever window
//! last used the vault, it locks after IDLE_LOCK_SECS, when the system's
//! lock screen comes up and after the computer slept, and both are told.
//!
//! Every request carries who asked ("app", "quick", or "extension" from
//! browser.rs), taken from the window's label, never from the page: the
//! vault's access log and theft guard go by it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tokio::sync::{mpsc::Receiver, Mutex};

use crate::clipboard::{self, SecretClipboard};

/// An open vault nobody touched this long locks itself.
const IDLE_LOCK_SECS: u64 = 5 * 60;
/// How often an open vault is checked: idle, the system's lock screen, sleep.
const TICK: Duration = Duration::from_secs(5);
/// A tick this much longer than TICK means the computer slept in between.
const SLEPT: Duration = Duration::from_secs(30);
/// The vault's answer when its theft guard locked it mid-request (modules/vault/src/access.rs).
const ALARM: &str = "alarm";
/// Requests after which the vault may be open, and after which it is shut.
const OPENING: &[&str] = &["create", "unlock", "recovery_unlock", "backup_restore"];
const CLOSING: &[&str] = &["lock", "nuke", "reset"];
/// Sent to every window when the vault locks, so none keeps showing it.
const LOCKED_EVENT: &str = "vault-locked";

pub const QUICK_WINDOW: &str = "quick";
const QUICK_SHOWN_EVENT: &str = "quick-shown";
/// Ctrl+Shift+Space, ⌘⇧Space on macOS.
const SHORTCUT: &str = "CommandOrControl+Shift+Space";
/// Its presence in the app's data folder means the user turned the shortcut off.
const SHORTCUT_OFF_FILE: &str = "quick-shortcut-off";

struct VaultSession {
    child: CommandChild,
    rx: Receiver<CommandEvent>,
}

#[derive(Default)]
pub struct VaultState {
    session: Mutex<Option<VaultSession>>,
    /// Unix seconds of the last use while the vault may be open; 0 once it is shut.
    last_use: AtomicU64,
    /// Files the user chose in a dialog, by the name the page may use (vault_pick.rs).
    pub(crate) picks: std::sync::Mutex<HashMap<String, crate::vault_pick::Pick>>,
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[tauri::command]
pub async fn vault_start(app: AppHandle, state: State<'_, VaultState>) -> Result<(), String> {
    let mut guard = state.session.lock().await;
    if guard.is_some() {
        return Ok(());
    }
    let (rx, child) = crate::module_command(&app, "vault")?.spawn().map_err(|e| e.to_string())?;
    *guard = Some(VaultSession { child, rx });
    state.last_use.store(0, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
pub async fn vault_stop(app: AppHandle, state: State<'_, VaultState>) -> Result<(), String> {
    kill(&mut *state.session.lock().await);
    shut(&app, &state);
    Ok(())
}

fn kill(guard: &mut Option<VaultSession>) {
    if let Some(session) = guard.take() {
        let _ = session.child.kill();
    }
}

/// One request line out, one answer line back. A process that failed is
/// killed and dropped, so the next start spawns a new one.
async fn send(guard: &mut Option<VaultSession>, payload: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut line = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    line.push('\n');
    let session = guard.as_mut().ok_or("proces sejfu nie jest uruchomiony")?;
    if let Err(e) = session.child.write(line.as_bytes()) {
        kill(guard);
        return Err(e.to_string());
    }
    loop {
        let failure = match session.rx.recv().await {
            Some(CommandEvent::Stdout(bytes)) => return serde_json::from_str(String::from_utf8_lossy(&bytes).trim()).map_err(|e| e.to_string()),
            // It never writes to stderr: a line there is a panic.
            Some(CommandEvent::Stderr(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
            Some(CommandEvent::Error(e)) => e,
            Some(CommandEvent::Terminated(_)) => "proces sejfu zakończył działanie".into(),
            None => "proces sejfu nie odpowiedział".into(),
            Some(_) => continue,
        };
        kill(guard);
        return Err(failure);
    }
}

/// The vault is shut: a copied secret leaves the clipboard and every window hears of it.
/// While the vault is open, screen capture and recording show the windows black (Windows and macOS; Linux has no such switch).
fn protect(app: &AppHandle, on: bool) {
    for window in app.webview_windows().values() {
        let _ = window.set_content_protected(on);
    }
}

fn shut(app: &AppHandle, state: &VaultState) {
    protect(app, false);
    state.last_use.store(0, Ordering::Relaxed);
    clipboard::clear_pending(&app.state::<SecretClipboard>(), None);
    let _ = app.emit(LOCKED_EVENT, ());
}

#[derive(Debug, PartialEq)]
enum Effect {
    Opened,
    Shut,
    Used,
}

/// A refused request changes nothing: a wrong PIN opens nothing, and a wipe
/// that failed halfway leaves the vault open, so the idle lock keeps watching it.
fn effect(cmd: &str, answer: &serde_json::Value) -> Effect {
    if answer["error"] == ALARM {
        return Effect::Shut;
    }
    let done = answer["ok"] == true && answer["data"]["status"].as_str().is_none_or(|s| s == "success");
    if done && CLOSING.contains(&cmd) {
        Effect::Shut
    } else if done && OPENING.contains(&cmd) {
        Effect::Opened
    } else {
        Effect::Used
    }
}

fn source_of(window: &WebviewWindow) -> &'static str {
    if window.label() == QUICK_WINDOW {
        "quick"
    } else {
        "app"
    }
}

#[tauri::command]
pub async fn vault_request(app: AppHandle, window: WebviewWindow, state: State<'_, VaultState>, mut payload: serde_json::Value) -> Result<serde_json::Value, String> {
    {
        let mut picks = state.picks.lock().map_err(|_| "okno wyboru plików jest zablokowane".to_string())?;
        crate::vault_pick::resolve(&mut picks, &mut payload, now())?;
    }
    request(&app, &state, payload, source_of(&window)).await
}

/// Copies one part of an entry (the vault's `reveal`) straight to the
/// clipboard: the secret never passes through the page.
#[tauri::command]
pub async fn vault_copy(app: AppHandle, window: WebviewWindow, state: State<'_, VaultState>, id: i64, part: serde_json::Value) -> Result<u64, String> {
    let answer = request(&app, &state, serde_json::json!({ "cmd": "reveal", "id": id, "part": part, "copy": true }), source_of(&window)).await?;
    match answer["data"].as_str() {
        Some(text) if answer["ok"] == true => clipboard::copy(&app, text.to_owned()),
        _ => Err(answer["error"].as_str().unwrap_or("nie udało się skopiować").to_owned()),
    }
}

/// One request to the vault from `source`, which replaces any the payload carries.
pub async fn request(app: &AppHandle, state: &VaultState, mut payload: serde_json::Value, source: &str) -> Result<serde_json::Value, String> {
    if let Some(fields) = payload.as_object_mut() {
        fields.insert("source".into(), source.into());
    }
    let cmd = payload.get("cmd").and_then(|c| c.as_str()).unwrap_or_default().to_owned();
    touch(state);
    let (answer, died) = {
        let mut guard = state.session.lock().await;
        let answer = send(&mut guard, &payload).await;
        // Before the session is free, so an idle check waiting for it sees this use (a long backup).
        touch(state);
        (answer, guard.is_none())
    };
    match answer.as_ref().map(|a| effect(&cmd, a)) {
        _ if died => shut(app, state),
        Ok(Effect::Shut) => shut(app, state),
        Ok(Effect::Opened) => {
            protect(app, true);
            state.last_use.store(now(), Ordering::Relaxed);
        }
        _ => {}
    }
    answer
}

fn touch(state: &VaultState) {
    // A lock landing between the two only costs the idle check one extra, harmless lock.
    if state.last_use.load(Ordering::Relaxed) != 0 {
        state.last_use.store(now(), Ordering::Relaxed);
    }
}

/// The user is working in a vault window without asking the vault anything (typing a long note).
#[tauri::command]
pub fn vault_touch(state: State<'_, VaultState>) {
    touch(&state);
}

/// Locks the open vault, whichever window opened it, once it has sat
/// unused for IDLE_LOCK_SECS, when the system's lock screen comes up, and
/// after the computer slept.
pub fn watch_idle(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let open = |state: &VaultState| state.last_use.load(Ordering::Relaxed) != 0;
        let idle = |state: &VaultState| {
            let last = state.last_use.load(Ordering::Relaxed);
            last != 0 && now().saturating_sub(last) >= IDLE_LOCK_SECS
        };
        let (mut last_tick, mut was_away) = (SystemTime::now(), false);
        loop {
            tokio::time::sleep(TICK).await;
            // The wall clock runs on while the computer sleeps; the timer does not.
            let slept = last_tick.elapsed().is_ok_and(|took| took > TICK + SLEPT);
            last_tick = SystemTime::now();
            let state = app.state::<VaultState>();
            // Asked even while the vault is shut: going away also means the next unlock asks for the 2FA code.
            let away = slept || tokio::task::spawn_blocking(crate::screen_lock::is_locked).await.unwrap_or(false);
            let gone = away && !was_away;
            was_away = away;
            if !gone && !idle(&state) {
                continue;
            }
            let was_open = {
                let mut guard = state.session.lock().await;
                // A request may have come in while this waited for the session; going away still holds.
                // No vault process: a new one asks for the code anyway.
                if guard.is_none() || (!gone && !idle(&state)) {
                    continue;
                }
                let was_open = open(&state);
                let locked = send(&mut guard, &serde_json::json!({ "cmd": "lock", "away": gone })).await.is_ok_and(|a| a["ok"] == true);
                if !locked {
                    // The key must not outlive the lock, whatever went wrong.
                    kill(&mut guard);
                }
                was_open
            };
            if was_open {
                shut(&app, &state);
            }
        }
    });
}

// ------------------------------------------------------------ quick window

/// Shows the quick window, making it on first use. Same page as the main
/// window; the frontend renders the quick search for this window's label.
pub fn open_quick(app: &AppHandle) {
    let app = app.clone();
    // On its own task: making a window from a shortcut, single-instance or sync command callback deadlocks on Windows.
    tauri::async_runtime::spawn(async move {
        if let Some(window) = app.get_webview_window(QUICK_WINDOW) {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            let _ = app.emit_to(QUICK_WINDOW, QUICK_SHOWN_EVENT, ());
            return;
        }
        let _ = WebviewWindowBuilder::new(&app, QUICK_WINDOW, WebviewUrl::default())
            .content_protected(true)
            .title("POSMA")
            .inner_size(560.0, 440.0)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .center()
            .focused(true)
            .build();
    });
}

#[tauri::command]
pub fn quick_open(app: AppHandle) {
    open_quick(&app);
}

#[tauri::command]
pub fn quick_hide(app: AppHandle) {
    if let Some(window) = app.get_webview_window(QUICK_WINDOW) {
        let _ = window.hide();
    }
}

/// Wayland gives no app a global shortcut of its own: there the user binds
/// `posma --quick` in the system's settings instead.
fn wayland() -> bool {
    cfg!(target_os = "linux") && (std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s == "wayland"))
}

fn shortcut_wanted(app: &AppHandle) -> bool {
    app.path().app_data_dir().map(|dir| !dir.join(SHORTCUT_OFF_FILE).exists()).unwrap_or(true)
}

pub fn shortcut_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                open_quick(app);
            }
        })
        .build()
}

/// At start: on where the vault is installed, unless the user turned it off.
/// Taken by another program, it stays off; the quick window's settings say so.
pub fn register_shortcut(app: &AppHandle) {
    if !wayland() && shortcut_wanted(app) && crate::install::path(app, "vault").is_some() {
        let _ = app.global_shortcut().register(SHORTCUT);
    }
}

#[derive(Serialize)]
pub struct QuickStatus {
    /// What the user chose.
    enabled: bool,
    /// Whether the shortcut works right now.
    active: bool,
    wayland: bool,
}

#[tauri::command]
pub fn quick_status(app: AppHandle) -> QuickStatus {
    QuickStatus { enabled: shortcut_wanted(&app), active: app.global_shortcut().is_registered(SHORTCUT), wayland: wayland() }
}

#[tauri::command]
pub fn quick_shortcut(app: AppHandle, enabled: bool) -> Result<QuickStatus, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let marker = dir.join(SHORTCUT_OFF_FILE);
    let shortcuts = app.global_shortcut();
    if enabled {
        let _ = std::fs::remove_file(&marker);
        if !wayland() && !shortcuts.is_registered(SHORTCUT) {
            shortcuts.register(SHORTCUT).map_err(|e| format!("skrótu nie da się ustawić — zajął go inny program ({e})"))?;
        }
    } else {
        std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&marker, b"")).map_err(|e| e.to_string())?;
        if shortcuts.is_registered(SHORTCUT) {
            shortcuts.unregister(SHORTCUT).map_err(|e| e.to_string())?;
        }
    }
    Ok(quick_status(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_keeps_an_open_vault_open_and_leaves_a_shut_one_shut() {
        let state = VaultState::default();
        touch(&state);
        assert_eq!(state.last_use.load(Ordering::Relaxed), 0, "a shut vault is not woken by a touch");
        state.last_use.store(1, Ordering::Relaxed);
        touch(&state);
        assert!(state.last_use.load(Ordering::Relaxed) > 1, "an open one starts its five minutes again");
    }

    #[test]
    fn only_a_request_that_worked_opens_or_shuts_the_vault() {
        use serde_json::json;
        assert_eq!(effect("unlock", &json!({ "ok": true, "data": { "status": "success" } })), Effect::Opened);
        assert_eq!(effect("unlock", &json!({ "ok": true, "data": { "status": "wrong_pin", "attempts_remaining": 4 } })), Effect::Used);
        assert_eq!(effect("create", &json!({ "ok": true, "data": true })), Effect::Opened);
        assert_eq!(effect("backup_restore", &json!({ "ok": false, "error": "zły kod" })), Effect::Used);
        assert_eq!(effect("lock", &json!({ "ok": true, "data": true })), Effect::Shut);
        assert_eq!(effect("nuke", &json!({ "ok": false, "error": "magazyn kluczy nie odpowiada" })), Effect::Used, "a failed nuke leaves the vault watched");
        assert_eq!(effect("get_entry", &json!({ "ok": true, "data": {} })), Effect::Used);
        assert_eq!(effect("reveal", &json!({ "ok": false, "error": "alarm" })), Effect::Shut, "the theft guard locked it");
    }
}
