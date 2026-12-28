//! Connections that a team shares through an encrypted file. Each file holds one folder with
//! everything in it. The app shows it among this computer's own connections, and splits what is
//! saved into the parts again.

mod disk;
mod file;
mod merge;
mod vault;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::PathBuf,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex,
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;

use crate::{
    bitwarden,
    model::{is_bw_ref, is_op_ref, CredentialConfig, CredentialMode, Document, Node, NodeKind},
    onepassword,
    store::Store,
    CurrentDocument, DOCUMENT_FILE,
};
use file::{Opened, Place, Trouble, Unsettled};
use merge::Tree;

const LIST_FILE: &str = "shared.json";
const PERSONAL_FILE: &str = "personal.json";
pub const EXTENSION: &str = "gangway";
/// How often to look whether someone else has changed a file.
const LOOK: Duration = Duration::from_secs(3);

/// What this computer remembers of a file it uses.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    /// What the folder was called, to show while it is locked.
    name: String,
    path: PathBuf,
    /// Where the password is in 1Password or Bitwarden. Empty to ask for it.
    #[serde(default)]
    password_ref: String,
}

/// How the person at this computer signs in to something in a shared folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Personal {
    /// The shared folder that it is in.
    home: String,
    credential: CredentialConfig,
}

struct Share {
    entry: Mutex<Entry>,
    /// Empty while it is locked.
    opened: Mutex<Option<Opened>>,
    /// Held by whoever reads or replaces the file, which can take long.
    busy: Mutex<()>,
    /// Asks for a sync. The thread that does them ends when this is gone.
    wake: Mutex<Option<mpsc::Sender<()>>>,
}

#[derive(Default)]
pub struct Library(Mutex<Contents>);

#[derive(Default)]
struct Contents {
    /// This computer's own connections.
    own: Document,
    shares: Vec<Arc<Share>>,
    /// By the id of the connection or folder.
    personal: BTreeMap<String, Personal>,
    serial: u64,
}

/// Everything the UI shows.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    /// Rises with each change, as these can overtake each other.
    serial: u64,
    document: Document,
    shared: Vec<SharedFile>,
    personal: BTreeMap<String, CredentialConfig>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SharedFile {
    #[serde(flatten)]
    entry: Entry,
    locked: bool,
    /// Someone has set another password.
    new_password: bool,
    problem: Option<String>,
    /// Has changes that aren't in the file yet.
    unsent: bool,
    clashes: Vec<Unsettled>,
}

/// The nodes in a folder, itself included.
fn inside(document: &Document, root: &str) -> BTreeSet<String> {
    let mut ids = BTreeSet::from([root.to_string()]);
    loop {
        let more: Vec<String> = document
            .nodes
            .iter()
            .filter(|n| n.parent_id.as_ref().is_some_and(|p| ids.contains(p)))
            .filter(|n| !ids.contains(&n.id))
            .map(|n| n.id.clone())
            .collect();
        if more.is_empty() {
            return ids;
        }
        ids.extend(more);
    }
}

/// A folder with everything in it, tasks included.
fn part(document: &Document, root: &str) -> Tree {
    let ids = inside(document, root);
    let within = |id: Option<&String>| id.is_some_and(|id| ids.contains(id));
    Tree::new(
        document.nodes.iter().filter(|n| ids.contains(&n.id)),
        document.tasks.iter().filter(|t| within(t.scope.as_ref())),
    )
}

fn without(document: &Document, trees: &[&Tree]) -> Document {
    let gone = |id: &str| trees.iter().any(|t| t.nodes.contains_key(id));
    let mut rest = document.clone();
    rest.nodes.retain(|n| !gone(&n.id));
    rest.tasks
        .retain(|t| !trees.iter().any(|tree| tree.tasks.contains_key(&t.id)));
    rest
}

/// What is in a file must not need anything outside it, which others wouldn't have.
fn check_references(all: &Document, homes: &HashMap<String, String>) -> Result<(), String> {
    for node in &all.nodes {
        let Some(jump) = node.jump.as_deref().and_then(|id| all.node(id)) else {
            continue;
        };
        if homes.get(&node.id) != homes.get(&jump.id) {
            return Err(format!(
                "\"{}\" goes through the jump host \"{}\", which isn't in the same shared folder. Keep them together, or choose another jump host first.",
                node.name, jump.name
            ));
        }
    }
    Ok(())
}

