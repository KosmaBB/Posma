//! Windows: the programs Settings lists under "Installed apps", read from
//! the registry's Uninstall keys, and removed through winget by the key's
//! name. Built everywhere so its reading is tested everywhere; main.rs
//! calls it only on Windows.
//!
//! A machine-wide program is removed by the broker, elevated. One installed
//! for this account only is removed here, as the user: its uninstall entry
//! is the account's own to edit, so running it as admin would let anything
//! the account runs choose what an administrator runs.

use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;

use crate::{AppRef, InstalledApp, UninstallResult};

/// Every entry with an uninstaller: the machine's, in both registry views,
/// and this account's. System components and updates stay out, as they do
/// in Settings. One line, so no line break has to survive the command line.
const LIST_SCRIPT: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
$keys = 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*', \
'HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*', \
'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*'; \
$apps = Get-ItemProperty $keys -ErrorAction SilentlyContinue | \
Where-Object { $_.DisplayName -and $_.SystemComponent -ne 1 -and -not $_.ParentKeyName -and ($_.UninstallString -or $_.QuietUninstallString) } | \
ForEach-Object { [pscustomobject]@{ id = $_.PSChildName; name = [string]$_.DisplayName; version = [string]$_.DisplayVersion; \
publisher = [string]$_.Publisher; size_kb = $_.EstimatedSize; user = $_.PSPath -like '*HKEY_CURRENT_USER*' } }; \
ConvertTo-Json -InputObject @($apps) -Compress";

#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
    version: String,
    publisher: String,
    /// A DWORD in KiB when the installer wrote one; any other shape is no size.
    size_kb: serde_json::Value,
    user: bool,
}

