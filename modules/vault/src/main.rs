//! vault sidecar: local encrypted password manager.
//!
//! Unlike every other sidecar in this app, this one is NOT spawn-per-
//! request — it needs to hold the real encryption key in memory across
//! many actions (list entries, view one, add one) without re-fetching it
//! from the OS keychain or re-asking for the PIN on every click. So this
//! process stays alive for as long as the vault is unlocked: the Tauri
//! side spawns it once, keeps its stdin/stdout pipes open, and sends one
//! JSON request line per action for as long as the session lasts, closing
//! it (or sending {"cmd":"lock"} then leaving it running locked) when the
//! user locks the vault or the app exits.
//!
//! Protocol — one JSON line in, one JSON line out, repeated for the life of
//! the process:
//!   {"cmd":"status"}                                   // initialized, unlocked, recovery set, two_factor, code_needed
//!   {"cmd":"create","pin":"123456"}
//!   {"cmd":"unlock","pin":"123456","code":"123456"}  // code: 2FA, when status says code_needed
//!   {"cmd":"lock"}  {"cmd":"lock","away":true}         // away: screen locked or slept, the next unlock asks for the 2FA code
//!   {"cmd":"two_factor_begin"} {"cmd":"two_factor_enable","code":"…"} {"cmd":"two_factor_disable","pin":"…"}
//!   {"cmd":"change_pin","old_pin":"123456","new_pin":"654321"}
//!   {"cmd":"reset"}               // only once the key is gone from the system's store
//!   {"cmd":"nuke","pin":"…","pin_again":"…"}   // destroys the vault, its key and the copies kept next to it; answers with how many copies
//!   {"cmd":"drop_key"}            // only when there is no vault: removes a key left in the system's store
//!   {"cmd":"recovery_status"} / {"cmd":"recovery_create"}
//!   {"cmd":"recovery_unlock","code":"ABCDE-…","pin":"123456"}   // forgotten PIN or lost key
//!   {"cmd":"backup_write","path":"…"} / {"cmd":"backup_restore","path":"…","code":"…","pin":"…"}
//!   {"cmd":"export_plain","pin":"…","path":"…","format":"csv"|"json"} / {"cmd":"import_preview","path":"…"}
//!   {"cmd":"import_file","path":"…","to":{"new":"…"}|{"folder":1},"moves":[[0,3]],"expect":12}
//!   {"cmd":"list_structure"}                           // folders, entries (no secrets), trash
//!   {"cmd":"get_entry","id":1}                       // secret values blank, listed in `hidden`
//!   {"cmd":"reveal","id":1,"part":{"field":"Hasło"}|"notes"|"username"|"password"|"main","copy":false}
//!   {"cmd":"edit_entry","id":1} / {"cmd":"entry_history","id":1}   // in the clear, so counted like reveal
//!   {"cmd":"access_log","limit":200} / {"cmd":"alarm"} / {"cmd":"alarm_ack"}
//!   {"cmd":"add_attachment","entry_id":1,"path":"…"} / {"cmd":"save_attachment","id":1,"path":"…"} / {"cmd":"delete_attachment","id":1}
//!   {"cmd":"ssh_generate","folder_id":1,"title":"…","comment":"…"} / {"cmd":"ssh_import","folder_id":1,"title":"…","path":"…","passphrase":null}
//!   {"cmd":"ssh_save","id":1,"path":"…","passphrase":null}   // key file 0600 plus path.pub
//!   {"cmd":"site_logins","url":"…"} / {"cmd":"site_fill","id":1,"url":"…"} / {"cmd":"site_save","url":"…","username":"…","password":"…"} / {"cmd":"ssh_keys"} / {"cmd":"ssh_sign","key":"<base64 public blob>","data":"<base64>","flags":0} / {"cmd":"form_entries"} / {"cmd":"form_fill","id":1}
//!   {"cmd":"add_entry","folder_id":1,"title":"…","template_id":1,"fields":[{"name","value","secret"}],"notes":"…","tags":[…]}
//!   {"cmd":"update_entry","id":1, …same as add_entry without folder_id}
//!   {"cmd":"set_favorite","id":1,"favorite":true} / {"cmd":"move_entry","id":1,"new_folder_id":2}
//!   {"cmd":"delete_entry","id":1}  // to the trash; restore_entry / purge_entry / empty_trash
//!   {"cmd":"add_folder","name":"…","parent_id":1} / rename_folder / delete_folder
//!   {"cmd":"list_templates"} / add_template / update_template / delete_template
//!   {"cmd":"generate_password","length":20,"upper":true,"lower":true,"digits":true,"symbols":true}   // the password alone
//!   {"cmd":"generate", …same, plus "min_upper|min_lower|min_digits|min_symbols", or "words":6,"separator":"-","capitalize","number"}  // {value, entropy_bits}
//!   {"cmd":"estimate_strength","password":"…"}
//!   {"cmd":"security_audit"} / {"cmd":"breach_prefixes"} / {"cmd":"breach_match","prefix":"5BAA6","body":"…"}
//!
//! Every request may carry "source" ("app", "quick", "extension"), set by
//! the core: who asked, for the access log (access.rs). Every secret that
//! leaves goes through access.rs's theft guard.
//!
//! See crypto.rs and os_keychain.rs for the encryption design (a random key
//! in OS-managed secure storage, gated by a 6-digit PIN that never derives
//! or touches the key itself), recovery.rs for the recovery code and
//! backups, store.rs for the SQLite schema and the PIN lockout.
//!
//! Nothing here writes to stderr: the core reads one stdout line per
//! request, and a stray stderr line would answer the wrong request.

