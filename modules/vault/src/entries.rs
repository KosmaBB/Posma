//! Entries: what one holds (fields, notes, tags) and how it is stored —
//! one AES-256-GCM blob per entry, fresh nonce per write — plus the
//! password history, favourites, last use and the 30-day trash.

use std::collections::HashMap;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::access::Action;
use crate::attachments::AttachmentInfo;
use crate::crypto::{self, KEY_LEN};
use crate::store::{clean_name, err, now_unix, FolderInfo, TemplateField, Vault};

const DAMAGED: &str = "ten wpis jest uszkodzony i nie da się go odczytać — możesz go usunąć";

/// An entry's data, or why it no longer decrypts.
pub(crate) type Readable = Result<EntryData, String>;

/// What sits in the trash longer than this is gone for good.
const TRASH_DAYS: u64 = 30;
/// Old values kept per field; older ones drop off.
const HISTORY_PER_FIELD: i64 = 20;
const DAY: u64 = 86_400;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub secret: bool,
    /// When a secret value last changed (unix seconds); None before 0.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<u64>,
}

/// The encrypted part of an entry. Stored as `{"v":2, …}`; a blob without
/// `v` is the 0.1.0 format, a plain name → value map.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct EntryData {
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Username,
    Password,
    Url,
}

/// What a field holds, guessed from its name — the templates and every
/// importer name them, so this is how a login's parts are found.
pub fn role_of(name: &str) -> Option<Role> {
    let n = name.to_lowercase();
    if ["hasło", "haslo", "password"].iter().any(|k| n.contains(k)) {
        Some(Role::Password)
    } else if n == "url" || ["adres www", "website", "strona", "uri"].iter().any(|k| n.contains(k)) {
        Some(Role::Url)
    } else if ["użytkownik", "uzytkownik", "username", "login", "e-mail", "email", "user"].iter().any(|k| n.contains(k)) {
        Some(Role::Username)
    } else {
        None
    }
}

/// For fields with no template to say: does the name sound like a secret?
pub fn looks_secret(name: &str) -> bool {
    let n = name.to_lowercase();
    ["hasło", "haslo", "password", "klucz", "key", "cvc", "cvv", "pin", "token", "sekret", "secret", "totp"].iter().any(|k| n.contains(k))
}

/// Secret fields the audit and the breach check look at: passwords and
/// keys, not card numbers, expiry dates or CVCs, which are short by nature.
pub fn is_password_like(field: &Field) -> bool {
    let n = field.name.to_lowercase();
    field.secret
        && !field.value.is_empty()
        && !crate::ssh::is_private_key(&field.value)
        && !["cvc", "cvv", "karty", "card", "ważności", "expir", "pin", "totp"].iter().any(|k| n.contains(k))
        && !is_identity_field(&n)
}

/// A document or personal number: PESEL, ID card, passport, the fields of an imported identity.
fn is_identity_field(lowercase_name: &str) -> bool {
    ["pesel", "dowod", "dowód", "paszport", "passport", "data urodzenia", "birth", "ssn", "firstname", "lastname", "licensenumber"]
        .iter()
        .any(|k| lowercase_name.contains(k))
}

fn is_card_number(lowercase_name: &str) -> bool {
    ["numer karty", "card number", "cardnumber"].iter().any(|k| lowercase_name.contains(k))
}

/// What sort of thing an entry is, for the list's tabs; read from its fields, like `is_note`.
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Login,
    Card,
    Identity,
    Note,
    Ssh,
    Other,
}

/// What a payment card shows in the list. The last four digits are what a
/// receipt prints, so they may be on show; the number, expiry and CVC are not.
#[derive(Serialize, Debug, PartialEq)]
pub struct CardFace {
    pub last4: Option<String>,
    pub brand: Option<&'static str>,
    pub holder: Option<String>,
}

/// The network a card number belongs to, from its first digits.
fn brand_of(digits: &str) -> Option<&'static str> {
    let prefix = |n: usize| digits.get(..n).and_then(|p| p.parse::<u32>().ok());
    if digits.starts_with('4') {
        Some("Visa")
    } else if prefix(2).is_some_and(|p| (51..=55).contains(&p)) || prefix(4).is_some_and(|p| (2221..=2720).contains(&p)) {
        Some("Mastercard")
    } else if prefix(2).is_some_and(|p| p == 34 || p == 37) {
        Some("American Express")
    } else {
        None
    }
}

/// Which part of an entry `reveal` hands out.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Field(String),
    Notes,
    Username,
    Password,
    /// What the quick window's Enter copies: the password, a note's text, an SSH key's public half, else the login.
    Main,
}

