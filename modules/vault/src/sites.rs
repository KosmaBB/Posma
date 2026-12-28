//! Logins for the page in a browser tab: which entries belong to it, the
//! login and password of one of them, and a login typed on a page saved
//! back. The browser extension reaches these through the core
//! (core/src-tauri/src/browser.rs) and never lists the vault: it learns the
//! logins of the one site it is on, and a password only when it fills it.

use rusqlite::params;
use serde::Serialize;

use crate::access::Action;
use crate::entries::{role_of, EntryInput, Field, Kind, Part, Role};
use crate::store::{err, now_unix, Vault, ROOT_FOLDER};

/// A page or a saved address: scheme (None when the address had none), host,
/// and the registrable domain logins are matched by ("login.ipko.pl" → "ipko.pl").
#[derive(Debug, PartialEq)]
struct Site {
    https: Option<bool>,
    host: String,
    domain: String,
}

fn site_of(url: &str) -> Option<Site> {
    let url = url.trim();
    let scheme_like = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let (https, rest) = match url.split_once("://").filter(|(scheme, _)| scheme_like(scheme)) {
        Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
            "https" => (Some(true), rest),
            "http" => (Some(false), rest),
            _ => return None,
        },
        // "mailto:…", "javascript:…": a colon not followed by a port is a scheme, not a host.
        None if !url.starts_with('[') && url.split(['/', '?', '#']).next().and_then(|head| head.split_once(':')).is_some_and(|(_, after)| !after.starts_with(|c: char| c.is_ascii_digit())) => return None,
        None => (None, url),
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host_port.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => host_port.split(':').next()?,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c == '\\') {
        return None;
    }
    let domain = if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        host.clone()
    } else {
        // None for a bare public suffix ("co.uk", "github.io"): it is nobody's site.
        psl::domain_str(&host)?.to_owned()
    };
    Some(Site { https, host, domain })
}

/// May a login saved for `saved` fill `page`? Same registrable domain, and
/// never a page over plain http with a login saved for https.
fn fits(saved: &Site, page: &Site) -> bool {
    saved.domain == page.domain && !(saved.https == Some(true) && page.https == Some(false))
}

fn page_of(url: &str) -> Result<Site, String> {
    site_of(url).filter(|s| s.https.is_some()).ok_or_else(|| "to nie jest adres strony (http albo https)".into())
}

#[derive(Serialize, Debug)]
pub struct SiteLogin {
    pub id: i64,
    pub title: String,
    pub username: Option<String>,
    /// Saved for this very host, not only for its domain.
    pub exact: bool,
}

#[derive(Serialize, Debug)]
pub struct Credentials {
    pub username: Option<String>,
    pub password: String,
}

/// A card or an identity the extension may offer on any page; no values.
#[derive(Serialize, Debug)]
pub struct FormEntry {
    pub id: i64,
    pub title: String,
    pub kind: Kind,
    pub last4: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SaveStatus {
    Created,
    Updated,
    Unchanged,
}

#[derive(Serialize, Debug)]
pub struct Saved {
    pub id: i64,
    pub status: SaveStatus,
}

impl Vault {
    /// The logins that may fill `url`, no secrets: this host's first, then favourites, then the latest used.
    pub fn site_logins(&self, url: &str) -> Result<Vec<SiteLogin>, String> {
        let page = page_of(url)?;
        let mut found: Vec<(SiteLogin, bool, Option<i64>)> = self
            .live_entries()?
            .into_iter()
            .filter_map(|(row, data)| {
                let data = data.ok()?;
                data.value_of(Role::Password)?;
                let saved = site_of(data.value_of(Role::Url)?)?;
                fits(&saved, &page).then(|| {
                    let login = SiteLogin { id: row.id, title: row.title, username: data.value_of(Role::Username).map(str::to_owned), exact: saved.host == page.host };
                    (login, row.favorite, row.last_used)
                })
            })
            .collect();
        found.sort_by(|a, b| b.0.exact.cmp(&a.0.exact).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));
        Ok(found.into_iter().map(|(login, ..)| login).collect())
    }

