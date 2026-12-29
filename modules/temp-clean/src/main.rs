//! temp-clean sidecar: scans well-known temp/cache locations and deletes
//! only what the frontend explicitly passes back after user confirmation.
//!
//! Protocol (one JSON line on stdin -> one JSON line on stdout):
//!   {"cmd":"scan"}
//!   {"cmd":"clean","paths":["/abs/path", ...]}
//!
//! Safety rules:
//!  - scan only whitelisted roots for the current OS
//!  - in shared temp dirs (/tmp, /var/tmp) only user-owned entries older than MIN_AGE
//!  - clean re-validates every path against the same whitelist before touching it

mod catalog;
mod drives;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use catalog::{Mode, Risk};

/// Entries in shared temp dirs younger than this are skipped — running
/// applications keep live state there.
const MIN_AGE: Duration = Duration::from_secs(48 * 60 * 60);
/// A log or temporary file smaller than this is not worth a row.
const MIN_LOG_SIZE: u64 = 64 * 1024;
/// The most such files one place lists, largest first.
const MAX_LOG_ENTRIES: usize = 300;
/// The most the search of one drive lists.
const MAX_DRIVE_ENTRIES: usize = 500;
/// Ignore cache subdirectories smaller than this to keep the list readable.
const MIN_CACHE_SIZE: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Request {
    Scan {
        #[serde(default)]
        mode: ScanMode,
        /// Drives to search deeply and to take the Recycle Bin from; every drive when absent.
        #[serde(default)]
        drives: Option<Vec<String>>,
    },
    Drives,
    Clean { paths: Vec<String> },
}

/// How far a scan reaches, each including the one before it.
#[derive(Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ScanMode {
    /// Only what nothing notices the loss of.
    Safe,
    /// Also what rebuilds itself at some cost: app and tool caches.
    Balanced,
    /// Everything, with a search of the chosen drives for old logs, copies and temp files.
    #[default]
    Full,
}

impl ScanMode {
    fn reaches(self, risk: Risk) -> bool {
        match risk {
            Risk::Safe => true,
            Risk::Cost => self != ScanMode::Safe,
            Risk::Advanced => self == ScanMode::Full,
        }
    }
}

#[derive(Default)]
struct ScanOptions {
    mode: ScanMode,
    drives: Option<Vec<String>>,
}

#[derive(Serialize)]
struct Entry {
    path: String,
    size_bytes: u64,
    files: u64,
}

#[derive(Serialize)]
struct Category {
    id: String,
    name: String,
    entries: Vec<Entry>,
    total_bytes: u64,
    /// Outside the user's reach: cleaned by the broker, not by this module.
    privileged: bool,
    /// What it costs to lose: nothing visible, a slower start, or a deliberate choice.
    risk: Risk,
}

#[derive(Serialize)]
struct ScanResult {
    categories: Vec<Category>,
    total_bytes: u64,
}

#[derive(Serialize)]
struct CleanResult {
    freed_bytes: u64,
    removed: u64,
    errors: Vec<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Response<T: Serialize> {
    Ok { ok: bool, data: T },
    Err { ok: bool, error: String },
}

fn ok<T: Serialize>(data: T) -> Response<T> {
    Response::Ok { ok: true, data }
}

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").or_else(|_| env::var("USERPROFILE")).unwrap_or_else(|_| "/root".into()))
}

#[cfg(unix)]
fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

#[cfg(unix)]
fn owned_by_me(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == current_uid()
}

#[cfg(not(unix))]
fn owned_by_me(_meta: &fs::Metadata) -> bool {
    true
}

fn is_old_enough(meta: &fs::Metadata) -> bool {
    let now = SystemTime::now();
    let newest = meta
        .modified()
        .ok()
        .into_iter()
        .chain(meta.accessed().ok())
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    now.duration_since(newest).map(|age| age >= MIN_AGE).unwrap_or(false)
}

