//! The signed index of every POSMA version (index.json): which core and
//! module versions exist, their notes, and the SHA-256 of every file. CI
//! writes it only when a release is published and signs it with the
//! minisign key the Tauri updater checks too, so a server is transport,
//! not trust: a file is accepted only if an index under that key lists it.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

/// The newest `schema` this app reads; a higher one needs a newer POSMA.
const SCHEMA: u32 = 1;
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
/// Where index.json, its signature and the files live: posma.pro first, the `index` branch on GitHub second.
const SOURCES: [&str; 2] = ["https://posma.pro/modules/", "https://raw.githubusercontent.com/KosmaBB/Posma/index/"];
const GITHUB_RELEASES: &str = "https://github.com/KosmaBB/Posma/releases/download";
// Modules are released in their own repository, so POSMA's Releases page lists only the app.
const GITHUB_MODULES: &str = "https://github.com/KosmaBB/posma-modules/releases/download";

/// The target this build runs as, e.g. x86_64-unknown-linux-gnu.
pub const TARGET: &str = env!("POSMA_TARGET");

#[derive(Debug, Clone, Deserialize)]
pub struct Index {
    pub core: Product,
    #[serde(default)]
    pub modules: HashMap<String, Product>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Product {
    #[serde(default)]
    pub versions: Vec<Version>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub version: String,
    pub importance: Importance,
    #[serde(default)]
    pub notes: Text,
    pub reason: Option<Text>,
    pub min_core: Option<String>,
    #[serde(default)]
    pub min_modules: HashMap<String, String>,
    #[serde(default)]
    pub files: HashMap<String, Vec<File>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Text {
    #[serde(default)]
    pub pl: String,
    #[serde(default)]
    pub en: String,
}

/// From the least to the most serious. A tag this app does not know (a
/// beta, or one added later) is never offered, so its place in the order
/// never matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Importance {
    Comfort,
    Performance,
    Important,
    Critical,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct File {
    pub name: String,
    pub sha256: String,
    pub size: u64,
}

impl Version {
    pub fn files_for(&self, target: &str) -> &[File] {
        self.files.get(target).map_or(&[], Vec::as_slice)
    }

    /// Whether a core of version `core` runs this module version.
    pub fn runs_on(&self, core: &str) -> bool {
        self.min_core.as_deref().is_none_or(|min| !newer(min, core))
    }
}

impl Product {
    /// The versions this app may offer on `target`, newest first.
    pub fn offered(&self, target: &str) -> Vec<&Version> {
        let mut versions: Vec<&Version> = self
            .versions
            .iter()
            .filter(|v| v.importance != Importance::Unknown && parse(&v.version).is_some() && !v.files_for(target).is_empty())
            .collect();
        versions.sort_by_key(|v| std::cmp::Reverse(parse(&v.version)));
        versions
    }
}

/// "X.Y.Z" as numbers; anything else is not a version this app installs.
pub fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|n| n.parse::<u64>().ok());
    let parsed = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(parsed)
}

/// Whether `a` is a higher version than `b`. Nothing unparsable is ever newer.
pub fn newer(a: &str, b: &str) -> bool {
    matches!((parse(a), parse(b)), (Some(a), Some(b)) if a > b)
}

#[derive(Debug, PartialEq)]
pub enum NoVersion {
    /// Versions exist for this system, but each needs a newer core.
    NeedsCore,
    /// No version has a file for this system.
    Unavailable,
}

impl NoVersion {
    /// What the frontend matches on to say which of the two it is.
    pub fn code(&self) -> String {
        match self {
            NoVersion::NeedsCore => "needs-core".into(),
            NoVersion::Unavailable => "unavailable".into(),
        }
    }
}

