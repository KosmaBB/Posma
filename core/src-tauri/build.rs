use std::fmt::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

fn main() {
    tauri_build::build();
    module_table();
}

/// Writes `modules.rs`: (id, file, SHA-256) for every module binary built for
/// this target, except the two the installer carries itself (system-info
/// and the broker). The app downloads the rest and runs a file only if its
/// hash matches this table, so the server is transport, not trust.
///
/// Hashes only in a release build: a debug build runs modules straight from
/// binaries/ and never downloads, and hashing debug binaries on every
/// `tauri dev` start would cost seconds.
fn module_table() {
    println!("cargo:rerun-if-changed=binaries");
    let target = std::env::var("TARGET").expect("cargo sets TARGET");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let suffix = format!("-{target}");

    let mut files: Vec<String> = std::fs::read_dir("binaries")
        .map(|dir| dir.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    files.sort();

    let mut table = String::from("&[\n");
    for file in files {
        let Some(id) = file.strip_prefix("posma-").map(|n| n.strip_suffix(".exe").unwrap_or(n)).and_then(|n| n.strip_suffix(&suffix)) else {
            continue;
        };
        if id == "system-info" || id.ends_with("-broker") {
            continue;
        }
        let hash = if release {
            let bytes = std::fs::read(Path::new("binaries").join(&file)).expect("module binary readable");
            Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
        } else {
            String::new()
        };
        writeln!(table, "    ({id:?}, {file:?}, {hash:?}),").unwrap();
    }
    table.push(']');

    let out = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("modules.rs");
    std::fs::write(out, table).expect("OUT_DIR writable");
}