    /// The cards and identities (no values), favourites and latest used first.
    pub fn form_entries(&self) -> Result<Vec<FormEntry>, String> {
        let mut found: Vec<(FormEntry, bool, Option<i64>)> = self
            .live_entries()?
            .into_iter()
            .filter_map(|(row, data)| {
                let data = data.ok()?;
                let kind = data.kind();
                matches!(kind, Kind::Card | Kind::Identity).then(|| {
                    let last4 = data.card_face().and_then(|f| f.last4);
                    (FormEntry { id: row.id, title: row.title, kind, last4 }, row.favorite, row.last_used)
                })
            })
            .collect();
        found.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
        Ok(found.into_iter().map(|(entry, ..)| entry).collect())
    }

    /// Every filled field of one card or identity, as name and value; each secret one goes through the theft guard.
    pub fn form_fill(&mut self, id: i64) -> Result<Vec<(String, String)>, String> {
        let key = self.require_key()?;
        let row = self.entry_row(id)?;
        if row.deleted_at.is_some() {
            return Err("ten wpis jest w koszu".into());
        }
        let data = self.decrypt_row(&key, &row, &self.template_fields()?)?;
        if !matches!(data.kind(), Kind::Card | Kind::Identity) {
            return Err("to nie jest karta ani tożsamość".into());
        }
        let fields: Vec<(String, String, bool)> = data.fields.iter().filter(|f| !f.value.is_empty()).map(|f| (f.name.clone(), f.value.clone(), f.secret)).collect();
        for (name, _, secret) in &fields {
            if *secret {
                self.release(id, &row.title, name, Action::Fill)?;
            }
        }
        self.conn.execute("UPDATE entries SET last_used = ?1 WHERE id = ?2", params![now_unix() as i64, id]).map_err(err)?;
        Ok(fields.into_iter().map(|(name, value, _)| (name, value)).collect())
    }

    /// One login's username and password, only for a page it belongs to. Counts as using it.
    pub fn site_fill(&mut self, id: i64, url: &str) -> Result<Credentials, String> {
        let page = page_of(url)?;
        let key = self.require_key()?;
        let row = self.entry_row(id)?;
        if row.deleted_at.is_some() {
            return Err("ten wpis jest w koszu".into());
        }
        let data = self.decrypt_row(&key, &row, &self.template_fields()?)?;
        if !data.value_of(Role::Url).and_then(site_of).is_some_and(|saved| fits(&saved, &page)) {
            return Err("ten login nie należy do tej strony".into());
        }
        let (field, password) = data.part(&Part::Password).ok_or("ten wpis nie ma hasła")?;
        self.release(id, &row.title, &field, Action::Fill)?;
        self.conn.execute("UPDATE entries SET last_used = ?1 WHERE id = ?2", params![now_unix() as i64, id]).map_err(err)?;
        Ok(Credentials { username: data.value_of(Role::Username).map(str::to_owned), password })
    }

