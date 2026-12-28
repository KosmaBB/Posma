//! The SSH agent: a Unix socket (`SSH_AUTH_SOCK=$XDG_RUNTIME_DIR/posma-ssh-agent.sock`)
//! that offers the vault's Ed25519, ECDSA and RSA keys to `ssh`, `git` and the like. The private
//! key never leaves the vault process: a program sends data, the vault signs it,
//! and every single signature waits for a click in a system dialog and goes
//! through the theft guard (source "agent"). A locked vault offers no keys.
//! Linux and macOS; Windows has no Unix socket for ssh to use.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::vault::{request, VaultState};

const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
/// A real request is a few hundred bytes; the cap keeps a stray program from making us read for ever.
const MAX_MESSAGE: usize = 256 * 1024;

fn socket_path() -> std::io::Result<std::path::PathBuf> {
    let var = if cfg!(target_os = "macos") { "TMPDIR" } else { "XDG_RUNTIME_DIR" };
    let dir = std::env::var_os(var).ok_or_else(|| std::io::Error::other(format!("brak zmiennej {var}, więc nie ma prywatnego miejsca na gniazdo agenta")))?;
    Ok(std::path::PathBuf::from(dir).join("posma-ssh-agent.sock"))
}

/// `string` of the agent protocol: a u32 length, then the bytes.
fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// The next `string` of `body` from `at`, and where it ends.
fn take(body: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let len = u32::from_be_bytes(body.get(at..at + 4)?.try_into().ok()?) as usize;
    let end = (at + 4).checked_add(len)?;
    Some((body.get(at + 4..end)?, end))
}

/// What the vault offers: (title, public blob) of each key. Empty when it is locked or shut.
async fn keys(app: &AppHandle) -> Vec<(String, Vec<u8>)> {
    let state = app.state::<VaultState>();
    let Ok(answer) = request(app, &state, json!({ "cmd": "ssh_keys" }), "agent").await else { return Vec::new() };
    answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| Some((k["title"].as_str()?.to_owned(), B64.decode(k["blob"].as_str()?).ok()?)))
        .collect()
}

fn identities(listed: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![IDENTITIES_ANSWER];
    out.extend_from_slice(&(listed.len() as u32).to_be_bytes());
    for (title, blob) in listed {
        put(&mut out, blob);
        put(&mut out, title.as_bytes());
    }
    out
}

/// The answer to one message, or a failure (which is also what a refused signature gets).
async fn answer(app: &AppHandle, body: &[u8]) -> Vec<u8> {
    match body.first() {
        Some(&REQUEST_IDENTITIES) => identities(&keys(app).await),
        Some(&SIGN_REQUEST) => sign(app, body).await.unwrap_or_else(|| vec![FAILURE]),
        _ => vec![FAILURE],
    }
}

async fn sign(app: &AppHandle, body: &[u8]) -> Option<Vec<u8>> {
    let (blob, next) = take(body, 1)?;
    let (data, end) = take(body, next)?;
    let flags = u32::from_be_bytes(body.get(end..end + 4)?.try_into().ok()?);
    let title = keys(app).await.into_iter().find(|(_, b)| b == blob)?.0;
    let text = format!("Program prosi o podpis kluczem SSH „{title}”.\n\nPodpisać? Jeśli to nie ty go uruchomiłeś, odmów.");
    let asking = app.clone();
    let allowed = tauri::async_runtime::spawn_blocking(move || {
        asking.dialog().message(text).title("POSMA · agent SSH").kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::OkCancelCustom("Podpisz".into(), "Odmów".into())).blocking_show()
    })
    .await
    .ok()?;
    if !allowed {
        return None;
    }
    let state = app.state::<VaultState>();
    let signed = request(app, &state, json!({ "cmd": "ssh_sign", "key": B64.encode(blob), "data": B64.encode(data), "flags": flags }), "agent").await.ok()?;
    let wire = B64.decode(signed["data"].as_str().filter(|_| signed["ok"] == Value::Bool(true))?).ok()?;
    let mut out = vec![SIGN_RESPONSE];
    put(&mut out, &wire);
    Some(out)
}

async fn serve(app: AppHandle, mut stream: UnixStream) -> std::io::Result<()> {
    loop {
        let mut len = [0u8; 4];
        if stream.read_exact(&mut len).await.is_err() {
            return Ok(());
        }
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_MESSAGE {
            return Ok(());
        }
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body).await?;
        let reply = answer(&app, &body).await;
        stream.write_all(&(reply.len() as u32).to_be_bytes()).await?;
        stream.write_all(&reply).await?;
    }
}

async fn listen(app: AppHandle) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = socket_path()?;
    // A socket that answers is another POSMA's; one that does not was left by a crash.
    if UnixStream::connect(&path).await.is_ok() {
        return Err(std::io::Error::other("gniazdo agenta SSH ma już inna kopia POSMA"));
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    loop {
        let (stream, _) = listener.accept().await?;
        tauri::async_runtime::spawn(serve(app.clone(), stream));
    }
}

/// At start. A failure (no runtime dir, another copy running) only means no agent.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = listen(app).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_round_trip_and_a_cut_one_is_refused() {
        let mut out = Vec::new();
        put(&mut out, b"abc");
        put(&mut out, b"");
        let (first, next) = take(&out, 0).unwrap();
        assert_eq!((first, take(&out, next).unwrap().0), (&b"abc"[..], &b""[..]));
        assert!(take(&out[..5], 0).is_none(), "a string cut short");
        assert!(take(&[0xff; 4], 0).is_none(), "a length longer than the message");
    }

    #[test]
    fn identities_list_each_key_with_its_title() {
        let reply = identities(&[("Serwer".into(), vec![1, 2, 3])]);
        assert_eq!((reply[0], u32::from_be_bytes(reply[1..5].try_into().unwrap())), (IDENTITIES_ANSWER, 1));
        let (blob, next) = take(&reply, 5).unwrap();
        assert_eq!((blob, take(&reply, next).unwrap().0), (&[1u8, 2, 3][..], &b"Serwer"[..]));
    }
}
