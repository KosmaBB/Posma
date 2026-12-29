//! The browser extension's way into the vault (extension/ in the repo).
//!
//! A browser cannot talk to a running app, only start a "native messaging
//! host" and exchange length-prefixed JSON with it over stdin/stdout. That
//! host is POSMA's own binary: started by the browser (see
//! `started_by_browser`), it does nothing but relay each message, one line
//! each, to the running app over a local socket only this user can reach,
//! and the answers back. The app passes a short list of requests (`ALLOWED`)
//! to the vault sidecar, so the extension can ask for the logins of the page
//! it is on, fill one, fill a card or identity, save one and unlock with the PIN — never list,
//! export or change anything else. Off until the user turns it on, which
//! writes the host's manifest where each installed browser looks for it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt};

/// The host's name in every browser's registry of native hosts.
const HOST: &str = "pro.posma.vault";
/// Fixed by the `key` in extension/manifest.json (its private half stays out of the repo).
const CHROMIUM_ID: &str = "clafpbidehegkkhcgkfbiakkfipmcbhb";
const FIREFOX_ID: &str = "vault@posma.pro";
/// Its presence in the app's data folder means the user turned the integration on.
const ON_FILE: &str = "browser-on";
/// A request from the extension is a few hundred bytes.
const MAX_MESSAGE: usize = 64 * 1024;
/// What the extension may ask the vault. Nothing that lists, exports or changes the vault beyond one login.
const ALLOWED: &[&str] = &["status", "unlock", "lock", "site_logins", "site_fill", "site_save", "generate_password", "generate", "form_entries", "form_fill"];

// ------------------------------------------------------------ the host side

/// Chromium starts the host as `posma chrome-extension://<id>/`, Firefox as
/// `posma <manifest.json> vault@posma.pro`.
pub fn started_by_browser(args: &[String]) -> bool {
    args.get(1).is_some_and(|a| a.starts_with("chrome-extension://")) || args.get(2).is_some_and(|a| a == FIREFOX_ID)
}

/// The whole life of a host process: relay until the browser closes the port.
pub fn relay() -> i32 {
    match pump(io::stdin().lock(), io::stdout().lock(), connect) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn read_message(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "wiadomość z przeglądarki jest za duża"));
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn write_message(output: &mut impl Write, body: &[u8]) -> io::Result<()> {
    output.write_all(&(body.len() as u32).to_ne_bytes())?;
    output.write_all(body)?;
    output.flush()
}

/// Each browser message goes to the app as one line, its answer comes back.
/// The app not running is an answer too (`app_closed`), and the next message tries again.
fn pump<C: Read + Write>(mut input: impl Read, mut output: impl Write, mut connect: impl FnMut() -> io::Result<C>) -> io::Result<()> {
    let mut app: Option<BufReader<C>> = None;
    while let Some(body) = read_message(&mut input)? {
        let answer = match serde_json::from_slice::<Value>(&body) {
            Err(_) => json!({ "ok": false, "error": "bad_request" }).to_string(),
            Ok(request) => ask(&mut app, &mut connect, &request).unwrap_or_else(|_| {
                app = None;
                json!({ "ok": false, "error": "app_closed" }).to_string()
            }),
        };
        write_message(&mut output, answer.trim_end().as_bytes())?;
    }
    Ok(())
}

fn ask<C: Read + Write>(app: &mut Option<BufReader<C>>, connect: &mut impl FnMut() -> io::Result<C>, request: &Value) -> io::Result<String> {
    let conn = match app {
        Some(conn) => conn,
        None => app.insert(BufReader::new(connect()?)),
    };
    // Re-serialized, so the request is one line whatever the browser sent.
    conn.get_mut().write_all(format!("{request}\n").as_bytes())?;
    let mut answer = String::new();
    if conn.read_line(&mut answer)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(answer)
}

/// In a folder only this user can enter, so nobody else can listen there first.
#[cfg(unix)]
fn socket_path() -> io::Result<PathBuf> {
    let var = if cfg!(target_os = "macos") { "TMPDIR" } else { "XDG_RUNTIME_DIR" };
    let dir = std::env::var_os(var).ok_or_else(|| io::Error::other(format!("brak zmiennej {var}, więc nie ma prywatnego miejsca na gniazdo")))?;
    Ok(PathBuf::from(dir).join("posma-vault.sock"))
}

