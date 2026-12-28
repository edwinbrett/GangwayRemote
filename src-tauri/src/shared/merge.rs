//! Brings together what two people did to the same connections. Changes to different things are all
//! kept. Where both changed the same thing, the other person's stands, and yours is handed back so
//! that you can choose.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::model::{Document, Node, NodeKind, Task, DOCUMENT_VERSION};

/// A connection, folder or task with all its fields, including ones from newer versions.
pub type Item = Map<String, Value>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub nodes: BTreeMap<String, Item>,
    #[serde(default)]
    pub tasks: BTreeMap<String, Item>,
}

/// Both changed the same fields of something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clash {
    pub id: String,
    pub task: bool,
    pub fields: Vec<String>,
    pub mine: Item,
    pub theirs: Item,
}

fn item<T: Serialize>(value: &T) -> Item {
    match serde_json::to_value(value) {
        Ok(Value::Object(item)) => item,
        _ => unreachable!("structs become objects"),
    }
}

/// Fills in what an older version left out, and keeps what this one doesn't know.
fn complete<T: Serialize + for<'a> Deserialize<'a>>(raw: Item) -> Result<Item, String> {
    let known: T = serde_json::from_value(Value::Object(raw.clone()))
        .map_err(|_| "This file has things in it that need a newer version of Gangway Remote.")?;
    let mut all = raw;
    all.extend(item(&known));
    Ok(all)
}

fn text<'a>(item: &'a Item, field: &str) -> Option<&'a str> {
    item.get(field).and_then(Value::as_str)
}

impl Tree {
    pub fn new<'a>(
        nodes: impl IntoIterator<Item = &'a Node>,
        tasks: impl IntoIterator<Item = &'a Task>,
    ) -> Self {
        Self {
            nodes: nodes.into_iter().map(|n| (n.id.clone(), item(n))).collect(),
            tasks: tasks.into_iter().map(|t| (t.id.clone(), item(t))).collect(),
        }
    }

    pub fn completed(self) -> Result<Self, String> {
        let nodes = self.nodes.into_iter();
        let tasks = self.tasks.into_iter();
        Ok(Self {
            nodes: nodes
                .map(|(id, raw)| Ok((id, complete::<Node>(raw)?)))
                .collect::<Result<_, String>>()?,
            tasks: tasks
                .map(|(id, raw)| Ok((id, complete::<Task>(raw)?)))
                .collect::<Result<_, String>>()?,
        })
    }

    pub fn document(&self) -> Result<Document, String> {
        fn read<T: for<'a> Deserialize<'a>>(
            items: &BTreeMap<String, Item>,
        ) -> Result<Vec<T>, String> {
            let read = |raw: &Item| serde_json::from_value(Value::Object(raw.clone()));
            items
                .values()
                .map(|raw| read(raw).map_err(|e| e.to_string()))
                .collect()
        }
        Ok(Document {
            version: DOCUMENT_VERSION,
            nodes: read(&self.nodes)?,
            tasks: read(&self.tasks)?,
            ..Default::default()
        })
    }

    /// Everything is in the folder with this id, and nothing refers to anything outside.
    pub fn check(&self, root: &str) -> Result<Document, String> {
        let document = self.document()?;
        document.validate()?;
        let damaged = || "This shared file is damaged.".to_string();
        let ids = |items: &BTreeMap<String, Item>| {
            items.iter().all(|(id, raw)| text(raw, "id") == Some(id))
        };
        if !ids(&self.nodes) || !ids(&self.tasks) {
            return Err(damaged());
        }
        let mut tops = document.nodes.iter().filter(|n| n.parent_id.is_none());
        match (tops.next(), tops.next()) {
            (Some(top), None) if top.id == root && top.kind == NodeKind::Folder => {}
            _ => return Err(damaged()),
        }
        let scoped = |t: &Task| {
            t.scope
                .as_deref()
                .is_some_and(|s| document.node(s).is_some())
        };
        if !document.tasks.iter().all(scoped) {
            return Err(damaged());
        }
        Ok(document)
    }

    /// Ids of what isn't the same in both.
    pub fn differences(&self, other: &Self) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        for (a, b) in [(&self.nodes, &other.nodes), (&self.tasks, &other.tasks)] {
            for id in a.keys().chain(b.keys()) {
                if a.get(id) != b.get(id) {
                    ids.insert(id.clone());
                }
            }
        }
        ids
    }
}

/// A field that is missing was written by a version that doesn't know it.
fn changed(base: &Item, now: &Item) -> bool {
    now.iter()
        .any(|(field, value)| base.get(field) != Some(value))
}

