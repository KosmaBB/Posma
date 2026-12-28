//! Known places where applications and the system leave things that come back
//! by themselves. Each place belongs to a group, and each group has a risk:
//!
//!  - `Safe`: nothing visible happens when it goes (logs, dumps, old temp files);
//!  - `Cost`: it rebuilds, but something is slower or re-downloaded first
//!    (an app's cache, a package manager's downloads, shader caches);
//!  - `Advanced`: large and deliberate (device backups, build repositories),
//!    taken only by a conscious choice.
//!
//! Browsers are not here: `browser-hygiene` owns their caches, so the same
//! folder is never offered in two places.
//!
//! The windows and linux brokers keep their own copy of the privileged
//! places (`clean_system_paths`): change them together.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Safe,
    Cost,
    Advanced,
}

pub struct Group {
    pub id: &'static str,
    pub name: &'static str,
    pub risk: Risk,
    /// Outside the user's reach: cleaned by the broker, not by this module.
    pub privileged: bool,
}

const fn group(id: &'static str, name: &'static str, risk: Risk, privileged: bool) -> Group {
    Group { id, name, risk, privileged }
}

/// In display order inside a risk tier.
pub const GROUPS: &[Group] = &[
    group("applogs", "Logi aplikacji", Risk::Safe, false),
    group("logfiles", "Pliki .log, .old i .tmp (starsze niż 48h)", Risk::Safe, false),
    group("crashreports", "Zrzuty pamięci i raporty błędów aplikacji", Risk::Safe, false),
    group("syslogfiles", "Pliki .log, .old i .tmp w katalogach systemu (wymaga uprawnień administratora)", Risk::Safe, true),
    group("coredump", "Zrzuty pamięci procesów (wymaga uprawnień administratora)", Risk::Safe, true),
    group("werreports", "Raporty błędów i zrzuty pamięci Windows (wymaga uprawnień administratora)", Risk::Safe, true),
    group("cbslogs", "Logi systemu Windows (wymaga uprawnień administratora)", Risk::Safe, true),
    group("delivery", "Cache optymalizacji dostarczania Windows (wymaga uprawnień administratora)", Risk::Safe, true),
    group("electron", "Cache aplikacji desktopowych", Risk::Cost, false),
    group("devcache", "Cache narzędzi programistycznych", Risk::Cost, false),
    group("gamecache", "Cache launcherów gier", Risk::Cost, false),
    group("flatpak", "Cache aplikacji Flatpak i Snap", Risk::Cost, false),
    group("storecache", "Cache Sklepu Windows i pakietu Office", Risk::Cost, false),
    group("prefetch", "Prefetch (wymaga uprawnień administratora)", Risk::Cost, true),
    group("syscache", "Cache systemowe macOS (wymaga uprawnień administratora)", Risk::Cost, true),
    group("iosbackups", "Kopie zapasowe urządzeń iOS", Risk::Advanced, false),
    group("drivejunk", "Stare pliki .log, .old i .tmp na wybranych dyskach", Risk::Advanced, false),
    group("debugbuild", "Katalogi debug w projektach (target/debug, bin/Debug, obj/Debug)", Risk::Advanced, false),
    group("buildcache", "Pobrane biblioteki i narzędzia (Maven, Gradle, rustup)", Risk::Advanced, false),
];

pub fn is_privileged(group: &str) -> bool {
    GROUPS.iter().any(|g| g.id == group && g.privileged)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The folder itself is one entry.
    Whole,
    /// Each item inside it is an entry.
    Children,
    /// Each file directly inside it, if it is old enough.
    OldFiles,
    /// Every old log, backup-copy or temporary file anywhere below it.
    LogTree,
    /// Every `target/debug` of a Rust project and `bin/Debug`, `obj/Debug` of a
    /// .NET one below a drive's own folders; each is one entry.
    BuildDirs,
    /// The same on a whole drive: a person's own folders, so it also leaves out
    /// every hidden folder and the places programs and developers keep.
    DriveTree,
}

pub struct Spot {
    pub group: &'static str,
    pub path: PathBuf,
    pub mode: Mode,
}

fn spot(group: &'static str, path: PathBuf, mode: Mode) -> Spot {
    Spot { group, path, mode }
}

