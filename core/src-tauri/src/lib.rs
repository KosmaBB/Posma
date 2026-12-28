// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
use tauri::Manager;
use tauri_plugin_shell::{process::CommandEvent, ShellExt};

// Capability catalog (Access_plan.md §2), the permission registry that
// tracks grant state against it (§6 step 2), and the privileged broker
// (§6 step 3) that real elevated operations go through.
mod breach;
mod broker;
mod browser;
mod capabilities;
mod clipboard;
mod index;
mod install;
mod permissions;
mod profile;
mod screen_lock;
mod update;
mod vault;
mod vault_pick;
#[cfg(unix)]
mod agent;
mod winsxs;

use capabilities::CapabilityId;

/// The one system config file this app manages today. Passed explicitly to
/// the broker (rather than implied by the operation name) because the
/// broker protocol is now cross-OS and generic — the broker re-validates it
/// against its own closed list of managed files regardless.
const GRUB_CONFIG_PATH: &str = "/etc/default/grub";
use permissions::{AccessLevel, PermissionRegistry, PermissionStatus};
use profile::{ProfileOverrides, ProfileStore};

/// What starts `module`: system-info ships inside the app, every other
/// module is the file installed for it (see install.rs).
fn module_command(app: &tauri::AppHandle, module: &str) -> Result<tauri_plugin_shell::process::Command, String> {
    if module == "system-info" {
        return app.shell().sidecar("posma-system-info").map_err(|e| e.to_string());
    }
    let path = install::path(app, module).ok_or_else(|| format!("moduł {module} nie jest zainstalowany"))?;
    Ok(app.shell().command(path))
}

/// Spawns a module, sends one JSON request line over stdin and returns the
/// single JSON response line it prints to stdout. Every module starts with
/// the user's corrections to the system profile in its environment.
async fn call_sidecar(
    app: &tauri::AppHandle,
    module: &str,
    request: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let (mut rx, mut child) = module_command(app, module)?
        .envs(app.state::<ProfileStore>().get().env())
        .spawn()
        .map_err(|e| e.to_string())?;

    let mut payload = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    payload.push('\n');
    child.write(payload.as_bytes()).map_err(|e| e.to_string())?;

    // stderr is collected, not fatal: a module (or a library it links) may
    // emit warnings there before answering on stdout — the answer is what
    // counts. Collected stderr becomes the error only if the module exits
    // without ever producing a stdout line.
    let mut stderr_lines: Vec<String> = Vec::new();
    while let Some(event) = rx.recv().await {
        match event {
            CommandEvent::Stdout(line) => {
                let text = String::from_utf8_lossy(&line);
                return serde_json::from_str(text.trim()).map_err(|e| e.to_string());
            }
            CommandEvent::Stderr(line) => {
                stderr_lines.push(String::from_utf8_lossy(&line).into_owned());
            }
            CommandEvent::Error(e) => return Err(e),
            CommandEvent::Terminated(_) => break,
            _ => {}
        }
    }

    if stderr_lines.is_empty() {
        Err(format!("module {module} produced no output"))
    } else {
        Err(stderr_lines.join("\n"))
    }
}

/// Any request to an unprivileged module. No capability gate: a module runs
/// as the user and checks its own input, so the interface could do nothing
/// through it that the user cannot already. Only modules the catalog lists
/// start — the name becomes a path next to the executable.
#[tauri::command]
async fn call_module(app: tauri::AppHandle, module: String, request: serde_json::Value) -> Result<serde_json::Value, String> {
    if !capabilities::is_module(&module) {
        return Err(format!("moduł {module} nie występuje w access/catalog.json — odmowa"));
    }
    call_sidecar(&app, &module, request).await
}

#[tauri::command]
fn module_files(app: tauri::AppHandle) -> std::collections::HashMap<&'static str, Option<String>> {
    install::files(&app)
}

/// A debug build runs modules from binaries/ and never goes online for them.
const DEV_BUILD: &str = "build deweloperski nie pobiera modułów ani aktualizacji, bierze moduły z binaries/ (npm --prefix core run sidecars)";