#[cfg(unix)]
fn connect() -> io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(socket_path()?)
}

#[cfg(windows)]
fn pipe_name() -> String {
    format!(r"\\.\pipe\posma-vault-{}", std::env::var("USERNAME").unwrap_or_default())
}

/// Any program could make a pipe of this name first: the host talks only to this same POSMA.
#[cfg(windows)]
fn connect() -> io::Result<std::fs::File> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let pipe = std::fs::OpenOptions::new().read(true).write(true).open(pipe_name())?;
    let mut pid = 0u32;
    // SAFETY: the handle belongs to `pipe`, which is open.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let same = |p: &Path| p.to_string_lossy().to_lowercase();
    if same(&windows::process_image(pid)?) != same(&std::env::current_exe()?) {
        return Err(io::Error::other("potok sejfu otworzył inny program niż POSMA"));
    }
    Ok(pipe)
}

// ------------------------------------------------------------- the app side

#[derive(Default)]
pub struct BrowserState {
    server: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    problem: Mutex<Option<String>>,
}

/// One connection from a host: a request per line, an answer per line.
async fn serve<F, Fut>(read: impl AsyncRead + Unpin, mut write: impl AsyncWrite + Unpin, handle: F) -> io::Result<()>
where
    F: Fn(Value) -> Fut,
    Fut: std::future::Future<Output = Value>,
{
    // Unbounded lines are fine: only this user reaches the socket, and the host caps what the browser sends.
    let mut lines = tokio::io::BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(request) if request["cmd"].as_str().is_some_and(|c| ALLOWED.contains(&c)) => handle(request).await,
            Ok(_) => json!({ "ok": false, "error": "not_allowed" }),
            Err(_) => json!({ "ok": false, "error": "bad_request" }),
        };
        write.write_all(format!("{answer}\n").as_bytes()).await?;
    }
    Ok(())
}

/// Through the same vault session and idle lock as the app's own windows.
async fn ask_vault(app: AppHandle, request: Value) -> Value {
    if crate::install::path(&app, "vault").is_none() {
        return json!({ "ok": false, "error": "no_vault" });
    }
    let answer = match crate::vault::vault_start(app.clone(), app.state()).await {
        Ok(()) => crate::vault::request(&app, &app.state::<crate::vault::VaultState>(), request, "extension").await,
        Err(e) => Err(e),
    };
    answer.unwrap_or_else(|e| json!({ "ok": false, "error": e }))
}

#[cfg(unix)]
async fn listen(app: AppHandle) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::{UnixListener, UnixStream};
    let path = socket_path()?;
    // A socket that answers is another POSMA's; one that does not was left by a crash.
    if UnixStream::connect(&path).await.is_ok() {
        return Err(io::Error::other("gniazdo sejfu ma już inna kopia POSMA"));
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    loop {
        let (stream, _) = listener.accept().await?;
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (read, write) = stream.into_split();
            let _ = serve(read, write, |request| ask_vault(app.clone(), request)).await;
        });
    }
}

#[cfg(windows)]
async fn listen(app: AppHandle) -> io::Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = pipe_name();
    // Fails if another program made the pipe first, rather than sharing it.
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name)?;
    loop {
        server.connect().await?;
        let connected = std::mem::replace(&mut server, ServerOptions::new().create(&name)?);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (read, write) = tokio::io::split(connected);
            let _ = serve(read, write, |request| ask_vault(app.clone(), request)).await;
        });
    }
}

fn start_server(app: &AppHandle) {
    let state = app.state::<BrowserState>();
    let mut server = state.server.lock().unwrap_or_else(|e| e.into_inner());
    if server.as_ref().is_some_and(|task| !task.inner().is_finished()) {
        return;
    }
    *state.problem.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let handle = app.clone();
    *server = Some(tauri::async_runtime::spawn(async move {
        if let Err(e) = listen(handle.clone()).await {
            *handle.state::<BrowserState>().problem.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        }
    }));
}