fn merge_items(
    base: &BTreeMap<String, Item>,
    mine: &BTreeMap<String, Item>,
    theirs: &BTreeMap<String, Item>,
    task: bool,
    clashes: &mut Vec<Clash>,
) -> BTreeMap<String, Item> {
    let none = Item::new();
    let mut merged = BTreeMap::new();
    let ids: BTreeSet<&String> = mine.keys().chain(theirs.keys()).collect();
    for id in ids {
        let before = base.get(id);
        let kept = match (mine.get(id), theirs.get(id)) {
            (Some(m), Some(t)) => {
                let before = before.unwrap_or(&none);
                let mut both = t.clone();
                let mut fields = Vec::new();
                for (field, value) in m {
                    let (was, other) = (before.get(field), t.get(field));
                    if other == Some(value) || was == Some(value) {
                        continue;
                    }
                    if other == was {
                        both.insert(field.clone(), value.clone());
                    } else {
                        fields.push(field.clone());
                    }
                }
                if !fields.is_empty() {
                    clashes.push(Clash {
                        id: id.clone(),
                        task,
                        fields,
                        mine: m.clone(),
                        theirs: t.clone(),
                    });
                }
                Some(both)
            }
            // Gone on one side. A change on the other brings it back, as work shouldn't get lost.
            (Some(one), None) | (None, Some(one)) => {
                let keep = before.is_none_or(|b| changed(b, one));
                keep.then(|| one.clone())
            }
            (None, None) => None,
        };
        if let Some(kept) = kept {
            merged.insert(id.clone(), kept);
        }
    }
    merged
}

/// Brings back what is still referred to: a folder with something in it, or a jump host.
fn repair(tree: &mut Tree, root: &str, sources: [&Tree; 3]) {
    loop {
        let mut wanted = BTreeSet::new();
        for node in tree.nodes.values() {
            wanted.extend(text(node, "parentId").map(str::to_owned));
            wanted.extend(text(node, "jump").map(str::to_owned));
        }
        for task in tree.tasks.values() {
            wanted.extend(text(task, "scope").map(str::to_owned));
        }
        wanted.remove("");
        wanted.insert(root.into());
        let mut found = false;
        for id in wanted {
            if tree.nodes.contains_key(&id) {
                continue;
            }
            if let Some(node) = sources.iter().find_map(|s| s.nodes.get(&id)) {
                tree.nodes.insert(id, node.clone());
                found = true;
            }
        }
        if !found {
            return;
        }
    }
}

/// `root` is the id of the folder that holds everything. All three have passed `Tree::check`,
/// except that `base` may be empty if nothing is known about what both started from.
pub fn merge(root: &str, base: &Tree, mine: &Tree, theirs: &Tree) -> (Tree, Vec<Clash>) {
    let mut clashes = Vec::new();
    let mut merged = Tree {
        nodes: merge_items(&base.nodes, &mine.nodes, &theirs.nodes, false, &mut clashes),
        tasks: merge_items(&base.tasks, &mine.tasks, &theirs.tasks, true, &mut clashes),
    };
    let sources = [theirs, mine, base];
    repair(&mut merged, root, sources);
    if merged.check(root).is_ok() {
        return (merged, clashes);
    }

    // Changes that are fine one by one, but not together: two folders moved into each other, or
    // jump hosts in a circle. Where things are goes by the other person.
    for (id, node) in &mut merged.nodes {
        let Some(other) = theirs.nodes.get(id) else {
            continue;
        };
        for field in ["parentId", "jump", "kind", "tunnels"] {
            if node.get(field) == other.get(field) {
                continue;
            }
            node.insert(field.into(), other[field].clone());
            let clash = clashes.iter_mut().find(|c| c.id == *id && !c.task);
            match (clash, mine.nodes.get(id)) {
                (Some(clash), _) => clash.fields.push(field.into()),
                (None, Some(m)) => clashes.push(Clash {
                    id: id.clone(),
                    task: false,
                    fields: vec![field.into()],
                    mine: m.clone(),
                    theirs: other.clone(),
                }),
                (None, None) => {}
            }
        }
    }
    repair(&mut merged, root, sources);
    if merged.check(root).is_ok() {
        return (merged, clashes);
    }

    // Shouldn't happen. Theirs is whole, and mine isn't lost.
    let lost = |id: &String| {
        let (m, t) = (mine.nodes.get(id)?, theirs.nodes.get(id)?);
        let fields: Vec<String> = m
            .iter()
            .filter(|(field, value)| t.get(*field) != Some(value))
            .map(|(field, _)| field.clone())
            .collect();
        (!fields.is_empty()).then(|| Clash {
            id: id.clone(),
            task: false,
            fields,
            mine: m.clone(),
            theirs: t.clone(),
        })
    };
    (theirs.clone(), mine.nodes.keys().filter_map(lost).collect())
}