/// Installs a module, or updates it to the newest version this core runs.
/// A running vault is stopped first, as for removal: Windows cannot replace
/// a running program.
#[tauri::command]
async fn module_install(app: tauri::AppHandle, vault: tauri::State<'_, vault::VaultState>, id: String) -> Result<String, String> {
    if cfg!(debug_assertions) {
        return Err(DEV_BUILD.into());
    }
    let index = index::fetch(&app).await?;
    if id == "vault" && install::path(&app, "vault").is_some() {
        vault::vault_stop(app.clone(), vault).await?;
    }
    install::install(&app, &index, &id).await
}

/// What the update window shows; `skipped` maps an item to the version the user skipped.
#[tauri::command]
async fn update_check(
    app: tauri::AppHandle,
    skipped: std::collections::HashMap<String, String>,
) -> Result<Vec<update::Item>, String> {
    if cfg!(debug_assertions) {
        return Ok(Vec::new());
    }
    let index = index::fetch(&app).await?;
    let core = app.package_info().version.to_string();
    Ok(update::items(&index, index::TARGET, &core, &install::installed(&app), &skipped))
}

/// Of the modules the user turned on, those to install at the first start
/// after a core update: missing ones, ones the update window left waiting
/// for this core, and ones below the minimum this core needs.
#[tauri::command]
async fn modules_due(app: tauri::AppHandle, enabled: Vec<String>, waiting: Vec<String>) -> Result<Vec<String>, String> {
    if cfg!(debug_assertions) {
        return Ok(Vec::new());
    }
    let index = index::fetch(&app).await?;
    let core = app.package_info().version.to_string();
    let installed = install::installed(&app);
    let below = update::modules_below_minimum(&index, &core, &installed);
    let files = install::files(&app);
    Ok(enabled
        .into_iter()
        .filter(|id| files.contains_key(id.as_str()))
        .filter(|id| !installed.contains_key(id) || waiting.contains(id) || below.contains(id))
        .collect())
}

#[tauri::command]
async fn update_install_core(app: tauri::AppHandle) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err(DEV_BUILD.into());
    }
    update::install_core(&app).await
}

#[tauri::command]
fn app_restart(app: tauri::AppHandle) {
    // Through the exit events, so the single-instance lock is let go before the new process looks for it.
    app.request_restart()
}

/// Stops the vault first: Windows cannot delete a running program, and a
/// removed vault must not stay unlocked in memory.
#[tauri::command]
async fn module_remove(app: tauri::AppHandle, vault: tauri::State<'_, vault::VaultState>, id: String) -> Result<(), String> {
    if id == "vault" {
        vault::vault_stop(app.clone(), vault).await?;
    }
    install::remove(&app, &id)
}


/// The Linux system profile: what detection found and, where the user
/// corrected it, the correction — plus the stored corrections themselves,
/// which the profile alone cannot tell apart from detection.
#[tauri::command]
async fn get_system_profile(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let mut profile = call_sidecar(&app, "system-info", serde_json::json!({ "cmd": "profile" })).await?;
    if let Some(data) = profile.get_mut("data").and_then(|d| d.as_object_mut()) {
        let overrides = app.state::<ProfileStore>().get();
        data.insert("overrides".into(), serde_json::to_value(overrides).map_err(|e| e.to_string())?);
    }
    Ok(profile)
}

/// Stores the user's corrections and answers with the profile as every
/// module will now see it.
#[tauri::command]
async fn set_system_profile(
    app: tauri::AppHandle,
    store: tauri::State<'_, ProfileStore>,
    overrides: ProfileOverrides,
) -> Result<serde_json::Value, String> {
    store.set(overrides)?;
    get_system_profile(app).await
}

/// Records the level chosen at onboarding. Kept in the core, not only in
/// local storage: it decides whether a privileged grant survives a restart.
#[tauri::command]
async fn set_access_level(
    state: tauri::State<'_, PermissionRegistry>,
    level: AccessLevel,
) -> Result<(), String> {
    state.set_access_level(level).await;
    Ok(())
}

#[tauri::command]
async fn get_access_level(state: tauri::State<'_, PermissionRegistry>) -> Result<AccessLevel, String> {
    Ok(state.access_level().await)
}