fn stop_server(app: &AppHandle) {
    if let Some(task) = app.state::<BrowserState>().server.lock().unwrap_or_else(|e| e.into_inner()).take() {
        task.abort();
    }
    #[cfg(unix)]
    if let Ok(path) = socket_path() {
        let _ = std::fs::remove_file(path);
    }
}

fn wanted(app: &AppHandle) -> bool {
    app.path().app_data_dir().is_ok_and(|dir| dir.join(ON_FILE).exists())
}

/// At start, when the user turned it on: the manifests again (the binary may
/// have moved, an AppImage does every update) and the socket.
pub fn start(app: &AppHandle) {
    if wanted(app) {
        let _ = register(app, true);
        start_server(app);
    }
}

// ------------------------------------------------------ host registration

struct Browser {
    name: &'static str,
    /// Where the browser keeps its data, relative to the home folder (unix); its presence means it is installed.
    #[cfg_attr(windows, allow(dead_code))]
    data: &'static str,
    /// Where it looks for native hosts: a folder (unix) or a registry key under HKCU (Windows).
    hosts: &'static str,
    firefox: bool,
}

const fn browser(name: &'static str, data: &'static str, hosts: &'static str, firefox: bool) -> Browser {
    Browser { name, data, hosts, firefox }
}

#[cfg(target_os = "linux")]
const BROWSERS: &[Browser] = &[
    browser("Google Chrome", ".config/google-chrome", ".config/google-chrome/NativeMessagingHosts", false),
    browser("Chromium", ".config/chromium", ".config/chromium/NativeMessagingHosts", false),
    browser("Brave", ".config/BraveSoftware/Brave-Browser", ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts", false),
    browser("Brave Origin", ".config/BraveSoftware/Brave-Origin", ".config/BraveSoftware/Brave-Origin/NativeMessagingHosts", false),
    browser("Microsoft Edge", ".config/microsoft-edge", ".config/microsoft-edge/NativeMessagingHosts", false),
    browser("Vivaldi", ".config/vivaldi", ".config/vivaldi/NativeMessagingHosts", false),
    browser("Firefox", ".mozilla", ".mozilla/native-messaging-hosts", true),
];

#[cfg(target_os = "macos")]
const BROWSERS: &[Browser] = &[
    browser("Google Chrome", "Library/Application Support/Google/Chrome", "Library/Application Support/Google/Chrome/NativeMessagingHosts", false),
    browser("Chromium", "Library/Application Support/Chromium", "Library/Application Support/Chromium/NativeMessagingHosts", false),
    browser("Brave", "Library/Application Support/BraveSoftware/Brave-Browser", "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts", false),
    browser("Microsoft Edge", "Library/Application Support/Microsoft Edge", "Library/Application Support/Microsoft Edge/NativeMessagingHosts", false),
    browser("Vivaldi", "Library/Application Support/Vivaldi", "Library/Application Support/Vivaldi/NativeMessagingHosts", false),
    browser("Firefox", "Library/Application Support/Firefox", "Library/Application Support/Mozilla/NativeMessagingHosts", true),
];

#[cfg(windows)]
const BROWSERS: &[Browser] = &[
    browser("Google Chrome", "", r"Software\Google\Chrome\NativeMessagingHosts\pro.posma.vault", false),
    browser("Chromium", "", r"Software\Chromium\NativeMessagingHosts\pro.posma.vault", false),
    browser("Brave", "", r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\pro.posma.vault", false),
    browser("Microsoft Edge", "", r"Software\Microsoft\Edge\NativeMessagingHosts\pro.posma.vault", false),
    browser("Vivaldi", "", r"Software\Vivaldi\NativeMessagingHosts\pro.posma.vault", false),
    browser("Firefox", "", r"Software\Mozilla\NativeMessagingHosts\pro.posma.vault", true),
];

/// The binary the browser starts. An AppImage's own path changes every run; the file it was started from does not.
fn host_binary() -> io::Result<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).map_or_else(std::env::current_exe, Ok)
}

fn manifest(binary: &Path, firefox: bool) -> Value {
    let mut manifest = json!({ "name": HOST, "description": "POSMA — sejf haseł", "path": binary, "type": "stdio" });
    if firefox {
        manifest["allowed_extensions"] = json!([FIREFOX_ID]);
    } else {
        manifest["allowed_origins"] = json!([format!("chrome-extension://{CHROMIUM_ID}/")]);
    }
    manifest
}