/// Ensures every directory in `path`'s tree is writable by its owner, so a
/// subsequent `remove_dir_all` can unlink read-only cache trees (dotslash,
/// pip, some Xcode/Cargo artifacts mark directories `555` to guard against
/// accidental modification — that also blocks deleting their contents).
/// Best-effort: chmod failures are ignored here and surface as the real
/// removal error instead.
#[cfg(unix)]
fn make_tree_removable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_dir() {
            if let Ok(meta) = entry.metadata() {
                let mut perms = meta.permissions();
                let mode = perms.mode();
                if mode & 0o200 == 0 {
                    perms.set_mode(mode | 0o700);
                    let _ = fs::set_permissions(entry.path(), perms);
                }
            }
        }
    }
}

#[cfg(not(unix))]
fn make_tree_removable(_path: &Path) {}

/// Recursively measure size + file count without following symlinks.
fn measure(path: &Path) -> (u64, u64) {
    let mut size = 0u64;
    let mut files = 0u64;
    if path.is_symlink() {
        return (0, 1);
    }
    if path.is_file() {
        return (fs::metadata(path).map(|m| m.len()).unwrap_or(0), 1);
    }
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_file() {
            size += entry.metadata().map(|m| m.len()).unwrap_or(0);
            files += 1;
        }
    }
    (size, files)
}

/// The per-user temp folder `$TMPDIR` names where it is not /tmp: on macOS
/// that is a private folder under /var/folders, where most temp files go.
fn user_tmpdir() -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("TMPDIR")?).canonicalize().ok()?;
    let shared = [Path::new("/"), Path::new("/tmp"), Path::new("/var/tmp"), Path::new("/private/tmp")];
    (dir.is_dir() && dir != home() && !shared.contains(&dir.as_path())).then_some(dir)
}

/// Whitelisted roots a clean request is allowed to touch.
fn allowed_roots() -> Vec<PathBuf> {
    let h = home();
    let mut roots = vec![h.join(".cache"), h.join(".local/share/Trash"), h.join(".Trash")];
    if cfg!(target_os = "linux") {
        roots.push(PathBuf::from("/tmp"));
        roots.push(PathBuf::from("/var/tmp"));
    }
    if cfg!(target_os = "macos") {
        roots.push(h.join("Library/Caches"));
        roots.push(PathBuf::from("/private/tmp"));
        roots.push(PathBuf::from("/private/var/tmp"));
    }
    roots.extend(user_tmpdir());
    if cfg!(target_os = "windows") {
        if let Ok(tmp) = env::var("TEMP") {
            roots.push(PathBuf::from(tmp));
        }
        roots.extend(windows_caches());
        roots.extend(windows_app_caches());
        roots.extend(recycle_bins(None));
    }
    roots
}

/// Caches that rebuild themselves but hold something an application may
/// want back sooner: the old web cache and Explorer's thumbnails. Offered
/// under app caches, picked one by one.
fn windows_app_caches() -> Vec<PathBuf> {
    let Ok(local) = env::var("LOCALAPPDATA").map(PathBuf::from) else { return Vec::new() };
    [r"Microsoft\Windows\INetCache", r"Microsoft\Windows\Explorer"]
        .iter()
        .map(|dir| local.join(dir))
        .collect()
}

/// This account's Recycle Bin on every drive. Each drive keeps one folder per
/// account, and only the account's own can be read, so that is what remains.
fn recycle_bins(drives: Option<&[String]>) -> Vec<PathBuf> {
    ('A'..='Z')
        .filter(|drive| drives.is_none_or(|d| d.iter().any(|x| x.to_ascii_uppercase().starts_with(*drive))))
        .filter_map(|drive| fs::read_dir(format!(r"{drive}:\$Recycle.Bin")).ok())
        .flat_map(|read| read.flatten().map(|e| e.path()))
        .filter(|dir| fs::read_dir(dir).is_ok())
        .collect()
}

/// What Windows and the graphics drivers rebuild by themselves, from the
/// places Disk Cleanup offers too: crash dumps, error reports, shader caches.
fn windows_caches() -> Vec<PathBuf> {
    let Ok(local) = env::var("LOCALAPPDATA").map(PathBuf::from) else { return Vec::new() };
    [
        "CrashDumps",
        r"Microsoft\Windows\WER\ReportArchive",
        r"Microsoft\Windows\WER\ReportQueue",
        "D3DSCache",
        r"NVIDIA\DXCache",
        r"NVIDIA\GLCache",
        r"AMD\DxCache",
        r"AMD\DxcCache",
        r"AMD\GLCache",
        r"AMD\VkCache",
        r"Intel\ShaderCache",
    ]
    .iter()
    .map(|dir| local.join(dir))
    .collect()
}

