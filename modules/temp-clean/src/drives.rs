//! The drives a cleanup can be pointed at, and where on each one the deep
//! search of the "full" mode looks.
//!
//! A drive is a Windows drive letter, a volume under `/Volumes` on macOS, or
//! on Linux every block device mounted somewhere (a btrfs filesystem mounted
//! at several subvolumes is one drive). The system drive is searched only in
//! the user's own home: the rest of it is covered by the known places.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Serialize)]
pub struct Drive {
    /// What the frontend sends back to choose it.
    pub id: String,
    /// Where it is: `D:\`, `/mnt/data`.
    pub path: String,
    pub fs: String,
    /// 0 where the system does not tell without more than the standard library.
    pub total_bytes: u64,
    pub free_bytes: u64,
    /// Holds the operating system (and so is searched in the home folder only).
    pub system: bool,
    pub removable: bool,
}

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").or_else(|_| env::var("USERPROFILE")).unwrap_or_else(|_| "/".into()))
}

#[cfg(unix)]
fn space(path: &Path) -> (u64, u64) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return (0, 0) };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return (0, 0);
    }
    let block = s.f_frsize as u64;
    (s.f_blocks as u64 * block, s.f_bavail as u64 * block)
}

#[cfg(not(unix))]
fn space(_path: &Path) -> (u64, u64) {
    (0, 0)
}

/// Filesystems that hold a person's files; not the system's virtual ones.
const REAL_FILESYSTEMS: &[&str] =
    &["ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "zfs", "jfs", "reiserfs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk", "hfsplus", "apfs"];

/// Mount points that are the system's own, whatever they hold.
fn is_system_mount(mount: &str) -> bool {
    ["/boot", "/efi", "/snap", "/var/lib", "/sys", "/proc", "/dev", "/usr"]
        .iter()
        .any(|p| mount == *p || mount.starts_with(&format!("{p}/")))
}

/// The lines of /proc/mounts worth offering, as device, mount point and
/// filesystem, with the octal escapes the kernel writes undone.
fn parse_mounts(text: &str) -> Vec<(String, String, String)> {
    let unescape = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let (src, mount, kind) = (f.next()?, f.next()?, f.next()?);
            (REAL_FILESYSTEMS.contains(&kind) && src.starts_with('/') && !is_system_mount(mount))
                .then(|| (src.to_string(), unescape(mount), kind.to_string()))
        })
        .collect()
}

/// The mount points of each device, shortest first, with its filesystem. The
/// device is the key, so the subvolumes of one filesystem are one drive.
fn mounts_by_device(text: &str) -> BTreeMap<String, (String, Vec<String>)> {
    let mut out: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for (src, mount, kind) in parse_mounts(text) {
        let entry = out.entry(src).or_insert((kind, Vec::new()));
        if !entry.1.contains(&mount) {
            entry.1.push(mount);
        }
    }
    for (_, mounts) in out.values_mut() {
        mounts.sort_by_key(|m| (m.len(), m.clone()));
    }
    out
}

fn windows_letters() -> Vec<String> {
    ('A'..='Z').map(|l| format!(r"{l}:\")).filter(|root| fs::read_dir(root).is_ok()).collect()
}

fn drive(id: &str, path: &str, kind: &str, system: bool, removable: bool) -> Drive {
    let (total_bytes, free_bytes) = space(Path::new(path));
    Drive { id: id.into(), path: path.into(), fs: kind.into(), total_bytes, free_bytes, system, removable }
}

pub fn list() -> Vec<Drive> {
    if cfg!(target_os = "windows") {
        let system = env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_ascii_uppercase();
        return windows_letters()
            .iter()
            .map(|root| drive(root, root, "", root.to_ascii_uppercase().starts_with(&system), false))
            .collect();
    }
    if cfg!(target_os = "macos") {
        let mut out = vec![drive("/", "/", "apfs", true, false)];
        out.extend(
            fs::read_dir("/Volumes")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path().to_string_lossy().into_owned())
                .map(|p| drive(&p, &p, "", false, true)),
        );
        return out;
    }
    let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    mounts_by_device(&text)
        .into_iter()
        .map(|(src, (kind, mounts))| {
            let removable = mounts[0].starts_with("/media/") || mounts[0].starts_with("/run/media/");
            drive(&src, &mounts[0], &kind, mounts.iter().any(|m| m == "/"), removable)
        })
        .collect()
}

/// Where the deep search starts on each chosen drive (all of them when
/// `chosen` is `None`): the home folder for the system drive, the whole drive
/// for any other.
pub fn search_roots(chosen: Option<&[String]>) -> Vec<PathBuf> {
    let picked = |id: &str| chosen.is_none_or(|c| c.iter().any(|x| x.eq_ignore_ascii_case(id)));
    let mut roots = Vec::new();
    if cfg!(target_os = "linux") {
        let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
        for (src, (_, mounts)) in mounts_by_device(&text).into_iter().filter(|(src, _)| picked(src)) {
            let _ = src;
            if mounts.iter().any(|m| m == "/") {
                roots.push(home());
                continue;
            }
            for m in &mounts {
                if !roots.iter().any(|r| Path::new(m).starts_with(r)) {
                    roots.push(PathBuf::from(m));
                }
            }
        }
    } else {
        for d in list().iter().filter(|d| picked(&d.id)) {
            roots.push(if d.system { home() } else { PathBuf::from(&d.path) });
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
/dev/nvme0n1p2 / btrfs rw 0 0
/dev/nvme0n1p2 /home btrfs rw 0 0
/dev/nvme0n1p2 /var/cache btrfs rw 0 0
/dev/nvme0n1p1 /boot vfat rw 0 0
/dev/sda1 /mnt/Data\\040Disk ext4 rw 0 0
tmpfs /tmp tmpfs rw 0 0
proc /proc proc rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
/dev/sdb1 /run/media/kosma/USB exfat rw 0 0
";

    /// Subvolumes are one drive; the system's own mounts and virtual
    /// filesystems are not offered; a space in a mount point survives.
    #[test]
    fn a_drive_is_a_device_and_the_systems_own_mounts_are_left_out() {
        let by = mounts_by_device(MOUNTS);
        let ids: Vec<&str> = by.keys().map(String::as_str).collect();
        assert_eq!(ids, ["/dev/nvme0n1p2", "/dev/sda1", "/dev/sdb1"]);
        assert_eq!(by["/dev/nvme0n1p2"].1, ["/", "/home", "/var/cache"]);
        assert_eq!(by["/dev/sda1"].1, ["/mnt/Data Disk"]);
    }
}
