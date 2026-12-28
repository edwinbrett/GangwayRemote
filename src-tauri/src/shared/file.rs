//! One shared file: what this computer has of it, and bringing that in line with the file itself.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{
    disk,
    merge::{merge, Clash, Tree},
    vault::{self, Key, Kind},
};
use crate::model::DOCUMENT_VERSION;

/// Versions remembered on this computer. One of them has to be among those that led to the file, to
/// know who changed what since.
const KEPT: usize = 12;
/// Versions named in the file, which have to reach back to the last time that everyone saw it.
const NAMED: usize = 400;

/// Who last changed something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub by: String,
    /// Milliseconds since 1970.
    pub at: u64,
}

/// Encrypted in the file.
#[derive(Serialize, Deserialize)]
struct Contents {
    version: u32,
    /// Every version that this one includes, oldest first and itself last.
    revisions: Vec<String>,
    #[serde(flatten)]
    tree: Tree,
    #[serde(default)]
    changes: BTreeMap<String, Change>,
}

/// Encrypted on this computer, so that connections stay usable without the file, and changes made
/// then aren't lost.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Copy {
    /// What the file held, newest last.
    history: Vec<(String, Tree)>,
    mine: Tree,
    changes: BTreeMap<String, Change>,
    clashes: Vec<Unsettled>,
}

/// A clash that waits for someone to choose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unsettled {
    pub key: String,
    pub change: Option<Change>,
    #[serde(flatten)]
    pub clash: Clash,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Trouble {
    #[default]
    None,
    /// Someone set another password.
    Password,
    Other(String),
}

#[derive(Clone)]
pub struct Opened {
    pub id: String,
    path: PathBuf,
    copy: PathBuf,
    /// Who the changes made here are by.
    user: String,
    key: Key,
    held: Copy,
    seen: Option<disk::Stamp>,
    /// Works on the side of another one, which then takes over the result.
    aside: bool,
    pub trouble: Trouble,
}