impl EntryData {
    /// The part's field name ("" for the notes) and value; None when the entry has no such part.
    pub fn part(&self, part: &Part) -> Option<(String, String)> {
        let field = |f: &Field| (f.name.clone(), f.value.clone());
        let by_role = |role| self.fields.iter().find(|f| !f.value.is_empty() && role_of(&f.name) == Some(role)).map(field);
        let notes = || (String::new(), self.notes.clone());
        match part {
            Part::Field(name) => self.fields.iter().find(|f| &f.name == name).map(field),
            Part::Notes => Some(notes()),
            Part::Username => by_role(Role::Username),
            Part::Password => by_role(Role::Password),
            Part::Main => by_role(Role::Password)
                .or_else(|| self.is_note().then(notes))
                .or_else(|| self.fields.iter().find(|f| crate::ssh::is_public_key(&f.value)).map(field))
                .or_else(|| by_role(Role::Username)),
        }
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut value = serde_json::to_value(self).expect("entry data serializes");
        value["v"] = Value::from(2);
        serde_json::to_vec(&value).expect("entry data serializes")
    }

    pub(crate) fn decode(plain: &[u8], template: Option<&[TemplateField]>) -> Result<Self, String> {
        let Value::Object(map) = serde_json::from_slice::<Value>(plain).map_err(err)? else {
            return Err("uszkodzony wpis".into());
        };
        if map.contains_key("v") {
            return serde_json::from_value(Value::Object(map)).map_err(err);
        }
        Ok(Self::from_v1(map, template))
    }

    /// A 0.1.0 entry: its template's fields in the template's order, then
    /// whatever else it held; secret as the template says, else by name.
    fn from_v1(map: Map<String, Value>, template: Option<&[TemplateField]>) -> Self {
        let text = |v: &Value| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
        let mut fields: Vec<Field> = template
            .unwrap_or_default()
            .iter()
            .filter_map(|t| map.get(&t.name).map(|v| Field { name: t.name.clone(), value: text(v), secret: t.secret, changed: None }))
            .collect();
        for (name, value) in &map {
            if !fields.iter().any(|f| &f.name == name) {
                fields.push(Field { name: name.clone(), value: text(value), secret: looks_secret(name), changed: None });
            }
        }
        EntryData { fields, notes: String::new(), tags: Vec::new() }
    }

    /// Only text, no field with a value: what a secure note is, whatever its template.
    pub fn is_ssh(&self) -> bool {
        self.fields.iter().any(|f| crate::ssh::is_private_key(&f.value))
    }

    pub fn is_note(&self) -> bool {
        !self.notes.is_empty() && self.fields.iter().all(|f| f.value.is_empty())
    }

    pub fn kind(&self) -> Kind {
        let names: Vec<String> = self.fields.iter().filter(|f| !f.value.is_empty()).map(|f| f.name.to_lowercase()).collect();
        if self.is_ssh() {
            Kind::Ssh
        } else if names.iter().any(|n| is_card_number(n)) {
            Kind::Card
        } else if self.is_note() {
            Kind::Note
        } else if self.value_of(Role::Password).is_some() {
            Kind::Login
        } else if names.iter().any(|n| is_identity_field(n)) {
            Kind::Identity
        } else if self.value_of(Role::Username).is_some() || self.value_of(Role::Url).is_some() {
            Kind::Login
        } else {
            Kind::Other
        }
    }

    /// For a card: the face the list shows, never more than the last four digits.
    pub fn card_face(&self) -> Option<CardFace> {
        let number = self.fields.iter().find(|f| is_card_number(&f.name.to_lowercase()))?;
        let digits: String = number.value.chars().filter(char::is_ascii_digit).collect();
        // A short or partial number would show most of itself.
        let full = digits.len() >= 12;
        let holder = self.fields.iter().find(|f| {
            let n = f.name.to_lowercase();
            !f.secret && !f.value.is_empty() && (n.contains("nazwisko") || n.contains("holder") || n.contains("name on card"))
        });
        Some(CardFace {
            last4: full.then(|| digits[digits.len() - 4..].to_owned()),
            brand: if full { brand_of(&digits) } else { None },
            holder: holder.map(|f| f.value.clone()),
        })
    }

    pub fn value_of(&self, role: Role) -> Option<&str> {
        self.fields.iter().find(|f| !f.value.is_empty() && role_of(&f.name) == Some(role)).map(|f| f.value.as_str())
    }
}