/// Deleting local Time Machine snapshots is the broker's, which lists them
/// again as root.
#[tauri::command]
async fn delete_local_snapshots(
    state: tauri::State<'_, PermissionRegistry>,
    keep_latest: bool,
) -> Result<serde_json::Value, String> {
    state.require_operation("delete_local_snapshots").await?;
    broker::call_broker(serde_json::json!({ "op": "delete_local_snapshots", "keep_latest": keep_latest })).await
}

/// The reason in a broker answer that did not succeed.
fn broker_failure(answer: &serde_json::Value) -> String {
    answer["data"]["error"].as_str().or(answer["error"].as_str()).unwrap_or("nieznany błąd").to_string()
}

/// Sent when Windows refused a new point because one is under 24 hours old;
/// the interface asks the person and calls again with `allow_recent`. The
/// Windows broker prints the same marker.
const RECENT_POINT: &str = "POSMA-RECENT-RESTORE-POINT";

/// A System Restore point before a critical Windows change, and without one
/// no change: Access_plan.md makes it a condition, not an option. `operation`
/// names the catalog entry of the module asking, so its grant is checked.
/// Windows makes at most one point a day, so a second change that day goes
/// ahead on the earlier point only once the person said so (`allow_recent`).
async fn restore_point(state: &PermissionRegistry, operation: &str, description: &str, allow_recent: bool) -> Result<(), String> {
    state.require_operation(operation).await?;
    let point = broker::call_broker(serde_json::json!({ "op": "create_restore_point", "description": description })).await?;
    if point["data"]["success"] == true {
        let recent = point["data"]["output"].as_str().is_some_and(|o| o.contains(RECENT_POINT));
        return if recent && !allow_recent { Err(RECENT_POINT.into()) } else { Ok(()) };
    }
    Err(format!(
        "Nie udało się utworzyć punktu przywracania, więc nic nie zostało zmienione. Potrzebna jest włączona \
         Ochrona systemu dla dysku C: (Panel sterowania → Odzyskiwanie). ({})",
        broker_failure(&point)
    ))
}

/// Removes the picked apps for this account, after a restore point. The
/// module removes them itself: they are the account's own.
#[tauri::command]
async fn remove_bloatware(
    app: tauri::AppHandle,
    state: tauri::State<'_, PermissionRegistry>,
    packages: Vec<String>,
    allow_recent: Option<bool>,
) -> Result<serde_json::Value, String> {
    restore_point(&state, "bloatware_restore_point", "POSMA przed usunieciem aplikacji", allow_recent == Some(true)).await?;
    call_sidecar(&app, "bloatware", serde_json::json!({ "cmd": "remove", "packages": packages })).await
}