    /// A login typed on `url`. The same username on the same site gets the new
    /// password (the old one goes to the history); otherwise a new entry.
    pub fn site_save(&self, url: &str, username: &str, password: &str) -> Result<Saved, String> {
        let page = page_of(url)?;
        let username = username.trim();
        if password.is_empty() {
            return Err("na stronie nie ma wpisanego hasła".into());
        }
        for (row, data) in self.live_entries()? {
            let Ok(data) = data else { continue };
            let same_site = data.value_of(Role::Url).and_then(site_of).is_some_and(|saved| fits(&saved, &page));
            if !same_site || data.value_of(Role::Username).unwrap_or_default() != username {
                continue;
            }
            if data.value_of(Role::Password) == Some(password) {
                return Ok(Saved { id: row.id, status: SaveStatus::Unchanged });
            }
            let mut fields = data.fields;
            match fields.iter_mut().find(|f| role_of(&f.name) == Some(Role::Password)) {
                Some(field) => field.value = password.to_owned(),
                None => fields.push(Field { name: "Hasło".into(), value: password.to_owned(), secret: true, changed: None }),
            }
            self.update_entry(row.id, EntryInput { title: row.title, template_id: row.template_id, fields, notes: data.notes, tags: data.tags })?;
            return Ok(Saved { id: row.id, status: SaveStatus::Updated });
        }
        let field = |name: &str, value: String, secret: bool| Field { name: name.into(), value, secret, changed: None };
        let scheme = if page.https == Some(true) { "https" } else { "http" };
        let fields = vec![
            field("Nazwa użytkownika", username.to_owned(), false),
            field("Hasło", password.to_owned(), true),
            field("URL", format!("{scheme}://{}", page.host), false),
        ];
        let input = EntryInput { title: page.domain, template_id: self.template_id_by_name("Login")?, fields, notes: String::new(), tags: Vec::new() };
        Ok(Saved { id: self.add_entry(ROOT_FOLDER, input)?, status: SaveStatus::Created })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::vault;

    fn site(url: &str) -> Site {
        site_of(url).unwrap_or_else(|| panic!("{url} is a site"))
    }

    #[test]
    fn a_login_fits_its_domain_and_nothing_next_to_it() {
        let saved = site("https://www.ipko.pl/logowanie");
        assert_eq!(saved, Site { https: Some(true), host: "www.ipko.pl".into(), domain: "ipko.pl".into() });
        assert!(fits(&saved, &site("https://login.ipko.pl/?a=1")));
        assert!(fits(&site("IPKO.pl"), &site("https://ipko.pl:443/")), "no scheme, any case, a port");
        assert!(!fits(&saved, &site("https://ipko.pl.evil.com/")));
        assert!(!fits(&saved, &site("https://evil.com/#https://ipko.pl")));
        assert!(!fits(&saved, &site("https://ipko.pl@evil.com/")), "userinfo is not the host");
        assert!(!fits(&saved, &site("http://ipko.pl/")), "an https login never fills a plain http page");
        assert!(!fits(&site("https://a.co.uk"), &site("https://b.co.uk")), "a public suffix is nobody's domain");
        assert!(!fits(&site("https://ja.github.io"), &site("https://ty.github.io")), "nor is a hosting one");
        assert!(site_of("https://co.uk/").is_none());
        assert!(fits(&site("http://192.168.1.1/"), &site("http://192.168.1.1:8080/admin")));
        assert!(!fits(&site("http://192.168.1.1/"), &site("http://192.168.1.10/")));
        assert!(fits(&site("http://localhost:3000"), &site("http://localhost/")));
        assert!(site_of("ftp://ipko.pl").is_none() && site_of("javascript:alert(1)").is_none() && site_of("").is_none());
        assert!(page_of("ipko.pl").is_err(), "a page always has a scheme");
        assert_eq!(site("www.ipko.pl/login?next=https://x").domain, "ipko.pl", "a colon in the path is not a scheme");
    }

    fn login(vault: &Vault, title: &str, user: &str, password: &str, url: &str) -> i64 {
        let field = |name: &str, value: &str, secret| Field { name: name.into(), value: value.into(), secret, changed: None };
        let fields = vec![field("Nazwa użytkownika", user, false), field("Hasło", password, true), field("URL", url, false)];
        vault.add_entry(ROOT_FOLDER, EntryInput { title: title.into(), template_id: None, fields, notes: String::new(), tags: vec![] }).unwrap()
    }

    #[test]
    fn a_page_gets_its_own_logins_and_a_password_only_for_itself() {
        let mut vault = vault();
        let bank = login(&vault, "Bank", "ja", "Zq8#vT!r2Lm@9wXk", "https://www.ipko.pl");
        let exact = login(&vault, "Bank — firma", "firma", "inne-haslo-123", "https://login.ipko.pl");
        let mail = login(&vault, "Poczta", "ja@proton.me", "poczta-haslo", "https://mail.proton.me");
        let gone = login(&vault, "Stary bank", "stary", "stare", "https://ipko.pl");
        vault.delete_entry(gone).unwrap();

        let found = vault.site_logins("https://login.ipko.pl/auth").unwrap();
        assert_eq!(found.iter().map(|l| l.id).collect::<Vec<_>>(), [exact, bank], "this host first, no trash, no other site");
        assert!(found[0].exact && !found[1].exact && found[1].username.as_deref() == Some("ja"));
        assert!(!format!("{found:?}").contains("Zq8#"), "the list carries no password");

        let creds = vault.site_fill(bank, "https://login.ipko.pl/auth").unwrap();
        assert_eq!((creds.username.as_deref(), creds.password.as_str()), (Some("ja"), "Zq8#vT!r2Lm@9wXk"));
        assert!(vault.site_fill(mail, "https://login.ipko.pl/").is_err(), "another site's password is refused");
        assert!(vault.site_fill(bank, "http://login.ipko.pl/").is_err(), "and so is a plain http page");
        assert!(vault.site_fill(gone, "https://ipko.pl/").is_err(), "and a login in the trash");
    }

    #[test]
    fn a_card_is_offered_without_values_and_filled_only_as_a_card() {
        let mut vault = vault();
        let bank = login(&vault, "Bank", "ja", "Zq8#vT!r2Lm@9wXk", "https://www.ipko.pl");
        let field = |name: &str, value: &str, secret: bool| Field { name: name.into(), value: value.into(), secret, changed: None };
        let fields = vec![field("Numer karty", "4111 1111 1111 1111", true), field("CVV", "123", true), field("Imię i nazwisko", "Jan Kowalski", false)];
        let input = EntryInput { title: "Visa".into(), template_id: vault.template_id_by_name("Login").unwrap(), fields, notes: String::new(), tags: Vec::new() };
        let card = vault.add_entry(ROOT_FOLDER, input).unwrap();

        let offered = vault.form_entries().unwrap();
        assert_eq!(offered.iter().map(|e| e.id).collect::<Vec<_>>(), [card], "the login is not a form entry");
        assert_eq!(offered[0].last4.as_deref(), Some("1111"));
        assert!(!format!("{offered:?}").contains("4111"), "the list carries no number");

        let filled = vault.form_fill(card).unwrap();
        assert!(filled.contains(&("CVV".to_owned(), "123".to_owned())));
        assert!(vault.form_fill(bank).is_err(), "a login is not filled as a form");
    }

    #[test]
    fn a_typed_login_is_saved_once_and_a_new_password_keeps_the_old() {
        let mut vault = vault();
        let new = vault.site_save("https://konto.allegro.pl/login?x=1", "ja", "pierwsze-haslo").unwrap();
        assert_eq!(new.status, SaveStatus::Created);
        let entry = vault.entry_detail(new.id, true).unwrap();
        assert_eq!(entry.title, "allegro.pl");
        assert_eq!(entry.data.value_of(Role::Url), Some("https://konto.allegro.pl"));
        assert_eq!(vault.site_logins("https://allegro.pl/").unwrap().len(), 1);

        assert_eq!(vault.site_save("https://allegro.pl/", "ja", "pierwsze-haslo").unwrap().status, SaveStatus::Unchanged);
        let changed = vault.site_save("https://allegro.pl/", "ja", "drugie-haslo").unwrap();
        assert_eq!((changed.id, changed.status), (new.id, SaveStatus::Updated));
        assert_eq!(vault.site_fill(new.id, "https://allegro.pl/").unwrap().password, "drugie-haslo");
        assert_eq!(vault.entry_history(new.id).unwrap()[0].value, "pierwsze-haslo");

        assert_eq!(vault.site_save("https://allegro.pl/", "drugie-konto", "x1").unwrap().status, SaveStatus::Created, "another username is another login");
        assert!(vault.site_save("https://allegro.pl/", "ja", "").is_err());
        assert!(vault.site_save("chrome://settings", "ja", "x").is_err());
    }
}