/// The shared folder that each node is in.
fn homes(all: &Document, roots: &[String]) -> HashMap<String, String> {
    let pairs = roots.iter().flat_map(|root| {
        let ids = inside(all, root).into_iter();
        ids.map(move |id| (id, root.clone()))
    });
    pairs.collect()
}

fn user() -> String {
    let name = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" });
    name.unwrap_or_else(|_| "Someone".into())
}

fn copy_path(store: &Store, id: &str) -> PathBuf {
    // Ids come from files, and this makes a file name of one.
    let safe = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = id.chars().take(64).map(safe).collect();
    store.dir().join(format!("shared-{name}.copy"))
}

impl Contents {
    fn share(&self, id: &str) -> Result<Arc<Share>, String> {
        let found = self
            .shares
            .iter()
            .find(|s| s.entry.lock().unwrap().id == id);
        found
            .cloned()
            .ok_or("That shared folder isn't in your list any more.".into())
    }

    fn save_list(&self, store: &Store) -> Result<(), String> {
        let shares = self.shares.iter();
        let list: Vec<Entry> = shares.map(|s| s.entry.lock().unwrap().clone()).collect();
        store.save(LIST_FILE, &list)
    }

    /// Brings together what the UI shows, and what connecting goes by.
    fn view(&mut self, app: &AppHandle) -> View {
        let mut document = Document::default();
        let mut shared = Vec::new();
        for share in &self.shares {
            let mut entry = share.entry.lock().unwrap();
            let opened = share.opened.lock().unwrap();
            let mut file = SharedFile {
                entry: entry.clone(),
                locked: opened.is_none(),
                new_password: false,
                problem: None,
                unsent: false,
                clashes: Vec::new(),
            };
            if let Some(opened) = &*opened {
                // It was checked when it was read or changed.
                let part = opened.tree().document().unwrap_or_default();
                if let Some(root) = part.node(&entry.id) {
                    entry.name = root.name.clone();
                    file.entry.name = root.name.clone();
                }
                file.new_password = opened.trouble == Trouble::Password;
                file.problem = match &opened.trouble {
                    Trouble::None => None,
                    Trouble::Password => Some("Someone has changed the password.".into()),
                    Trouble::Other(e) => Some(e.clone()),
                };
                file.unsent = opened.unsent();
                file.clashes = opened.clashes().to_vec();
                // Something can be in two places for a while, if one person moved it out and
                // another changed it.
                let new = |n: &Node| document.node(&n.id).is_none();
                let nodes: Vec<Node> = part.nodes.into_iter().filter(new).collect();
                for node in &nodes {
                    // Something that has moved elsewhere is no longer the same thing.
                    let own = self.personal.get(&node.id);
                    if let Some(own) = own.filter(|own| own.home == entry.id) {
                        let credential = own.credential.clone();
                        document.personal.insert(node.id.clone(), credential);
                    }
                }
                document.nodes.extend(nodes);
                document.tasks.extend(part.tasks);
            }
            shared.push(file);
        }
        let own = Tree::new(&document.nodes, &document.tasks);
        let own = without(&self.own, &[&own]);
        document.nodes.extend(own.nodes);
        document.tasks.extend(own.tasks);
        self.serial += 1;
        *app.state::<CurrentDocument>().0.lock().unwrap() = document.clone();
        View {
            serial: self.serial,
            personal: document.personal.clone(),
            document,
            shared,
        }
    }
}

impl Share {
    fn new(entry: Entry, opened: Option<Opened>) -> Self {
        Self {
            entry: Mutex::new(entry),
            opened: Mutex::new(opened),
            busy: Mutex::default(),
            wake: Mutex::default(),
        }
    }

    /// Something that uses the file. Meanwhile, the connections can be used and changed.
    fn work<T>(&self, work: impl FnOnce(&mut Opened) -> T) -> Option<(T, bool)> {
        let _busy = self.busy.lock().unwrap();
        let before = self.opened.lock().unwrap().as_ref()?.aside();
        let mut after = before.clone();
        let result = work(&mut after);
        let mut opened = self.opened.lock().unwrap();
        let different = opened.as_mut()?.adopt(&before, after);
        Some((result, different))
    }

    fn sync_soon(&self) {
        if let Some(wake) = &*self.wake.lock().unwrap() {
            let _ = wake.send(());
        }
    }