/// Switches the services of a profile off, or back to their Windows
/// defaults, after one restore point. The broker accepts only services a
/// profile lists, and decides the start type itself.
#[tauri::command]
async fn set_services(
    state: tauri::State<'_, PermissionRegistry>,
    names: Vec<String>,
    enabled: bool,
    allow_recent: Option<bool>,
) -> Result<serde_json::Value, String> {
    state.require_operation("set_services").await?;
    restore_point(&state, "services_restore_point", "POSMA przed zmiana uslug", allow_recent == Some(true)).await?;
    let mut changed = Vec::new();
    let mut errors = Vec::new();
    for name in names {
        match broker::call_broker(serde_json::json!({ "op": "service_set_enabled", "name": name, "enabled": enabled })).await {
            Ok(answer) if answer["data"]["success"] == true => changed.push(name),
            Ok(answer) => errors.push(format!("{name}: {}", broker_failure(&answer))),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    Ok(serde_json::json!({ "ok": true, "data": { "changed": changed, "errors": errors } }))
}

/// DISM's report on the component store — the preview before cleaning it —
/// with its numbers read out as `report` when they could be.
#[tauri::command]
async fn analyze_component_store(state: tauri::State<'_, PermissionRegistry>) -> Result<serde_json::Value, String> {
    state.require_operation("analyze_component_store").await?;
    let mut answer = broker::call_broker(serde_json::json!({ "op": "analyze_component_store" })).await?;
    let report = answer["data"]["output"].as_str().and_then(winsxs::parse);
    if let (Some(data), Some(report)) = (answer["data"].as_object_mut(), report) {
        data.insert("report".into(), serde_json::to_value(report).map_err(|e| e.to_string())?);
    }
    Ok(answer)
}

#[tauri::command]
async fn clean_component_store(
    state: tauri::State<'_, PermissionRegistry>,
    allow_recent: Option<bool>,
) -> Result<serde_json::Value, String> {
    state.require_operation("clean_component_store").await?;
    restore_point(&state, "winsxs_restore_point", "POSMA przed czyszczeniem WinSxS", allow_recent == Some(true)).await?;
    broker::call_broker(serde_json::json!({ "op": "component_store_cleanup" })).await
}

/// Updates one application, elevated. One per call, so the view can say
/// which one is running and drop each from its list as it finishes. No
/// restore point: an update replaces an application, not the system.
#[tauri::command]
async fn winget_upgrade(state: tauri::State<'_, PermissionRegistry>, id: String) -> Result<(), String> {
    state.require_operation("winget_upgrade").await?;
    let answer = broker::call_broker(serde_json::json!({ "op": "pkg_upgrade", "source": "winget", "id": id })).await?;
    if answer["data"]["success"] == true { Ok(()) } else { Err(broker_failure(&answer)) }
}

/// Raw ATA/NVMe passthrough needs root, so this goes through the broker
/// rather than the sidecar. It was wired to the sidecar, which can only ever
/// come back with a permission error — the module's own comment said as much.
///
/// The broker hands back smartctl's own output; reading it stays with the
/// module, the same code that reads it when no root is needed.
#[tauri::command]
async fn health_smart(
    app: tauri::AppHandle,
    state: tauri::State<'_, PermissionRegistry>,
    device: String,
) -> Result<serde_json::Value, String> {
    // macOS gives SMART to an ordinary user, and its smartctl comes from a
    // Homebrew prefix the user owns, which a root broker must never run.
    if cfg!(target_os = "macos") {
        return call_sidecar(&app, "health-monitor", serde_json::json!({ "cmd": "smart", "device": device })).await;
    }
    state.require_operation("health_smart").await?;
    let raw = broker::call_broker(serde_json::json!({ "op": "smart_read", "device": device })).await?;
    let Some(data) = raw.get("data").filter(|_| raw["ok"] == true) else {
        return Ok(raw);
    };
    let request = serde_json::json!({
        "cmd": "smart_report",
        "device": device,
        "output": data["output"],
        "error": data["error"],
    });
    call_sidecar(&app, "health-monitor", request).await
}

#[tauri::command]
async fn request_permission(
    state: tauri::State<'_, PermissionRegistry>,
    capability: CapabilityId,
) -> Result<PermissionStatus, String> {
    state.request(capability).await
}

/// Whether macOS has given POSMA Full Disk Access — always so elsewhere.
#[tauri::command]
fn full_disk_access() -> bool {
    permissions::full_disk_access()
}

/// Opens the one System Settings pane that grants Full Disk Access; macOS
/// lets no program grant it to itself.
#[tauri::command]
fn open_full_disk_access_settings() -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Pełny dostęp do dysku istnieje tylko na macOS".into());
    }
    let opened = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .status()
        .map_err(|e| e.to_string())?;
    if opened.success() { Ok(()) } else { Err("nie udało się otworzyć Ustawień systemowych".into()) }
}

/// Deletes flat files directly inside /var/log via the privileged broker —
/// the operation temp-clean's own unprivileged "syslog" category cannot
/// perform itself. Gated on `fs-system` already being granted; the broker
/// re-validates every path itself regardless.
#[tauri::command]
async fn clean_system_paths(
    state: tauri::State<'_, PermissionRegistry>,
    paths: Vec<String>,
) -> Result<serde_json::Value, String> {
    state.require_operation("clean_system_paths").await?;
    broker::call_broker(serde_json::json!({ "op": "clean_system_paths", "paths": paths })).await
}