/// An entry as the frontend sends it to be saved.
#[derive(Deserialize)]
pub struct EntryInput {
    pub title: String,
    pub template_id: Option<i64>,
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl EntryInput {
    /// Trims what came in, drops blank rows and refuses unnamed or repeated fields.
    fn clean(self) -> Result<(String, Option<i64>, EntryData), String> {
        let title = clean_name(&self.title, "wpis")?;
        let mut fields: Vec<Field> = Vec::new();
        for f in self.fields {
            let name = f.name.trim().to_string();
            if name.is_empty() && f.value.is_empty() {
                continue;
            }
            if name.is_empty() {
                return Err("każde pole z wartością musi mieć nazwę".into());
            }
            if fields.iter().any(|o| o.name.to_lowercase() == name.to_lowercase()) {
                return Err(format!("pole „{name}” powtarza się"));
            }
            fields.push(Field { name, value: f.value, secret: f.secret, changed: None });
        }
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
            if !tags.iter().any(|o| o.to_lowercase() == tag.to_lowercase()) {
                tags.push(tag.to_string());
            }
        }
        Ok((title, self.template_id, EntryData { fields, notes: self.notes.trim_end().to_string(), tags }))
    }
}

/// One row of `entries` with its blob still encrypted.
pub(crate) struct EntryRow {
    pub id: i64,
    pub folder_id: i64,
    pub title: String,
    pub template_id: Option<i64>,
    pub favorite: bool,
    pub last_used: Option<i64>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub deleted_at: Option<i64>,
    blob: Vec<u8>,
}

const ENTRY_COLUMNS: &str =
    "id, folder_id, title, template_id, favorite, last_used, created, CAST(strftime('%s', last_modified) AS INTEGER), deleted_at, encrypted_fields";

#[derive(Serialize)]
pub struct EntrySummary {
    pub id: i64,
    pub folder_id: i64,
    pub title: String,
    pub template_id: Option<i64>,
    pub favorite: bool,
    pub last_used: Option<i64>,
    pub updated: Option<i64>,
    pub username: Option<String>,
    pub url: Option<String>,
    pub tags: Vec<String>,
    /// Whether there is a password to copy — the list never carries the password itself.
    pub has_password: bool,
    /// A secure note: nothing but its text.
    pub note: bool,
    /// It no longer decrypts: shown so it can be removed, and nothing else.
    pub damaged: bool,
    /// An SSH key: its private key, public key and fingerprint.
    pub ssh: bool,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<CardFace>,
}

#[derive(Serialize)]
pub struct TrashedEntry {
    pub id: i64,
    pub title: String,
    pub deleted_at: i64,
}

#[derive(Serialize)]
pub struct Structure {
    pub folders: Vec<FolderInfo>,
    pub entries: Vec<EntrySummary>,
    pub trash: Vec<TrashedEntry>,
}

