//! Remembers SSH host keys, and RDP and VNC certificates, that the user has accepted.

use std::{collections::BTreeMap, sync::Mutex};

use tauri::Manager;

use crate::{
    session::{route::Place, SessionIo},
    store::Store,
};

const FILE: &str = "trusted-hosts.json";

/// Serialises read-modify-write of the file between sessions.
#[derive(Default)]
pub struct TrustLock(Mutex<()>);

fn key(protocol: &str, place: &Place) -> String {
    let mut key = format!(
        "{protocol}://{}:{}",
        place.host.to_ascii_lowercase(),
        place.port
    );
    for jump in &place.via {
        key += &format!(" via {}", jump.to_ascii_lowercase());
    }
    key
}

/// True if `fingerprint` is already trusted for this server, or the user accepts it now.
pub async fn verify(
    io: &SessionIo,
    protocol: &str,
    place: &Place,
    fingerprint: &str,
) -> Result<bool, String> {
    let key = key(protocol, place);
    let Place { host, port, via } = place;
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
            match via.last() {
                Some(jump) => format!(
                    "This is the first time you've connected to {host}:{port} through {jump}."
                ),
                None => format!("This is the first time you've connected to {host}:{port}."),
            },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_address_behind_a_jump_host_is_another_server() {
        let mut place = Place {
            host: "Localhost".into(),
            port: 22,
            via: Vec::new(),
        };
        // As saved before there were jump hosts.
        assert_eq!(key("ssh", &place), "ssh://localhost:22");
        place.via = vec!["Bastion:22".into(), "inner:22".into()];
        assert_eq!(
            key("ssh", &place),
            "ssh://localhost:22 via bastion:22 via inner:22"
        );
    }
}