/// /var/log is deliberately NOT a blanket-allowed root: it holds systemd's
/// binary journal and various subsystem subdirectories (installer, apt,
/// sssd, apache2...) that must never be recursively wiped by a generic
/// "clean" click. Only flat rotated log *files* sitting directly inside
/// /var/log are eligible for deletion — exactly the syslog/kern.log-style
/// bloat this category exists to surface; journal/ and other subdirs are
/// excluded entirely (the journal has its own safe trim tool, `journalctl
/// --vacuum-size`, which needs a completely different call than unlink).
fn is_allowed_var_log_file(path: &Path) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let Some(parent) = path.parent().and_then(|p| p.canonicalize().ok()) else {
        return false;
    };
    if parent != Path::new("/var/log") {
        return false;
    }
    path.is_file() && !path.is_symlink()
}

/// Shared temp dirs: list user-owned, old-enough top-level entries.
fn scan_shared_tmp(dir: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(dir) else { return out };
    for entry in read.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !owned_by_me(&meta) || !is_old_enough(&meta) {
            continue;
        }
        let (size, files) = measure(&path);
        if size == 0 && files == 0 {
            continue;
        }
        out.push(Entry { path: path.to_string_lossy().into_owned(), size_bytes: size, files });
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

/// User cache: every top-level subdirectory as its own entry so the user
/// can pick per-application.
fn scan_user_cache(dir: &Path, skip: &[&str]) -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(dir) else { return out };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        let (size, files) = measure(&path);
        if size < MIN_CACHE_SIZE {
            continue;
        }
        out.push(Entry { path: path.to_string_lossy().into_owned(), size_bytes: size, files });
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

/// Flat log files directly inside /var/log, ≥1MB — the same set
/// `is_allowed_var_log_file` accepts, so everything listed here is
/// something the clean path (via the privileged broker) can actually act on.
fn scan_var_log_files() -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir("/var/log") else { return out };
    for entry in read.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || path.is_symlink() || meta.len() < MIN_CACHE_SIZE {
            continue;
        }
        out.push(Entry { path: path.to_string_lossy().into_owned(), size_bytes: meta.len(), files: 1 });
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

/// Files directly inside `dir` that are big enough to matter and old enough
/// not to be in use.
fn scan_old_files(dir: &Path) -> Vec<Entry> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    read.flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let path = entry.path();
            (meta.is_file() && !path.is_symlink() && meta.len() >= MIN_CACHE_SIZE && is_old_enough(&meta))
                .then(|| Entry { path: path.to_string_lossy().into_owned(), size_bytes: meta.len(), files: 1 })
        })
        .collect()
}

/// Old logs, `.old` copies and temporary files anywhere below `dir`, the
/// largest first. Folders of database files are not entered.
fn scan_log_tree(dir: &Path, whole_drive: bool, debug: bool) -> Vec<Entry> {
    let mut out: Vec<Entry> = WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir()
                    && (catalog::is_data_dir(e.path()) || (whole_drive && catalog::is_skipped_on_drive(e.path()))))
        })
        .flatten()
        .filter(|e| e.file_type().is_file() && e.file_name().to_str().is_some_and(|n| catalog::junk_name(n) || (debug && catalog::debug_name(n))))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            (meta.len() >= MIN_LOG_SIZE && is_old_enough(&meta))
                .then(|| Entry { path: e.path().to_string_lossy().into_owned(), size_bytes: meta.len(), files: 1 })
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out.truncate(if whole_drive { MAX_DRIVE_ENTRIES } else { MAX_LOG_ENTRIES });
    out
}