    /// Keeps it in line with the file from now on.
    fn watch(self: &Arc<Self>, app: &AppHandle) {
        let (wake, asked) = mpsc::channel();
        *self.wake.lock().unwrap() = Some(wake);
        let (share, app) = (Arc::downgrade(self), app.clone());
        std::thread::spawn(move || loop {
            match asked.recv_timeout(LOOK) {
                Err(RecvTimeoutError::Disconnected) => return,
                Ok(()) => while asked.try_recv().is_ok() {},
                Err(RecvTimeoutError::Timeout) => {}
            }
            let Some(share) = share.upgrade() else {
                return;
            };
            let unsent = || {
                let opened = share.opened.lock().unwrap();
                opened.as_ref().map(Opened::unsent)
            };
            let before = unsent();
            let done = share.work(Opened::sync);
            if done.is_some_and(|((), different)| different) || before != unsent() {
                tell(&app);
            }
        });
    }
}

/// Shows changes that weren't asked for by the UI.
fn tell(app: &AppHandle) {
    let library = app.state::<Library>();
    let view = library.0.lock().unwrap().view(app);
    let _ = app.emit("library", view);
}

/// At the start of the app. Shared folders stay locked until someone opens them.
#[tauri::command]
pub fn load_library(
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    let own: Document = store.load(DOCUMENT_FILE)?.unwrap_or_default();
    own.validate()?;
    let list: Vec<Entry> = store.load(LIST_FILE)?.unwrap_or_default();
    let mut contents = library.0.lock().unwrap();
    contents.own = own;
    contents.personal = store.load(PERSONAL_FILE)?.unwrap_or_default();
    // The page can load again without the app starting again.
    if contents.shares.is_empty() {
        let shares = list.into_iter().map(|e| Arc::new(Share::new(e, None)));
        contents.shares = shares.collect();
    }
    Ok(contents.view(&app))
}

/// `before` is what the change was made to, as someone else's can have come in since.
#[tauri::command(async)]
pub fn save_library(
    before: Document,
    after: Document,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    after.validate()?;
    let mut contents = library.0.lock().unwrap();
    let mut open = Vec::new();
    for share in &contents.shares {
        if share.opened.lock().unwrap().is_some() {
            let id = share.entry.lock().unwrap().id.clone();
            open.push((id, share.clone()));
        }
    }
    let roots: Vec<String> = open.iter().map(|(id, _)| id.clone()).collect();
    check_references(&after, &homes(&after, &roots))?;
    let mut parts = Vec::new();
    for (id, share) in &open {
        let new = part(&after, id);
        // Someone may have opened it since the UI last heard.
        if before.node(id).is_none() && after.node(id).is_none() {
            continue;
        }
        new.check(id)
            .map_err(|_| "A shared folder has to stay at the top level.")?;
        parts.push((share, part(&before, id), new));
    }
    let new: Vec<&Tree> = parts.iter().map(|(_, _, new)| new).collect();
    let own = without(&after, &new);
    own.validate()?;

    // What moves into a shared folder is there before it leaves this computer's own list.
    for (share, old, new) in &parts {
        if old != new {
            if let Some(opened) = share.opened.lock().unwrap().as_mut() {
                opened.edit(old, new)?;
            }
            share.sync_soon();
        }
    }
    if own != contents.own {
        store.save(DOCUMENT_FILE, &own)?;
        contents.own = own;
    }
    Ok(contents.view(&app))
}

fn check_reference(reference: &str) -> Result<(), String> {
    if reference.is_empty() || is_op_ref(reference) || is_bw_ref(reference) {
        return Ok(());
    }
    // Not repeated, as it is probably the password.
    Err(
        "Where the password is kept must be an op:// or bw:// reference, not the password itself."
            .into(),
    )
}

/// People paste paths with quotes, as Explorer copies them.
fn clean_path(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path.trim().trim_matches('"'));
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Enter the whole path of the file, starting with a drive or a server.".into());
    }
    Ok(path)
}

