//! Folders on this computer that an RDP server may use, chosen for each connection. They are only
//! saved here and never in a shared folder, so nobody else can have this computer's files sent out.

use std::{collections::BTreeMap, path::Path, sync::Mutex};

use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

use crate::{
    model::Node,
    session::{drive::Root, SessionIo},
    store::Store,
    CurrentDocument,
};

const FILE: &str = "folders.json";

/// Serialises read-modify-write of the file.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    path: String,
    #[serde(default)]
    read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// The server they were chosen for.
    server: String,
    folders: Vec<Folder>,
}

type Entries = BTreeMap<String, Entry>;

fn server(node: &Node) -> String {
    let host = node.host.trim().to_ascii_lowercase();
    format!("{host}:{}", node.effective_port())
}

fn save(store: &Store, id: &str, entry: Option<Entry>) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap();
    let mut entries: Entries = store.load(FILE)?.unwrap_or_default();
    match entry {
        Some(entry) => entries.insert(id.into(), entry),
        None => entries.remove(id),
    };
    store.save(FILE, &entries)
}

#[tauri::command]
pub fn folders_get(id: String, store: State<Store>) -> Result<Vec<Folder>, String> {
    let mut entries: Entries = store.load(FILE)?.unwrap_or_default();
    Ok(entries.remove(&id).map(|e| e.folders).unwrap_or_default())
}

#[tauri::command(async)]
pub fn folders_set(
    id: String,
    folders: Vec<Folder>,
    store: State<Store>,
    current: State<CurrentDocument>,
) -> Result<(), String> {
    for folder in &folders {
        let path = Path::new(&folder.path);
        if !path.is_absolute() || !path.is_dir() {
            return Err(format!("{} isn't a folder on this computer.", folder.path));
        }
    }
    let server = current.0.lock().unwrap().node(&id).map(server);
    let server = server.ok_or("That connection no longer exists.")?;
    let entry = Some(Entry { server, folders }).filter(|e| !e.folders.is_empty());
    save(&store, &id, entry)
}

/// What to share with a server. Asks if it isn't the one that the folders were chosen for, as
/// someone else may have changed the address of a connection in a shared folder.
pub async fn of(node: &Node, io: &SessionIo) -> Result<Vec<Root>, String> {
    let store = io.app.state::<Store>();
    let mut entries: Entries = store.load(FILE)?.unwrap_or_default();
    let Some(mut entry) = entries.remove(&node.id) else {
        return Ok(Vec::new());
    };
    let server = server(node);
    if entry.server != server {
        let list: Vec<&str> = entry.folders.iter().map(|f| f.path.as_str()).collect();
        let message = format!(
            "You chose to share {} with {}, but this connection now goes to {server}.",
            list.join(", "),
            entry.server
        );
        let title = "Share your folders with another server?";
        if !io.ask_confirm(title, message, "Share", "Don't share").await {
            return Ok(Vec::new());
        }
        entry.server = server;
        save(&store, &node.id, Some(entry.clone()))?;
    }
    let mut roots: Vec<Root> = Vec::new();
    for folder in entry.folders {
        let path = folder.path.clone();
        let taken: Vec<String> = roots.iter().map(|r| r.name.clone()).collect();
        // A network drive that is gone can take long to say so.
        let open = move || Root::new(Path::new(&folder.path), folder.read_only, &taken);
        match tokio::task::spawn_blocking(open).await.expect("no panic") {
            Ok(root) => roots.push(root),
            Err(e) => {
                let message = format!("{path} can't be opened: {e}");
                let title = "Connect without this folder?";
                if !io.ask_confirm(title, message, "Connect", "Cancel").await {
                    return Err("Cancelled.".into());
                }
            }
        }
    }
    Ok(roots)
}