/// Trims the systemd journal via the privileged broker (journalctl
/// --vacuum-size/--vacuum-time always need root). `mode` is `"size"`
/// (megabytes) or `"time"` (days); the broker re-validates both
/// independently of whatever the frontend already checked.
#[tauri::command]
async fn vacuum_journal(
    state: tauri::State<'_, PermissionRegistry>,
    mode: String,
    value: u64,
) -> Result<serde_json::Value, String> {
    state.require_operation("vacuum_journal").await?;
    broker::call_broker(serde_json::json!({ "op": "trim_system_logs", "mode": mode, "value": value })).await
}

/// `source` is the manager the scan reported for this system (apt, pacman,
/// dnf, zypper). The broker checks it against the machine itself and
/// refuses a mismatch, so it names the manager rather than choosing it.
#[tauri::command]
async fn pkg_cache_clean(state: tauri::State<'_, PermissionRegistry>, source: String) -> Result<serde_json::Value, String> {
    state.require_operation("pkg_cache_clean").await?;
    broker::call_broker(serde_json::json!({ "op": "pkg_cache_clean", "source": source })).await
}

#[tauri::command]
async fn pkg_autoremove(state: tauri::State<'_, PermissionRegistry>, source: String) -> Result<serde_json::Value, String> {
    state.require_operation("pkg_autoremove").await?;
    broker::call_broker(serde_json::json!({ "op": "pkg_autoremove", "source": source })).await
}

#[tauri::command]
async fn snap_remove_revision(
    state: tauri::State<'_, PermissionRegistry>,
    name: String,
    revision: u64,
) -> Result<serde_json::Value, String> {
    state.require_operation("snap_remove_revision").await?;
    broker::call_broker(serde_json::json!({ "op": "pkg_remove_revision", "source": "snap", "id": name, "revision": revision })).await
}

/// Gated on both `boot` and `pkg` (module.json declares both) — the broker
/// re-derives the running/latest-kernel lock itself regardless (see
/// remove_kernel in linux-broker), this is just the consent gate.
#[tauri::command]
async fn remove_kernel(
    state: tauri::State<'_, PermissionRegistry>,
    package: String,
) -> Result<serde_json::Value, String> {
    state.require_operation("remove_kernel").await?;
    state.require_operation("remove_kernel_package").await?;
    broker::call_broker(serde_json::json!({ "op": "remove_kernel", "package": package })).await
}

#[tauri::command]
async fn write_grub_config(
    state: tauri::State<'_, PermissionRegistry>,
    content: String,
    keep_backups: u64,
) -> Result<serde_json::Value, String> {
    state.require_operation("write_grub_config").await?;
    broker::call_broker(serde_json::json!({ "op": "write_system_file", "path": GRUB_CONFIG_PATH, "content": content, "keep_backups": keep_backups })).await
}

#[tauri::command]
async fn install_grub_theme(
    state: tauri::State<'_, PermissionRegistry>,
    source_dir: String,
    name: String,
    content: String,
    keep_backups: u64,
) -> Result<serde_json::Value, String> {
    state.require_operation("install_grub_theme").await?;
    broker::call_broker(
        serde_json::json!({ "op": "install_directory", "source_dir": source_dir, "dest_name": name, "activate_content": content, "activate_path": GRUB_CONFIG_PATH, "keep_backups": keep_backups }),
    )
    .await
}

/// `path` names another loader's config, as `read_boot_entries` reported
/// it; the broker accepts only the one this machine boots through.
#[tauri::command]
async fn restore_grub_backup(
    state: tauri::State<'_, PermissionRegistry>,
    filename: String,
    keep_backups: u64,
    path: Option<String>,
) -> Result<serde_json::Value, String> {
    state.require_operation("restore_grub_backup").await?;
    let path = path.unwrap_or_else(|| GRUB_CONFIG_PATH.into());
    broker::call_broker(serde_json::json!({ "op": "restore_system_file_backup", "path": path, "filename": filename, "keep_backups": keep_backups })).await
}

/// Default entry and timeout of Limine, systemd-boot or rEFInd. `None`
/// leaves a setting as it is.
#[tauri::command]
async fn set_boot_options(
    state: tauri::State<'_, PermissionRegistry>,
    default_entry: Option<String>,
    timeout: Option<String>,
    keep_backups: u64,
) -> Result<serde_json::Value, String> {
    state.require_operation("set_boot_options").await?;
    broker::call_broker(serde_json::json!({ "op": "set_boot_options", "default_entry": default_entry, "timeout": timeout, "keep_backups": keep_backups })).await
}