/// The module version to install: the highest with a file for `target`
/// that a core of version `core` runs.
pub fn select<'a>(product: &'a Product, target: &str, core: &str) -> Result<&'a Version, NoVersion> {
    let offered = product.offered(target);
    match offered.iter().find(|v| v.runs_on(core)) {
        Some(version) => Ok(version),
        None if offered.is_empty() => Err(NoVersion::Unavailable),
        None => Err(NoVersion::NeedsCore),
    }
}

/// Where a file of `id` (a module, or "core" for the installers) is served.
pub fn urls(id: &str, version: &str, name: &str) -> Vec<String> {
    let github = if id == "core" { format!("{GITHUB_RELEASES}/v{version}") } else { format!("{GITHUB_MODULES}/{id}-v{version}") };
    vec![format!("{}{id}/{version}/{name}", SOURCES[0]), format!("{github}/{name}")]
}

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(30)).build()
}

/// A plain GET: no version, system or identifier goes with it, not even in the User-Agent.
pub fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let res = agent.get(url).set("User-Agent", "POSMA").call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    res.into_reader().take(limit).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The public half of the signing key, the one the updater is configured with.
fn pubkey() -> Result<String, String> {
    let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).map_err(|e| e.to_string())?;
    match config["plugins"]["updater"]["pubkey"].as_str() {
        Some(key) if !key.is_empty() => Ok(key.to_string()),
        _ => Err("ta wersja POSMA nie ma klucza do sprawdzania spisu wersji".into()),
    }
}