#[derive(Serialize)]
pub struct EntryDetail {
    pub id: i64,
    pub folder_id: i64,
    pub title: String,
    pub template_id: Option<i64>,
    pub favorite: bool,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub deleted_at: Option<i64>,
    /// How many old values the history holds for this entry.
    pub history: i64,
    pub attachments: Vec<AttachmentInfo>,
    /// Secret fields with a value, sent blank: `reveal` hands them out one at a time.
    pub hidden: Vec<String>,
    /// A secure note's text, sent blank the same way.
    pub notes_hidden: bool,
    pub note: bool,
    pub ssh: bool,
    #[serde(flatten)]
    pub data: EntryData,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct HistoryItem {
    pub field: String,
    pub value: String,
    pub replaced_at: i64,
}

impl Vault {
    pub(crate) fn entry_rows(&self, where_sql: &str, args: impl rusqlite::Params) -> Result<Vec<EntryRow>, String> {
        let mut stmt = self.conn.prepare(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE {where_sql} ORDER BY title COLLATE NOCASE")).map_err(err)?;
        let rows = stmt
            .query_map(args, |r| {
                Ok(EntryRow {
                    id: r.get(0)?,
                    folder_id: r.get(1)?,
                    title: r.get(2)?,
                    template_id: r.get(3)?,
                    favorite: r.get::<_, i64>(4)? != 0,
                    last_used: r.get(5)?,
                    created: r.get(6)?,
                    updated: r.get(7)?,
                    deleted_at: r.get(8)?,
                    blob: r.get(9)?,
                })
            })
            .map_err(err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(err)
    }

    pub(crate) fn entry_row(&self, id: i64) -> Result<EntryRow, String> {
        self.entry_rows("id = ?1", params![id])?.pop().ok_or_else(|| "nie ma takiego wpisu".to_string())
    }

    pub(crate) fn decrypt_row(&self, key: &[u8; KEY_LEN], row: &EntryRow, templates: &HashMap<i64, Vec<TemplateField>>) -> Result<EntryData, String> {
        crypto::open(key, &crypto::row_aad("entries", "encrypted_fields", row.id), &row.blob)
            .and_then(|plain| EntryData::decode(&plain, row.template_id.and_then(|t| templates.get(&t)).map(Vec::as_slice)))
            .map_err(|_| DAMAGED.to_string())
    }

    /// Every entry not in the trash, decrypted, each on its own: one that no
    /// longer decrypts is an `Err` in its place, never the end of the list.
    /// Stays inside the sidecar: the list, the audit, exports and backups
    /// use it, never the frontend directly.
    pub(crate) fn live_entries(&self) -> Result<Vec<(EntryRow, Readable)>, String> {
        let key = self.require_key()?;
        let templates = self.template_fields()?;
        Ok(self.entry_rows("deleted_at IS NULL", [])?.into_iter().map(|row| {
            let data = self.decrypt_row(&key, &row, &templates);
            (row, data)
        }).collect())
    }

    /// Folders, entries with what the list and the search need (login,
    /// address, tags — never a secret), and the trash.
    pub fn list_structure(&self) -> Result<Structure, String> {
        let entries = self
            .live_entries()?
            .into_iter()
            .map(|(row, data)| {
                let damaged = data.is_err();
                let data = data.unwrap_or_default();
                let kind = data.kind();
                EntrySummary {
                    id: row.id,
                    folder_id: row.folder_id,
                    title: row.title,
                    template_id: row.template_id,
                    favorite: row.favorite,
                    last_used: row.last_used,
                    updated: row.updated,
                    username: data.value_of(Role::Username).map(str::to_owned),
                    url: data.value_of(Role::Url).map(str::to_owned),
                    has_password: data.value_of(Role::Password).is_some(),
                    note: data.is_note(),
                    damaged,
                    ssh: data.is_ssh(),
                    kind,
                    card: if kind == Kind::Card { data.card_face() } else { None },
                    tags: data.tags,
                }
            })
            .collect();
        let trash = self
            .entry_rows("deleted_at IS NOT NULL", [])?
            .into_iter()
            .map(|row| TrashedEntry { id: row.id, title: row.title, deleted_at: row.deleted_at.unwrap_or_default() })
            .collect();
        Ok(Structure { folders: self.list_folders()?, entries, trash })
    }

    /// One entry to look at, its secrets held back (see `reveal`). Opening it counts as using it.
    pub fn get_entry(&self, id: i64) -> Result<EntryDetail, String> {
        let detail = self.entry_detail(id, false)?;
        self.mark_used(id)?;
        Ok(detail)
    }

    /// One entry in full, to edit it: its secrets leave, so the theft guard counts it.
    pub fn edit_entry(&mut self, id: i64) -> Result<EntryDetail, String> {
        let detail = self.entry_detail(id, true)?;
        self.release(id, &detail.title, "", Action::Edit)?;
        Ok(detail)
    }

    /// One part of an entry in the clear, for a window to show or the core
    /// to copy. It passes the theft guard first.
    pub fn reveal(&mut self, id: i64, part: &Part, copy: bool) -> Result<String, String> {
        let key = self.require_key()?;
        let row = self.entry_row(id)?;
        let data = self.decrypt_row(&key, &row, &self.template_fields()?)?;
        let (field, value) = data.part(part).ok_or("tego pola nie ma już we wpisie")?;
        self.release(id, &row.title, &field, if copy { Action::Copy } else { Action::Show })?;
        self.mark_used(id)?;
        Ok(value)
    }

    fn mark_used(&self, id: i64) -> Result<(), String> {
        self.conn.execute("UPDATE entries SET last_used = ?1 WHERE id = ?2", params![now_unix() as i64, id]).map_err(err)?;
        Ok(())
    }

    /// The entry with its secrets blank unless `whole`.
    pub(crate) fn entry_detail(&self, id: i64, whole: bool) -> Result<EntryDetail, String> {
        let key = self.require_key()?;
        let row = self.entry_row(id)?;
        let mut data = self.decrypt_row(&key, &row, &self.template_fields()?)?;
        let (note, ssh) = (data.is_note(), data.is_ssh());
        let mut hidden = Vec::new();
        if !whole {
            for field in data.fields.iter_mut().filter(|f| f.secret && !f.value.is_empty()) {
                hidden.push(field.name.clone());
                field.value.clear();
            }
            if note {
                data.notes.clear();
            }
        }
        let history: i64 = self.conn.query_row("SELECT COUNT(*) FROM history WHERE entry_id = ?1", params![id], |r| r.get(0)).map_err(err)?;
        Ok(EntryDetail {
            id,
            folder_id: row.folder_id,
            title: row.title,
            template_id: row.template_id,
            favorite: row.favorite,
            created: row.created,
            updated: row.updated,
            deleted_at: row.deleted_at,
            history,
            attachments: self.attachments_of(id)?,
            hidden,
            notes_hidden: note && !whole,
            note,
            ssh,
            data,
        })
    }

    /// Writes a row as given — for new entries, imports and restores alike.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_entry(
        &self,
        folder_id: i64,
        title: &str,
        template_id: Option<i64>,
        data: &EntryData,
        favorite: bool,
        created: Option<i64>,
        last_used: Option<i64>,
    ) -> Result<i64, String> {
        let key = self.require_key()?;
        let id = self.next_id("entries")?;
        let blob = crypto::seal(&key, &crypto::row_aad("entries", "encrypted_fields", id), &data.encode());
        self.conn
            .execute(
                "INSERT INTO entries (id, folder_id, title, template_id, encrypted_fields, favorite, created, last_used) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, folder_id, title, template_id, blob, favorite as i64, created.unwrap_or(now_unix() as i64), last_used],
            )
            .map_err(err)?;
        Ok(id)
    }

    pub fn add_entry(&self, folder_id: i64, input: EntryInput) -> Result<i64, String> {
        let (title, template_id, mut data) = input.clean()?;
        let now = now_unix();
        for field in data.fields.iter_mut().filter(|f| f.secret) {
            field.changed = Some(now);
        }
        self.insert_entry(folder_id, &title, template_id, &data, false, None, None)
    }

    /// Saves the entry. A secret field whose value changed keeps its old
    /// value in the history and gets a new `changed` time; one that did not
    /// change keeps its time, so the audit can tell how old a password is.
    pub fn update_entry(&self, id: i64, input: EntryInput) -> Result<(), String> {
        let key = self.require_key()?;
        let (title, template_id, mut data) = input.clean()?;
        let old = self.decrypt_row(&key, &self.entry_row(id)?, &self.template_fields()?)?;
        let now = now_unix();
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        for field in data.fields.iter_mut() {
            match old.fields.iter().find(|o| o.name == field.name) {
                Some(before) if before.value == field.value => field.changed = before.changed,
                Some(before) if before.secret && !before.value.is_empty() => {
                    self.remember(&key, id, &before.name, &before.value, now)?;
                    field.changed = field.secret.then_some(now);
                }
                _ => field.changed = field.secret.then_some(now),
            }
        }
        // A secret field removed outright is remembered too.
        for before in old.fields.iter().filter(|b| b.secret && !b.value.is_empty() && !data.fields.iter().any(|f| f.name == b.name)) {
            self.remember(&key, id, &before.name, &before.value, now)?;
        }
        let blob = crypto::seal(&key, &crypto::row_aad("entries", "encrypted_fields", id), &data.encode());
        tx.execute(
            "UPDATE entries SET title = ?1, template_id = ?2, encrypted_fields = ?3, last_modified = CURRENT_TIMESTAMP WHERE id = ?4",
            params![title, template_id, blob, id],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    /// One old value of a field, sealed to its own row.
    pub(crate) fn insert_history(&self, key: &[u8; KEY_LEN], entry_id: i64, field: &str, value: &str, at: i64) -> Result<(), String> {
        let id = self.next_id("history")?;
        let sealed = crypto::seal(key, &crypto::row_aad("history", "value_enc", id), value.as_bytes());
        self.conn
            .execute("INSERT INTO history (id, entry_id, field, value_enc, replaced_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, entry_id, field, sealed, at])
            .map_err(err)?;
        Ok(())
    }

    fn remember(&self, key: &[u8; KEY_LEN], entry_id: i64, field: &str, value: &str, at: u64) -> Result<(), String> {
        self.insert_history(key, entry_id, field, value, at as i64)?;
        self.conn
            .execute(
                "DELETE FROM history WHERE entry_id = ?1 AND field = ?2 AND id NOT IN
                 (SELECT id FROM history WHERE entry_id = ?1 AND field = ?2 ORDER BY replaced_at DESC, id DESC LIMIT ?3)",
                params![entry_id, field, HISTORY_PER_FIELD],
            )
            .map_err(err)?;
        Ok(())
    }

    /// Old values of the entry's secret fields, newest first. They leave in
    /// the clear, so the theft guard counts them as one use of the entry.
    pub fn entry_history(&mut self, id: i64) -> Result<Vec<HistoryItem>, String> {
        let items = self.history_of(id)?;
        if !items.is_empty() {
            let title = self.entry_row(id)?.title;
            self.release(id, &title, "", Action::History)?;
        }
        Ok(items)
    }

    pub(crate) fn history_of(&self, id: i64) -> Result<Vec<HistoryItem>, String> {
        let key = self.require_key()?;
        let mut stmt = self.conn.prepare("SELECT field, value_enc, replaced_at, id FROM history WHERE entry_id = ?1 ORDER BY replaced_at DESC, id DESC").map_err(err)?;
        let rows = stmt.query_map(params![id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))).map_err(err)?;
        let mut out = Vec::new();
        for row in rows {
            let (field, blob, replaced_at, row_id) = row.map_err(err)?;
            let value = String::from_utf8(crypto::open(&key, &crypto::row_aad("history", "value_enc", row_id), &blob)?).map_err(err)?;
            out.push(HistoryItem { field, value, replaced_at });
        }
        Ok(out)
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<(), String> {
        self.conn.execute("UPDATE entries SET favorite = ?1 WHERE id = ?2", params![favorite as i64, id]).map_err(err)?;
        Ok(())
    }

    pub fn move_entry(&self, id: i64, new_folder_id: i64) -> Result<(), String> {
        self.conn.execute("UPDATE entries SET folder_id = ?1 WHERE id = ?2", params![new_folder_id, id]).map_err(err)?;
        Ok(())
    }

    /// Moves the entry to the trash; it can be restored for 30 days.
    pub fn delete_entry(&self, id: i64) -> Result<(), String> {
        self.conn.execute("UPDATE entries SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL", params![now_unix() as i64, id]).map_err(err)?;
        Ok(())
    }

    pub fn restore_entry(&self, id: i64) -> Result<(), String> {
        self.conn.execute("UPDATE entries SET deleted_at = NULL WHERE id = ?1", params![id]).map_err(err)?;
        Ok(())
    }

    /// Deletes one trashed entry for good, with its history.
    pub fn purge_entry(&self, id: i64) -> Result<(), String> {
        self.conn.execute("DELETE FROM entries WHERE id = ?1 AND deleted_at IS NOT NULL", params![id]).map_err(err)?;
        Ok(())
    }

    pub fn empty_trash(&self) -> Result<usize, String> {
        self.conn.execute("DELETE FROM entries WHERE deleted_at IS NOT NULL", []).map_err(err)
    }

    pub(crate) fn purge_expired_trash(&self) -> Result<(), String> {
        let cutoff = now_unix().saturating_sub(TRASH_DAYS * DAY) as i64;
        self.conn.execute("DELETE FROM entries WHERE deleted_at IS NOT NULL AND deleted_at < ?1", params![cutoff]).map_err(err)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn entry_exists(&self, id: i64) -> Result<bool, String> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.query_row("SELECT 1 FROM entries WHERE id = ?1", params![id], |_| Ok(())).optional().map_err(err)?.is_some())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::tests::vault;
    use crate::store::ROOT_FOLDER;

    fn data(fields: &[(&str, &str, bool)], notes: &str) -> EntryData {
        let fields = fields.iter().map(|(n, v, s)| Field { name: (*n).into(), value: (*v).into(), secret: *s, changed: None }).collect();
        EntryData { fields, notes: notes.into(), tags: Vec::new() }
    }

    #[test]
    fn an_entry_is_sorted_by_what_its_fields_hold() {
        let card = data(&[("Imię i nazwisko na karcie", "JAN KOWALSKI", false), ("Numer karty", "5105 1051 0510 5100", true), ("Kod CVC/CVV", "123", true)], "");
        assert_eq!(card.kind(), Kind::Card);
        assert_eq!(card.card_face(), Some(CardFace { last4: Some("5100".into()), brand: Some("Mastercard"), holder: Some("JAN KOWALSKI".into()) }));
        let short = data(&[("Numer karty", "4111", true)], "");
        assert_eq!(short.card_face().unwrap().last4, None, "a partial number is not shown at all");

        let identity = data(&[("Imię i nazwisko", "Jan Kowalski", false), ("PESEL", "90010112345", true), ("E-mail", "jan@example.pl", false)], "");
        assert_eq!(identity.kind(), Kind::Identity);
        assert!(!is_password_like(&identity.fields[1]), "a PESEL is not graded as a password");
        let bitwarden = data(&[("firstName", "Jan", false), ("ssn", "123", true), ("username", "jan", false)], "");
        assert_eq!(bitwarden.kind(), Kind::Identity);

        assert_eq!(data(&[("Hasło", "x", true), ("Imię", "Jan", false)], "").kind(), Kind::Login);
        assert_eq!(data(&[("URL", "https://a.pl", false)], "").kind(), Kind::Login);
        assert_eq!(data(&[], "tekst").kind(), Kind::Note);
        assert_eq!(data(&[("Klucz licencyjny", "AAAA-BBBB", true)], "").kind(), Kind::Other);
    }

    pub(crate) fn login(title: &str, user: &str, password: &str) -> EntryInput {
        EntryInput {
            title: title.into(),
            template_id: None,
            fields: vec![
                Field { name: "Nazwa użytkownika".into(), value: user.into(), secret: false, changed: None },
                Field { name: "Hasło".into(), value: password.into(), secret: true, changed: None },
                Field { name: "URL".into(), value: "https://example.org".into(), secret: false, changed: None },
            ],
            notes: String::new(),
            tags: Vec::new(),
        }
    }

    pub(crate) fn add(vault: &Vault, folder: i64, title: &str, password: &str) -> i64 {
        vault.add_entry(folder, login(title, "ja", password)).unwrap()
    }

    #[test]
    fn one_damaged_entry_takes_nothing_else_down() {
        let vault = vault();
        let good = add(&vault, ROOT_FOLDER, "Bank", "Zq8#vT!r2Lm@9wXk");
        let bad = add(&vault, ROOT_FOLDER, "Poczta", "inne-haslo-123");
        vault.conn.execute("UPDATE entries SET encrypted_fields = x'00ff' WHERE id = ?1", params![bad]).unwrap();

        let list = vault.list_structure().unwrap().entries;
        let damaged: Vec<_> = list.iter().map(|e| (e.title.as_str(), e.damaged)).collect();
        assert_eq!(damaged, [("Bank", false), ("Poczta", true)]);
        assert_eq!(vault.entry_detail(bad, true).err().as_deref(), Some(DAMAGED));
        assert_eq!(vault.entry_detail(good, true).unwrap().data.fields[1].value, "Zq8#vT!r2Lm@9wXk");
        vault.security_audit().unwrap();
        let dump = vault.dump().unwrap();
        assert_eq!((dump.entries.len(), dump.skipped), (1, 1), "the backup keeps the rest and says what it left out");
        vault.delete_entry(bad).unwrap();
        assert!(vault.list_structure().unwrap().entries.iter().all(|e| !e.damaged), "and it can be thrown away");
    }

    pub(crate) fn add_with_template(vault: &Vault, folder: i64, title: &str, template_id: Option<i64>) -> i64 {
        let input = EntryInput {
            title: title.into(),
            template_id,
            fields: vec![Field { name: "Token".into(), value: "abc".into(), secret: true, changed: None }],
            notes: String::new(),
            tags: Vec::new(),
        };
        vault.add_entry(folder, input).unwrap()
    }

    #[test]
    fn a_0_1_0_entry_reads_with_its_templates_order_and_secrets() {
        let template = vec![
            TemplateField { name: "Nazwa użytkownika".into(), secret: false },
            TemplateField { name: "Hasło".into(), secret: true },
            TemplateField { name: "URL".into(), secret: false },
        ];
        let plain = r#"{"URL":"https://a.pl","Hasło":"x","Nazwa użytkownika":"kosma","Klucz API":"k"}"#.as_bytes();
        let data = EntryData::decode(plain, Some(&template)).unwrap();
        let names: Vec<&str> = data.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Nazwa użytkownika", "Hasło", "URL", "Klucz API"]);
        assert!(data.fields[1].secret && data.fields[3].secret && !data.fields[0].secret);
        assert_eq!(data.value_of(Role::Username), Some("kosma"));
    }

    #[test]
    fn the_list_carries_login_and_address_but_no_secret() {
        let vault = vault();
        let mut input = login("Poczta", "kosma@example.org", "tajne-hasło-123");
        input.tags = vec![" praca ".into(), "Praca".into(), "".into()];
        vault.add_entry(ROOT_FOLDER, input).unwrap();
        let structure = vault.list_structure().unwrap();
        let entry = &structure.entries[0];
        assert_eq!(entry.username.as_deref(), Some("kosma@example.org"));
        assert_eq!(entry.url.as_deref(), Some("https://example.org"));
        assert_eq!(entry.tags, ["praca"], "trimmed and deduplicated");
        assert!(entry.has_password);
        assert!(!serde_json::to_string(&structure).unwrap().contains("tajne-hasło-123"));
    }

    #[test]
    fn a_changed_password_goes_to_the_history() {
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Bank", "pierwsze-hasło");
        let first = vault.entry_detail(id, true).unwrap().data.fields[1].changed;
        vault.update_entry(id, login("Bank", "ja", "pierwsze-hasło")).unwrap();
        assert_eq!(vault.entry_detail(id, true).unwrap().data.fields[1].changed, first, "an unchanged password keeps its time");
        assert!(vault.entry_history(id).unwrap().is_empty());

        vault.update_entry(id, login("Bank", "nowy-login", "drugie-hasło")).unwrap();
        let history = vault.entry_history(id).unwrap();
        assert_eq!(history.len(), 1, "a changed login is not a secret and is not kept");
        assert_eq!((history[0].field.as_str(), history[0].value.as_str()), ("Hasło", "pierwsze-hasło"));
        assert_eq!(vault.entry_detail(id, true).unwrap().history, 1);
    }

    #[test]
    fn the_history_keeps_only_the_newest_values() {
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Bank", "hasło-0");
        for i in 1..=(HISTORY_PER_FIELD + 5) {
            vault.update_entry(id, login("Bank", "ja", &format!("hasło-{i}"))).unwrap();
        }
        let history = vault.entry_history(id).unwrap();
        assert_eq!(history.len() as i64, HISTORY_PER_FIELD);
        assert_eq!(history[0].value, format!("hasło-{}", HISTORY_PER_FIELD + 4));
    }

    #[test]
    fn the_trash_restores_purges_and_forgets_after_thirty_days() {
        let vault = vault();
        let keep = add(&vault, ROOT_FOLDER, "Zostaje", "a-b-c-d-e-f");
        let old = add(&vault, ROOT_FOLDER, "Stary", "a-b-c-d-e-f");
        vault.delete_entry(keep).unwrap();
        vault.delete_entry(old).unwrap();
        vault.conn.execute("UPDATE entries SET deleted_at = 1 WHERE id = ?1", params![old]).unwrap();
        vault.purge_expired_trash().unwrap();
        assert!(!vault.entry_exists(old).unwrap());
        assert_eq!(vault.list_structure().unwrap().trash.len(), 1);
        vault.restore_entry(keep).unwrap();
        assert_eq!(vault.list_structure().unwrap().entries.len(), 1);
        vault.delete_entry(keep).unwrap();
        assert_eq!(vault.empty_trash().unwrap(), 1);
        assert!(!vault.entry_exists(keep).unwrap());
    }

    #[test]
    fn blank_rows_are_dropped_and_bad_ones_refused() {
        let vault = vault();
        let mut input = login("X", "ja", "pw");
        input.fields.push(Field { name: " ".into(), value: String::new(), secret: false, changed: None });
        let id = vault.add_entry(ROOT_FOLDER, input).unwrap();
        assert_eq!(vault.entry_detail(id, true).unwrap().data.fields.len(), 3);
        let mut unnamed = login("X", "ja", "pw");
        unnamed.fields.push(Field { name: "".into(), value: "v".into(), secret: false, changed: None });
        assert!(vault.add_entry(ROOT_FOLDER, unnamed).is_err());
        let mut twice = login("X", "ja", "pw");
        twice.fields.push(Field { name: "hasło".into(), value: "v".into(), secret: true, changed: None });
        assert!(vault.add_entry(ROOT_FOLDER, twice).is_err());
        assert!(vault.add_entry(ROOT_FOLDER, login("  ", "ja", "pw")).is_err(), "a title is required");
    }

    #[test]
    fn favourites_and_last_use_are_kept() {
        let vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Poczta", "pw-pw-pw-pw");
        assert!(vault.list_structure().unwrap().entries[0].last_used.is_none());
        vault.set_favorite(id, true).unwrap();
        vault.get_entry(id).unwrap();
        let entry = &vault.list_structure().unwrap().entries[0];
        assert!(entry.favorite);
        assert!(entry.last_used.is_some());
    }

    #[test]
    fn an_opened_entry_holds_its_secrets_back_until_each_is_asked_for() {
        let mut vault = vault();
        let id = add(&vault, ROOT_FOLDER, "Poczta", "pw-pw-pw-pw");
        let shown = vault.get_entry(id).unwrap();
        assert_eq!(shown.hidden, vec!["Hasło".to_string()]);
        assert!(shown.data.fields.iter().all(|f| f.value != "pw-pw-pw-pw"));
        assert_eq!(shown.data.fields[0].value, "ja", "a login is not a secret");
        assert_eq!(vault.reveal(id, &Part::Field("Hasło".into()), false).unwrap(), "pw-pw-pw-pw");
        assert_eq!(vault.reveal(id, &Part::Username, true).unwrap(), "ja");
        assert!(vault.reveal(id, &Part::Field("PIN".into()), false).is_err());
        assert_eq!(vault.edit_entry(id).unwrap().data.fields[1].value, "pw-pw-pw-pw", "editing gets it whole");

        let note = vault.add_entry(ROOT_FOLDER, EntryInput { title: "Szyfr".into(), template_id: None, fields: vec![], notes: "tajny tekst".into(), tags: vec![] }).unwrap();
        let shown = vault.get_entry(note).unwrap();
        assert!(shown.note && shown.notes_hidden && shown.data.notes.is_empty());
        assert_eq!(vault.reveal(note, &Part::Main, true).unwrap(), "tajny tekst");
    }
}
