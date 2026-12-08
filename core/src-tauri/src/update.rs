//! What the update window lists, and how the core itself is updated.
//!
//! The window follows three rules: the core is offered to everyone who
//! checks (B), a module only to those who have it installed (C), and a
//! module nobody installed never shows up (A) — installing it later takes
//! the newest version anyway.

use std::collections::HashMap;

use serde::Serialize;
use tauri::AppHandle;

use crate::index::{self, Importance, Index, Product, Text, Version};

#[derive(Debug, Serialize)]
pub struct Note {
    pub version: String,
    pub notes: Text,
    pub reason: Option<Text>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// "core", or a module id.
    pub id: String,
    pub current: String,
    pub new: String,
    /// The most serious tag among the versions above `current`: a skipped
    /// important one still counts once a comfort release follows it.
    pub importance: Importance,
    /// The notes of every version above `current`, newest first.
    pub notes: Vec<Note>,
    /// A module version that runs only on the core this window also offers.
    pub waits_for_core: bool,
}

/// The versions of `product` above `current` this app may offer, newest first.
fn pending<'a>(product: &'a Product, target: &str, current: &str) -> Vec<&'a Version> {
    product.offered(target).into_iter().filter(|v| index::newer(&v.version, current)).collect()
}

fn item(id: &str, current: &str, versions: &[&Version], waits_for_core: bool) -> Option<Item> {
    Some(Item {
        id: id.into(),
        current: current.into(),
        new: versions.first()?.version.clone(),
        importance: versions.iter().map(|v| v.importance).max()?,
        notes: versions
            .iter()
            .map(|v| Note { version: v.version.clone(), notes: v.notes.clone(), reason: v.reason.clone() })
            .collect(),
        waits_for_core,
    })
}

/// The window's items: the core first, then installed modules by id. A
/// skipped version stays hidden until a newer one comes out, except a
/// critical one, which cannot be skipped.
pub fn items(
    index: &Index,
    target: &str,
    core: &str,
    installed: &HashMap<String, String>,
    skipped: &HashMap<String, String>,
) -> Vec<Item> {
    let core_versions = pending(&index.core, target, core);
    let next_core = core_versions.first().map(|v| v.version.clone());
    let mut items: Vec<Item> = item("core", core, &core_versions, false).into_iter().collect();

    let mut ids: Vec<&String> = installed.keys().collect();
    ids.sort();
    for id in ids {
        let current = &installed[id];
        let Some(product) = index.modules.get(id) else { continue };
        let newer = pending(product, target, current);
        let now: Vec<&Version> = newer.iter().copied().filter(|v| v.runs_on(core)).collect();
        let after_core: Vec<&Version> = match &next_core {
            Some(next) => newer.iter().copied().filter(|v| v.runs_on(next)).collect(),
            None => Vec::new(),
        };
        items.extend(item(id, current, &now, false).or_else(|| item(id, current, &after_core, true)));
    }

    items.retain(|it| it.importance == Importance::Critical || skipped.get(&it.id).is_none_or(|s| index::newer(&it.new, s)));
    items
}

/// Installed modules the running core needs in a newer version than they are
/// (`min_modules` of this core's release): they update at the first start
/// after a core update, whatever the check setting, or they would not work.
pub fn modules_below_minimum(index: &Index, core: &str, installed: &HashMap<String, String>) -> Vec<String> {
    let Some(release) = index.core.versions.iter().find(|v| v.version == core) else { return Vec::new() };
    let mut ids: Vec<String> = release
        .min_modules
        .iter()
        .filter(|(id, min)| installed.get(*id).is_some_and(|current| index::newer(min, current)))
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

/// Where the Tauri updater reads which installer is newest: the same two
/// places as the index, generated next to it by CI.
#[cfg(not(target_os = "linux"))]
const UPDATER_ENDPOINTS: [&str; 2] =
    ["https://posma.pro/modules/updater.json", "https://raw.githubusercontent.com/KosmaBB/Posma/index/updater.json"];

/// Windows and macOS: the Tauri updater downloads the installer, checks its
/// minisign signature, runs it and restarts POSMA.
#[cfg(not(target_os = "linux"))]
pub async fn install_core(app: &AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let endpoints = UPDATER_ENDPOINTS.iter().map(|u| u.parse()).collect::<Result<Vec<tauri::Url>, _>>().map_err(|e| e.to_string())?;
    let updater = app.updater_builder().endpoints(endpoints).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())?;
    let update = updater.check().await.map_err(|e| e.to_string())?.ok_or("Masz już najnowszą wersję POSMA.")?;
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    app.restart()
}

