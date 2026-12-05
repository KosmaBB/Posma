//! Module files on disk. The installer carries the core, system-info and the
//! broker; every other module is downloaded when it is turned on, into a
//! folder of this app version, and deleted when it is turned off.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

/// (id, file, SHA-256) of every module this build can install, written by
/// build.rs from the very files the release uploads. Hashes are empty in a
/// debug build, which runs modules from binaries/ instead.
const MODULES: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/modules.rs"));

/// The largest module is about 5 MB; anything far past that is not one.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

fn entry(id: &str) -> Result<(&'static str, &'static str), String> {
    MODULES
        .iter()
        .find(|m| m.0 == id)
        .map(|m| (m.1, m.2))
        .ok_or_else(|| format!("moduł {id} nie jest dostępny na tym systemie"))
}

/// Modules speak the protocol of the views compiled into this app, so each
/// app version keeps its own folder.
fn version_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    Ok(base.join("modules").join(app.package_info().version.to_string()))
}

/// Where module `id` runs from, if it is on disk. A debug build also takes
/// the copy in binaries/, which `npm run sidecars` keeps current.
pub fn path(app: &AppHandle, id: &str) -> Option<PathBuf> {
    let (file, _) = entry(id).ok()?;
    let installed = version_dir(app).ok()?.join(file);
    if installed.is_file() {
        return Some(installed);
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries").join(file);
    (cfg!(debug_assertions) && dev.is_file()).then_some(dev)
}

/// Every module this build can install, and whether its file is on disk.
/// A module missing here has no file of its own (WinSxS works through the
/// broker alone) and needs no download.
pub fn files(app: &AppHandle) -> std::collections::HashMap<&'static str, bool> {
    MODULES.iter().map(|m| (m.0, path(app, m.0).is_some())).collect()
}

/// One install at a time: the manager and an opened module view can ask for
/// the same module at once, and both would write the same temporary file.
static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn install(app: &AppHandle, id: &str) -> Result<(), String> {
    let (file, sha) = entry(id)?;
    let _one_at_a_time = INSTALLING.lock().await;
    if path(app, id).is_some() {
        return Ok(());
    }
    if sha.is_empty() {
        return Err("build deweloperski nie pobiera modułów, bierze je z binaries/ (npm --prefix core run sidecars)".into());
    }
    let version = app.package_info().version.to_string();
    let urls = vec![
        format!("https://posma.pro/modules/{version}/{file}"),
        format!("https://github.com/KosmaBB/Posma/releases/download/v{version}/{file}"),
    ];
    let bytes = tauri::async_runtime::spawn_blocking(move || download(&urls, sha)).await.map_err(|e| e.to_string())??;
    let dir = version_dir(app)?;
    write_module(&dir, file, &bytes)?;
    remove_other_versions(&dir);
    Ok(())
}

pub fn remove(app: &AppHandle, id: &str) -> Result<(), String> {
    let (file, _) = entry(id)?;
    match std::fs::remove_file(version_dir(app)?.join(file)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The first source that serves exactly the file this build was made with.
fn download(urls: &[String], sha: &str) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(30)).build();
    let mut errors = Vec::new();
    for url in urls {
        let fetched = agent.get(url).call().map_err(|e| e.to_string()).and_then(|res| {
            let mut bytes = Vec::new();
            res.into_reader().take(MAX_BYTES).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            Ok(bytes)
        });
        match fetched {
            Ok(bytes) if sha256(&bytes) == sha => return Ok(bytes),
            Ok(_) => errors.push(format!("{url}: plik różni się od tego, z którym zbudowano aplikację")),
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }
    Err(format!("nie udało się pobrać modułu ({})", errors.join("; ")))
}

/// Through a temporary name, so a half-written file is never taken for a module.
fn write_module(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), String> {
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

/// Folders an app update left behind. Best effort: on Windows a module still
/// running keeps its folder until the next install.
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
    use std::io::Write;
    use std::net::TcpListener;

    /// A one-request HTTP server answering with `body`.
    fn serve(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/module", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });
        url
    }

    #[test]
    fn a_file_with_another_hash_is_refused_and_the_next_source_tried() {
        let urls = [serve(b"tampered"), serve(b"module")];
        assert_eq!(download(&urls, &sha256(b"module")).unwrap(), b"module");
    }

    #[test]
    fn no_source_with_the_right_file_is_an_error() {
        let urls = [serve(b"tampered"), "http://127.0.0.1:1/module".to_string()];
        let error = download(&urls, &sha256(b"module")).unwrap_err();
        assert!(error.contains("różni się"), "{error}");
    }

    #[test]
    fn install_leaves_an_executable_and_clears_other_versions() {
        let root = std::env::temp_dir().join(format!("posma-install-test-{}", std::process::id()));
        let current = root.join("0.4.0");
        std::fs::create_dir_all(root.join("0.3.1")).unwrap();

        write_module(&current, "posma-x", b"module").unwrap();
        remove_other_versions(&current);

        assert_eq!(std::fs::read(current.join("posma-x")).unwrap(), b"module");
        assert!(!current.join("posma-x.part").exists());
        assert!(!root.join("0.3.1").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(current.join("posma-x")).unwrap().permissions().mode() & 0o777, 0o755);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