/// Puts back what someone chose to keep of their own.
pub fn take_mine(root: &str, tree: &Tree, clash: &Clash) -> Result<Tree, String> {
    let mut next = tree.clone();
    let items = if clash.task {
        &mut next.tasks
    } else {
        &mut next.nodes
    };
    let Some(target) = items.get_mut(&clash.id) else {
        return Err("Someone has deleted it since.".into());
    };
    for field in &clash.fields {
        if let Some(value) = clash.mine.get(field) {
            target.insert(field.clone(), value.clone());
        }
    }
    next.check(root)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `(id, parent, kind)`, with the id as the host too.
    fn tree(nodes: &[(&str, &str, &str)]) -> Tree {
        let nodes = nodes.iter().map(|(id, parent, kind)| {
            let parent = (!parent.is_empty()).then_some(parent);
            let raw = json!({ "id": id, "parentId": parent, "name": id, "kind": kind, "host": id });
            (id.to_string(), raw.as_object().unwrap().clone())
        });
        Tree {
            nodes: nodes.collect(),
            tasks: BTreeMap::new(),
        }
        .completed()
        .unwrap()
    }

    fn set(tree: &mut Tree, id: &str, field: &str, value: Value) {
        tree.nodes.get_mut(id).unwrap().insert(field.into(), value);
    }

    fn start() -> Tree {
        tree(&[
            ("team", "", "folder"),
            ("web", "team", "folder"),
            ("db", "team", "folder"),
            ("a", "web", "ssh"),
            ("b", "web", "rdp"),
        ])
    }

    /// Merges both ways around, which must give the same apart from clashes.
    fn both(base: &Tree, mine: &Tree, theirs: &Tree) -> (Tree, Vec<Clash>) {
        let (merged, clashes) = merge("team", base, mine, theirs);
        merged.check("team").unwrap();
        let (other, _) = merge("team", base, theirs, mine);
        other.check("team").unwrap();
        if clashes.is_empty() {
            assert_eq!(merged, other);
        }
        // Once merged, there is nothing more to do.
        assert_eq!(
            merge("team", theirs, &merged, &merged),
            (merged.clone(), vec![])
        );
        (merged, clashes)
    }

    #[test]
    fn keeps_changes_to_different_things() {
        let base = start();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        set(&mut mine, "a", "host", json!("a.new"));
        set(&mut theirs, "a", "port", json!(2222));
        set(&mut theirs, "b", "name", json!("B"));
        mine.nodes
            .extend(tree(&[("team", "", "folder"), ("c", "db", "ssh")]).nodes);
        theirs.nodes.remove("db");
        mine.nodes.remove("b");
        let (merged, clashes) = both(&base, &mine, &theirs);
        assert_eq!(clashes, vec![]);
        assert_eq!(merged.nodes["a"]["host"], "a.new");
        assert_eq!(merged.nodes["a"]["port"], 2222);
        // Deleted by one and changed by the other.
        assert_eq!(merged.nodes["b"]["name"], "B");
        // Deleted by one and filled by the other.
        assert!(merged.nodes.contains_key("db") && merged.nodes.contains_key("c"));
    }

    #[test]
    fn deletes_what_nobody_changed() {
        let base = start();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.nodes.remove("a");
        theirs.nodes.remove("db");
        let (merged, clashes) = both(&base, &mine, &theirs);
        assert_eq!(clashes, vec![]);
        let left: Vec<_> = merged.nodes.keys().collect();
        assert_eq!(left, ["b", "team", "web"]);
    }

    #[test]
    fn hands_back_what_clashed() {
        let base = start();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        set(&mut mine, "a", "host", json!("mine"));
        set(&mut mine, "a", "notes", json!("noted"));
        set(&mut theirs, "a", "host", json!("theirs"));
        let (merged, clashes) = both(&base, &mine, &theirs);
        assert_eq!(merged.nodes["a"]["host"], "theirs");
        assert_eq!(merged.nodes["a"]["notes"], "noted");
        assert_eq!(clashes.len(), 1);
        assert_eq!(clashes[0].fields, ["host"]);
        let chosen = take_mine("team", &merged, &clashes[0]).unwrap();
        assert_eq!(chosen.nodes["a"]["host"], "mine");
        // The same change by both is no clash.
        assert_eq!(both(&base, &mine, &mine).1, vec![]);
    }

    #[test]
    fn untangles_folders_moved_into_each_other() {
        let base = start();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        set(&mut mine, "web", "parentId", json!("db"));
        set(&mut theirs, "db", "parentId", json!("web"));
        let (merged, clashes) = both(&base, &mine, &theirs);
        assert_eq!(merged.nodes["db"]["parentId"], "web");
        assert_eq!(merged.nodes["web"]["parentId"], "team");
        assert_eq!(clashes[0].id, "web");
        assert!(take_mine("team", &merged, &clashes[0]).is_err());
    }

    #[test]
    fn keeps_a_jump_host_that_is_needed() {
        let base = start();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        set(&mut mine, "b", "jump", json!("a"));
        theirs.nodes.remove("a");
        let (merged, _) = both(&base, &mine, &theirs);
        assert!(merged.nodes.contains_key("a"));
        // It can't be the jump host any more as something else.
        let mut theirs = base.clone();
        set(&mut theirs, "a", "kind", json!("telnet"));
        let (merged, clashes) = both(&base, &mine, &theirs);
        assert_eq!(merged.nodes["b"]["jump"], Value::Null);
        assert_eq!(clashes[0].fields, ["jump"]);
    }

    #[test]
    fn keeps_what_newer_versions_added() {
        let mut theirs = start();
        set(&mut theirs, "a", "colour", json!("blue"));
        let base = theirs.clone();
        // This version writes only the fields it knows.
        let document = theirs.document().unwrap();
        let mut mine = Tree::new(&document.nodes, &document.tasks);
        assert!(!mine.nodes["a"].contains_key("colour"));
        set(&mut mine, "a", "host", json!("moved"));
        let (merged, clashes) = merge("team", &base, &mine, &theirs);
        assert_eq!(clashes, vec![]);
        assert_eq!(merged.nodes["a"]["colour"], "blue");
        assert_eq!(merged.nodes["a"]["host"], "moved");
        // And a deletion isn't taken for a change.
        mine.nodes.remove("a");
        assert!(!merge("team", &base, &mine, &theirs)
            .0
            .nodes
            .contains_key("a"));
    }

    #[test]
    fn loses_nothing_without_a_common_start() {
        let (mut mine, mut theirs) = (start(), start());
        set(&mut mine, "a", "host", json!("mine"));
        theirs.nodes.remove("b");
        let (merged, clashes) = both(&Tree::default(), &mine, &theirs);
        assert!(merged.nodes.contains_key("b"));
        assert_eq!(clashes[0].fields, ["host"]);
    }

    #[test]
    fn refuses_what_does_not_hang_together() {
        assert!(start().check("team").is_ok());
        assert!(start().check("web").is_err());
        assert!(tree(&[("team", "", "folder"), ("x", "", "ssh")])
            .check("team")
            .is_err());
        let mut odd = start();
        set(&mut odd, "a", "id", json!("b"));
        assert!(odd.check("team").is_err());
        set(&mut odd, "a", "kind", json!("teleport"));
        assert!(odd.completed().unwrap_err().contains("newer version"));
    }

    /// Many random edits on both sides always give something whole, and never lose an addition.
    #[test]
    fn always_ends_up_whole() {
        let mut seed = 7u64;
        let mut pick = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for round in 0..400 {
            let base = start();
            let mut sides = [base.clone(), base.clone()];
            for (which, side) in sides.iter_mut().enumerate() {
                for step in 0..6 {
                    let ids: Vec<String> = side.nodes.keys().cloned().collect();
                    let id = ids[pick(ids.len())].clone();
                    let to = ids[pick(ids.len())].clone();
                    let mut next = side.clone();
                    match pick(5) {
                        0 => drop(next.nodes.remove(&id)),
                        1 => set(&mut next, &id, "parentId", json!(to)),
                        2 => set(&mut next, &id, "jump", json!(to)),
                        3 => set(&mut next, &id, "host", json!(format!("{which}{step}"))),
                        _ => {
                            let new = format!("n{which}{step}");
                            let added = tree(&[(new.as_str(), to.as_str(), "ssh")]);
                            next.nodes.extend(added.nodes);
                        }
                    }
                    // Only what the app would have let someone save.
                    if next.check("team").is_ok() {
                        *side = next;
                    }
                }
            }
            let (merged, _) = both(&base, &sides[0], &sides[1]);
            for id in sides.iter().flat_map(|s| s.nodes.keys()) {
                let new = id.starts_with('n');
                assert!(!new || merged.nodes.contains_key(id), "round {round}: {id}");
            }
        }
    }
}