/// The same key name can sit in both registry views; it is one program.
fn read_list(json: &str) -> Result<Vec<InstalledApp>, String> {
    let entries: Vec<Entry> = serde_json::from_str(json.trim_start_matches('\u{feff}').trim()).map_err(|e| format!("lista programów: {e}"))?;
    let mut seen = std::collections::HashSet::new();
    let mut apps: Vec<InstalledApp> = entries
        .into_iter()
        .filter(|e| seen.insert((e.id.clone(), e.user)))
        .map(|e| InstalledApp {
            size_bytes: e.size_kb.as_u64().filter(|&kb| kb > 0).map(|kb| kb * 1024),
            id: e.id,
            name: e.name,
            version: e.version,
            source: "winget".into(),
            user_scope: e.user,
            description: e.publisher,
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    Ok(apps)
}

pub fn list_apps() -> Result<Vec<InstalledApp>, String> {
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", LIST_SCRIPT])
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    read_list(&String::from_utf8_lossy(&out.stdout))
}

/// The broker's check for a machine-wide program, copied rather than shared:
/// this module does not link broker-common. Keep in step with
/// `broker_common::guards::is_safe_product_code`.
fn is_product_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 255 && !code.starts_with('-') && !code.chars().any(|c| c.is_control() || matches!(c, '"' | '\\'))
}

fn failed(error: String) -> UninstallResult {
    UninstallResult { success: false, output: String::new(), error: Some(error), install_hint: None }
}

/// An account's own program, as the user. A machine-wide one is the
/// broker's and is refused here rather than failing halfway for lack of rights.
pub fn uninstall(app: &AppRef) -> UninstallResult {
    if !app.user_scope {
        return failed("program zainstalowany dla wszystkich usuwa broker z uprawnieniami administratora".into());
    }
    if app.source != "winget" || !is_product_code(&app.id) {
        return failed(format!("{}: nieprawidłowy identyfikator programu — pominięto", app.id));
    }
    let args = ["uninstall", "--product-code", &app.id, "--exact", "--scope", "user", "--disable-interactivity", "--accept-source-agreements"];
    match Command::new("winget").args(args).output() {
        Ok(out) if out.status.success() => UninstallResult { success: true, output: String::from_utf8_lossy(&out.stdout).into_owned(), error: None, install_hint: None },
        // winget explains itself on stdout; stderr is mostly empty.
        Ok(out) => failed(String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => failed("Nie znaleziono winget — zainstaluj „Instalator aplikacji” ze Sklepu Microsoft.".into()),
        Err(e) => failed(format!("winget: {e}")),
    }
}

/// A display name without its version and edition: "7-Zip 23.01 (x64
/// edition)" is "7-Zip", "Mozilla Firefox 120.0 (x64 en-US)" is "Mozilla
/// Firefox". Only a dotted number is a version: "Microsoft 365 Apps" stays
/// whole, or it would name the folder every Microsoft program shares.
pub fn program_name(display: &str) -> &str {
    let is_version = |word: &str| word.contains('.') && word.chars().all(|c| c.is_ascii_digit() || c == '.');
    let cut = display
        .find(" (")
        .into_iter()
        .chain(display.match_indices(' ').map(|(i, _)| i).find(|&i| display[i + 1..].split(' ').next().is_some_and(is_version)))
        .min()
        .unwrap_or(display.len());
    display[..cut].trim()
}

/// AppData folders many programs share; never one program's leftover,
/// whatever its name.
pub fn is_shared_folder(normalized: &str) -> bool {
    matches!(normalized, "microsoft" | "packages" | "programs" | "temp")
}

/// Where a program keeps its data for this account: roaming and local
/// AppData. Both come from the account's environment, which is fine here:
/// this runs as that account and deletes only what it could delete anyway.
pub fn data_roots() -> Vec<(PathBuf, &'static str)> {
    ["APPDATA", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(|dir| (PathBuf::from(dir), "data")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the script prints for three entries, one of them in both views.
    #[test]
    fn the_registry_list_reads_into_apps() {
        let json = "\u{feff}[{\"id\":\"{23170F69-40C1-2702-2301-000001000000}\",\"name\":\"7-Zip 23.01 (x64 edition)\",\"version\":\"23.01.00.0\",\"publisher\":\"Igor Pavlov\",\"size_kb\":5521,\"user\":false},\
{\"id\":\"Spotify\",\"name\":\"Spotify\",\"version\":\"1.2.25\",\"publisher\":\"Spotify AB\",\"size_kb\":null,\"user\":true},\
{\"id\":\"Spotify\",\"name\":\"Spotify\",\"version\":\"1.2.25\",\"publisher\":\"Spotify AB\",\"size_kb\":\"bogus\",\"user\":true},\
{\"id\":\"Discord\",\"name\":\"discord\",\"version\":\"\",\"publisher\":\"\",\"size_kb\":0,\"user\":true}]";
        let apps = read_list(json).expect("a list");
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["7-Zip 23.01 (x64 edition)", "discord", "Spotify"]);
        assert_eq!(apps[0].size_bytes, Some(5521 * 1024));
        assert!(apps[1].size_bytes.is_none() && apps[2].size_bytes.is_none());
        assert!(!apps[0].user_scope && apps[2].user_scope);
        assert!(read_list("[]").expect("empty").is_empty());
    }

    #[test]
    fn a_display_name_loses_its_version_and_edition() {
        assert_eq!(program_name("7-Zip 23.01 (x64 edition)"), "7-Zip");
        assert_eq!(program_name("Mozilla Firefox 120.0 (x64 en-US)"), "Mozilla Firefox");
        assert_eq!(program_name("Notepad++ (64-bit x64)"), "Notepad++");
        assert_eq!(program_name("Discord"), "Discord");
        assert_eq!(program_name("Microsoft 365 Apps for enterprise - pl-pl"), "Microsoft 365 Apps for enterprise - pl-pl");
        assert_eq!(program_name("Python 3.12.0 (64-bit)"), "Python");
        assert!(is_shared_folder("microsoft") && !is_shared_folder("discord"));
    }

    /// A machine-wide program or a flag-like id never reaches winget here.
    #[test]
    fn only_an_accounts_own_program_is_removed_here() {
        let machine = AppRef { source: "winget".into(), id: "Spotify".into(), user_scope: false };
        assert!(!uninstall(&machine).success);
        let flag = AppRef { source: "winget".into(), id: "--all".into(), user_scope: true };
        assert!(uninstall(&flag).error.is_some_and(|e| e.contains("nieprawidłowy")));
    }
}
