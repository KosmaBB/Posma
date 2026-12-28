//! SSH keys kept as vault entries: made here (Ed25519) or read from an
//! OpenSSH private key file, and written back out to a file when a program
//! needs one. An entry holds the private key (secret), the public key and
//! its fingerprint, so search, favourites, history, backups and the export
//! treat it like any other entry. An agent that hands keys straight to the
//! terminal may come later.

use std::path::{Path, PathBuf};

use ssh_key::getrandom::SysRng;
use ssh_key::rand_core::UnwrapErr;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Serialize;
use signature::Signer;
use ssh_key::{Algorithm, HashAlg, Kdf, LineEnding, PrivateKey, PublicKey, Signature};
use zeroize::Zeroizing;

use crate::access::Action;
use crate::entries::{EntryInput, Field};
use crate::store::{err, Vault};
use crate::transfer::write_private;

pub const TEMPLATE: &str = "Klucz SSH";
const PRIVATE: &str = "Klucz prywatny";
const PUBLIC: &str = "Klucz publiczny";
const FINGERPRINT: &str = "Odcisk";
/// What the frontend waits for to ask for the key file's passphrase.
pub const PASSPHRASE_NEEDED: &str = "passphrase_needed";
/// A private key file is a few kilobytes; anything far bigger is not one.
const MAX_FILE: u64 = 64 * 1024;
/// bcrypt rounds of a passphrase-protected file: ssh-keygen uses 16 and `-a`
/// raises it. A crafted file could ask for billions and hang the vault.
const MAX_ROUNDS: u32 = 1024;

/// What the SSH agent may learn of a key: no secret in it.
#[derive(Serialize, Debug)]
pub struct AgentKey {
    pub id: i64,
    pub title: String,
    pub blob: String,
}

/// What the agent signs with: the same key types ssh-keygen makes by default.
fn agent_algorithm(algorithm: &Algorithm) -> bool {
    matches!(algorithm, Algorithm::Ed25519 | Algorithm::Rsa { .. } | Algorithm::Ecdsa { .. })
}

pub fn is_private_key(value: &str) -> bool {
    value.trim_start().starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
}

/// "ssh-ed25519 AAAA… comment": a public key, as the UI tells one too.
pub fn is_public_key(value: &str) -> bool {
    ["ssh-", "ecdsa-", "sk-"].iter().any(|p| value.starts_with(p)) && value.split_whitespace().nth(1).is_some()
}

fn pub_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pub");
    PathBuf::from(name)
}

impl Vault {
    /// A new Ed25519 key as an entry in `folder_id`.
    pub fn ssh_generate(&self, folder_id: i64, title: &str, comment: &str) -> Result<i64, String> {
        self.require_key()?;
        let mut key = PrivateKey::random(&mut UnwrapErr(SysRng), Algorithm::Ed25519).map_err(err)?;
        key.set_comment(comment.trim());
        self.add_ssh_entry(folder_id, title, &key)
    }