/// A path of the table: on Linux, Chromium-family browsers follow $XDG_CONFIG_HOME (~/.config unless set).
#[cfg(unix)]
fn place(app: &AppHandle, path: &str) -> Result<PathBuf, String> {
    let resolved = match path.strip_prefix(".config/") {
        Some(rest) if cfg!(target_os = "linux") => app.path().config_dir().map(|dir| dir.join(rest)),
        _ => app.path().home_dir().map(|home| home.join(path)),
    };
    resolved.map_err(|e| e.to_string())
}

/// Whether the host is registered in `browser`, pointing at this binary; None when the browser is not installed.
#[cfg(unix)]
fn registered(app: &AppHandle, browser: &Browser, binary: &Path) -> Option<bool> {
    if !place(app, browser.data).ok()?.is_dir() {
        return None;
    }
    let written = std::fs::read(place(app, browser.hosts).ok()?.join(format!("{HOST}.json"))).ok();
    Some(written.and_then(|text| serde_json::from_slice::<Value>(&text).ok()).is_some_and(|m| m["path"] == json!(binary)))
}

#[cfg(unix)]
fn register(app: &AppHandle, on: bool) -> Result<(), String> {
    let binary = host_binary().map_err(|e| e.to_string())?;
    for browser in BROWSERS {
        let hosts = place(app, browser.hosts)?;
        let file = hosts.join(format!("{HOST}.json"));
        if !on {
            let _ = std::fs::remove_file(&file);
        } else if place(app, browser.data)?.is_dir() {
            let text = serde_json::to_vec_pretty(&manifest(&binary, browser.firefox)).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&hosts).and_then(|_| std::fs::write(&file, text)).map_err(|e| format!("{}: {e}", browser.name))?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn registered(app: &AppHandle, browser: &Browser, _binary: &Path) -> Option<bool> {
    let expected = manifest_file(app, browser.firefox).ok()?;
    Some(windows::reg_get(browser.hosts).is_some_and(|path| Path::new(&path) == expected))
}

#[cfg(windows)]
fn manifest_file(app: &AppHandle, firefox: bool) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?.join("native-messaging");
    Ok(dir.join(if firefox { "firefox.json" } else { "chromium.json" }))
}

#[cfg(windows)]
fn register(app: &AppHandle, on: bool) -> Result<(), String> {
    let binary = host_binary().map_err(|e| e.to_string())?;
    for firefox in [false, true] {
        let file = manifest_file(app, firefox)?;
        if on {
            let text = serde_json::to_vec_pretty(&manifest(&binary, firefox)).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(file.parent().expect("has a folder")).and_then(|_| std::fs::write(&file, text)).map_err(|e| e.to_string())?;
        } else {
            let _ = std::fs::remove_file(&file);
        }
    }
    for browser in BROWSERS {
        if on {
            windows::reg_set(browser.hosts, &manifest_file(app, browser.firefox)?.to_string_lossy()).map_err(|e| format!("{}: {e}", browser.name))?;
        } else {
            windows::reg_delete(browser.hosts);
        }
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Registry::{RegDeleteKeyW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn process_image(pid: u32) -> io::Result<PathBuf> {
        // SAFETY: a plain query; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` u16s and the call writes at most that many.
        let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(process) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    /// The key's default value; RegSetKeyValueW makes the key when it is missing.
    pub fn reg_set(key: &str, value: &str) -> io::Result<()> {
        let (key, value) = (wide(key), wide(value));
        // SAFETY: both strings are NUL-terminated and outlive the call; the size is in bytes.
        let err = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), std::ptr::null(), REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32) };
        if err == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(err as i32))
        }
    }

    pub fn reg_get(key: &str) -> Option<String> {
        let key = wide(key);
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: `buf` is `size` bytes long and the call writes at most that many.
        let err = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
        (err == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    }

    pub fn reg_delete(key: &str) {
        let key = wide(key);
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
}

// ----------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct BrowserInfo {
    name: &'static str,
    connected: bool,
}