/// The debug build folders of the projects below `root`. A project's own folder
/// is not entered once found, nor is anything hidden or a system place.
fn scan_build_dirs(root: &Path) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut walk = WalkDir::new(root).follow_links(false).into_iter();
    // An unreadable folder (lost+found) is skipped, it does not end the search.
    while let Some(next) = walk.next() {
        let Ok(e) = next else { continue };
        if !e.file_type().is_dir() || e.depth() == 0 {
            continue;
        }
        if catalog::is_debug_build_dir(e.path()) {
            found.push(e.into_path());
            walk.skip_current_dir();
        } else if catalog::is_data_dir(e.path()) || (catalog::is_skipped_on_drive(e.path()) && e.file_name() != "target") {
            walk.skip_current_dir();
        }
    }
    let mut out: Vec<Entry> = found.iter().flat_map(|dir| scan_whole(dir)).collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out.truncate(MAX_DRIVE_ENTRIES);
    out
}

/// A folder that is one entry, listed only when it holds enough to matter.
fn scan_whole(path: &Path) -> Vec<Entry> {
    scan_single(path).into_iter().filter(|e| e.size_bytes >= MIN_CACHE_SIZE).collect()
}

/// The catalog's groups, each as a category of the entries its places produce.
fn scan_catalog(opts: &ScanOptions) -> Vec<Category> {
    let spots = catalog::spots();
    let chosen_roots = opts.drives.as_deref().map(|d| drives::search_roots(Some(d)));
    catalog::GROUPS
        .iter()
        .filter(|group| opts.mode.reaches(group.risk))
        .map(|group| {
            let mut entries: Vec<Entry> = spots
                .iter()
                .filter(|s| s.group == group.id)
                .filter(|s| !matches!(s.mode, Mode::DriveTree | Mode::BuildDirs) || chosen_roots.as_ref().is_none_or(|roots| roots.contains(&s.path)))
                .flat_map(|s| match s.mode {
                    Mode::Whole => scan_whole(&s.path),
                    Mode::Children => scan_user_cache(&s.path, &[]),
                    Mode::OldFiles => scan_old_files(&s.path),
                    Mode::LogTree => scan_log_tree(&s.path, false, !catalog::is_privileged(s.group)),
                    Mode::DriveTree => scan_log_tree(&s.path, true, true),
                    Mode::BuildDirs => scan_build_dirs(&s.path),
                })
                .collect();
            entries.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
            entries.dedup_by(|a, b| a.path == b.path);
            let mut c = category(group.id, group.name, entries);
            c.risk = group.risk;
            c.privileged = group.privileged;
            c
        })
        .collect()
}

fn scan_single(path: &Path) -> Vec<Entry> {
    if !path.exists() {
        return Vec::new();
    }
    let (size, files) = measure(path);
    if size == 0 {
        return Vec::new();
    }
    vec![Entry { path: path.to_string_lossy().into_owned(), size_bytes: size, files }]
}

fn category(id: &str, name: &str, entries: Vec<Entry>) -> Category {
    let total_bytes = entries.iter().map(|e| e.size_bytes).sum();
    Category { id: id.into(), name: name.into(), entries, total_bytes, privileged: false, risk: Risk::Safe }
}

fn costly(category: Category) -> Category {
    Category { risk: Risk::Cost, ..category }
}

fn privileged(category: Category) -> Category {
    Category { privileged: true, ..category }
}