/// Puts a folder into a new shared file. Without one with that id, `node` is a new one.
#[tauri::command(async)]
pub fn shared_create(
    path: String,
    password: String,
    password_ref: String,
    node: Node,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    let password = Zeroizing::new(password);
    check_reference(&password_ref)?;
    let mut path = clean_path(&path)?;
    if path.extension().is_none() {
        path.set_extension(EXTENSION);
    }
    let id = node.id.clone();
    let mut contents = library.0.lock().unwrap();
    if node.kind != NodeKind::Folder || contents.share(&id).is_ok() {
        return Err("That folder is shared already.".into());
    }
    let own = &contents.own;
    let mut all = own.clone();
    if own.node(&id).is_none() {
        all.nodes.push(node);
    } else {
        // It leaves the folders that it is in, and takes along what it has from them.
        let credential = own.effective_credential(&id);
        let jump = own
            .node(&id)
            .and_then(|n| own.jump(n).ok().flatten())
            .map(|j| j.id.clone());
        let gateway = own.node(&id).and_then(|n| own.gateway(n)).cloned();
        let root = all.nodes.iter_mut().find(|n| n.id == id).expect("found");
        if root.parent_id.take().is_some() {
            if root.credential.mode == CredentialMode::Inherit && credential != Default::default() {
                root.credential = credential;
            }
            root.jump = root.jump.take().or(jump);
            root.gateway = root.gateway.take().or(gateway);
        }
    }
    check_references(&all, &homes(&all, std::slice::from_ref(&id)))?;
    let tree = part(&all, &id);
    let rest = without(&all, &[&tree]);
    rest.validate()?;

    let place = Place {
        path: path.clone(),
        copy: copy_path(&store, &id),
        user: user(),
    };
    let opened = Opened::create(place, &id, &password, tree)?;
    let entry = Entry {
        name: String::new(),
        id,
        path,
        password_ref,
    };
    let share = Arc::new(Share::new(entry, Some(opened)));
    contents.shares.push(share.clone());
    let view = contents.view(&app);
    // From here on nothing is lost if saving fails, since the shared folder takes precedence.
    contents.save_list(&store)?;
    store.save(DOCUMENT_FILE, &rest)?;
    contents.own = rest;
    share.watch(&app);
    Ok(view)
}

/// Adds a file that someone else made.
#[tauri::command(async)]
pub fn shared_open(
    path: String,
    password: String,
    password_ref: String,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    let password = Zeroizing::new(password);
    check_reference(&password_ref)?;
    let path = clean_path(&path)?;
    let id = file::identify(&path)?;
    let listed = |contents: &Contents| match contents.share(&id) {
        Ok(_) => Err("That shared folder is already in your list.".to_string()),
        Err(_) => Ok(()),
    };
    listed(&library.0.lock().unwrap())?;
    let place = Place {
        path: path.clone(),
        copy: copy_path(&store, &id),
        user: user(),
    };
    let opened = Opened::open(place, &id, &password)?;
    let mut contents = library.0.lock().unwrap();
    listed(&contents)?;
    let entry = Entry {
        name: String::new(),
        id: id.clone(),
        path,
        password_ref,
    };
    let share = Arc::new(Share::new(entry, Some(opened)));
    contents.shares.push(share.clone());
    let view = contents.view(&app);
    if let Err(e) = contents.save_list(&store) {
        contents.shares.pop();
        contents.view(&app);
        return Err(e);
    }
    share.watch(&app);
    Ok(view)
}

/// Without a password, it is read from where it is kept.
#[tauri::command]
pub async fn shared_unlock(
    id: String,
    password: Option<String>,
    app: AppHandle,
) -> Result<View, String> {
    let share = app.state::<Library>().0.lock().unwrap().share(&id)?;
    let entry = share.entry.lock().unwrap().clone();
    let password = match password {
        Some(password) => Zeroizing::new(password),
        None if is_op_ref(&entry.password_ref) => onepassword::read(&entry.password_ref).await?,
        None if is_bw_ref(&entry.password_ref) => {
            bitwarden::read_unlocked(&entry.password_ref).await?
        }
        None => return Err("Enter the password.".into()),
    };
    let work = move || {
        let known = share.opened.lock().unwrap().is_some();
        if known {
            let entered = share.work(|o| o.enter_password(&password));
            entered.map_or(Ok(()), |(result, _)| result)?;
        } else {
            let place = Place {
                path: entry.path,
                copy: copy_path(&app.state::<Store>(), &entry.id),
                user: user(),
            };
            let busy = share.busy.lock().unwrap();
            if share.opened.lock().unwrap().is_none() {
                let opened = Opened::open(place, &entry.id, &password)?;
                *share.opened.lock().unwrap() = Some(opened);
                share.watch(&app);
            }
            drop(busy);
        }
        let library = app.state::<Library>();
        let mut contents = library.0.lock().unwrap();
        let view = contents.view(&app);
        // The name may have changed since. It isn't worth an error.
        let _ = contents.save_list(&app.state::<Store>());
        Ok(view)
    };
    let done = tauri::async_runtime::spawn_blocking(work).await;
    done.map_err(|e| e.to_string())?
}