fn read_contents(bytes: &[u8], key: &Key, id: &str) -> Option<Result<Contents, String>> {
    let opened = key.open(bytes)?;
    let read = || {
        let newer = "This file needs a newer version of Gangway Remote.";
        let mut contents: Contents = serde_json::from_slice(&opened).map_err(|_| newer)?;
        if contents.version > DOCUMENT_VERSION {
            return Err(newer.into());
        }
        if contents.revisions.is_empty() {
            return Err("This shared file is damaged.".into());
        }
        contents.tree = contents.tree.completed()?;
        contents.tree.check(id)?;
        Ok(contents)
    };
    Some(read())
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

pub struct Place {
    pub path: PathBuf,
    pub copy: PathBuf,
    pub user: String,
}

/// The id of the shared folder in a file.
pub fn identify(path: &Path) -> Result<String, String> {
    let bytes = disk::read(path).map_err(|e| disk::explain(&e, path))?;
    vault::header(&bytes, Kind::Shared).map(|h| h.id)
}

impl Opened {
    /// Makes a new file. Never replaces one.
    pub fn create(place: Place, id: &str, password: &str, tree: Tree) -> Result<Self, String> {
        tree.check(id)?;
        let key = Key::new(id, password)?;
        let revision = vault::random_name();
        let change = Change {
            by: place.user.clone(),
            at: now(),
        };
        let ids = tree.nodes.keys().chain(tree.tasks.keys());
        let mut opened = Self {
            id: id.into(),
            held: Copy {
                changes: ids.map(|id| (id.clone(), change.clone())).collect(),
                history: vec![(revision.clone(), tree.clone())],
                mine: tree,
                clashes: Vec::new(),
            },
            path: place.path,
            copy: place.copy,
            user: place.user,
            key,
            seen: None,
            aside: false,
            trouble: Trouble::None,
        };
        let path = opened.path.clone();
        let fail = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => "That folder doesn't exist.".to_string(),
            _ => format!("{} can't be saved: {e}", path.display()),
        };
        let _lock = disk::lock(&path).map_err(fail)?;
        if path.exists() {
            return Err("There is already a file with that name. Choose another name, or open the file instead.".into());
        }
        opened.keep()?;
        let bytes = opened.contents(vec![revision]);
        if let Err(e) = disk::replace(&path, &bytes) {
            let _ = fs::remove_file(&opened.copy);
            return Err(fail(e));
        }
        opened.seen = disk::stamp(&path).ok();
        Ok(opened)
    }

    /// Opens the file, or without it this computer's copy.
    pub fn open(place: Place, id: &str, password: &str) -> Result<Self, String> {
        let file = disk::read(&place.path);
        let copy = fs::read(&place.copy).ok();
        let mut unreadable = None;
        let mut main = None;
        let header = match &file {
            Ok(bytes) => match vault::header(bytes, Kind::Shared) {
                Err(e) if copy.is_none() => return Err(e),
                header => header.ok(),
            },
            Err(_) => None,
        };
        if let (Ok(bytes), Some(header)) = (&file, header) {
            if header.id != id {
                return Err(format!(
                    "{} is another shared file now.",
                    place.path.display()
                ));
            }
            let key = Key::derive(&header, password)?;
            match read_contents(bytes, &key, id) {
                Some(Ok(contents)) => main = Some((key, contents)),
                Some(Err(e)) if copy.is_none() => return Err(e),
                Some(Err(_)) => {}
                None => unreadable = Some(key),
            }
        }

        let head = copy.as_deref().map(|b| vault::header(b, Kind::Copy));
        let mut held = None;
        if let (Some(bytes), Some(Ok(header))) = (&copy, &head) {
            let same = main.as_ref().map(|(key, _)| key).or(unreadable.as_ref());
            let derived;
            let key = match same.filter(|k| k.fits(header)) {
                Some(key) => key,
                None => {
                    derived = Key::derive(header, password)?;
                    &derived
                }
            };
            let read = key.open(bytes);
            held = read.and_then(|b| serde_json::from_slice::<Copy>(&b).ok());
            if held.is_none() && main.is_some() && header.unsent {
                return Err("The password was changed, and this computer still has changes of yours that aren't in the file. Enter the old password first, and the new one after that.".into());
            }
        }

        let (key, held, trouble) = match (main, held) {
            (Some((key, _)), Some(held)) => (key, held, Trouble::None),
            (Some((key, contents)), None) => {
                let revision = contents.revisions.last().cloned().unwrap_or_default();
                let held = Copy {
                    history: vec![(revision, contents.tree.clone())],
                    mine: contents.tree,
                    changes: contents.changes,
                    clashes: Vec::new(),
                };
                (key, held, Trouble::None)
            }
            (None, Some(held)) => {
                let header = head.expect("it was read")?;
                let key = Key::derive(&header, password)?;
                let trouble = match &file {
                    // Another password, or damaged, which the next look tells apart.
                    Ok(_) => Trouble::Password,
                    Err(e) => Trouble::Other(disk::explain(e, &place.path)),
                };
                (key, held, trouble)
            }
            (None, None) => {
                return Err(match file {
                    Ok(_) => "That password isn't right.".into(),
                    Err(e) if copy.is_none() => disk::explain(&e, &place.path),
                    Err(e) => format!(
                        "{} The password isn't the one it had when you last used it, either.",
                        disk::explain(&e, &place.path)
                    ),
                });
            }
        };
        let mut opened = Self {
            id: id.into(),
            path: place.path,
            copy: place.copy,
            user: place.user,
            key,
            held,
            seen: None,
            aside: false,
            trouble,
        };
        opened.keep()?;
        opened.sync();
        Ok(opened)
    }

    /// The file is somewhere else now.
    pub fn move_to(&mut self, path: PathBuf) {
        self.path = path;
        self.seen = None;
    }

    pub fn tree(&self) -> &Tree {
        &self.held.mine
    }

    pub fn clashes(&self) -> &[Unsettled] {
        &self.held.clashes
    }

    /// Whether there are changes that aren't in the file yet.
    pub fn unsent(&self) -> bool {
        self.held
            .history
            .last()
            .is_none_or(|(_, tree)| *tree != self.held.mine)
    }

    /// For work that waits for the disk or the network, which nothing else should have to wait for.
    pub fn aside(&self) -> Self {
        Self {
            aside: true,
            ..self.clone()
        }
    }

    /// Takes over the result of that, and keeps what was changed here since. Says whether anything
    /// is different now. If this never happens, the next look at the file comes to the same.
    pub fn adopt(&mut self, before: &Self, after: Self) -> bool {
        if after.held == before.held && after.key.same(&self.key) {
            self.path = after.path;
            self.seen = after.seen;
            let different = self.trouble != after.trouble;
            self.trouble = after.trouble;
            return different;
        }
        let start = &before.held;
        let (mine, clashes) = merge(&self.id, &start.mine, &self.held.mine, &after.held.mine);
        let new = after.held.clashes.into_iter();
        let new = new.filter(|c| !start.clashes.iter().any(|old| old.key == c.key));
        self.held.clashes.extend(new);
        self.held.history = after.held.history;
        self.held.changes = after.held.changes;
        self.held.mine = mine;
        self.note(clashes);
        self.key = after.key;
        self.path = after.path;
        self.seen = after.seen;
        self.trouble = after.trouble;
        if let Err(e) = self.keep() {
            self.trouble = Trouble::Other(e);
        }
        true
    }

    /// Changes something here. `sync` then sends it.
    pub fn edit(&mut self, before: &Tree, after: &Tree) -> Result<(), String> {
        let (merged, clashes) = merge(&self.id, before, after, &self.held.mine);
        self.settle(merged, clashes)
    }

    pub fn resolve(&mut self, key: &str, mine: bool) -> Result<(), String> {
        let clashes = &self.held.clashes;
        let Some(at) = clashes.iter().position(|c| c.key == key) else {
            return Ok(());
        };
        let tree = if mine {
            super::merge::take_mine(&self.id, &self.held.mine, &clashes[at].clash)?
        } else {
            self.held.mine.clone()
        };
        let clash = self.held.clashes.remove(at);
        self.settle(tree, Vec::new()).inspect_err(|_| {
            self.held.clashes.insert(at, clash);
        })
    }

    fn settle(&mut self, tree: Tree, clashes: Vec<Clash>) -> Result<(), String> {
        let before = (self.held.mine.clone(), self.held.clashes.len());
        self.held.mine = tree;
        self.note(clashes);
        self.keep().inspect_err(|_| {
            self.held.mine = before.0;
            self.held.clashes.truncate(before.1);
        })
    }

    fn note(&mut self, clashes: Vec<Clash>) {
        for clash in clashes {
            let change = self.held.changes.get(&clash.id).cloned();
            self.held.clashes.push(Unsettled {
                key: vault::random_name(),
                change,
                clash,
            });
        }
    }

    /// Saves this computer's copy.
    fn keep(&self) -> Result<(), String> {
        if self.aside {
            return Ok(());
        }
        let plain = Zeroizing::new(serde_json::to_vec(&self.held).map_err(|e| e.to_string())?);
        let bytes = self.key.seal(Kind::Copy, self.unsent(), &plain);
        let saved = disk::replace(&self.copy, &bytes);
        saved.map_err(|e| format!("{} can't be saved: {e}", self.copy.display()))
    }

    fn contents(&self, revisions: Vec<String>) -> Vec<u8> {
        let contents = Contents {
            version: DOCUMENT_VERSION,
            revisions,
            tree: self.held.mine.clone(),
            changes: self.held.changes.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&contents).expect("only text and numbers"));
        self.key.seal(Kind::Shared, false, &plain)
    }

    /// Takes over what others changed and sends what was changed here. `trouble` says how it went.
    /// Can take long, so the caller shouldn't hold up anything else.
    pub fn sync(&mut self) {
        self.trouble = match self.bring_in_line(None) {
            Ok(trouble) => trouble,
            Err(e) => Trouble::Other(e),
        };
    }

    pub fn set_password(&mut self, password: &str) -> Result<(), String> {
        let key = Key::new(&self.id, password)?;
        match self.bring_in_line(Some(key))? {
            Trouble::None => Ok(()),
            Trouble::Password => {
                Err("Someone else has changed the password. Enter that one first.".into())
            }
            Trouble::Other(e) => Err(e),
        }
    }

    /// With the password that someone else has set.
    pub fn enter_password(&mut self, password: &str) -> Result<(), String> {
        let bytes = disk::read(&self.path).map_err(|e| disk::explain(&e, &self.path))?;
        let key = Key::derive(&vault::header(&bytes, Kind::Shared)?, password)?;
        read_contents(&bytes, &key, &self.id).ok_or("That password isn't right.")??;
        self.key = key;
        self.seen = None;
        self.keep()?;
        self.sync();
        Ok(())
    }

    fn bring_in_line(&mut self, new_key: Option<Key>) -> Result<Trouble, String> {
        let unreachable = |e: io::Error| disk::explain(&e, &self.path);
        let stamp = disk::stamp(&self.path).map_err(unreachable)?;
        let sending = self.unsent() || new_key.is_some();
        if !sending && self.seen == Some(stamp) {
            return Ok(self.trouble.clone());
        }
        // Without the right to change the file, there are still other people's changes to read.
        let lock = if sending {
            disk::lock(&self.path).map(Some)
        } else {
            Ok(None)
        };
        let stamp = disk::stamp(&self.path).map_err(unreachable)?;
        let bytes = disk::read(&self.path).map_err(unreachable)?;
        let header = vault::header(&bytes, Kind::Shared)?;
        if header.id != self.id {
            return Err(format!(
                "{} is another shared file now.",
                self.path.display()
            ));
        }
        let Some(contents) = read_contents(&bytes, &self.key, &self.id) else {
            self.seen = Some(stamp);
            return if self.key.fits(&header) {
                Err(format!("{} is damaged. Your copy of the connections still works. Put back an earlier version of the file.", self.path.display()))
            } else {
                Ok(Trouble::Password)
            };
        };
        let contents = contents?;
        let mut revisions = contents.revisions;
        let theirs = contents.tree;
        let revision = revisions.last().cloned().unwrap_or_default();

        let nothing = Tree::default();
        let base = self.held.history.iter().rev();
        let base = base
            .filter(|(name, _)| revisions.contains(name))
            .map(|(_, tree)| tree)
            .next()
            .unwrap_or(&nothing);
        let (merged, clashes) = merge(&self.id, base, &self.held.mine, &theirs);

        // Versions that the file has lost, for example because OneDrive kept someone else's. What
        // was in them goes back in now.
        let mut included: Vec<String> = Vec::new();
        for (name, _) in &self.held.history {
            if !revisions.contains(name) {
                included.push(name.clone());
            }
        }
        let known = self.held.history.last().map(|(name, _)| name) == Some(&revision);
        let news = !known || !clashes.is_empty() || merged != self.held.mine;
        self.held.changes = contents.changes;
        self.note(clashes);
        self.held.mine = merged;
        if !known {
            self.held.history.retain(|(name, _)| *name != revision);
            self.held.history.push((revision, theirs.clone()));
        }
        self.trim();
        if news {
            self.keep()?;
        }
        if !self.unsent() && new_key.is_none() {
            self.seen = Some(stamp);
            return Ok(Trouble::None);
        }

        let locked = match lock {
            Ok(Some(lock)) => lock,
            // What came in has to be combined with something of ours, so it takes a second look.
            Ok(None) => return self.bring_in_line(new_key),
            Err(e) => {
                return Err(match e.kind() {
                    io::ErrorKind::PermissionDenied => format!("Your changes can't be saved to {}: you may only read it, or someone else is saving.", self.path.display()),
                    _ => disk::explain(&e, &self.path),
                })
            }
        };
        let old_key = new_key.map(|key| std::mem::replace(&mut self.key, key));
        let ids = self.held.mine.differences(&theirs);
        for id in ids {
            let change = Change {
                by: self.user.clone(),
                at: now(),
            };
            self.held.changes.insert(id, change);
        }
        let mine = &self.held.mine;
        self.held
            .changes
            .retain(|id, _| mine.nodes.contains_key(id) || mine.tasks.contains_key(id));
        let name = vault::random_name();
        // Before the ones that were there, so that the last stays the newest.
        included.append(&mut revisions);
        included.push(name.clone());
        let excess = included.len().saturating_sub(NAMED);
        let bytes = self.contents(included.split_off(excess));
        if let Err(e) = disk::replace(&self.path, &bytes) {
            if let Some(key) = old_key {
                self.key = key;
            }
            return Err(match e.kind() {
                io::ErrorKind::PermissionDenied => format!(
                    "Your changes can't be saved to {}: you may only read it.",
                    self.path.display()
                ),
                _ => disk::explain(&e, &self.path),
            });
        }
        self.seen = disk::stamp(&self.path).ok();
        drop(locked);
        self.held.history.push((name, self.held.mine.clone()));
        self.trim();
        self.keep()?;
        Ok(Trouble::None)
    }

    fn trim(&mut self) {
        let excess = self.held.history.len().saturating_sub(KEPT);
        self.held.history.drain(..excess);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Document;

    const PASSWORD: &str = "correct horse";

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("gw-share-{}", vault::random_name()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn place(&self, who: &str) -> Place {
            Place {
                path: self.0.join("team.gangway"),
                copy: self.0.join(format!("{who}.copy")),
                user: who.into(),
            }
        }
        fn open(&self, who: &str) -> Opened {
            Opened::open(self.place(who), "team", PASSWORD).unwrap()
        }
        fn create(&self) -> Opened {
            let mut nodes = vec![r#"{"id":"team","name":"Team","kind":"folder"}"#.to_string()];
            for id in ["a", "b"] {
                nodes.push(format!(
                    r#"{{"id":"{id}","parentId":"team","name":"{id}","kind":"ssh","host":"{id}"}}"#
                ));
            }
            let json = format!(r#"{{"version":1,"nodes":[{}]}}"#, nodes.join(","));
            let document: Document = serde_json::from_str(&json).unwrap();
            let tree = Tree::new(&document.nodes, &[]);
            Opened::create(self.place("anna"), "team", PASSWORD, tree).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Opened {
        fn host(&self, id: &str) -> &str {
            self.tree().nodes[id]["host"].as_str().unwrap()
        }
        fn set(&mut self, id: &str, field: &str, value: &str) {
            let before = self.tree().clone();
            let mut after = before.clone();
            let node = after.nodes.get_mut(id).unwrap();
            node.insert(field.into(), value.into());
            self.edit(&before, &after).unwrap();
        }
        fn synced(&mut self) -> &mut Self {
            // Stamps can be too coarse for changes this close together.
            self.seen = None;
            self.sync();
            assert_eq!(self.trouble, Trouble::None);
            assert!(!self.unsent());
            self
        }
    }

    #[test]
    fn two_people_see_each_others_changes() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let mut ben = folder.open("ben");
        assert_eq!(ben.host("a"), "a");
        anna.set("a", "host", "a.new");
        ben.set("b", "host", "b.new");
        anna.synced();
        ben.synced();
        anna.synced();
        for one in [&anna, &ben] {
            assert_eq!((one.host("a"), one.host("b")), ("a.new", "b.new"));
            assert!(one.clashes().is_empty());
            assert_eq!(one.held.changes["a"].by, "anna");
            assert_eq!(one.held.changes["b"].by, "ben");
        }
        let raw = fs::read(&anna.path).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"a.new"));
        // Never over a file that is there.
        let tree = anna.tree().clone();
        assert!(Opened::create(folder.place("x"), "team", PASSWORD, tree).is_err());
    }

    #[test]
    fn changes_made_during_a_slow_sync_stay() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let mut ben = folder.open("ben");
        ben.set("b", "host", "ben");
        ben.synced();
        anna.set("a", "host", "first");
        let before = anna.aside();
        let mut after = before.clone();
        after.synced();
        anna.set("a", "host", "second");
        anna.set("a", "notes", "meanwhile");
        assert!(anna.adopt(&before, after));
        assert_eq!((anna.host("a"), anna.host("b")), ("second", "ben"));
        assert!(anna.unsent() && anna.clashes().is_empty());
        drop(anna);
        let anna = folder.open("anna");
        assert!(!anna.unsent());
        assert_eq!(ben.synced().host("a"), "second");
        // Nothing new isn't news.
        let before = ben.aside();
        let mut after = before.clone();
        after.synced();
        assert!(!ben.adopt(&before, after));
    }

    #[test]
    fn a_clash_waits_until_someone_chooses() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let mut ben = folder.open("ben");
        anna.set("a", "host", "anna");
        ben.set("a", "host", "ben");
        anna.synced();
        ben.synced();
        assert_eq!(ben.host("a"), "anna");
        // Also after closing the app.
        drop(ben);
        let mut ben = folder.open("ben");
        let waiting = ben.clashes()[0].clone();
        assert_eq!(waiting.change.as_ref().unwrap().by, "anna");
        ben.resolve(&waiting.key, true).unwrap();
        assert!(ben.clashes().is_empty());
        ben.synced();
        assert_eq!(anna.synced().host("a"), "ben");
        assert!(anna.clashes().is_empty());
    }

    #[test]
    fn works_without_the_file_and_sends_changes_later() {
        let folder = Folder::new();
        let mut anna = folder.create();
        drop(folder.open("ben"));
        let (path, away) = (anna.path.clone(), folder.0.join("away"));
        fs::rename(&path, &away).unwrap();
        let mut ben = folder.open("ben");
        assert!(matches!(&ben.trouble, Trouble::Other(e) if e.contains("isn't there")));
        ben.set("a", "host", "offline");
        ben.sync();
        assert!(ben.unsent() && !path.exists());
        assert!(Opened::open(folder.place("ben"), "team", "wrong password").is_err());
        drop(ben);
        fs::rename(&away, &path).unwrap();
        anna.set("a", "name", "Renamed");
        anna.synced();
        let ben = folder.open("ben");
        assert_eq!(ben.trouble, Trouble::None);
        assert_eq!(anna.synced().host("a"), "offline");
        assert_eq!(anna.tree().nodes["a"]["name"], "Renamed");
        // Someone new needs the file itself.
        fs::remove_file(&path).unwrap();
        assert!(Opened::open(folder.place("new"), "team", PASSWORD).is_err());
    }

    /// OneDrive keeps one of two versions made at the same time, and puts the other one aside.
    #[test]
    fn puts_back_what_a_sync_service_dropped() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let mut ben = folder.open("ben");
        let path = anna.path.clone();
        let start = fs::read(&path).unwrap();
        ben.set("b", "host", "ben");
        ben.synced();
        ben.set("b", "notes", "twice");
        ben.synced();
        // Anna's computer hadn't seen that yet.
        fs::write(&path, &start).unwrap();
        anna.set("a", "host", "anna");
        anna.synced();
        assert_eq!(anna.host("b"), "b");
        // Ben's gets hers.
        ben.synced();
        assert_eq!((ben.host("a"), ben.host("b")), ("anna", "ben"));
        anna.synced();
        assert_eq!((anna.host("a"), anna.host("b")), ("anna", "ben"));
        assert_eq!(anna.tree().nodes["b"]["notes"], "twice");
        assert!(anna.clashes().is_empty() && ben.clashes().is_empty());
    }

    #[test]
    fn a_new_password_locks_out_the_old_one() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let mut ben = folder.open("ben");
        ben.set("b", "host", "ben");
        anna.set_password("battery staple").unwrap();
        ben.sync();
        assert_eq!(ben.trouble, Trouble::Password);
        assert!(ben.unsent());
        assert!(ben.set_password("battery staples").is_err());
        assert!(ben.enter_password("not this one").is_err());
        // After closing the app, the old password still opens what wasn't sent.
        drop(ben);
        let new = |who| Opened::open(folder.place(who), "team", "battery staple");
        assert!(new("ben").err().unwrap().contains("old password first"));
        let mut ben = folder.open("ben");
        assert_eq!(ben.trouble, Trouble::Password);
        ben.enter_password("battery staple").unwrap();
        assert_eq!(ben.trouble, Trouble::None);
        assert_eq!(anna.synced().host("b"), "ben");
        drop(ben);
        assert!(new("ben").is_ok());
        assert!(Opened::open(folder.place("carl"), "team", PASSWORD).is_err());
    }

    #[test]
    fn leaves_a_damaged_file_alone() {
        let folder = Folder::new();
        let mut anna = folder.create();
        let path = anna.path.clone();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        for damaged in [bytes, b"".to_vec(), b"something else".to_vec()] {
            fs::write(&path, &damaged).unwrap();
            anna.set("a", "host", "changed");
            anna.seen = None;
            anna.sync();
            assert!(matches!(&anna.trouble, Trouble::Other(e) if e.contains("damaged")));
            assert_eq!(fs::read(&path).unwrap(), damaged);
        }
        assert_eq!(anna.host("a"), "changed");
    }

    #[test]
    fn many_saving_at_once_lose_nothing() {
        let folder = Folder::new();
        drop(folder.create());
        let names = ["p", "q", "r"];
        std::thread::scope(|threads| {
            for who in names {
                let mut one = folder.open(who);
                threads.spawn(move || {
                    for n in 0..5 {
                        let before = one.tree().clone();
                        let mut after = before.clone();
                        let mut node = after.nodes["a"].clone();
                        let id = format!("{who}{n}");
                        node.insert("id".into(), id.clone().into());
                        after.nodes.insert(id, node);
                        one.edit(&before, &after).unwrap();
                        one.synced();
                    }
                });
            }
        });
        let all = folder.open("last");
        assert_eq!(all.tree().nodes.len(), 3 + 15);
        assert!(all.clashes().is_empty());
    }
}