mod access;
mod attachments;
mod audit;
mod crypto;
mod entries;
mod generator;
mod os_keychain;
mod recovery;
mod sealed;
mod sites;
mod ssh;
mod store;
mod two_factor;
mod transfer;

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use entries::{EntryInput, Field, Part};
use store::{TemplateField, Vault};

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Request {
    Status,
    Create { pin: String },
    Unlock { pin: String, #[serde(default)] code: Option<String> },
    Lock { #[serde(default)] away: bool },
    TwoFactorBegin,
    TwoFactorEnable { code: String },
    TwoFactorDisable { pin: String },
    ChangePin { old_pin: String, new_pin: String },
    Reset,
    Nuke { pin: String, pin_again: String },
    DropKey,
    RecoveryStatus,
    RecoveryCreate,
    RecoveryUnlock { code: String, pin: String },
    BackupWrite { path: String },
    BackupRestore { path: String, code: String, pin: String },
    ExportPlain { pin: String, path: String, format: String },
    ImportPreview { path: String },
    ImportFile {
        path: String,
        #[serde(flatten)]
        plan: transfer::ImportPlan,
    },
    SshGenerate { folder_id: i64, title: String, comment: String },
    SshImport { folder_id: i64, title: String, path: String, passphrase: Option<String> },
    SshSave { id: i64, path: String, passphrase: Option<String> },
    SiteLogins { url: String },
    SiteFill { id: i64, url: String },
    FormEntries,
    SshKeys,
    SshSign { key: String, data: String, #[serde(default)] flags: u32 },
    FormFill { id: i64 },
    SiteSave { url: String, username: String, password: String },
    ListStructure,
    GetEntry { id: i64 },
    Reveal { id: i64, part: Part, #[serde(default)] copy: bool },
    EditEntry { id: i64 },
    EntryHistory { id: i64 },
    AccessLog { limit: Option<u32> },
    Alarm,
    AlarmAck,
    AddAttachment { entry_id: i64, path: String },
    SaveAttachment { id: i64, path: String },
    DeleteAttachment { id: i64 },
    AddEntry { folder_id: i64, title: String, template_id: Option<i64>, #[serde(default)] fields: Vec<Field>, #[serde(default)] notes: String, #[serde(default)] tags: Vec<String> },
    UpdateEntry { id: i64, title: String, template_id: Option<i64>, #[serde(default)] fields: Vec<Field>, #[serde(default)] notes: String, #[serde(default)] tags: Vec<String> },
    SetFavorite { id: i64, favorite: bool },
    MoveEntry { id: i64, new_folder_id: i64 },
    DeleteEntry { id: i64 },
    RestoreEntry { id: i64 },
    PurgeEntry { id: i64 },
    EmptyTrash,
    AddFolder { name: String, parent_id: i64 },
    RenameFolder { id: i64, name: String },
    DeleteFolder { id: i64 },
    ListTemplates,
    AddTemplate { name: String, fields: Vec<TemplateField> },
    UpdateTemplate { id: i64, name: String, fields: Vec<TemplateField> },
    DeleteTemplate { id: i64 },
    /// Answers with the password alone (older callers); `Generate` adds the entropy.
    GeneratePassword(generator::Options),
    Generate(generator::Options),
    EstimateStrength { password: String },
    SecurityAudit,
    BreachPrefixes,
    BreachMatch { prefix: String, body: String },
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

fn respond<T: Serialize>(result: Result<T, String>) -> String {
    let payload = match result {
        Ok(data) => serde_json::to_string(&ok(data)),
        Err(e) => serde_json::to_string(&Response::<()>::Err { ok: false, error: e }),
    };
    payload.expect("response must serialize")
}

fn vault_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        return PathBuf::from(home).join("Library/Application Support/posma/vault.db");
    }
    if cfg!(target_os = "windows") {
        let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
        return PathBuf::from(appdata).join("posma/vault.db");
    }
    // Linux (and fallback): XDG data dir.
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/share"));
    base.join("posma").join("vault.db")
}

fn handle(vault: &mut Vault, line: &str) -> String {
    let mut value: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return respond::<()>(Err(format!("invalid request: {e}"))),
    };
    let source = value.as_object_mut().and_then(|m| m.remove("source"));
    vault.source = access::Source::parse(source.as_ref().and_then(|s| s.as_str()));
    let request: Request = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(e) => return respond::<()>(Err(format!("invalid request: {e}"))),
    };

    match request {
        Request::Status => respond(vault.recovery_status().and_then(|r| {
            Ok(serde_json::json!({ "initialized": vault.is_initialized()?, "unlocked": vault.is_unlocked(), "recovery": r.set, "alarm": vault.alarm_pending()?,
                "two_factor": vault.two_factor_on()?, "code_needed": vault.code_needed()? }))
        })),
        Request::Create { pin } => respond(vault.create(&pin).map(|_| true)),
        Request::Unlock { pin, code } => respond(vault.unlock(&pin, code.as_deref())),
        Request::Lock { away } => {
            vault.lock();
            if away {
                vault.second_factor = false;
            }
            respond(Ok(true))
        }
        Request::ChangePin { old_pin, new_pin } => respond(vault.change_pin(&old_pin, &new_pin).map(|_| true)),
        Request::Reset => respond(vault.reset().map(|_| true)),
        Request::Nuke { pin, pin_again } => respond(vault.nuke(&pin, &pin_again)),
        Request::DropKey => respond(vault.drop_key().map(|_| true)),
        Request::RecoveryStatus => respond(vault.recovery_status()),
        Request::RecoveryCreate => respond(vault.recovery_create()),
        Request::RecoveryUnlock { code, pin } => respond(vault.recovery_unlock(&code, &pin).map(|_| true)),
        Request::BackupWrite { path } => respond(vault.backup_write(Path::new(&path))),
        Request::BackupRestore { path, code, pin } => respond(vault.backup_restore(Path::new(&path), &code, &pin)),
        Request::ExportPlain { pin, path, format } => respond(vault.export_plain(&pin, Path::new(&path), &format)),
        Request::ImportPreview { path } => respond(vault.import_preview(Path::new(&path))),
        Request::ImportFile { path, plan } => respond(vault.import_file(Path::new(&path), plan)),
        Request::SshGenerate { folder_id, title, comment } => respond(vault.ssh_generate(folder_id, &title, &comment)),
        Request::SshImport { folder_id, title, path, passphrase } => respond(vault.ssh_import(folder_id, &title, Path::new(&path), passphrase.as_deref())),
        Request::SshSave { id, path, passphrase } => respond(vault.ssh_save(id, Path::new(&path), passphrase.as_deref()).map(|_| true)),
        Request::SiteLogins { url } => respond(vault.site_logins(&url)),
        Request::SiteFill { id, url } => respond(vault.site_fill(id, &url)),
        Request::SshKeys => respond(vault.ssh_keys()),
        Request::SshSign { key, data, flags } => respond(vault.ssh_sign(&key, &data, flags)),
        Request::FormEntries => respond(vault.form_entries()),
        Request::FormFill { id } => respond(vault.form_fill(id)),
        Request::SiteSave { url, username, password } => respond(vault.site_save(&url, &username, &password)),
        Request::ListStructure => respond(vault.list_structure()),
        Request::GetEntry { id } => respond(vault.get_entry(id)),
        Request::Reveal { id, part, copy } => respond(vault.reveal(id, &part, copy)),
        Request::EditEntry { id } => respond(vault.edit_entry(id)),
        Request::EntryHistory { id } => respond(vault.entry_history(id)),
        Request::AccessLog { limit } => respond(vault.access_log(limit.unwrap_or(200))),
        Request::Alarm => respond(vault.alarm()),
        Request::AlarmAck => respond(vault.alarm_ack().map(|_| true)),
        Request::TwoFactorBegin => respond(vault.two_factor_begin()),
        Request::TwoFactorEnable { code } => respond(vault.two_factor_enable(&code)),
        Request::TwoFactorDisable { pin } => respond(vault.two_factor_disable(&pin).map(|_| true)),
        Request::AddAttachment { entry_id, path } => respond(vault.add_attachment(entry_id, Path::new(&path))),
        Request::SaveAttachment { id, path } => respond(vault.save_attachment(id, Path::new(&path)).map(|_| true)),
        Request::DeleteAttachment { id } => respond(vault.delete_attachment(id).map(|_| true)),
        Request::AddEntry { folder_id, title, template_id, fields, notes, tags } => {
            respond(vault.add_entry(folder_id, EntryInput { title, template_id, fields, notes, tags }))
        }
        Request::UpdateEntry { id, title, template_id, fields, notes, tags } => {
            respond(vault.update_entry(id, EntryInput { title, template_id, fields, notes, tags }).map(|_| true))
        }
        Request::SetFavorite { id, favorite } => respond(vault.set_favorite(id, favorite).map(|_| true)),
        Request::MoveEntry { id, new_folder_id } => respond(vault.move_entry(id, new_folder_id).map(|_| true)),
        Request::DeleteEntry { id } => respond(vault.delete_entry(id).map(|_| true)),
        Request::RestoreEntry { id } => respond(vault.restore_entry(id).map(|_| true)),
        Request::PurgeEntry { id } => respond(vault.purge_entry(id).map(|_| true)),
        Request::EmptyTrash => respond(vault.empty_trash()),
        Request::AddFolder { name, parent_id } => respond(vault.add_folder(&name, parent_id)),
        Request::RenameFolder { id, name } => respond(vault.rename_folder(id, &name).map(|_| true)),
        Request::DeleteFolder { id } => respond(vault.delete_folder(id).map(|_| true)),
        Request::ListTemplates => respond(vault.list_templates()),
        Request::AddTemplate { name, fields } => respond(vault.add_template(&name, &fields)),
        Request::UpdateTemplate { id, name, fields } => respond(vault.update_template(id, &name, &fields).map(|_| true)),
        Request::DeleteTemplate { id } => respond(vault.delete_template(id).map(|_| true)),
        Request::GeneratePassword(opts) => respond(generator::generate(&opts).map(|g| g.value)),
        Request::Generate(opts) => respond(generator::generate(&opts)),
        Request::EstimateStrength { password } => respond(Ok::<u8, String>(crypto::estimate_strength(&password))),
        Request::SecurityAudit => respond(vault.security_audit()),
        Request::BreachPrefixes => respond(vault.breach_prefixes()),
        Request::BreachMatch { prefix, body } => respond(vault.breach_match(&prefix, &body)),
    }
}

fn main() {
    let path = vault_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut vault = match Vault::open(&path) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", respond::<()>(Err(e)));
            io::stdout().flush().ok();
            return;
        }
    };

    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        println!("{}", handle(&mut vault, &line));
        io::stdout().flush().ok();
    }
}
