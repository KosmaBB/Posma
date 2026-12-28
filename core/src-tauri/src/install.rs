//! Module files on disk. The installer carries the core, system-info and the
//! broker; every other module is downloaded when it is turned on, in the
//! newest version this core runs (index.rs), and deleted when it is turned
//! off. Each module keeps one folder per installed version:
//! `modules/<id>/<version>/posma-<id>-<target>[.exe]`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::index::{self, Index, NoVersion, TARGET};

/// Every module this target can download (build.rs, from each module.json).
const MODULES: &[&str] = include!(concat!(env!("OUT_DIR"), "/modules.rs"));

/// The largest module is about 5 MB and an installer about 15; anything far past that is neither.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

fn file_name(id: &str) -> String {
    format!("posma-{id}-{TARGET}{}", std::env::consts::EXE_SUFFIX)
}

fn modules_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("modules"))
}

/// The installed version of `id` and its file. On Windows a module still
/// running keeps an older folder around, so the highest version wins.
fn installed_in(dir: &Path, id: &str) -> Option<(String, PathBuf)> {
    let file = file_name(id);
    std::fs::read_dir(dir.join(id))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = entry.file_name().into_string().ok()?;
            index::parse(&version)?;
            let path = entry.path().join(&file);
            path.is_file().then_some((version, path))
        })
        .max_by_key(|(version, _)| index::parse(version))
}

/// Where module `id` runs from, if it is on disk. A debug build also takes
/// the copy in binaries/, which `npm run sidecars` keeps current.
pub fn path(app: &AppHandle, id: &str) -> Option<PathBuf> {
    if !MODULES.contains(&id) {
        return None;
    }
    let installed = modules_dir(app).ok().and_then(|dir| installed_in(&dir, id));
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries").join(file_name(id));
    // A debug build runs the copy built from this source: a downloaded older
    // one would answer the new UI with "unknown variant". A newer download
    // still wins, so an update can be tried out.
    let source_wins = cfg!(debug_assertions)
        && dev.is_file()
        && installed.as_ref().is_none_or(|(version, _)| source_version(id).is_none_or(|source| !index::newer(version, &source)));
    if source_wins {
        return Some(dev);
    }
    installed.map(|(_, path)| path)
}

/// The version of module `id` in this source tree (modules/<id>/module.json), for debug builds.
fn source_version(id: &str) -> Option<String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modules").join(id).join("module.json");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    json["version"].as_str().map(Into::into)
}

/// The installed version of every downloaded module.
pub fn installed(app: &AppHandle) -> HashMap<String, String> {
    let Ok(dir) = modules_dir(app) else { return HashMap::new() };
    MODULES.iter().filter_map(|id| Some((id.to_string(), installed_in(&dir, id)?.0))).collect()
}

/// Every module this build can download and its installed version, null
/// when it is not on disk. A module missing here has no file of its own
/// (WinSxS works through the broker alone) and needs no download. A debug
/// build reports its copies in binaries/ as "dev".
pub fn files(app: &AppHandle) -> HashMap<&'static str, Option<String>> {
    let versions = installed(app);
    MODULES
        .iter()
        .map(|id| {
            let dev = cfg!(debug_assertions) && path(app, id).is_some();
            (*id, versions.get(*id).cloned().or_else(|| dev.then(|| "dev".to_string())))
        })
        .collect()
}

/// One install at a time: the manager and an opened module view can ask for
/// the same module at once, and both would write the same temporary file.
static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Installs `id`, or updates it, to the newest version this core runs, and
/// returns the version now on disk. Never goes down a version.
pub async fn install(app: &AppHandle, index: &Index, id: &str) -> Result<String, String> {
    if !MODULES.contains(&id) {
        return Err(NoVersion::Unavailable.code());
    }
    let _one_at_a_time = INSTALLING.lock().await;
    let dir = modules_dir(app)?;
    let core = app.package_info().version.to_string();
    let product = index.modules.get(id).ok_or_else(|| NoVersion::Unavailable.code())?;
    let version = index::select(product, TARGET, &core).map_err(|e| e.code())?;
    if let Some((current, _)) = installed_in(&dir, id) {
        if !index::newer(&version.version, &current) {
            return Ok(current);
        }
    }
    let file = version.files_for(TARGET)[0].clone();
    let urls = index::urls(id, &version.version, &file.name);
    let bytes = tauri::async_runtime::spawn_blocking(move || download(&urls, &file.sha256, file.size))
        .await
        .map_err(|e| e.to_string())??;
    let folder = dir.join(id).join(&version.version);
    write_module(&folder, &file_name(id), &bytes)?;
    remove_other_versions(&folder);
    Ok(version.version.clone())
}