/// A file a program writes and forgets: a log (also a rotated one,
/// `auth.log.1`), a `.old` copy, a `.tmp` or `.temp` file. The records of who
/// logged in are never among them, whatever they are called.
pub fn junk_name(name: &str) -> bool {
    const LOGINS: [&str; 6] = ["wtmp", "btmp", "utmp", "lastlog", "faillog", "tallylog"];
    let lower = name.to_ascii_lowercase();
    if LOGINS.iter().any(|r| lower.strip_prefix(r).is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-']))) {
        return false;
    }
    lower.ends_with(".log") || lower.contains(".log.") || [".old", ".tmp", ".temp"].iter().any(|ext| lower.ends_with(ext))
}

/// What a crashed or profiled program leaves: a memory dump, a Java heap dump,
/// a Cygwin stack dump, a trace, a Linux `core.<pid>`. Only where the user's own
/// cleanup looks: the privileged brokers keep their own, shorter rule.
pub fn debug_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".dmp", ".mdmp", ".hprof", ".stackdump", ".trace"].iter().any(|ext| lower.ends_with(ext))
        || lower.strip_prefix("core.").is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// A folder that is a project's debug build output: `target/debug` beside a
/// `Cargo.toml`, `bin/Debug` or `obj/Debug` beside a .NET project file.
pub fn is_debug_build_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let parent = path.parent();
    let parent_name = parent.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
    let Some(project) = parent.and_then(Path::parent) else { return false };
    if name == "debug" && parent_name == "target" {
        return project.join("Cargo.toml").is_file();
    }
    name == "Debug"
        && ["bin", "obj"].contains(&parent_name)
        && fs::read_dir(project).is_ok_and(|read| {
            read.flatten().any(|e| matches!(e.path().extension().and_then(|x| x.to_str()), Some("csproj" | "fsproj" | "vbproj")))
        })
}

/// A folder that holds a database's own files (LevelDB, which browsers and
/// Electron apps use, keeps its write-ahead log as `*.log` and `LOG.old`),
/// or the system journal. Deleting those files destroys data, so the tree
/// search never enters them.
pub fn is_data_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
    ["journal", "leveldb", "indexeddb", "local storage", "session storage", "databases", "sync data", "blob_storage"]
        .contains(&name.as_str())
        || path.join("CURRENT").is_file()
}

/// Folders the search of a whole drive does not enter, besides the ones that
/// hold a database: hidden ones (the apps' own data), the places a system or
/// a developer keeps files that look like junk and are not.
pub fn is_skipped_on_drive(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    name.starts_with('.')
        || [
            "node_modules", "AppData", "Library", "Windows", "Program Files", "Program Files (x86)", "ProgramData",
            "$Recycle.Bin", "System Volume Information", "Recovery", "lost+found", "steamapps", "target",
        ]
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").or_else(|_| env::var("USERPROFILE")).unwrap_or_else(|_| "/root".into()))
}

fn var(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// What an Electron app keeps under its profile folder and rebuilds on start.
/// Cookies, local storage and settings sit elsewhere in it and stay.
const ELECTRON_CACHES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "GrShaderCache",
    "ShaderCache",
    "CachedData",
    "CachedExtensionVSIXs",
    "CachedProfilesData",
    "Service Worker/CacheStorage",
    "Service Worker/ScriptCache",
];

/// Profile folder names; the same app uses one name on every system.
const ELECTRON_APPS: &[&str] = &[
    "discord",
    "Discord",
    "Slack",
    "Microsoft Teams",
    "teams-for-linux",
    "Code",
    "Code - OSS",
    "VSCodium",
    "Cursor",
    "Claude",
    "obsidian",
    "Notion",
    "Signal",
    "Element",
    "Postman",
    "GitHub Desktop",
    "Skype",
    "skypeforlinux",
    "Figma",
    "1Password",
];

fn electron_spots(config: &Path) -> Vec<Spot> {
    let mut out = Vec::new();
    for app in ELECTRON_APPS {
        let dir = config.join(app);
        if !dir.is_dir() {
            continue;
        }
        for sub in ELECTRON_CACHES {
            out.push(spot("electron", dir.join(sub), Mode::Whole));
        }
        out.push(spot("applogs", dir.join("logs"), Mode::Whole));
        for sub in ["Crashpad", "Crash Reports"] {
            out.push(spot("crashreports", dir.join(sub), Mode::Whole));
        }
    }
    out
}

/// One cache folder per installed sandboxed app: `<root>/<app>/<sub>`.
fn per_app_spots(group: &'static str, root: &Path, sub: &str) -> Vec<Spot> {
    let Ok(read) = fs::read_dir(root) else { return Vec::new() };
    read.flatten().filter(|e| e.path().is_dir()).map(|e| spot(group, e.path().join(sub), Mode::Whole)).collect()
}