#[tauri::command]
async fn read_boot_entries(state: tauri::State<'_, PermissionRegistry>) -> Result<serde_json::Value, String> {
    state.require_operation("read_boot_entries").await?;
    broker::call_broker(serde_json::json!({ "op": "read_boot_entries" })).await
}

/// Removes a native-manager or snap package via the privileged broker.
/// The uninstaller's own `uninstall` always fails for these two sources
/// (needs root); flatpak keeps that unprivileged path since it has its own
/// escalation. The broker re-validates the package id itself regardless.
#[tauri::command]
async fn uninstall_pkg_privileged(
    state: tauri::State<'_, PermissionRegistry>,
    source: String,
    id: String,
) -> Result<serde_json::Value, String> {
    state.require_operation("uninstall_pkg_privileged").await?;
    broker::call_broker(serde_json::json!({ "op": "pkg_remove", "source": source, "id": id })).await
}

/// When a browser started this binary as its native messaging host
/// (browser.rs): the relay's exit code, and no app at all.
pub fn browser_host() -> Option<i32> {
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    browser::started_by_browser(&args).then(browser::relay)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let single_instance = tauri_plugin_single_instance::Builder::new().callback(|app, args, _cwd| {
        if args.iter().any(|a| a == "--quick") {
            vault::open_quick(app);
        } else if let Some(main) = app.get_webview_window("main") {
            let _ = main.unminimize();
            let _ = main.show();
            let _ = main.set_focus();
        }
    });
    // A dev build next to the installed POSMA stays an instance of its own.
    #[cfg(all(target_os = "linux", debug_assertions))]
    let single_instance = single_instance.dbus_id("com.posma.app.dev");

    tauri::Builder::default()
        // First, so a second start hands over its arguments before anything else runs.
        .plugin(single_instance.build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(vault::shortcut_plugin())
        .manage(vault::VaultState::default())
        .manage(clipboard::SecretClipboard::default())
        .manage(browser::BrowserState::default())
        .setup(|app| {
            install::migrate(app.handle());
            let permissions_path = app.path().app_data_dir()?.join("permissions.json");
            app.manage(PermissionRegistry::load(permissions_path));
            app.manage(ProfileStore::load(app.path().app_data_dir()?.join("system-profile.json")));
            vault::watch_idle(app.handle().clone());
            vault::register_shortcut(app.handle());
            browser::start(app.handle());
            #[cfg(unix)]
            agent::start(app.handle());
            if std::env::args().any(|a| a == "--quick") {
                vault::open_quick(app.handle());
            }
            Ok(())
        })
        // The quick window only hides; without the main window nothing could show it or quit the app.
        .on_window_event(|window, event| {
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            call_module,
            get_system_profile,
            set_system_profile,
            set_access_level,
            get_access_level,
            remove_bloatware,
            set_services,
            analyze_component_store,
            clean_component_store,
            winget_upgrade,
            delete_local_snapshots,
            health_smart,
            vault::vault_start,
            vault::vault_stop,
            vault::vault_request,
            vault_pick::vault_pick,
            vault::vault_copy,
            vault::vault_touch,
            vault::quick_open,
            vault::quick_hide,
            vault::quick_status,
            vault::quick_shortcut,
            browser::browser_status,
            browser::browser_set,
            clipboard::copy_secret,
            breach::hibp_range,
            module_files,
            module_install,
            module_remove,
            update_check,
            modules_due,
            update_install_core,
            app_restart,
            request_permission,
            full_disk_access,
            open_full_disk_access_settings,
            clean_system_paths,
            uninstall_pkg_privileged,
            vacuum_journal,
            pkg_cache_clean,
            pkg_autoremove,
            snap_remove_revision,
            remove_kernel,
            write_grub_config,
            install_grub_theme,
            restore_grub_backup,
            set_boot_options,
            read_boot_entries
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // The clearing timer dies with the process; a secret must not outlive the app on the clipboard.
            if let tauri::RunEvent::Exit = event {
                clipboard::clear_pending(&app.state::<clipboard::SecretClipboard>(), None);
            }
        });
}