pub fn remove(app: &AppHandle, id: &str) -> Result<(), String> {
    // The id comes from the webview and becomes a path: "../.." would take the data folder or $HOME.
    if !MODULES.contains(&id) {
        return Err(NoVersion::Unavailable.code());
    }
    match std::fs::remove_dir_all(modules_dir(app)?.join(id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// 0.4.0 kept modules in one folder per app version (`modules/0.4.0/`).
/// Those are told apart by a version number for a name, where a module
/// folder has its id.
pub fn migrate(app: &AppHandle) {
    let Ok(dir) = modules_dir(app) else { return };
    remove_version_folders(&dir);
}

fn remove_version_folders(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str().and_then(index::parse).is_some() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The first source that serves exactly the file the signed index lists.
pub fn download(urls: &[String], sha: &str, size: u64) -> Result<Vec<u8>, String> {
    let agent = index::agent();
    let mut errors = Vec::new();
    for url in urls {
        match index::get(&agent, url, MAX_BYTES) {
            Ok(bytes) if bytes.len() as u64 == size && sha256(&bytes) == sha => return Ok(bytes),
            Ok(_) => errors.push(format!("{url}: plik różni się od tego w podpisanym spisie wersji")),
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }
    Err(format!("nie udało się pobrać pliku ({})", errors.join("; ")))
}

/// Through a temporary name, so a half-written file is never taken for a module.
pub fn write_module(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{file}.part"));
    std::fs::write(&part, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&part, dir.join(file)).map_err(|e| e.to_string())
}

/// Older versions of the same module. Best effort: on Windows a module
/// still running keeps its folder until the next install.
fn remove_other_versions(current: &Path) {
    let Some(Ok(entries)) = current.parent().map(std::fs::read_dir) else { return };
    for entry in entries.flatten() {
        if entry.path() != current {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::serve;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("posma-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_file_with_another_hash_or_size_is_refused_and_the_next_source_tried() {
        let bad = serve(vec![("m", b"tampered".to_vec())]);
        let good = serve(vec![("m", b"module".to_vec())]);
        let urls = [format!("{bad}m"), format!("{good}m")];
        assert_eq!(download(&urls, &sha256(b"module"), 6).unwrap(), b"module");
        assert!(download(&urls[1..], &sha256(b"module"), 7).unwrap_err().contains("różni się"));
    }

    #[test]
    fn no_source_with_the_right_file_is_an_error() {
        let bad = serve(vec![("m", b"tampered".to_vec())]);
        let urls = [format!("{bad}m"), "http://127.0.0.1:1/m".to_string()];
        assert!(download(&urls, &sha256(b"module"), 6).unwrap_err().contains("różni się"));
    }

    #[test]
    fn an_install_leaves_one_executable_version_of_the_module() {
        let root = temp("layout");
        let old = root.join("vault").join("0.1.0");
        let new = root.join("vault").join("0.2.0");
        write_module(&old, &file_name("vault"), b"old").unwrap();

        write_module(&new, &file_name("vault"), b"new").unwrap();
        remove_other_versions(&new);

        let (version, path) = installed_in(&root, "vault").unwrap();
        assert_eq!((version.as_str(), std::fs::read(&path).unwrap()), ("0.2.0", b"new".to_vec()));
        assert!(!old.exists());
        assert!(!new.join(format!("{}.part", file_name("vault"))).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_leftover_older_folder_never_hides_the_newer_one() {
        let root = temp("leftover");
        write_module(&root.join("vault").join("0.10.0"), &file_name("vault"), b"new").unwrap();
        write_module(&root.join("vault").join("0.9.0"), &file_name("vault"), b"old").unwrap();
        std::fs::create_dir_all(root.join("vault").join("0.11.0")).unwrap();
        assert_eq!(installed_in(&root, "vault").unwrap().0, "0.10.0");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_folders_of_0_4_0_go_and_module_folders_stay() {
        let root = temp("migrate");
        write_module(&root.join("0.4.0"), "posma-vault", b"old").unwrap();
        write_module(&root.join("vault").join("0.1.0"), &file_name("vault"), b"new").unwrap();

        remove_version_folders(&root);

        assert!(!root.join("0.4.0").exists());
        assert!(installed_in(&root, "vault").is_some());
        std::fs::remove_dir_all(root).unwrap();
    }
}