fn dev_spots(h: &Path) -> Vec<Spot> {
    let mut out: Vec<Spot> = [
        ".npm/_cacache",
        ".cargo/registry/cache",
        ".cargo/registry/src",
        ".cargo/git/checkouts",
        ".gradle/caches",
        "go/pkg/mod/cache",
        ".nuget/packages",
    ]
    .iter()
    .map(|rel| spot("devcache", h.join(rel), Mode::Whole))
    .collect();
    let extra: &[&str] = if cfg!(target_os = "macos") {
        &["Library/pnpm/store", "Library/Caches/pip", "Library/Caches/Yarn", "Library/Caches/go-build", "Library/Caches/Composer"]
    } else if cfg!(target_os = "windows") {
        &[]
    } else {
        &[".local/share/pnpm/store", ".cache/pip", ".cache/yarn", ".cache/go-build", ".cache/composer"]
    };
    out.extend(extra.iter().map(|rel| spot("devcache", h.join(rel), Mode::Whole)));
    out.extend(
        [".m2/repository", ".gradle/wrapper/dists", ".rustup/downloads", ".rustup/tmp"]
            .iter()
            .map(|rel| spot("buildcache", h.join(rel), Mode::Whole)),
    );
    out
}

fn windows_spots() -> Vec<Spot> {
    let mut out = Vec::new();
    if let Some(local) = var("LOCALAPPDATA") {
        for rel in ["npm-cache", r"pip\Cache", r"Yarn\Cache", r"pnpm\store", "go-build", r"NuGet\v3-cache", "Composer"] {
            out.push(spot("devcache", local.join(rel), Mode::Whole));
        }
        out.push(spot("electron", local.join(r"Spotify\Data"), Mode::Whole));
        for rel in [r"CrashDumps", r"Microsoft\Windows\WER\ReportArchive", r"Microsoft\Windows\WER\ReportQueue"] {
            out.push(spot("crashreports", local.join(rel), Mode::Children));
        }
        for rel in ["webcache", "webcache_4147", "webcache_4430"] {
            out.push(spot("gamecache", local.join(r"EpicGamesLauncher\Saved").join(rel), Mode::Whole));
        }
        out.push(spot("gamecache", local.join(r"Steam\htmlcache"), Mode::Whole));
        out.push(spot("storecache", local.join(r"Packages\Microsoft.WindowsStore_8wekyb3d8bbwe\LocalCache"), Mode::Children));
        out.push(spot("storecache", local.join(r"Microsoft\Office\16.0\OfficeFileCache"), Mode::Whole));
    }
    if let Some(steam) = var("ProgramFiles(x86)").map(|p| p.join("Steam")) {
        out.extend(steam_spots(&steam));
    }
    if let Some(roaming) = var("APPDATA") {
        out.push(spot("iosbackups", roaming.join(r"Apple Computer\MobileSync\Backup"), Mode::Children));
    }

    // The places below are the system's own: only the broker can empty them.
    if let Some(windows) = var("SystemRoot") {
        out.push(spot("werreports", windows.join("Minidump"), Mode::Children));
        out.push(spot("werreports", windows.join("LiveKernelReports"), Mode::Children));
        out.push(spot("cbslogs", windows.join(r"Logs\CBS"), Mode::OldFiles));
        out.push(spot("cbslogs", windows.join(r"Logs\DISM"), Mode::OldFiles));
        out.push(spot("prefetch", windows.join("Prefetch"), Mode::Children));
        for dir in ["Logs", "Panther", "debug"] {
            out.push(spot("syslogfiles", windows.join(dir), Mode::LogTree));
        }
        out.push(spot(
            "delivery",
            windows.join(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache"),
            Mode::Children,
        ));
    }
    if let Some(data) = var("ProgramData") {
        for sub in ["ReportArchive", "ReportQueue", "Temp"] {
            out.push(spot("werreports", data.join(r"Microsoft\Windows\WER").join(sub), Mode::Children));
        }
    }
    out
}

fn steam_spots(steam: &Path) -> Vec<Spot> {
    vec![
        spot("gamecache", steam.join("steamapps/shadercache"), Mode::Whole),
        spot("gamecache", steam.join("appcache/httpcache"), Mode::Whole),
        spot("applogs", steam.join("logs"), Mode::Whole),
    ]
}

/// Every place worth looking at on this system, whether or not it exists.
pub fn spots() -> Vec<Spot> {
    let h = home();
    let mut out = dev_spots(&h);
    if cfg!(target_os = "windows") {
        out.extend(windows_spots());
        if let Some(roaming) = var("APPDATA") {
            out.extend(electron_spots(&roaming));
        }
    } else if cfg!(target_os = "macos") {
        let support = h.join("Library/Application Support");
        out.extend(electron_spots(&support));
        out.extend(steam_spots(&support.join("Steam")));
        out.push(spot("applogs", h.join("Library/Logs"), Mode::Children));
        out.push(spot("iosbackups", support.join("MobileSync/Backup"), Mode::Children));
        out.push(spot("syscache", PathBuf::from("/Library/Caches"), Mode::Children));
        for dir in ["/private/var/log", "/Library/Logs"] {
            out.push(spot("syslogfiles", PathBuf::from(dir), Mode::LogTree));
        }
    } else {
        out.extend(electron_spots(&h.join(".config")));
        out.extend(steam_spots(&h.join(".local/share/Steam")));
        out.extend(per_app_spots("flatpak", &h.join(".var/app"), "cache"));
        out.extend(per_app_spots("flatpak", &h.join("snap"), "common/.cache"));
        out.push(spot("coredump", PathBuf::from("/var/lib/systemd/coredump"), Mode::OldFiles));
        out.push(spot("coredump", PathBuf::from("/var/crash"), Mode::OldFiles));
        out.push(spot("syslogfiles", PathBuf::from("/var/log"), Mode::LogTree));
        out.push(spot("logfiles", h.join(".local/state"), Mode::LogTree));
        out.push(spot("logfiles", h.join(".local/share/xorg"), Mode::LogTree));
    }
    out.extend(crate::drives::search_roots(None).into_iter().map(|root| spot("drivejunk", root, Mode::DriveTree)));
    out.extend(crate::drives::search_roots(None).into_iter().map(|root| spot("debugbuild", root, Mode::BuildDirs)));
    out
}

/// `path`'s parent resolved through links, joined with its own name: the
/// entry itself may be a link that is about to be removed, so it is not followed.
fn resolved(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

/// Whether `full` lies under `dir` by a path that never passes through a
/// folder of database files.
fn in_log_tree(dir: &Path, full: &Path, whole_drive: bool) -> bool {
    let Ok(below) = full.strip_prefix(dir) else { return false };
    let mut here = dir.to_path_buf();
    let parts: Vec<_> = below.components().collect();
    parts.split_last().is_some_and(|(_, folders)| {
        folders.iter().all(|part| {
            here.push(part);
            !is_data_dir(&here) && !(whole_drive && is_skipped_on_drive(&here))
        })
    })
}

/// Whether a clean request names exactly an entry a user-level spot can
/// produce: the folder of a `Whole` spot, or something directly inside the
/// folder of the other two. Never the folder of a `Children` spot itself.
pub fn allows(spots: &[Spot], path: &Path) -> bool {
    let Some(full) = resolved(path) else { return false };
    let Some(parent) = full.parent() else { return false };
    spots.iter().filter(|s| !is_privileged(s.group)).any(|s| match s.mode {
        Mode::Whole => resolved(&s.path).is_some_and(|r| r == full),
        Mode::Children | Mode::OldFiles => s.path.canonicalize().is_ok_and(|dir| dir == parent),
        Mode::BuildDirs => is_debug_build_dir(&full) && s.path.canonicalize().is_ok_and(|dir| full.starts_with(dir)),
        Mode::LogTree | Mode::DriveTree => {
            full.file_name().and_then(|n| n.to_str()).is_some_and(|n| junk_name(n) || debug_name(n))
                && s.path.canonicalize().is_ok_and(|dir| full != dir && in_log_tree(&dir, &full, s.mode == Mode::DriveTree))
        }
    })
}

/// Names under a system cache folder that belong to `browser-hygiene`.
pub const BROWSER_CACHE_NAMES: &[&str] = &[
    "google-chrome",
    "chromium",
    "BraveSoftware",
    "microsoft-edge",
    "opera",
    "vivaldi",
    "mozilla",
    "Google",
    "com.google.Chrome",
    "com.brave.Browser",
    "com.operasoftware.Opera",
    "com.microsoft.edgemac",
    "com.vivaldi.Vivaldi",
    "Firefox",
    "Mozilla",
    "org.mozilla.firefox",
    "Microsoft Edge",
];