#[derive(Serialize)]
pub struct BrowserStatus {
    enabled: bool,
    listening: bool,
    problem: Option<String>,
    /// Installed browsers (all known ones on Windows) and whether the host is registered in each.
    browsers: Vec<BrowserInfo>,
    /// The extension's folder, to load it unpacked until it is in the stores.
    extension_dir: Option<String>,
}

fn extension_dir(app: &AppHandle) -> Option<PathBuf> {
    let bundled = app.path().resource_dir().ok().map(|dir| dir.join("extension"));
    #[cfg(debug_assertions)]
    let bundled = bundled.filter(|dir| dir.is_dir()).or_else(|| Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension")));
    bundled.filter(|dir| dir.is_dir()).map(|dir| dir.canonicalize().unwrap_or(dir))
}

#[tauri::command]
pub fn browser_status(app: AppHandle) -> BrowserStatus {
    let state = app.state::<BrowserState>();
    let listening = state.server.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|task| !task.inner().is_finished());
    let problem = state.problem.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let binary = host_binary().unwrap_or_default();
    BrowserStatus {
        enabled: wanted(&app),
        listening,
        problem,
        browsers: BROWSERS.iter().filter_map(|b| registered(&app, b, &binary).map(|connected| BrowserInfo { name: b.name, connected })).collect(),
        extension_dir: extension_dir(&app).map(|dir| dir.to_string_lossy().into_owned()),
    }
}

