use std::path::Path;

fn main() {
    tauri_build::build();
    module_list();
}

/// Writes `modules.rs`: the id of every module this target can download,
/// from the `platforms` of each modules/<id>/module.json. system-info and
/// the brokers ship inside the installer, so they are left out. The app
/// learns versions and hashes from the signed index, not from this list.
fn module_list() {
    let modules = Path::new("../../modules");
    println!("cargo:rerun-if-changed={}", modules.display());
    let target = std::env::var("TARGET").expect("cargo sets TARGET");
    println!("cargo:rustc-env=POSMA_TARGET={target}");
    let os = if target.contains("windows") {
        "windows"
    } else if target.contains("apple") {
        "macos"
    } else {
        "linux"
    };

    let mut ids: Vec<String> = std::fs::read_dir(modules)
        .expect("modules/ readable")
        .filter_map(|entry| {
            let dir = entry.ok()?.path();
            let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("module.json")).ok()?).ok()?;
            let id = manifest["id"].as_str()?.to_string();
            let here = manifest["platforms"].as_array()?.iter().any(|p| p == os);
            (here && id != "system-info").then_some(id)
        })
        .collect();
    ids.sort();

    let out = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("modules.rs");
    std::fs::write(out, format!("&{ids:?}")).expect("OUT_DIR writable");
}