/// Where this computer finds the file and its password.
#[tauri::command(async)]
pub fn shared_settings(
    id: String,
    path: String,
    password_ref: String,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    check_reference(&password_ref)?;
    let path = clean_path(&path)?;
    let share = library.0.lock().unwrap().share(&id)?;
    let old = share.entry.lock().unwrap().clone();
    if path != old.path {
        if file::identify(&path)? != id {
            return Err("That is another shared file.".into());
        }
        share.work(|opened| {
            opened.move_to(path.clone());
            opened.sync();
        });
    }
    let mut contents = library.0.lock().unwrap();
    {
        let mut entry = share.entry.lock().unwrap();
        entry.path = path;
        entry.password_ref = password_ref;
    }
    contents.save_list(&store)?;
    Ok(contents.view(&app))
}

/// For everyone. Whoever only knows the old one can't open the file any more.
#[tauri::command(async)]
pub fn shared_password(
    id: String,
    password: String,
    app: AppHandle,
    library: State<Library>,
) -> Result<View, String> {
    let password = Zeroizing::new(password);
    let share = library.0.lock().unwrap().share(&id)?;
    let done = share.work(|opened| opened.set_password(&password));
    done.ok_or("Unlock the shared folder first.")?.0?;
    let view = library.0.lock().unwrap().view(&app);
    Ok(view)
}

/// Takes it off this computer. The file stays as it is.
#[tauri::command(async)]
pub fn shared_remove(
    id: String,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    let share = library.0.lock().unwrap().share(&id)?;
    // Not while it is being saved.
    let _busy = share.busy.lock().unwrap();
    let mut contents = library.0.lock().unwrap();
    let before = contents.shares.clone();
    contents.shares.retain(|s| !Arc::ptr_eq(s, &share));
    if let Err(e) = contents.save_list(&store) {
        contents.shares = before;
        return Err(e);
    }
    *share.wake.lock().unwrap() = None;
    *share.opened.lock().unwrap() = None;
    let _ = fs::remove_file(copy_path(&store, &id));
    if contents.personal.values().any(|own| own.home == id) {
        contents.personal.retain(|_, own| own.home != id);
        store.save(PERSONAL_FILE, &contents.personal)?;
    }
    Ok(contents.view(&app))
}

#[tauri::command(async)]
pub fn shared_resolve(
    id: String,
    key: String,
    mine: bool,
    app: AppHandle,
    library: State<Library>,
) -> Result<View, String> {
    let mut contents = library.0.lock().unwrap();
    let share = contents.share(&id)?;
    if let Some(opened) = share.opened.lock().unwrap().as_mut() {
        opened.resolve(&key, mine)?;
    }
    share.sync_soon();
    Ok(contents.view(&app))
}

/// Sets how to sign in to something in a shared folder from this computer. `None` goes by what the
/// folder says again. Others don't see it.
#[tauri::command(async)]
pub fn shared_personal(
    id: String,
    credential: Option<CredentialConfig>,
    app: AppHandle,
    store: State<Store>,
    library: State<Library>,
) -> Result<View, String> {
    let mut contents = library.0.lock().unwrap();
    let mut home = None;
    for share in &contents.shares {
        if let Some(opened) = &*share.opened.lock().unwrap() {
            if opened.tree().nodes.contains_key(&id) {
                home = Some(opened.id.clone());
                break;
            }
        }
    }
    let home = home.ok_or("That is no longer in a shared folder.")?;
    let mut personal = contents.personal.clone();
    match credential.filter(|c| c.mode != CredentialMode::Inherit) {
        Some(credential) => {
            credential.check("your own sign-in")?;
            personal.insert(id, Personal { home, credential });
        }
        None => drop(personal.remove(&id)),
    }
    store.save(PERSONAL_FILE, &personal)?;
    contents.personal = personal;
    Ok(contents.view(&app))
}

/// Lets the user choose a file. `name` is for a new one.
#[tauri::command]
pub async fn pick_shared(
    name: Option<String>,
    window: WebviewWindow,
) -> Result<Option<PathBuf>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let files = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Gangway Remote shared folder", &[EXTENSION]);
    let done = |file| drop(tx.send(file));
    match name {
        Some(name) => files.set_file_name(name).save_file(done),
        None => files.pick_file(done),
    }
    let file = rx.await.ok().flatten().map(|f| f.into_path());
    file.transpose().map_err(|e| e.to_string())
}