#[tauri::command]
pub fn browser_set(app: AppHandle, enabled: bool) -> Result<BrowserStatus, String> {
    let marker = app.path().app_data_dir().map_err(|e| e.to_string())?.join(ON_FILE);
    if enabled {
        register(&app, true)?;
        std::fs::create_dir_all(marker.parent().expect("has a folder")).and_then(|_| std::fs::write(&marker, b"")).map_err(|e| e.to_string())?;
        start_server(&app);
    } else {
        let _ = std::fs::remove_file(&marker);
        stop_server(&app);
        register(&app, false)?;
    }
    Ok(browser_status(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(values: &[Value]) -> Vec<u8> {
        let mut out = Vec::new();
        for v in values {
            write_message(&mut out, v.to_string().as_bytes()).unwrap();
        }
        out
    }

    fn answers(mut bytes: &[u8]) -> Vec<Value> {
        std::iter::from_fn(|| read_message(&mut bytes).unwrap()).map(|b| serde_json::from_slice(&b).unwrap()).collect()
    }

    #[test]
    fn the_browser_starts_the_host_and_nothing_else_does() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(started_by_browser(&args(&["posma", "chrome-extension://clafpbidehegkkhcgkfbiakkfipmcbhb/"])));
        assert!(started_by_browser(&args(&["posma", "chrome-extension://x/", "--parent-window=0"])));
        assert!(started_by_browser(&args(&["posma", "/home/ja/.mozilla/native-messaging-hosts/pro.posma.vault.json", "vault@posma.pro"])));
        assert!(!started_by_browser(&args(&["posma"])) && !started_by_browser(&args(&["posma", "--quick"])));
    }

    #[cfg(unix)]
    #[test]
    fn messages_go_to_the_app_one_line_each_and_back() {
        use std::os::unix::net::UnixStream;
        let (ours, theirs) = UnixStream::pair().unwrap();
        let app = std::thread::spawn(move || {
            let mut reader = BufReader::new(theirs.try_clone().unwrap());
            let mut writer = theirs;
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let request: Value = serde_json::from_str(&line).unwrap();
                writeln!(writer, "{}", json!({ "ok": true, "data": request["cmd"] })).unwrap();
                line.clear();
            }
        });
        let input = framed(&[json!({ "cmd": "status" }), json!({ "cmd": "site_logins", "url": "https://a.pl/\n" })]);
        let mut output = Vec::new();
        let mut ours = Some(ours);
        pump(&input[..], &mut output, || ours.take().ok_or(io::ErrorKind::NotConnected.into())).unwrap();
        assert_eq!(answers(&output), [json!({ "ok": true, "data": "status" }), json!({ "ok": true, "data": "site_logins" })]);
        app.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_app_and_a_broken_message_are_answers_not_crashes() {
        let mut input = framed(&[json!({ "cmd": "status" })]);
        input.extend_from_slice(&3u32.to_ne_bytes());
        input.extend_from_slice(b"{{{");
        let mut output = Vec::new();
        pump(&input[..], &mut output, || Err::<std::os::unix::net::UnixStream, _>(io::ErrorKind::NotFound.into())).unwrap();
        assert_eq!(answers(&output), [json!({ "ok": false, "error": "app_closed" }), json!({ "ok": false, "error": "bad_request" })]);

        let huge = ((MAX_MESSAGE + 1) as u32).to_ne_bytes();
        assert!(pump(&huge[..], Vec::new(), || Err::<std::os::unix::net::UnixStream, _>(io::ErrorKind::NotFound.into())).is_err(), "an oversized message ends the host");
    }

    #[tokio::test]
    async fn the_app_answers_only_what_the_extension_may_ask() {
        let (client, server) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(server);
        let task = tokio::spawn(serve(read, write, |request: Value| async move { json!({ "ok": true, "data": request["cmd"] }) }));
        let (client_read, mut client_write) = tokio::io::split(client);
        for line in [r#"{"cmd":"site_fill","id":1,"url":"https://a.pl"}"#, r#"{"cmd":"export_plain","pin":"123456"}"#, r#"{"cmd":"list_structure"}"#, "nie json"] {
            client_write.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        }
        // Dropping a split half does not close the stream; shutting it down does.
        client_write.shutdown().await.unwrap();
        let mut lines = tokio::io::BufReader::new(client_read).lines();
        let mut got = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            got.push(serde_json::from_str::<Value>(&line).unwrap());
        }
        assert_eq!(got[0], json!({ "ok": true, "data": "site_fill" }));
        assert_eq!(got[1..], [json!({ "ok": false, "error": "not_allowed" }), json!({ "ok": false, "error": "not_allowed" }), json!({ "ok": false, "error": "bad_request" })]);
        task.await.unwrap().unwrap();
    }

    /// The pipe, the host's check on who made it, and the registry, for
    /// real: CI's Windows runner is the only Windows this code meets.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "takes this user's real pipe name and writes to HKCU; CI runs it"]
    async fn on_windows_the_host_reaches_this_posma_through_its_pipe() {
        use tokio::net::windows::named_pipe::ServerOptions;
        let server = ServerOptions::new().first_pipe_instance(true).create(pipe_name()).unwrap();
        let app = tokio::spawn(async move {
            server.connect().await?;
            let (read, write) = tokio::io::split(server);
            serve(read, write, |request: Value| async move { json!({ "ok": true, "data": request["cmd"] }) }).await
        });
        // One process on both ends, so the check that POSMA made the pipe has to pass.
        let host = tokio::task::spawn_blocking(|| {
            let input = framed(&[json!({ "cmd": "status" })]);
            let mut output = Vec::new();
            pump(&input[..], &mut output, connect).map(|()| output)
        });
        assert_eq!(answers(&host.await.unwrap().unwrap()), [json!({ "ok": true, "data": "status" })]);
        app.abort();

        let key = r"Software\POSMA-TEST-delete-me";
        windows::reg_set(key, r"C:\posma\chromium.json").unwrap();
        assert_eq!(windows::reg_get(key).as_deref(), Some(r"C:\posma\chromium.json"));
        windows::reg_delete(key);
        assert_eq!(windows::reg_get(key), None);
    }

    #[test]
    fn each_browser_family_lets_in_only_our_extension() {
        let chromium = manifest(Path::new("/usr/bin/posma"), false);
        assert_eq!(chromium["allowed_origins"], json!(["chrome-extension://clafpbidehegkkhcgkfbiakkfipmcbhb/"]));
        assert!(chromium.get("allowed_extensions").is_none() && chromium["path"] == "/usr/bin/posma" && chromium["name"] == HOST);
        let firefox = manifest(Path::new("/usr/bin/posma"), true);
        assert_eq!(firefox["allowed_extensions"], json!(["vault@posma.pro"]));
        assert!(firefox.get("allowed_origins").is_none());
    }
}