    /// An existing OpenSSH private key file as an entry. A passphrase-protected
    /// file is opened with `passphrase` and stored open: the vault is its lock now.
    pub fn ssh_import(&self, folder_id: i64, title: &str, path: &Path, passphrase: Option<&str>) -> Result<i64, String> {
        self.require_key()?;
        let meta = std::fs::metadata(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return Err("to nie wygląda na plik klucza SSH".into());
        }
        let text = Zeroizing::new(std::fs::read(path).map_err(|e| format!("nie da się odczytać pliku: {e}"))?);
        let key = PrivateKey::from_openssh(&*text).map_err(|_| {
            "to nie jest klucz prywatny OpenSSH (zaczyna się od „-----BEGIN OPENSSH PRIVATE KEY-----”); klucz w starszym formacie zamienisz poleceniem ssh-keygen -p -f <plik>".to_string()
        })?;
        let key = if key.is_encrypted() {
            let Some(passphrase) = passphrase.filter(|p| !p.is_empty()) else { return Err(PASSPHRASE_NEEDED.into()) };
            if let Kdf::Bcrypt { rounds, .. } = key.kdf() {
                if *rounds > MAX_ROUNDS {
                    return Err(format!("ten plik każe liczyć hasło {rounds} razy (zwykle 16) — nie otworzę go"));
                }
            }
            key.decrypt(passphrase).map_err(|_| "złe hasło klucza".to_string())?
        } else {
            key
        };
        let title = match title.trim() {
            "" if !key.comment().as_str_lossy().trim().is_empty() => key.comment().as_str_lossy().trim().to_string(),
            "" => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| TEMPLATE.into()),
            given => given.to_string(),
        };
        self.add_ssh_entry(folder_id, &title, &key)
    }

    /// The entry's private key to `path`, readable only by the user, and its
    /// public key next to it as `path.pub`. With a passphrase the file is
    /// encrypted the way ssh-keygen does it.
    pub fn ssh_save(&mut self, id: i64, path: &Path, passphrase: Option<&str>) -> Result<(), String> {
        let entry = self.entry_detail(id, true)?;
        let pem = entry.data.fields.iter().find(|f| is_private_key(&f.value)).ok_or("w tym wpisie nie ma klucza prywatnego SSH")?;
        self.release(id, &entry.title, &pem.name, Action::File)?;
        let mut key = PrivateKey::from_openssh(&pem.value).map_err(|_| "klucz prywatny w tym wpisie jest niepełny albo zmieniony ręcznie".to_string())?;
        // Before encrypting: an encrypted key keeps its comment in the encrypted part, so its public half comes out without one.
        let public = key.public_key().to_openssh().map_err(err)?;
        if let Some(passphrase) = passphrase.filter(|p| !p.is_empty()) {
            key = key.encrypt(&mut SysRng, passphrase).map_err(err)?;
        }
        write_private(path, key.to_openssh(LineEnding::LF).map_err(err)?.as_bytes())?;
        write_private(&pub_path(path), format!("{public}\n").as_bytes())
    }

    /// The keys the agent may offer (Ed25519, ECDSA, RSA): id, title and the public key's wire blob (base64). No secrets.
    pub fn ssh_keys(&self) -> Result<Vec<AgentKey>, String> {
        Ok(self
            .live_entries()?
            .into_iter()
            .filter_map(|(row, data)| {
                let data = data.ok()?;
                let public = PublicKey::from_openssh(&data.fields.iter().find(|f| f.name == PUBLIC)?.value).ok()?;
                if !agent_algorithm(&public.algorithm()) || !data.fields.iter().any(|f| is_private_key(&f.value)) {
                    return None;
                }
                Some(AgentKey { id: row.id, title: row.title, blob: B64.encode(public.to_bytes().ok()?) })
            })
            .collect())
    }

    /// A signature of `data` (base64) by the key whose public blob is `key` (base64), as the agent protocol wants it:
    /// the signature's own wire encoding, base64. Goes through the theft guard like any secret leaving.
    pub fn ssh_sign(&mut self, key: &str, data: &str, flags: u32) -> Result<String, String> {
        let data = B64.decode(data).map_err(|_| "dane do podpisu są uszkodzone".to_string())?;
        let found = self.ssh_keys()?.into_iter().find(|k| k.blob == key).ok_or("tego klucza nie ma w sejfie")?;
        let entry = self.entry_detail(found.id, true)?;
        let pem = entry.data.fields.iter().find(|f| is_private_key(&f.value)).ok_or("w tym wpisie nie ma klucza prywatnego SSH")?;
        self.release(found.id, &entry.title, &pem.name, Action::Sign)?;
        let private = PrivateKey::from_openssh(&pem.value).map_err(|_| "klucz prywatny w tym wpisie jest niepełny albo zmieniony ręcznie".to_string())?;
        let signature: Signature = match private.key_data().rsa() {
            // SSH_AGENT_RSA_SHA2_512 = 4, _256 = 2; plain ssh-rsa (SHA-1) is broken and not offered.
            Some(rsa) => {
                let hash = if flags & 4 != 0 { HashAlg::Sha512 } else if flags & 2 != 0 { HashAlg::Sha256 } else { return Err("klucz RSA podpisuje tylko SHA-256 albo SHA-512".into()) };
                (rsa, Some(hash)).try_sign(&data).map_err(err)?
            }
            None => private.try_sign(&data).map_err(err)?,
        };
        let name = signature.algorithm().to_string();
        let bytes = signature.as_bytes();
        // string format, string blob: what SSH_AGENT_SIGN_RESPONSE carries.
        let mut wire = Vec::with_capacity(name.len() + bytes.len() + 8);
        for part in [name.as_bytes(), bytes] {
            wire.extend_from_slice(&(part.len() as u32).to_be_bytes());
            wire.extend_from_slice(part);
        }
        Ok(B64.encode(wire))
    }

    fn add_ssh_entry(&self, folder_id: i64, title: &str, key: &PrivateKey) -> Result<i64, String> {
        let field = |name: &str, value: String, secret: bool| Field { name: name.into(), value, secret, changed: None };
        let fields = vec![
            field(PRIVATE, key.to_openssh(LineEnding::LF).map_err(err)?.to_string(), true),
            field(PUBLIC, key.public_key().to_openssh().map_err(err)?, false),
            field(FINGERPRINT, key.fingerprint(HashAlg::Sha256).to_string(), false),
        ];
        let title = if title.trim().is_empty() { TEMPLATE } else { title.trim() };
        self.add_entry(folder_id, EntryInput { title: title.into(), template_id: self.template_id_by_name(TEMPLATE)?, fields, notes: String::new(), tags: Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::vault;
    use crate::store::ROOT_FOLDER;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("posma-ssh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_made_key_is_a_whole_entry_the_audit_leaves_alone() {
        let vault = vault();
        let id = vault.ssh_generate(ROOT_FOLDER, "Serwer", "ja@laptop").unwrap();
        let entry = vault.entry_detail(id, true).unwrap();
        assert_eq!(entry.template_id, vault.template_id_by_name(TEMPLATE).unwrap());
        let [private, public, fingerprint] = &entry.data.fields[..] else { panic!("three fields") };
        let key = PrivateKey::from_openssh(&private.value).unwrap();
        assert!(private.secret && key.algorithm() == Algorithm::Ed25519);
        assert!(public.value.starts_with("ssh-ed25519 ") && public.value.ends_with(" ja@laptop"));
        assert_eq!(fingerprint.value, key.fingerprint(HashAlg::Sha256).to_string());
        assert!(vault.list_structure().unwrap().entries[0].ssh);
        assert_eq!(vault.security_audit().unwrap().checked, 0, "a private key is not a password to judge");
    }

    #[test]
    fn the_agent_signs_for_a_listed_key_and_for_no_other() {
        use signature::Verifier;
        let mut vault = vault();
        vault.ssh_generate(ROOT_FOLDER, "Serwer", "ja@laptop").unwrap();
        let keys = vault.ssh_keys().unwrap();
        assert_eq!(keys.len(), 1);
        assert!(!format!("{keys:?}").contains("PRIVATE"), "the list carries no secret");

        let signed = B64.decode(vault.ssh_sign(&keys[0].blob, &B64.encode(b"challenge"), 0).unwrap()).unwrap();
        let part = |at: usize| {
            let len = u32::from_be_bytes(signed[at..at + 4].try_into().unwrap()) as usize;
            (&signed[at + 4..at + 4 + len], at + 4 + len)
        };
        let (format, next) = part(0);
        let (blob, end) = part(next);
        assert_eq!((format, end), (&b"ssh-ed25519"[..], signed.len()));
        let signature = Signature::new(Algorithm::Ed25519, blob.to_vec()).unwrap();
        let public = PublicKey::from_bytes(&B64.decode(&keys[0].blob).unwrap()).unwrap();
        assert!(Verifier::verify(&public, b"challenge", &signature).is_ok());
        assert!(vault.ssh_sign(&B64.encode(b"not a key"), &B64.encode(b"x"), 0).is_err());
    }

    #[test]
    fn the_agent_signs_with_ecdsa_and_rsa_keys_as_ssh_expects() {
        use signature::Verifier;
        use ssh_key::{private::RsaKeypair, EcdsaCurve};
        let mut vault = vault();
        let mut rng = UnwrapErr(SysRng);
        let ecdsa = PrivateKey::random(&mut rng, Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
        let rsa = PrivateKey::from(RsaKeypair::random(&mut rng, 2048).unwrap());
        vault.add_ssh_entry(ROOT_FOLDER, "ecdsa", &ecdsa).unwrap();
        vault.add_ssh_entry(ROOT_FOLDER, "rsa", &rsa).unwrap();
        let keys = vault.ssh_keys().unwrap();
        assert_eq!(keys.len(), 2);
        for (key, flags, format) in [(&ecdsa, 0, "ecdsa-sha2-nistp256"), (&rsa, 2, "rsa-sha2-256"), (&rsa, 4, "rsa-sha2-512")] {
            let blob = B64.encode(key.public_key().to_bytes().unwrap());
            let signed = B64.decode(vault.ssh_sign(&blob, &B64.encode(b"challenge"), flags).unwrap()).unwrap();
            let name_len = u32::from_be_bytes(signed[..4].try_into().unwrap()) as usize;
            let (name, rest) = signed[4..].split_at(name_len);
            assert_eq!(name, format.as_bytes());
            let data_len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            assert_eq!(rest.len(), 4 + data_len, "one string after the format, nothing else");
            let signature = Signature::new(
                match format {
                    "rsa-sha2-256" => Algorithm::Rsa { hash: Some(HashAlg::Sha256) },
                    "rsa-sha2-512" => Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
                    other => Algorithm::new(other).unwrap(),
                },
                rest[4..].to_vec(),
            )
            .unwrap();
            assert!(Verifier::verify(key.public_key(), b"challenge", &signature).is_ok(), "{format} verifies");
        }
        assert!(vault.ssh_sign(&B64.encode(rsa.public_key().to_bytes().unwrap()), &B64.encode(b"x"), 0).is_err(), "plain ssh-rsa (SHA-1) is refused");
    }

    #[test]
    fn a_saved_key_comes_back_with_its_passphrase_and_only_with_it() {
        let mut vault = vault();
        let dir = dir("roundtrip");
        let id = vault.ssh_generate(ROOT_FOLDER, "Serwer", "ja@laptop").unwrap();
        let file = dir.join("id_ed25519");
        vault.ssh_save(id, &file, Some("tajne haslo")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let public = std::fs::read_to_string(pub_path(&file)).unwrap();
        assert!(PrivateKey::from_openssh(std::fs::read(&file).unwrap()).unwrap().is_encrypted());

        assert_eq!(vault.ssh_import(ROOT_FOLDER, "", &file, None).err().as_deref(), Some(PASSPHRASE_NEEDED));
        assert!(vault.ssh_import(ROOT_FOLDER, "", &file, Some("inne")).is_err());
        let again = vault.ssh_import(ROOT_FOLDER, "", &file, Some("tajne haslo")).unwrap();
        let entry = vault.entry_detail(again, true).unwrap();
        assert_eq!(entry.title, "ja@laptop", "named after the key's comment");
        assert_eq!(format!("{}\n", entry.data.fields[1].value), public);
        assert!(!PrivateKey::from_openssh(&entry.data.fields[0].value).unwrap().is_encrypted(), "stored open: the vault is its lock");

        std::fs::write(dir.join("notatki.txt"), "to nie klucz").unwrap();
        assert!(vault.ssh_import(ROOT_FOLDER, "", &dir.join("notatki.txt"), None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
