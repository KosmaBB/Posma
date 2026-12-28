//! Moving passwords in and out in the clear: imports from other password
//! managers and exports to CSV/JSON. Both read or write the file here, in
//! the sidecar, so the plaintext never passes through the frontend.
//!
//! An import is looked at first (`import_preview`: titles and logins, never a
//! password), then goes where the user said: a new folder of its own ("Import:
//! Bitwarden 2026-12-10", so a bad one is one folder to delete), the main
//! folder or another one, with single entries sent elsewhere.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entries::{looks_secret, role_of, EntryData, Field, Role};
use crate::recovery::{Dump, DumpEntry};
use crate::store::{err, now_unix, FolderInfo, TemplateField, TemplateInfo, Vault, DEFAULT_TEMPLATES, ROOT_FOLDER};

/// Writes `bytes` readable by the owner only, through a temporary file so a
/// failure never leaves half a file under the real name.
/// Exports and backups are megabytes. A file far bigger is not one, and
/// reading it whole would only exhaust memory.
const MAX_READ: u64 = 256 * 1024 * 1024;

pub(crate) fn read_text(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?.len();
    if size > MAX_READ {
        return Err("plik jest za duży jak na eksport haseł albo kopię sejfu".into());
    }
    std::fs::read_to_string(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_private_with(path, |file| file.write_all(bytes))
}

/// `write_private` for output made while it is written: a half-written file never takes `path`'s name.
pub(crate) fn write_private_with(path: &Path, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> Result<(), String> {
    // A fresh name, never an existing file: one planted or left behind could be a symlink or keep a looser mode.
    let tmp = path.with_extension(format!("posma-tmp-{:016x}", rand::random::<u64>()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options.open(&tmp).and_then(|mut f| write(&mut f).and_then(|_| f.sync_all())).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("nie udało się zapisać pliku: {e}"))
}

#[derive(Serialize, Debug)]
pub struct ImportReport {
    pub imported: usize,
    pub folder_id: i64,
    pub folder: String,
}

/// What a file holds, before anything is written.
#[derive(Serialize, Debug)]
pub struct ImportPreview {
    /// The name a new folder gets unless the user types another.
    pub folder: String,
    pub entries: Vec<PreviewEntry>,
}

/// One entry of the file, by its position there; never a secret.
#[derive(Serialize, Debug)]
pub struct PreviewEntry {
    pub title: String,
    pub username: Option<String>,
    /// Its folder in the file ("" at the top).
    pub folder: String,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ImportTo {
    /// A new folder under the main one.
    New(String),
    Folder(i64),
}

/// Where an import goes. Nothing given: a new folder with the suggested name.
#[derive(Deserialize, Debug, Default)]
pub struct ImportPlan {
    #[serde(default)]
    pub to: Option<ImportTo>,
    /// Entries that go to another existing folder: (position in the preview, folder id).
    #[serde(default)]
    pub moves: Vec<(usize, i64)>,
    /// How many entries the preview showed; a file changed since is refused.
    #[serde(default)]
    pub expect: Option<usize>,
}

const EXPORT_FORMAT: &str = "posma-vault-export";
const LOGIN: &str = "Login";
const CARD: &str = "Karta kredytowa";
const NOTE: &str = "Bezpieczna notatka";

impl Vault {
    /// Writes every live entry to `path` unencrypted, after the PIN once
    /// more. `format` is "json" (everything, re-importable into POSMA) or
    /// "csv" (Bitwarden's columns, which most managers import).
    pub fn export_plain(&mut self, pin: &str, path: &Path, format: &str) -> Result<usize, String> {
        self.require_key()?;
        self.check_pin(pin)?.require()?;
        let dump = self.dump()?;
        let bytes = match format {
            "json" => {
                let mut value = serde_json::to_value(&dump).map_err(err)?;
                value["format"] = Value::from(EXPORT_FORMAT);
                value["version"] = Value::from(1);
                value["exported"] = Value::from(now_unix());
                serde_json::to_vec_pretty(&value).map_err(err)?
            }
            "csv" => bitwarden_csv(&dump)?,
            other => return Err(format!("nieznany format eksportu: {other}")),
        };
        write_private(path, &bytes)?;
        self.log(crate::access::Action::Export, None)?;
        Ok(dump.entries.len())
    }

    fn read_import(&self, path: &Path) -> Result<(String, Dump), String> {
        self.require_key()?;
        let text = read_text(path)?;
        let text = text.trim_start_matches('\u{feff}');
        let (source, dump) = if text.trim_start().starts_with('{') { from_json(text)? } else { from_csv(text)? };
        if dump.entries.is_empty() {
            return Err("w pliku nie ma żadnych wpisów".into());
        }
        let today: String = self.conn.query_row("SELECT date('now', 'localtime')", [], |r| r.get(0)).map_err(err)?;
        Ok((format!("Import: {source} {today}"), dump))
    }

    /// What `import_file` would bring in, for choosing where it goes. Writes nothing.
    pub fn import_preview(&self, path: &Path) -> Result<ImportPreview, String> {
        let (folder, dump) = self.read_import(path)?;
        let paths = folder_paths(&dump.folders);
        let entries = dump
            .entries
            .iter()
            .map(|e| PreviewEntry {
                title: e.title.clone(),
                username: e.data.value_of(Role::Username).map(str::to_owned),
                folder: paths.get(&e.folder_id).cloned().unwrap_or_default(),
            })
            .collect();
        Ok(ImportPreview { folder, entries })
    }

    /// Reads another manager's export (or POSMA's own JSON export) into the
    /// folders `plan` names. Recognises Bitwarden JSON and the CSV of Bitwarden,
    /// Chrome/Edge, Firefox, KeePassXC, 1Password, LastPass and Proton Pass
    /// by their column names.
    pub fn import_file(&mut self, path: &Path, plan: ImportPlan) -> Result<ImportReport, String> {
        let (suggested, dump) = self.read_import(path)?;
        if plan.expect.is_some_and(|n| n != dump.entries.len()) {
            return Err("plik zmienił się od podglądu — wybierz go jeszcze raz".into());
        }
        let existing = self.list_folders()?;
        let name_of = |id: i64| existing.iter().find(|f| f.id == id).map(|f| f.name.clone()).ok_or("wybrany folder już nie istnieje");
        for (_, id) in &plan.moves {
            name_of(*id)?;
        }
        let moves: HashMap<usize, i64> = plan.moves.into_iter().collect();
        // Every entry sent elsewhere: no folder of its own, it would stay empty.
        let to = if (0..dump.entries.len()).all(|i| moves.contains_key(&i)) { Some(ImportTo::Folder(ROOT_FOLDER)) } else { plan.to };
        let (folder_id, folder, made) = match to {
            Some(ImportTo::Folder(id)) => (id, name_of(id)?, false),
            to => {
                let typed = match to {
                    Some(ImportTo::New(name)) if !name.trim().is_empty() => name.trim().to_owned(),
                    _ => suggested,
                };
                (self.add_folder(&typed, ROOT_FOLDER)?, typed, true)
            }
        };
        let imported = self.merge_dump(&dump, folder_id, &moves).inspect_err(|_| {
            if made {
                // A failed import leaves no empty folder behind.
                let _ = self.delete_folder(folder_id);
            }
        })?;
        Ok(ImportReport { imported, folder_id, folder })
    }
}

// ------------------------------------------------------------------ export

fn folder_paths(folders: &[FolderInfo]) -> HashMap<i64, String> {
    let by_id: HashMap<i64, &FolderInfo> = folders.iter().map(|f| (f.id, f)).collect();
    folders
        .iter()
        .map(|f| {
            let mut parts = Vec::new();
            let mut current = Some(f);
            while let Some(folder) = current.filter(|c| c.parent_id.is_some()) {
                parts.push(folder.name.as_str());
                current = folder.parent_id.and_then(|p| by_id.get(&p).copied());
            }
            parts.reverse();
            (f.id, parts.join("/"))
        })
        .collect()
}

/// A spreadsheet reads a cell that starts with one of these as a formula, so
/// a hostile title or password could run something when the export is opened
/// there. Such a cell gets a leading apostrophe, which the import takes off again.
const FORMULA_STARTS: [char; 6] = ['=', '+', '-', '@', '\t', '\r'];

fn formula_safe(cell: &str) -> String {
    if cell.starts_with(FORMULA_STARTS) {
        format!("'{cell}")
    } else {
        cell.to_string()
    }
}

fn formula_plain(cell: String) -> String {
    match cell.strip_prefix('\'') {
        Some(rest) if rest.starts_with(FORMULA_STARTS) => rest.to_string(),
        _ => cell,
    }
}

fn bitwarden_csv(dump: &Dump) -> Result<Vec<u8>, String> {
    let paths = folder_paths(&dump.folders);
    let mut out = csv::Writer::from_writer(Vec::new());
    out.write_record(["folder", "favorite", "type", "name", "notes", "fields", "reprompt", "login_uri", "login_username", "login_password", "login_totp"])
        .map_err(err)?;
    for e in &dump.entries {
        let d = &e.data;
        let totp = d.fields.iter().find(|f| f.name.eq_ignore_ascii_case("totp")).map(|f| f.value.as_str()).unwrap_or("");
        let taken = |f: &Field| {
            role_of(&f.name).is_some_and(|r| d.value_of(r) == Some(f.value.as_str())) || f.name.eq_ignore_ascii_case("totp") || f.value.is_empty()
        };
        let extra: Vec<String> = d.fields.iter().filter(|f| !taken(f)).map(|f| format!("{}: {}", f.name, f.value)).collect();
        let is_login = [Role::Username, Role::Password, Role::Url].iter().any(|r| d.value_of(*r).is_some());
        let mut notes = d.notes.clone();
        if !d.tags.is_empty() {
            notes = format!("{notes}{}Tagi: {}", if notes.is_empty() { "" } else { "\n" }, d.tags.join(", "));
        }
        out.write_record([
            formula_safe(paths.get(&e.folder_id).map(String::as_str).unwrap_or("")),
            if e.favorite { "1" } else { "" }.into(),
            if is_login { "login" } else { "note" }.into(),
            formula_safe(&e.title),
            formula_safe(&notes),
            formula_safe(&extra.join("\n")),
            "0".into(),
            formula_safe(d.value_of(Role::Url).unwrap_or("")),
            formula_safe(d.value_of(Role::Username).unwrap_or("")),
            formula_safe(d.value_of(Role::Password).unwrap_or("")),
            formula_safe(totp),
        ])
        .map_err(err)?;
    }
    out.into_inner().map_err(err)
}

// ------------------------------------------------------------------ import

/// A dump being built by an importer: one top folder (id 1), subfolders by
/// name, and the default templates under their usual names.
struct Builder {
    dump: Dump,
    folders: HashMap<String, i64>,
}

impl Builder {
    fn new() -> Self {
        let templates = DEFAULT_TEMPLATES
            .iter()
            .enumerate()
            .map(|(i, (name, fields))| TemplateInfo {
                id: i as i64 + 1,
                name: name.to_string(),
                fields: fields.iter().map(|(n, s)| TemplateField { name: n.to_string(), secret: *s }).collect(),
            })
            .collect();
        let root = FolderInfo { id: 1, parent_id: None, name: String::new() };
        Builder { dump: Dump { folders: vec![root], templates, ..Default::default() }, folders: HashMap::new() }
    }

    fn template(&self, name: &str) -> Option<i64> {
        self.dump.templates.iter().find(|t| t.name == name).map(|t| t.id)
    }

    fn folder(&mut self, name: &str) -> i64 {
        let name = name.trim();
        if name.is_empty() {
            return 1;
        }
        if let Some(id) = self.folders.get(name) {
            return *id;
        }
        let id = self.dump.folders.len() as i64 + 1;
        self.dump.folders.push(FolderInfo { id, parent_id: Some(1), name: name.to_string() });
        self.folders.insert(name.to_string(), id);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn push(&mut self, folder: &str, title: &str, template: &str, fields: Vec<Field>, notes: String, tags: Vec<String>, favorite: bool) {
        let fields: Vec<Field> = fields.into_iter().filter(|f| !f.value.trim().is_empty()).collect();
        if fields.is_empty() && notes.trim().is_empty() {
            return;
        }
        let title = match title.trim() {
            "" => fallback_title(&fields),
            t => t.to_string(),
        };
        let folder_id = self.folder(folder);
        let template_id = self.template(template);
        let now = Some(now_unix());
        let fields = fields.into_iter().map(|f| Field { changed: if f.secret { now } else { None }, ..f }).collect();
        self.dump.entries.push(DumpEntry {
            folder_id,
            title,
            template_id,
            favorite,
            created: None,
            last_used: None,
            data: EntryData { fields, notes, tags },
            history: Vec::new(),
            attachments: Vec::new(),
        });
    }
}

fn field(name: &str, value: &str, secret: bool) -> Field {
    Field { name: name.to_string(), value: value.to_string(), secret, changed: None }
}

fn login_fields(username: &str, password: &str, url: &str) -> Vec<Field> {
    vec![field("Nazwa użytkownika", username, false), field("Hasło", password, true), field("URL", url, false)]
}

/// The site's name from its address, else the login, else a placeholder.
fn fallback_title(fields: &[Field]) -> String {
    let value = |role| fields.iter().find(|f| role_of(&f.name) == Some(role) && !f.value.is_empty()).map(|f| f.value.as_str());
    if let Some(url) = value(Role::Url) {
        let host = url.split("://").last().unwrap_or(url).split(['/', ':', '?', '#']).next().unwrap_or("");
        let host = host.strip_prefix("www.").unwrap_or(host);
        if !host.is_empty() {
            return host.to_string();
        }
    }
    value(Role::Username).map(str::to_owned).unwrap_or_else(|| "Bez nazwy".to_string())
}

fn truthy(value: &str) -> bool {
    matches!(value.trim().to_lowercase().as_str(), "1" | "true" | "yes" | "tak" | "y")
}

fn from_json(text: &str) -> Result<(String, Dump), String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("plik JSON jest uszkodzony: {e}"))?;
    if value["format"] == EXPORT_FORMAT {
        let dump: Dump = serde_json::from_value(value).map_err(err)?;
        return Ok(("POSMA".into(), dump));
    }
    if value["format"] == "posma-vault-backup" {
        return Err("to kopia zapasowa — przywraca się ją przy tworzeniu sejfu, z kodem odzyskiwania".into());
    }
    if value.get("items").is_some() {
        if value["encrypted"] == true {
            return Err("to zaszyfrowany eksport Bitwardena — wyeksportuj go jako „JSON” bez szyfrowania".into());
        }
        return Ok(("Bitwarden".into(), bitwarden_json(&value)));
    }
    Err("nie rozpoznaję tego pliku JSON — obsługiwany jest eksport POSMA i Bitwardena".into())
}

fn bitwarden_json(value: &Value) -> Dump {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let folder_names: HashMap<String, String> =
        value["folders"].as_array().into_iter().flatten().map(|f| (s(&f["id"]), s(&f["name"]))).collect();
    let mut b = Builder::new();
    for item in value["items"].as_array().into_iter().flatten() {
        let folder = folder_names.get(&s(&item["folderId"])).cloned().unwrap_or_default();
        let notes = s(&item["notes"]);
        let favorite = item["favorite"].as_bool().unwrap_or(false);
        let mut extra: Vec<Field> = item["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| field(&s(&f["name"]), &s(&f["value"]), f["type"].as_i64() == Some(1)))
            .collect();
        let (template, mut fields) = match item["type"].as_i64() {
            Some(1) => {
                let login = &item["login"];
                let url = login["uris"].as_array().and_then(|u| u.first()).map(|u| s(&u["uri"])).unwrap_or_default();
                let mut fields = login_fields(&s(&login["username"]), &s(&login["password"]), &url);
                fields.push(field("TOTP", &s(&login["totp"]), true));
                (LOGIN, fields)
            }
            Some(3) => {
                let card = &item["card"];
                let (month, year) = (s(&card["expMonth"]), s(&card["expYear"]));
                let expiry = if month.is_empty() && year.is_empty() { String::new() } else { format!("{month:0>2}/{}", year.get(year.len().saturating_sub(2)..).unwrap_or("")) };
                (
                    CARD,
                    vec![
                        field("Imię i nazwisko na karcie", &s(&card["cardholderName"]), false),
                        field("Numer karty", &s(&card["number"]), true),
                        field("Data ważności (MM/RR)", &expiry, true),
                        field("Kod CVC/CVV", &s(&card["code"]), true),
                    ],
                )
            }
            Some(4) => {
                let fields = item["identity"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| v.as_str().map(|v| field(k, v, looks_secret(k))))
                    .collect();
                ("", fields)
            }
            _ => (NOTE, Vec::new()),
        };
        fields.append(&mut extra);
        b.push(&folder, &s(&item["name"]), template, fields, notes, Vec::new(), favorite);
    }
    b.dump
}

/// The column of the first header name present, by position.
fn column(headers: &[String], names: &[&str]) -> Option<usize> {
    names.iter().find_map(|n| headers.iter().position(|h| h == n))
}

fn from_csv(text: &str) -> Result<(String, Dump), String> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let headers: Vec<String> = reader.headers().map_err(|e| format!("plik CSV jest uszkodzony: {e}"))?.iter().map(|h| h.trim().to_lowercase()).collect();
    let has = |name: &str| headers.iter().any(|h| h == name);
    let title = column(&headers, &["name", "title", "account", "item name"]);
    let url = column(&headers, &["login_uri", "url", "website", "web site", "uri", "urls", "login url"]);
    let username = column(&headers, &["login_username", "username", "user name", "login name", "login", "user"]);
    let email = column(&headers, &["email", "e-mail"]);
    let password = column(&headers, &["login_password", "password", "pass"]);
    let notes = column(&headers, &["notes", "note", "comments", "comment", "extra"]);
    let folder = column(&headers, &["folder", "group", "grouping", "vault", "path"]);
    let totp = column(&headers, &["login_totp", "totp", "otpauth", "one-time password", "otp", "otp secret"]);
    let favorite = column(&headers, &["favorite", "favourite", "fav"]);
    let tags = column(&headers, &["tags", "tag"]);
    let extra = column(&headers, &["fields"]);
    if password.is_none() && username.is_none() && url.is_none() {
        return Err("nie rozpoznaję tego pliku CSV — brak kolumn z loginem, hasłem lub adresem".into());
    }
    let source = if has("login_uri") {
        "Bitwarden"
    } else if has("httprealm") {
        "Firefox"
    } else if has("grouping") {
        "LastPass"
    } else if has("group") && has("title") {
        "KeePassXC"
    } else if has("vault") && has("createtime") {
        "Proton Pass"
    } else if has("otpauth") || has("archived") {
        "1Password"
    } else if headers == ["name", "url", "username", "password", "note"] {
        "Chrome"
    } else {
        "CSV"
    };

    let mut b = Builder::new();
    for record in reader.records() {
        let record = record.map_err(|e| format!("plik CSV jest uszkodzony: {e}"))?;
        let get = |c: Option<usize>| {
            let cell = c.and_then(|i| record.get(i)).unwrap_or("").to_string();
            if source == "Bitwarden" { formula_plain(cell) } else { cell }
        };
        let user = Some(get(username)).filter(|u| !u.is_empty()).unwrap_or_else(|| get(email));
        let mut fields = login_fields(&user, &get(password), &get(url));
        fields.push(field("TOTP", &get(totp), true));
        for line in get(extra).lines() {
            if let Some((name, value)) = line.split_once(": ") {
                fields.push(field(name, value, looks_secret(name)));
            }
        }
        let tags = get(tags).split([',', ';']).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        let folder_name = get(folder);
        let folder_name = folder_name.strip_prefix("Root/").unwrap_or(&folder_name);
        let folder_name = if folder_name == "Root" { "" } else { folder_name };
        b.push(folder_name, &get(title), LOGIN, fields, get(notes), tags, truthy(&get(favorite)));
    }
    Ok((source.into(), b.dump))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::tests::{add, login};
    use crate::store::tests::vault;

    fn temp(name: &str, content: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("posma-import-{}-{name}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        path
    }

    fn import(content: &str, name: &str) -> (Vault, ImportReport) {
        let mut vault = vault();
        let path = temp(name, content);
        let report = vault.import_file(&path, ImportPlan::default()).unwrap();
        std::fs::remove_file(&path).unwrap();
        (vault, report)
    }

    #[test]
    fn chrome_csv_lands_in_its_own_folder_titled_by_site() {
        let csv = "\u{feff}name,url,username,password,note\n,https://www.github.com/login,kosma,gh-pass-1,\nPoczta,https://mail.example.org,ja@example.org,mail-pass,notatka\n";
        let (vault, report) = import(csv, "chrome.csv");
        assert_eq!(report.imported, 2);
        assert!(report.folder.starts_with("Import: Chrome "));
        let structure = vault.list_structure().unwrap();
        assert!(structure.entries.iter().all(|e| e.folder_id == report.folder_id));
        let titles: Vec<&str> = structure.entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["github.com", "Poczta"]);
        let detail = vault.entry_detail(structure.entries[1].id, true).unwrap();
        assert_eq!(detail.data.value_of(Role::Password), Some("mail-pass"));
        assert_eq!(detail.data.notes, "notatka");
        assert_eq!(detail.data.fields.len(), 3, "the empty TOTP column adds no field");
    }

    #[test]
    fn keepass_groups_become_folders_and_firefox_is_recognised() {
        let keepass = "\"Group\",\"Title\",\"Username\",\"Password\",\"URL\",\"Notes\",\"TOTP\"\n\"Root/Email\",\"Gmail\",\"a\",\"p1\",\"\",\"\",\"otpauth://x\"\n\"Root\",\"Bank\",\"b\",\"p2\",\"\",\"\",\"\"\n";
        let (vault, report) = import(keepass, "keepass.csv");
        assert!(report.folder.starts_with("Import: KeePassXC"));
        let structure = vault.list_structure().unwrap();
        let email = structure.folders.iter().find(|f| f.name == "Email").unwrap();
        assert_eq!(email.parent_id, Some(report.folder_id));
        let gmail = structure.entries.iter().find(|e| e.title == "Gmail").unwrap();
        assert_eq!(gmail.folder_id, email.id);
        assert_eq!(structure.entries.iter().find(|e| e.title == "Bank").unwrap().folder_id, report.folder_id);
        assert!(vault.entry_detail(gmail.id, true).unwrap().data.fields.iter().any(|f| f.name == "TOTP" && f.secret));

        let firefox = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\n\"https://a.pl\",\"u\",\"p\",,\"\",\"{1}\"\n";
        assert!(import(firefox, "firefox.csv").1.folder.starts_with("Import: Firefox"));
    }

    #[test]
    fn bitwarden_json_brings_logins_cards_notes_and_folders() {
        let json = r#"{"encrypted":false,"folders":[{"id":"f1","name":"Finanse"}],"items":[
            {"type":1,"name":"Bank","folderId":"f1","favorite":true,"notes":null,"fields":[{"name":"PIN","value":"1234","type":1}],
             "login":{"username":"jan","password":"bank-pw","totp":null,"uris":[{"uri":"https://bank.pl"}]}},
            {"type":3,"name":"Visa","folderId":null,"card":{"cardholderName":"Jan","number":"4111","expMonth":"3","expYear":"2029","code":"123"}},
            {"type":2,"name":"Sekret","folderId":null,"notes":"tylko tekst","secureNote":{"type":0}}]}"#;
        let (vault, report) = import(json, "bw.json");
        assert_eq!(report.imported, 3);
        let structure = vault.list_structure().unwrap();
        let bank = structure.entries.iter().find(|e| e.title == "Bank").unwrap();
        assert!(bank.favorite);
        assert_eq!(structure.folders.iter().find(|f| f.id == bank.folder_id).unwrap().name, "Finanse");
        let bank = vault.entry_detail(bank.id, true).unwrap();
        assert!(bank.data.fields.iter().any(|f| f.name == "PIN" && f.secret));
        let visa = vault.entry_detail(structure.entries.iter().find(|e| e.title == "Visa").unwrap().id, true).unwrap();
        assert!(visa.data.fields.iter().any(|f| f.name == "Data ważności (MM/RR)" && f.value == "03/29"));
        let flags: Vec<(&str, bool)> = structure.entries.iter().map(|e| (e.title.as_str(), e.note)).collect();
        assert!(flags.contains(&("Sekret", true)) && flags.contains(&("Bank", false)), "the list tells notes apart: {flags:?}");
        let note = vault.entry_detail(structure.entries.iter().find(|e| e.title == "Sekret").unwrap().id, true).unwrap();
        assert_eq!(note.data.notes, "tylko tekst");
        let templates = vault.list_templates().unwrap();
        assert_eq!(templates.iter().find(|t| Some(t.id) == note.template_id).unwrap().name, NOTE);

        let mut vault = crate::store::tests::vault();
        let path = temp("bw-enc.json", r#"{"encrypted":true,"items":[]}"#);
        assert!(vault.import_file(&path, ImportPlan::default()).unwrap_err().contains("zaszyfrowany"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_import_goes_where_the_plan_says_and_joins_folders_already_there() {
        let mut vault = vault();
        let email = vault.add_folder("Email", ROOT_FOLDER).unwrap();
        let bank = vault.add_folder("Bank", ROOT_FOLDER).unwrap();
        let csv = "Group,Title,Username,Password,URL,Notes,TOTP\nRoot/Email,Gmail,a,tajne-1,,,\nRoot,Sklep,b,tajne-2,,,\nPraca,Konto,c,tajne-3,,,\n";
        let path = temp("plan.csv", csv);

        let preview = vault.import_preview(&path).unwrap();
        assert!(preview.folder.starts_with("Import: KeePassXC "));
        assert_eq!(preview.entries.iter().map(|e| (e.title.as_str(), e.folder.as_str())).collect::<Vec<_>>(), [("Gmail", "Email"), ("Sklep", ""), ("Konto", "Praca")]);
        assert!(!format!("{preview:?}").contains("tajne"), "the preview carries no password");
        assert!(vault.list_structure().unwrap().entries.is_empty(), "and writes nothing");

        let plan = |to, moves: &[(usize, i64)], expect| ImportPlan { to: Some(to), moves: moves.to_vec(), expect: Some(expect) };
        assert!(vault.import_file(&path, plan(ImportTo::Folder(ROOT_FOLDER), &[], 2)).is_err(), "a file changed since the preview");
        assert!(vault.import_file(&path, plan(ImportTo::New("X".into()), &[(0, 999)], 3)).is_err(), "a folder that is gone");
        assert_eq!(vault.list_folders().unwrap().len(), 3, "a refused import makes no folder");

        let report = vault.import_file(&path, plan(ImportTo::Folder(ROOT_FOLDER), &[(2, bank)], 3)).unwrap();
        assert_eq!((report.imported, report.folder_id), (3, ROOT_FOLDER));
        let entries = vault.list_structure().unwrap().entries;
        let at = |title: &str| entries.iter().find(|e| e.title == title).unwrap().folder_id;
        assert_eq!((at("Gmail"), at("Sklep"), at("Konto")), (email, ROOT_FOLDER, bank));
        assert_eq!(vault.list_folders().unwrap().len(), 3, "no second Email, and no Praca left empty");

        let everywhere = [(0, bank), (1, bank), (2, bank)];
        vault.import_file(&path, plan(ImportTo::New("Pusty".into()), &everywhere, 3)).unwrap();
        assert_eq!(vault.list_folders().unwrap().len(), 3, "all sent elsewhere: no empty folder");

        let report = vault.import_file(&path, plan(ImportTo::New(" Stare ".into()), &[], 3)).unwrap();
        assert_eq!(report.folder, "Stare");
        let folders = vault.list_folders().unwrap();
        assert_eq!(folders.iter().filter(|f| f.parent_id == Some(report.folder_id)).count(), 2);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_unknown_file_is_refused_and_adds_no_folder() {
        let mut vault = vault();
        let path = temp("other.csv", "a,b,c\n1,2,3\n");
        assert!(vault.import_file(&path, ImportPlan::default()).is_err());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(vault.list_folders().unwrap().len(), 1);
    }

    #[test]
    fn the_json_export_imports_back_whole_and_the_csv_reads_as_bitwarden() {
        let mut source = vault();
        let id = add(&source, ROOT_FOLDER, "Bank", "pierwsze");
        let mut input = login("Bank", "jan", "drugie");
        input.tags = vec!["finanse".into()];
        input.fields.push(Field { name: "Klucz API".into(), value: "k-123".into(), secret: true, changed: None });
        source.update_entry(id, input).unwrap();

        let json = std::env::temp_dir().join(format!("posma-export-{}.json", std::process::id()));
        assert!(source.export_plain("000000", &json, "json").is_err(), "the PIN is checked");
        assert_eq!(source.export_plain("123456", &json, "json").unwrap(), 1);
        let mut target = vault();
        let report = target.import_file(&json, ImportPlan::default()).unwrap();
        assert!(report.folder.starts_with("Import: POSMA"));
        let entry = &target.list_structure().unwrap().entries[0];
        assert_eq!(entry.tags, ["finanse"]);
        assert_eq!(target.entry_history(entry.id).unwrap()[0].value, "pierwsze");
        std::fs::remove_file(&json).unwrap();

        let csv_path = std::env::temp_dir().join(format!("posma-export-{}.csv", std::process::id()));
        source.export_plain("123456", &csv_path, "csv").unwrap();
        let text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(text.starts_with("folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp"));
        assert!(text.contains("Klucz API: k-123"));
        let hostile = source.add_entry(ROOT_FOLDER, login("=HYPERLINK(\"http://x\")", "@jan", "-1+2=3")).unwrap();
        source.export_plain("123456", &csv_path, "csv").unwrap();
        let text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(text.contains("'=HYPERLINK") && text.contains("'@jan") && text.contains("'-1+2=3"), "no cell starts like a formula");
        assert!(!text.contains(",=HYPERLINK") && !text.contains(",@jan,") && !text.contains(",-1+2=3"));
        let mut again = vault();
        let report = again.import_file(&csv_path, ImportPlan::default()).unwrap();
        assert!(report.folder.starts_with("Import: Bitwarden"));
        let bank = again.list_structure().unwrap().entries.into_iter().find(|e| e.title == "Bank").unwrap();
        let detail = again.entry_detail(bank.id, true).unwrap();
        assert_eq!(detail.data.value_of(Role::Password), Some("drugie"));
        assert!(detail.data.fields.iter().any(|f| f.name == "Klucz API" && f.secret && f.value == "k-123"));
        let back = again.list_structure().unwrap().entries.into_iter().find(|e| e.title.starts_with("=HYPERLINK")).expect("the title comes back without the apostrophe");
        assert_eq!(again.entry_detail(back.id, true).unwrap().data.value_of(Role::Password), Some("-1+2=3"));
        let _ = hostile;
        std::fs::remove_file(&csv_path).unwrap();
    }
}
