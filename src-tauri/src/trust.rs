//! Remembers SSH host keys and RDP certificates the user has accepted.

use std::{collections::BTreeMap, sync::Mutex};

use tauri::Manager;

use crate::{session::SessionIo, store::Store};

const FILE: &str = "trusted-hosts.json";

/// Serialises read-modify-write of the file between sessions.
#[derive(Default)]
pub struct TrustLock(Mutex<()>);

/// True if `fingerprint` is already trusted for this host, or the user accepts it now.
pub async fn verify(
    io: &SessionIo,
    protocol: &str,
    host: &str,
    port: u16,
    fingerprint: &str,
) -> Result<bool, String> {
    let key = format!("{protocol}://{}:{port}", host.to_ascii_lowercase());
    let known: BTreeMap<String, String> = io.app.state::<Store>().load(FILE)?.unwrap_or_default();
    let previous = known.get(&key);
    if previous.is_some_and(|p| p == fingerprint) {
        return Ok(true);
    }

    let changed = previous.is_some();
    let (title, message) = if changed {
        (
            "This server's identity has changed",
            format!(
                "{host} is not presenting the identity you trusted before. The server may have been \
                 rebuilt, or someone may be intercepting the connection."
            ),
        )
    } else {
        (
            "Trust this server?",
            format!("This is the first time you've connected to {host}:{port}."),
        )
    };
    if !io.ask_trust(title, message, fingerprint, changed).await {
        return Ok(false);
    }

    let lock = io.app.state::<TrustLock>();
    let _guard = lock.0.lock().unwrap();
    let store = io.app.state::<Store>();
    let mut known: BTreeMap<String, String> = store.load(FILE)?.unwrap_or_default();
    known.insert(key, fingerprint.to_owned());
    store.save(FILE, &known)?;
    Ok(true)
}