fn base64_text(value: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(value.trim()).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// `signature` and `pubkey` as Tauri's signer writes them: base64 of the minisign text.
fn verify(data: &[u8], signature: &str, pubkey: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::decode(&base64_text(pubkey)?).map_err(|e| format!("klucz publiczny: {e}"))?;
    let signature = minisign_verify::Signature::decode(&base64_text(signature)?).map_err(|e| format!("podpis: {e}"))?;
    key.verify(data, &signature, true).map_err(|_| "podpis spisu się nie zgadza".to_string())
}

#[derive(Deserialize)]
struct Head {
    schema: u32,
    #[serde(default)]
    generated: String,
}

/// A signed index this app can read and that is not older than `last`, the
/// newest one seen: an old genuine index could hide a critical fix.
fn check(data: &[u8], last: Option<&str>) -> Result<Index, String> {
    let head: Head = serde_json::from_slice(data).map_err(|e| format!("spis nieczytelny: {e}"))?;
    if head.schema > SCHEMA {
        return Err("spis wymaga nowszej wersji POSMA: zaktualizuj ją ręcznie ze strony posma.pro".into());
    }
    if last.is_some_and(|last| head.generated.as_str() < last) {
        return Err("spis jest starszy niż ostatnio widziany".into());
    }
    serde_json::from_slice(data).map_err(|e| format!("spis nieczytelny: {e}"))
}

/// The first source whose index is signed and current. The accepted one is
/// kept in `cache`, which is what the next run compares `generated` against.
/// Also hands back the index and its signature as fetched, for the broker,
/// which checks the signature again itself.
fn fetch_from(sources: &[&str], pubkey: &str, cache: &Path) -> Result<(Index, Vec<u8>, String), String> {
    let last = std::fs::read(cache).ok().and_then(|bytes| serde_json::from_slice::<Head>(&bytes).ok()).map(|h| h.generated);
    let agent = agent();
    let mut errors = Vec::new();
    for base in sources {
        let fetched = get(&agent, &format!("{base}index.json"), MAX_INDEX_BYTES).and_then(|data| {
            let signature = get(&agent, &format!("{base}index.json.sig"), 4096)?;
            let signature = String::from_utf8_lossy(&signature).into_owned();
            verify(&data, &signature, pubkey)?;
            Ok((check(&data, last.as_deref())?, data, signature))
        });
        match fetched {
            Ok((index, data, signature)) => {
                // Best effort: without the copy the next run merely compares against an older one.
                let _ = cache.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(cache, &data);
                return Ok((index, data, signature));
            }
            Err(e) => errors.push(format!("{base}: {e}")),
        }
    }
    Err(format!("nie udało się pobrać spisu wersji ({})", errors.join("; ")))
}

pub async fn fetch(app: &AppHandle) -> Result<Index, String> {
    fetch_signed(app).await.map(|(index, _, _)| index)
}

/// `fetch`, plus the index text and signature exactly as they were verified.
pub async fn fetch_signed(app: &AppHandle) -> Result<(Index, Vec<u8>, String), String> {
    let cache = app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("index.json");
    let pubkey = pubkey()?;
    tauri::async_runtime::spawn_blocking(move || fetch_from(&SOURCES, &pubkey, &cache)).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    // A throwaway key made for these tests only (`tauri signer generate`), and an index signed with it.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDI3N0I2ODczOTY3Q0QzRUQKUldUdDAzeVdjMmg3Sis0WHk1OWNzUVNWbTkrQlBtaGdjSm9sZTByVnAyYitLMm1EdEc1ZnAveUcK";
    const OTHER_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDFCREM1NDVDQkYxRDFBRDUKUldUVkdoMi9YRlRjRzFLeXIyMlkwSVpmRmpBOW4wQjNiUUxFemtnUXl6SVphZW9lWnMwTnJsVjMK";
    const INDEX: &str = r#"{"schema":1,"generated":"2026-12-20T12:00:00.000Z","core":{"versions":[]},"modules":{}}"#;
    const INDEX_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUdDAzeVdjMmg3SjFsTnBGREhzbFFqQnUvN2M4UU93Yzd1bmVjZ2QvcmVZczg4U2pXL01uMUR2MjBKVEVpTHV5L1kvVUY5MjBvSHJ0T2o1a0hLa1lqQnNQY2xqNlVYTGdRPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2NTIxNzc1CWZpbGU6aW5kZXguanNvbgpIR0lDZHZZRzRsQmRRcEIrbVM0bDFwYmtYcU5wY0ExTkdNVm5VTlBqWFlRVlpLMjRYa29GTUQzbkJuQU9BVS9JNWtCaEVJUzQyVTlNNUQ3YnB1OHZBdz09Cg==";

    /// An HTTP server answering every request for a path in `files`, and 404 otherwise.
    pub fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0u8; 2048];
                let read = stream.read(&mut request).unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..read]).lines().next().unwrap_or_default().to_string();
                let path = line.split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                let found = files.iter().find(|(p, _)| *p == path);
                let (status, body) = found.map_or(("404 Not Found", &[][..]), |(_, b)| ("200 OK", b.as_slice()));
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body));
            }
        });
        base
    }

    pub fn version(v: &str, importance: Importance, min_core: Option<&str>, targets: &[&str]) -> Version {
        Version {
            version: v.into(),
            importance,
            notes: Text { pl: format!("notka {v}"), en: format!("note {v}") },
            reason: (importance == Importance::Critical).then(|| Text { pl: "powód".into(), en: "reason".into() }),
            min_core: min_core.map(Into::into),
            min_modules: HashMap::new(),
            files: targets.iter().map(|t| (t.to_string(), vec![File { name: format!("posma-x-{t}"), sha256: String::new(), size: 0 }])).collect(),
        }
    }

    #[test]
    fn a_signature_from_the_key_is_accepted_and_anything_else_refused() {
        assert!(verify(INDEX.as_bytes(), INDEX_SIG, TEST_KEY).is_ok());
        assert!(verify(INDEX.replace("2026", "2027").as_bytes(), INDEX_SIG, TEST_KEY).is_err());
        assert!(verify(INDEX.as_bytes(), INDEX_SIG, OTHER_KEY).is_err());
    }

    /// A mistyped key in tauri.conf.json would refuse every index and every update.
    #[test]
    fn the_configured_key_reads_as_a_minisign_public_key() {
        assert!(minisign_verify::PublicKey::decode(&base64_text(&pubkey().unwrap()).unwrap()).is_ok());
    }

    #[test]
    fn modules_and_installers_come_from_their_own_repositories() {
        assert_eq!(urls("vault", "0.1.0", "f")[1], "https://github.com/KosmaBB/posma-modules/releases/download/vault-v0.1.0/f");
        assert_eq!(urls("core", "0.4.0", "f")[1], "https://github.com/KosmaBB/Posma/releases/download/v0.4.0/f");
    }

    /// After a release: the published index, from each source on its own, as the app reads it.
    /// cargo test -p core -- --ignored the_published_index
    #[test]
    #[ignore = "goes online"]
    fn the_published_index_verifies_from_both_sources() {
        for source in SOURCES {
            let cache = std::env::temp_dir().join(format!("posma-live-index-{}", std::process::id()));
            let (index, _, _) = fetch_from(&[source], &pubkey().unwrap(), &cache).unwrap_or_else(|e| panic!("{source}: {e}"));
            let _ = std::fs::remove_file(&cache);
            println!("{source}: core {} versions, {} modules", index.core.versions.len(), index.modules.len());
        }
    }

    #[test]
    fn an_index_older_than_the_last_one_seen_or_of_a_newer_schema_is_refused() {
        assert!(check(INDEX.as_bytes(), Some("2026-12-20T12:00:00.000Z")).is_ok());
        assert!(check(INDEX.as_bytes(), Some("2026-12-21T00:00:00.000Z")).unwrap_err().contains("starszy"));
        let future = INDEX.replace(r#""schema":1"#, r#""schema":2,"new":{}"#);
        assert!(check(future.as_bytes(), None).unwrap_err().contains("nowszej wersji"));
    }

    #[test]
    fn a_source_with_a_bad_signature_is_skipped_for_the_next_one() {
        let bad = serve(vec![("index.json", INDEX.into()), ("index.json.sig", b"zly".to_vec())]);
        let good = serve(vec![("index.json", INDEX.into()), ("index.json.sig", INDEX_SIG.into())]);
        let cache = std::env::temp_dir().join(format!("posma-index-test-{}", std::process::id())).join("index.json");

        assert!(fetch_from(&[&bad, &good], TEST_KEY, &cache).is_ok());
        assert_eq!(std::fs::read_to_string(&cache).unwrap(), INDEX);
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_newest_version_this_core_runs_is_chosen() {
        let t = "x86_64-unknown-linux-gnu";
        let product = Product {
            versions: vec![
                version("0.1.0", Importance::Comfort, None, &[t]),
                version("0.3.0", Importance::Comfort, Some("0.6.0"), &[t]),
                version("0.2.0", Importance::Important, Some("0.5.0"), &[t]),
                version("0.2.5", Importance::Unknown, None, &[t]),
            ],
        };
        assert_eq!(select(&product, t, "0.5.0").unwrap().version, "0.2.0");
        assert_eq!(select(&product, t, "0.4.0").unwrap().version, "0.1.0");
        assert_eq!(select(&product, t, "0.9.0").unwrap().version, "0.3.0");
    }

    #[test]
    fn no_version_says_whether_a_newer_core_would_help() {
        let t = "x86_64-pc-windows-msvc";
        let needs = Product { versions: vec![version("0.1.0", Importance::Comfort, Some("0.9.0"), &[t])] };
        let elsewhere = Product { versions: vec![version("0.1.0", Importance::Comfort, None, &["x86_64-apple-darwin"])] };
        assert_eq!(select(&needs, t, "0.4.0").unwrap_err(), NoVersion::NeedsCore);
        assert_eq!(select(&elsewhere, t, "0.4.0").unwrap_err(), NoVersion::Unavailable);
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.4.0", "0.4.0"));
        assert!(!newer("0.5.0-beta", "0.4.0"));
        assert_eq!(parse("1.2"), None);
    }
}