fn scan(opts: &ScanOptions) -> ScanResult {
    let h = home();
    let mut categories = Vec::new();

    if cfg!(target_os = "linux") {
        let mut tmp_entries = scan_shared_tmp(Path::new("/tmp"));
        tmp_entries.extend(scan_shared_tmp(Path::new("/var/tmp")));
        tmp_entries.extend(user_tmpdir().iter().flat_map(|dir| scan_shared_tmp(dir)));
        categories.push(category("tmp", "Pliki tymczasowe (starsze niż 48h)", tmp_entries));

        // A misbehaving daemon (or a snap sandboxing bug) can silently blow
        // up /var/log to gigabytes — invisible until now because nothing
        // scanned it. Only flat FILES directly inside /var/log are listed —
        // exactly the set `is_allowed_var_log_file` (and the broker's
        // mirror of it) will accept for deletion. Subdirectories like
        // journal/ or apt/ are deliberately excluded: they can never be
        // cleaned through this category (the journal has its own module),
        // so showing them would offer gigabytes that every clean attempt
        // then refuses.
        categories.push(privileged(category(
            "syslog",
            "Logi systemowe (wymaga uprawnień administratora)",
            scan_var_log_files(),
        )));
    }
    if cfg!(target_os = "macos") {
        let mut tmp_entries = scan_shared_tmp(Path::new("/private/tmp"));
        tmp_entries.extend(scan_shared_tmp(Path::new("/private/var/tmp")));
        tmp_entries.extend(user_tmpdir().iter().flat_map(|dir| scan_shared_tmp(dir)));
        categories.push(category("tmp", "Pliki tymczasowe (starsze niż 48h)", tmp_entries));
    }
    if cfg!(target_os = "windows") {
        if let Ok(tmp) = env::var("TEMP") {
            categories.push(category("tmp", "Pliki tymczasowe (starsze niż 48h)", scan_shared_tmp(Path::new(&tmp))));
        }
        // Listed only where this account may look inside; the broker finds
        // the Windows directory itself before deleting anything there.
        if let Ok(windows) = env::var("SystemRoot").map(PathBuf::from) {
            categories.push(privileged(category(
                "wintemp",
                "Systemowe pliki tymczasowe (starsze niż 48h, wymaga uprawnień administratora)",
                scan_shared_tmp(&windows.join("Temp")),
            )));
            categories.push(privileged(category(
                "winupdate",
                "Pobrane aktualizacje Windows Update (wymaga uprawnień administratora)",
                scan_user_cache(&windows.join("SoftwareDistribution").join("Download"), &[]),
            )));
        }
        let mut leftovers: Vec<Entry> = windows_caches().iter().flat_map(|dir| scan_user_cache(dir, &[])).collect();
        leftovers.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
        categories.push(category("wincache", "Zrzuty awarii, raporty błędów i cache shaderów", leftovers));
        // Every item: a $R file with the content and a $I note naming it.
        let binned: Vec<Entry> = recycle_bins(opts.drives.as_deref())
            .iter()
            .filter_map(|bin| fs::read_dir(bin).ok())
            .flat_map(|read| read.flatten())
            .filter(|e| !e.file_name().eq_ignore_ascii_case("desktop.ini"))
            .filter_map(|e| scan_single(&e.path()).pop())
            .collect();
        categories.push(category("recycle", "Kosz", binned));
    }

    categories.push(category(
        "thumbnails",
        "Miniatury",
        scan_single(&h.join(".cache/thumbnails")),
    ));
    // The trash folder itself is an allowed root, which clean never removes:
    // emptying it means its files and the notes describing them.
    let trash = h.join(".local/share/Trash");
    let mut trashed = scan_single(&trash.join("files"));
    if !trashed.is_empty() {
        trashed.extend(scan_single(&trash.join("info")));
    }
    if cfg!(target_os = "macos") {
        // Everything in ~/.Trash, however small: that is what emptying it means.
        trashed.extend(
            fs::read_dir(h.join(".Trash")).into_iter().flatten().flatten().filter_map(|e| scan_single(&e.path()).pop()),
        );
    }
    categories.push(category("trash", "Kosz", trashed));

    let cache_root = if cfg!(target_os = "macos") { h.join("Library/Caches") } else { h.join(".cache") };
    let mut skip: Vec<&str> = vec!["thumbnails"];
    skip.extend(catalog::BROWSER_CACHE_NAMES);
    let mut app_cache = scan_user_cache(&cache_root, &skip);
    if cfg!(target_os = "windows") {
        app_cache.extend(windows_app_caches().iter().flat_map(|dir| scan_user_cache(dir, &[])));
    }
    // The catalog goes first: a folder it names is offered there, not again as an app cache.
    categories.extend(scan_catalog(opts));
    app_cache.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    if opts.mode.reaches(Risk::Cost) {
        categories.push(costly(category("appcache", "Cache aplikacji (wybierz świadomie)", app_cache)));
    }

    // Whatever two groups both found, the first keeps and the second does not repeat.
    let mut seen = HashSet::new();
    for c in &mut categories {
        c.entries.retain(|e| seen.insert(e.path.clone()));
        c.total_bytes = c.entries.iter().map(|e| e.size_bytes).sum();
    }

    categories.retain(|c| !c.entries.is_empty());
    let total_bytes = categories.iter().map(|c| c.total_bytes).sum();
    ScanResult { categories, total_bytes }
}

