//! The saved document: a flat list of folders and connections linked by parent id.
//! Secrets never appear here, only `op://` references to them.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const DOCUMENT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Folder,
    Rdp,
    Ssh,
    Telnet,
}

impl NodeKind {
    pub fn default_port(self) -> u16 {
        match self {
            NodeKind::Folder => 0,
            NodeKind::Rdp => 3389,
            NodeKind::Ssh => 22,
            NodeKind::Telnet => 23,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialMode {
    /// Use the nearest ancestor folder that sets credentials.
    #[default]
    Inherit,
    /// Ask for the password on every connect.
    Prompt,
    /// Read the password or key from 1Password on every connect.
    OnePassword,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CredentialConfig {
    pub mode: CredentialMode,
    /// A literal user name or an `op://` reference.
    pub username: String,
    pub domain: String,
    /// `op://` reference only.
    pub password_ref: String,
    /// SSH private key: a file path or an `op://` reference.
    pub private_key: String,
    /// Sign in over SSH with a key in the 1Password SSH agent instead of `private_key`.
    pub ssh_agent: bool,
    /// Fingerprint of that key. Empty for any key the server accepts.
    pub agent_key: String,
    /// What the key was called when it was chosen.
    pub agent_key_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: NodeKind,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub credential: CredentialConfig,
    #[serde(default)]
    pub notes: String,
    /// RDP only.
    #[serde(default = "yes")]
    pub share_clipboard: bool,
    /// Connect again by itself after the connection drops.
    #[serde(default = "yes")]
    pub auto_reconnect: bool,
}

fn yes() -> bool {
    true
}

impl Node {
    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or_else(|| self.kind.default_port())
    }
}

/// Saved commands, typed into a terminal when run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub name: String,
    pub command: String,
    /// The folder or connection it is for. Every terminal connection if there is none.
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub version: u32,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub tasks: Vec<Task>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: DOCUMENT_VERSION,
            nodes: Vec::new(),
            tasks: Vec::new(),
        }
    }
}

pub fn is_op_ref(value: &str) -> bool {
    value.starts_with("op://")
}

impl Document {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Credentials after inheritance. Falls back to prompting at the root.
    pub fn effective_credential(&self, id: &str) -> CredentialConfig {
        let mut seen = HashSet::new();
        let mut current = self.node(id);
        while let Some(node) = current {
            if !seen.insert(node.id.as_str()) {
                break;
            }
            if node.credential.mode != CredentialMode::Inherit {
                return node.credential.clone();
            }
            current = node.parent_id.as_deref().and_then(|p| self.node(p));
        }
        CredentialConfig {
            mode: CredentialMode::Prompt,
            ..Default::default()
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version > DOCUMENT_VERSION {
            return Err("This file was saved by a newer version of Gangway Remote.".into());
        }
        let mut ids = HashSet::new();
        for node in &self.nodes {
            if node.id.is_empty() || !ids.insert(node.id.as_str()) {
                return Err(format!("\"{}\" has a missing or duplicate id.", node.name));
            }
            let password = &node.credential.password_ref;
            if !password.is_empty() && !is_op_ref(password) {
                // Do not echo the value: it is probably a real password.
                return Err(format!(
                    "The password for \"{}\" must be an op:// reference, not the password itself.",
                    node.name
                ));
            }
        }
        for node in &self.nodes {
            let mut seen = HashSet::from([node.id.as_str()]);
            let mut parent = node.parent_id.as_deref();
            while let Some(id) = parent {
                if !seen.insert(id) {
                    return Err(format!("\"{}\" is inside itself.", node.name));
                }
                let Some(p) = self.node(id) else {
                    return Err(format!(
                        "\"{}\" is in a folder that doesn't exist.",
                        node.name
                    ));
                };
                if p.kind != NodeKind::Folder {
                    return Err(format!(
                        "\"{}\" is inside something that isn't a folder.",
                        node.name
                    ));
                }
                parent = p.parent_id.as_deref();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, kind: NodeKind) -> Node {
        Node {
            id: id.into(),
            parent_id: parent.map(Into::into),
            name: id.into(),
            kind,
            host: String::new(),
            port: None,
            credential: CredentialConfig::default(),
            notes: String::new(),
            share_clipboard: true,
            auto_reconnect: true,
        }
    }

    fn doc(nodes: Vec<Node>) -> Document {
        Document {
            version: DOCUMENT_VERSION,
            nodes,
            tasks: Vec::new(),
        }
    }

    #[test]
    fn inherits_from_nearest_folder_that_sets_credentials() {
        let mut outer = node("outer", None, NodeKind::Folder);
        outer.credential.mode = CredentialMode::OnePassword;
        outer.credential.username = "outer-user".into();
        let inner = node("inner", Some("outer"), NodeKind::Folder);
        let ssh = node("ssh", Some("inner"), NodeKind::Ssh);
        let d = doc(vec![outer, inner, ssh]);
        assert_eq!(d.effective_credential("ssh").username, "outer-user");
    }

    #[test]
    fn opens_files_from_before_there_were_tasks() {
        let old: Document = serde_json::from_str(r#"{"version":1,"nodes":[]}"#).unwrap();
        assert!(old.tasks.is_empty());
    }

    #[test]
    fn prompts_when_nothing_is_set() {
        let d = doc(vec![node("ssh", None, NodeKind::Ssh)]);
        assert_eq!(d.effective_credential("ssh").mode, CredentialMode::Prompt);
    }

    #[test]
    fn rejects_plaintext_password_without_leaking_it() {
        let mut n = node("ssh", None, NodeKind::Ssh);
        n.credential.password_ref = "hunter2".into();
        let err = doc(vec![n]).validate().unwrap_err();
        assert!(!err.contains("hunter2"));
    }

    #[test]
    fn rejects_cycles_and_missing_parents() {
        let a = node("a", Some("b"), NodeKind::Folder);
        let b = node("b", Some("a"), NodeKind::Folder);
        assert!(doc(vec![a, b]).validate().is_err());
        assert!(doc(vec![node("x", Some("gone"), NodeKind::Ssh)])
            .validate()
            .is_err());
    }
}