/// Linux: the updater handles only AppImage, so POSMA downloads its own
/// package, checks it against the signed index and installs it through the
/// broker with the system's package manager (one password prompt). The
/// caller restarts POSMA. "manual" means this system takes no .deb, .rpm
/// or pacman package, and the user installs from the releases page.
#[cfg(target_os = "linux")]
pub async fn install_core(app: &AppHandle) -> Result<(), String> {
    use tauri::Manager;
    let extension = match distro::manager_preferring(None) {
        Ok(distro::Manager::Apt) => ".deb",
        Ok(distro::Manager::Dnf | distro::Manager::Zypper) => ".rpm",
        Ok(distro::Manager::Pacman) => ".pkg.tar.zst",
        Err(_) => return Err("manual".into()),
    };
    let (index, signed, signature) = index::fetch_signed(app).await?;
    let core = app.package_info().version.to_string();
    let newest = *pending(&index.core, index::TARGET, &core).first().ok_or("Masz już najnowszą wersję POSMA.")?;
    let file = newest.files_for(index::TARGET).iter().find(|f| f.name.ends_with(extension)).ok_or("manual")?.clone();

    let urls = index::urls("core", &newest.version, &file.name);
    let (sha, size) = (file.sha256.clone(), file.size);
    let bytes = tauri::async_runtime::spawn_blocking(move || crate::install::download(&urls, &sha, size))
        .await
        .map_err(|e| e.to_string())??;
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("update");
    crate::install::write_module(&dir, &file.name, &bytes)?;
    let path = dir.join(&file.name);

    // The broker trusts no hash from here: it checks the signed index itself.
    let index_text = String::from_utf8(signed).map_err(|e| e.to_string())?;
    let request = serde_json::json!({ "op": "install_posma_package", "path": path, "index": index_text, "signature": signature });
    let answer = crate::broker::call_broker(request).await;
    let _ = std::fs::remove_dir_all(&dir);
    let answer = answer?;
    if answer["ok"] == true && answer["data"]["success"] == true {
        return Ok(());
    }
    let error = answer["data"]["error"].as_str().or(answer["error"].as_str()).unwrap_or("instalacja się nie powiodła");
    Err(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::version;
    use Importance::*;

    const T: &str = "x86_64-unknown-linux-gnu";

    fn index(core: Vec<Version>, modules: Vec<(&str, Vec<Version>)>) -> Index {
        Index {
            core: Product { versions: core },
            modules: modules.into_iter().map(|(id, versions)| (id.to_string(), Product { versions })).collect(),
        }
    }

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn the_core_shows_for_everyone_and_a_module_only_where_installed() {
        let index = index(
            vec![version("0.5.0", Comfort, None, &[T])],
            vec![("vault", vec![version("0.2.0", Comfort, None, &[T])]), ("shredder", vec![version("0.2.0", Comfort, None, &[T])])],
        );
        let items = items(&index, T, "0.4.0", &map(&[("vault", "0.1.0")]), &HashMap::new());
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["core", "vault"]);
    }

    #[test]
    fn the_tag_is_the_most_serious_of_the_versions_not_yet_installed() {
        let index = index(
            vec![
                version("0.6.0", Comfort, None, &[T]),
                version("0.5.0", Important, None, &[T]),
                version("0.4.0", Critical, None, &[T]),
            ],
            vec![],
        );
        let items = items(&index, T, "0.4.0", &HashMap::new(), &HashMap::new());
        assert_eq!((items[0].new.as_str(), items[0].importance), ("0.6.0", Important));
        let versions: Vec<&str> = items[0].notes.iter().map(|n| n.version.as_str()).collect();
        assert_eq!(versions, ["0.6.0", "0.5.0"]);
    }

    #[test]
    fn a_skipped_version_comes_back_with_a_newer_one_and_a_critical_cannot_be_skipped() {
        let comfort = index(vec![version("0.5.0", Comfort, None, &[T])], vec![]);
        let critical = index(vec![version("0.5.0", Critical, None, &[T])], vec![]);
        let newer = index(vec![version("0.5.1", Comfort, None, &[T]), version("0.5.0", Comfort, None, &[T])], vec![]);
        let skipped = map(&[("core", "0.5.0")]);
        assert!(items(&comfort, T, "0.4.0", &HashMap::new(), &skipped).is_empty());
        assert_eq!(items(&critical, T, "0.4.0", &HashMap::new(), &skipped).len(), 1);
        assert_eq!(items(&newer, T, "0.4.0", &HashMap::new(), &skipped)[0].new, "0.5.1");
    }

    #[test]
    fn a_module_that_needs_the_new_core_waits_for_it() {
        let modules = vec![("vault", vec![version("0.3.0", Important, Some("0.5.0"), &[T])])];
        let with_core = index(vec![version("0.5.0", Comfort, None, &[T])], modules.clone());
        let without = index(vec![], modules);
        let installed = map(&[("vault", "0.2.0")]);

        let items_now = items(&with_core, T, "0.4.0", &installed, &HashMap::new());
        assert!(items_now[1].waits_for_core && items_now[1].new == "0.3.0");
        assert!(items(&without, T, "0.4.0", &installed, &HashMap::new()).is_empty());
    }

    /// The index CI builds (scripts/test_release.py checks it matches release.py's output).
    #[test]
    fn the_index_ci_builds_reads_as_the_window_expects() {
        let index: Index = serde_json::from_str(include_str!("../../../scripts/fixtures/index.json")).unwrap();
        let items = items(&index, T, "0.4.0", &map(&[("vault", "0.1.0")]), &HashMap::new());
        // 0.6.0 is a beta: never offered.
        assert_eq!((items[0].id.as_str(), items[0].new.as_str(), items[0].importance), ("core", "0.5.0", Important));
        assert_eq!((items[1].id.as_str(), items[1].importance, items[1].waits_for_core), ("vault", Critical, true));
        assert!(items[1].notes[0].reason.is_some());
        assert_eq!(modules_below_minimum(&index, "0.5.0", &map(&[("vault", "0.1.0")])), ["vault"]);
    }

    #[test]
    fn modules_below_the_running_core_minimum_are_due() {
        let mut core = version("0.5.0", Comfort, None, &[T]);
        core.min_modules = map(&[("vault", "0.2.0"), ("shredder", "0.2.0")]);
        let index = index(vec![core], vec![]);
        let installed = map(&[("vault", "0.1.0"), ("shredder", "0.2.0")]);
        assert_eq!(modules_below_minimum(&index, "0.5.0", &installed), ["vault"]);
    }
}