fn clean(paths: Vec<String>) -> CleanResult {
    let roots = allowed_roots();
    let spots = catalog::spots();
    let mut freed = 0u64;
    let mut removed = 0u64;
    let mut errors = Vec::new();

    for raw in paths {
        let path = PathBuf::from(&raw);
        // Canonical parent check: the path itself may be a symlink that is
        // about to be deleted, so canonicalize its parent instead.
        let inside_allowed = is_allowed_var_log_file(&path)
            || catalog::allows(&spots, &path)
            || path
                .parent()
                .and_then(|p| p.canonicalize().ok())
                .map(|parent| {
                    let full = parent.join(path.file_name().unwrap_or_default());
                    roots.iter().any(|root| {
                        root.canonicalize()
                            // `full != r`: starts_with() is also true for the
                            // root itself, which would let a crafted request
                            // delete an entire whitelist root (all of /tmp,
                            // all of ~/.cache) rather than an entry inside it.
                            .map(|r| full.starts_with(&r) && full != r)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);

        if !inside_allowed {
            errors.push(format!("{raw}: poza dozwolonymi lokalizacjami — pominięto"));
            continue;
        }

        let (size, _files) = measure(&path);
        let result = if path.is_dir() && !path.is_symlink() {
            // Some caches (e.g. dotslash) mark extracted bundles read-only
            // to prevent tampering; that also blocks deleting them, so make
            // every directory in the tree owner-writable first.
            make_tree_removable(&path);
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        match result {
            Ok(()) => {
                freed += size;
                removed += 1;
            }
            Err(e) => errors.push(format!("{raw}: {e}")),
        }
    }

    CleanResult { freed_bytes: freed, removed, errors }
}

fn main() {
    let mut line = String::new();
    let output = match io::stdin().lock().read_line(&mut line) {
        Ok(0) => serde_json::to_string(&Response::<()>::Err {
            ok: false,
            error: "no command received on stdin".into(),
        }),
        Ok(_) => match serde_json::from_str::<Request>(line.trim()) {
            Ok(Request::Scan { mode, drives }) => serde_json::to_string(&ok(scan(&ScanOptions { mode, drives }))),
            Ok(Request::Drives) => serde_json::to_string(&ok(drives::list())),
            Ok(Request::Clean { paths }) => serde_json::to_string(&ok(clean(paths))),
            Err(e) => serde_json::to_string(&Response::<()>::Err {
                ok: false,
                error: format!("invalid request: {e}"),
            }),
        },
        Err(e) => serde_json::to_string(&Response::<()>::Err {
            ok: false,
            error: format!("failed to read stdin: {e}"),
        }),
    };
    println!("{}", output.expect("response must serialize"));
    io::stdout().flush().ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Both tests point HOME at a scratch folder, and the environment is shared.
    static HOME_LOCK: Mutex<()> = Mutex::new(());

    fn scratch_home(name: &str) -> PathBuf {
        let home = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target").join(name);
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        home
    }

    fn big_file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; 2 * 1024 * 1024]).unwrap();
    }

    /// An entry's path below `root`, with `/` on every system.
    fn relative(path: &str, root: &Path) -> String {
        Path::new(path).strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/")
    }

    #[cfg(target_os = "linux")]
    fn entries<'a>(scan: &'a ScanResult, id: &str) -> Vec<&'a str> {
        scan.categories.iter().filter(|c| c.id == id).flat_map(|c| c.entries.iter().map(|e| e.path.as_str())).collect()
    }

    /// The search of a whole drive takes old logs, copies and temp files from a
    /// person's own folders, and no other file, hidden folder, project
    /// dependency or database; clean takes exactly what the search can find.
    #[test]
    fn the_search_of_a_drive_leaves_hidden_and_project_folders_alone() {
        let root = scratch_home("test-drive-temp-clean");
        let aged = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        let files = [
            "Documents/export.tmp",
            "Documents/report.docx",
            "Projects/app/debug.log",
            "Projects/app/node_modules/pkg/x.log",
            ".config/app/settings.old",
            "Data/leveldb/000005.log",
            "Data/leveldb/CURRENT",
        ];
        for rel in files {
            big_file(&root.join(rel));
            fs::File::options()
                .write(true)
                .open(root.join(rel))
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(aged).set_accessed(aged))
                .unwrap();
        }
        let found: Vec<String> = scan_log_tree(&root, true, false)
            .into_iter()
            .map(|e| relative(&e.path, &root))
            .collect();
        let mut sorted = found.clone();
        sorted.sort();
        assert_eq!(sorted, ["Documents/export.tmp", "Projects/app/debug.log"]);

        let spots = vec![catalog::Spot { group: "drivejunk", path: root.clone(), mode: Mode::DriveTree }];
        let ask = |rel: &str| catalog::allows(&spots, &root.join(rel));
        assert!(ask("Documents/export.tmp") && ask("Projects/app/debug.log"));
        assert!(!ask("Documents/report.docx") && !ask(".config/app/settings.old"));
        assert!(!ask("Projects/app/node_modules/pkg/x.log") && !ask("Data/leveldb/000005.log"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// A crash dump is junk only for the user's own cleanup; a debug build
    /// folder only beside its project file, and cleaning takes exactly those.
    #[test]
    fn debug_dumps_and_build_folders_are_found_only_where_they_belong() {
        assert!(["a.dmp", "x.MDMP", "java.hprof", "core.4821", "t.trace"].iter().all(|n| catalog::debug_name(n)));
        assert!(!["core", "core.rs", "core.", "dump.txt"].iter().any(|n| catalog::debug_name(n)));

        let root = scratch_home("test-debug-temp-clean");
        for rel in ["rust/Cargo.toml", "rust/target/debug/app", "stray/target/debug/app", "dotnet/App.csproj", "dotnet/bin/Debug/app.dll", "dotnet/bin/Release/app.dll"] {
            big_file(&root.join(rel));
        }
        let found: Vec<String> = scan_build_dirs(&root).into_iter().map(|e| relative(&e.path, &root)).collect();
        let mut sorted = found.clone();
        sorted.sort();
        assert_eq!(sorted, ["dotnet/bin/Debug", "rust/target/debug"], "no project file, no debug folder; Release stays");

        let spots = vec![catalog::Spot { group: "debugbuild", path: root.clone(), mode: Mode::BuildDirs }];
        let ask = |rel: &str| catalog::allows(&spots, &root.join(rel));
        assert!(ask("rust/target/debug") && ask("dotnet/bin/Debug"));
        assert!(!ask("stray/target/debug") && !ask("dotnet/bin/Release") && !ask("rust/target"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// The catalog offers an app's cache, a package manager's downloads and
    /// build repositories under their own risk, never a browser's cache or an
    /// app's cookies, and each folder once. Clean takes exactly those entries.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_catalog_offers_caches_by_risk_and_cleans_only_them() {
        let _guard = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = scratch_home("test-home-temp-clean-catalog");
        let discord_cache = home.join(".config/discord/Cache");
        big_file(&discord_cache.join("blob"));
        big_file(&home.join(".config/discord/Cookies"));
        big_file(&home.join(".npm/_cacache/index"));
        big_file(&home.join(".cache/pip/http"));
        big_file(&home.join(".cache/google-chrome/Default/Cache/data"));
        big_file(&home.join(".m2/repository/lib.jar"));
        big_file(&home.join(".local/state/app/old.log"));
        big_file(&home.join(".local/state/app/session.tmp"));
        big_file(&home.join(".local/state/app/keep.db"));
        big_file(&home.join(".local/state/leveldb/000003.log"));
        big_file(&home.join(".local/state/leveldb/CURRENT"));
        big_file(&home.join(".local/state/other/LOG.old"));
        big_file(&home.join(".local/state/other/CURRENT"));
        let aged = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        for rel in [".local/state/app/old.log", ".local/state/app/keep.db", ".local/state/leveldb/000003.log", ".local/state/other/LOG.old"] {
            fs::File::options()
                .write(true)
                .open(home.join(rel))
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(aged).set_accessed(aged))
                .unwrap();
        }
        env::set_var("HOME", &home);

        let found = scan(&ScanOptions { mode: ScanMode::Full, drives: Some(Vec::new()) });
        let path = |rel: &str| home.join(rel).to_string_lossy().into_owned();
        assert_eq!(entries(&found, "electron"), [path(".config/discord/Cache")]);
        let mut dev = entries(&found, "devcache");
        dev.sort();
        assert_eq!(dev, [path(".cache/pip"), path(".npm/_cacache")]);
        assert_eq!(entries(&found, "buildcache"), [path(".m2/repository")]);
        let app = entries(&found, "appcache");
        assert!(app.iter().all(|p| !p.contains("google-chrome") && !p.ends_with("/pip")), "{app:?}");
        // Old logs and .old copies, never the database's own, the fresh one, or other kinds of file.
        assert_eq!(entries(&found, "logfiles"), [path(".local/state/app/old.log")]);
        // A narrower mode leaves out what costs more, and does not even look for it.
        let lighter = |mode| scan(&ScanOptions { mode, drives: Some(Vec::new()) });
        assert!(entries(&lighter(ScanMode::Safe), "electron").is_empty());
        assert!(!entries(&lighter(ScanMode::Balanced), "electron").is_empty());
        assert!(entries(&lighter(ScanMode::Balanced), "buildcache").is_empty());
        let risk = |id: &str| found.categories.iter().find(|c| c.id == id).map(|c| c.risk);
        assert!(risk("electron") == Some(Risk::Cost) && risk("buildcache") == Some(Risk::Advanced));

        // Only entries the catalog produces: not the cookies, not the app's folder, not the repository's folder.
        let refused = clean(vec![path(".config/discord/Cookies"), path(".config/discord"), path(".m2")]);
        assert_eq!(refused.removed, 0, "{:?}", refused.errors);
        assert_eq!(refused.errors.len(), 3);
        let wal = clean(vec![path(".local/state/leveldb/000003.log"), path(".local/state/app/keep.db")]);
        assert_eq!(wal.removed, 0, "a database's log and a non-log file are refused: {:?}", wal.errors);
        let taken = clean(vec![path(".local/state/app/old.log"), path(".config/discord/Cache"), path(".npm/_cacache"), path(".m2/repository")]);
        assert!(taken.errors.is_empty() && taken.removed == 4, "{:?}", taken.errors);
        assert!(home.join(".config/discord/Cookies").exists() && !discord_cache.exists());
        fs::remove_dir_all(&home).unwrap();
    }

    /// Emptying the trash takes its files and their notes, and never the
    /// trash folder itself, which clean refuses as a root.
    #[test]
    fn the_trash_empties_but_stays() {
        let _guard = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-home-temp-clean");
        let trash = home.join(".local/share/Trash");
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(trash.join("files")).unwrap();
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::write(trash.join("files/old.txt"), "x").unwrap();
        fs::write(trash.join("info/old.txt.trashinfo"), "[Trash Info]").unwrap();
        env::set_var("HOME", &home);
        let listed: Vec<String> =
            scan(&ScanOptions { mode: ScanMode::Safe, drives: Some(Vec::new()) }).categories.into_iter().filter(|c| c.id == "trash").flat_map(|c| c.entries).map(|e| e.path).collect();
        assert_eq!(listed.len(), 2, "{listed:?}");
        let emptied = clean(listed);
        assert!(emptied.errors.is_empty() && emptied.removed == 2, "{:?}", emptied.errors);
        assert!(trash.is_dir() && !trash.join("files").exists());
        assert_eq!(clean(vec![trash.to_string_lossy().into_owned()]).removed, 0, "the trash folder itself stays");
        fs::remove_dir_all(&home).unwrap();
    }
}
