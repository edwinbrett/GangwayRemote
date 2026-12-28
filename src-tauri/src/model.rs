//! The saved document: a flat list of folders and connections linked by parent id.
//! Secrets never appear here, only `op://` (1Password) and `bw://` (Bitwarden) references to them.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

pub const DOCUMENT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Folder,
    Rdp,
    Ssh,
    Telnet,
    Vnc,
    /// The port's name is in `host`.
    Serial,
    /// The whole address is in `host`.
    Web,
    PowerShell,
    HyperV,
    /// Windows services.
    Services,
    /// Windows event logs.
    Events,
}

impl NodeKind {
    pub fn default_port(self) -> u16 {
        match self {
            NodeKind::Folder | NodeKind::Serial | NodeKind::Web => 0,
            NodeKind::Rdp => 3389,
            NodeKind::Ssh => 22,
            NodeKind::Telnet => 23,
            NodeKind::Vnc => 5900,
            // Windows Remote Management. Port 5986 is the one over HTTPS.
            NodeKind::PowerShell | NodeKind::HyperV | NodeKind::Services | NodeKind::Events => 5985,
        }
    }

    /// Goes through Windows PowerShell.
    pub fn is_managed(self) -> bool {
        matches!(
            self,
            Self::PowerShell | Self::HyperV | Self::Services | Self::Events
        )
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
    /// The same from Bitwarden.
    Bitwarden,
}

/// Whose SSH agent to use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentApp {
    #[default]
    OnePassword,
    Bitwarden,
}

impl AgentApp {
    pub fn name(self) -> &'static str {
        match self {
            Self::OnePassword => "1Password",
            Self::Bitwarden => "Bitwarden",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CredentialConfig {
    pub mode: CredentialMode,
    /// A literal user name or a reference.
    pub username: String,
    pub domain: String,
    /// Reference only.
    pub password_ref: String,
    /// SSH private key: a file path or a reference.
    pub private_key: String,
    /// Sign in over SSH with a key in an SSH agent instead of `private_key`.
    pub ssh_agent: bool,
    pub agent_app: AgentApp,
    /// Fingerprint of that key. Empty for any key the server accepts.
    pub agent_key: String,
    /// What the key was called when it was chosen.
    pub agent_key_name: String,
}

impl CredentialConfig {
    pub fn check(&self, name: &str) -> Result<(), String> {
        let password = &self.password_ref;
        if password.is_empty() || is_op_ref(password) || is_bw_ref(password) {
            return Ok(());
        }
        // Do not echo the value: it is probably a real password.
        Err(format!(
            "The password for \"{name}\" must be an op:// or bw:// reference, not the password itself."
        ))
    }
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
    /// RDP and VNC.
    #[serde(default = "yes")]
    pub share_clipboard: bool,
    /// RDP only: where to play what the server plays.
    #[serde(default)]
    pub sound: Sound,
    /// RDP only: open in full screen on every display.
    #[serde(default)]
    pub all_displays: bool,
    /// VNC only: watch without touching.
    #[serde(default)]
    pub view_only: bool,
    /// Connect again by itself after the connection drops.
    #[serde(default = "yes")]
    pub auto_reconnect: bool,
    /// The SSH connection to go through. Empty to connect directly, `None` for the folder's.
    #[serde(default)]
    pub jump: Option<String>,
    /// The Remote Desktop Gateway for RDP. `None` for the folder's.
    #[serde(default)]
    pub gateway: Option<Gateway>,
    /// SSH only.
    #[serde(default)]
    pub tunnels: Vec<Tunnel>,
    #[serde(default)]
    pub serial: Serial,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Gateway {
    /// With a port if it isn't 443. Empty to use no gateway.
    pub host: String,
    /// `Inherit` is to sign in as at the server.
    pub credential: CredentialConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    #[default]
    Here,
    /// On the remote computer.
    There,
    Off,
}

/// How a serial port is set up. The other end has to be set the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Serial {
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
}

impl Default for Serial {
    /// What most network equipment comes with.
    fn default() -> Self {
        Self {
            baud: 9600,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow: Flow::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Parity {
    None,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    None,
    XonXoff,
    RtsCts,
}

/// A port on this computer that leads to `host:port` as the SSH server sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub local_port: u16,
    pub host: String,
    pub port: u16,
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
    /// How the person at this computer signs in to things in shared folders, by id. It takes the
    /// place of what the folder's file says, and is never saved with it.
    #[serde(skip)]
    pub personal: BTreeMap<String, CredentialConfig>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: DOCUMENT_VERSION,
            nodes: Vec::new(),
            tasks: Vec::new(),
            personal: Default::default(),
        }
    }
}

pub fn is_op_ref(value: &str) -> bool {
    value.starts_with("op://")
}

pub fn is_bw_ref(value: &str) -> bool {
    value.starts_with("bw://")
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
            let credential = self.personal.get(&node.id).unwrap_or(&node.credential);
            if credential.mode != CredentialMode::Inherit {
                return credential.clone();
            }
            current = node.parent_id.as_deref().and_then(|p| self.node(p));
        }
        CredentialConfig {
            mode: CredentialMode::Prompt,
            ..Default::default()
        }
    }

    /// What this goes through next, by its own setting or that of the nearest folder with one.
    pub fn jump(&self, node: &Node) -> Result<Option<&Node>, String> {
        let mut seen = HashSet::new();
        let mut inherited = false;
        let mut current = Some(node);
        while let Some(at) = current {
            if !seen.insert(at.id.as_str()) {
                break;
            }
            match at.jump.as_deref() {
                Some("") => return Ok(None),
                // The jump host of a folder can be in that folder.
                Some(id) if inherited && id == node.id => return Ok(None),
                Some(id) => {
                    return match self.node(id) {
                        Some(jump) if jump.kind == NodeKind::Ssh => Ok(Some(jump)),
                        Some(jump) => Err(format!(
                        "\"{}\" is the jump host of \"{}\", so it has to stay an SSH connection.",
                        jump.name, at.name
                    )),
                        None => Err(format!("The jump host of \"{}\" doesn't exist.", at.name)),
                    }
                }
                None => {}
            }
            inherited = true;
            current = at.parent_id.as_deref().and_then(|p| self.node(p));
        }
        Ok(None)
    }

    /// The Remote Desktop Gateway to use, if any.
    pub fn gateway<'a>(&'a self, node: &'a Node) -> Option<&'a Gateway> {
        if node.kind != NodeKind::Rdp && node.kind != NodeKind::Folder {
            return None;
        }
        let mut seen = HashSet::new();
        let mut current = Some(node);
        while let Some(at) = current.filter(|at| seen.insert(at.id.as_str())) {
            if let Some(gateway) = &at.gateway {
                return Some(gateway).filter(|g| !g.host.trim().is_empty());
            }
            current = at.parent_id.as_deref().and_then(|p| self.node(p));
        }
        None
    }

    /// The SSH connections to go through, nearest to this computer first.
    pub fn jumps(&self, node: &Node) -> Result<Vec<&Node>, String> {
        let mut jumps: Vec<&Node> = Vec::new();
        // A cable to this computer.
        if node.kind == NodeKind::Serial {
            return Ok(jumps);
        }
        while let Some(jump) = self.jump(jumps.last().copied().unwrap_or(node))? {
            if jump.id == node.id || jumps.iter().any(|j| j.id == jump.id) {
                return Err(format!(
                    "\"{}\" can't be reached, because its jump hosts go around in a circle.",
                    node.name
                ));
            }
            jumps.push(jump);
        }
        jumps.reverse();
        Ok(jumps)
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
            node.credential.check(&node.name)?;
            if let Some(gateway) = &node.gateway {
                gateway
                    .credential
                    .check(&format!("the gateway of {}", node.name))?;
            }
        }
        for node in &self.nodes {
            if node.kind == NodeKind::Web
                && crate::web::address(&node.host).is_ok_and(|url| url.password().is_some())
            {
                return Err(format!(
                    "Leave the password out of the address of \"{}\".",
                    node.name
                ));
            }
            let serial = &node.serial;
            if serial.baud == 0
                || !(5..=8).contains(&serial.data_bits)
                || !(1..=2).contains(&serial.stop_bits)
            {
                return Err(format!(
                    "The serial port settings of \"{}\" aren't valid.",
                    node.name
                ));
            }
            let mut ports = HashSet::new();
            for tunnel in &node.tunnels {
                if tunnel.local_port == 0 || tunnel.port == 0 || tunnel.host.trim().is_empty() {
                    return Err(format!("A tunnel of \"{}\" is incomplete.", node.name));
                }
                if !ports.insert(tunnel.local_port) {
                    return Err(format!(
                        "Two tunnels of \"{}\" use port {} on this computer.",
                        node.name, tunnel.local_port
                    ));
                }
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
        for node in &self.nodes {
            match node.kind {
                NodeKind::Folder => self.jump(node).map(drop)?,
                _ => self.jumps(node).map(drop)?,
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
            sound: Sound::Here,
            all_displays: false,
            view_only: false,
            auto_reconnect: true,
            jump: None,
            gateway: None,
            tunnels: Vec::new(),
            serial: Serial::default(),
        }
    }

    fn doc(nodes: Vec<Node>) -> Document {
        Document {
            version: DOCUMENT_VERSION,
            nodes,
            tasks: Vec::new(),
            ..Default::default()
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

    fn names(jumps: Result<Vec<&Node>, String>) -> Vec<String> {
        jumps.unwrap().iter().map(|n| n.id.clone()).collect()
    }

    #[test]
    fn goes_through_the_jump_host_of_the_folder_or_its_own() {
        let mut site = node("site", None, NodeKind::Folder);
        site.jump = Some("bastion".into());
        let mut inner = node("inner", Some("site"), NodeKind::Ssh);
        let mut direct = node("direct", Some("site"), NodeKind::Rdp);
        direct.jump = Some(String::new());
        let mut deep = node("deep", None, NodeKind::Telnet);
        let cable = node("cable", Some("site"), NodeKind::Serial);
        assert!(doc(vec![site.clone(), cable.clone()])
            .jumps(&cable)
            .unwrap()
            .is_empty());
        deep.jump = Some("inner".into());
        let bastion = node("bastion", Some("site"), NodeKind::Ssh);
        let d = doc(vec![
            site.clone(),
            inner.clone(),
            direct.clone(),
            deep.clone(),
            bastion.clone(),
        ]);
        d.validate().unwrap();
        assert_eq!(names(d.jumps(&inner)), ["bastion"]);
        assert_eq!(names(d.jumps(&deep)), ["bastion", "inner"]);
        assert!(names(d.jumps(&direct)).is_empty());
        // It is in the folder it is the jump host of.
        assert!(names(d.jumps(&bastion)).is_empty());

        inner.jump = Some("inner".into());
        assert!(doc(vec![inner]).validate().is_err());
    }

    #[test]
    fn rejects_tunnels_that_cannot_open_together() {
        let tunnel = |local_port, host: &str| Tunnel {
            local_port,
            host: host.into(),
            port: 5432,
        };
        let with = |tunnels| {
            let mut ssh = node("ssh", None, NodeKind::Ssh);
            ssh.tunnels = tunnels;
            doc(vec![ssh]).validate()
        };
        assert!(with(vec![tunnel(5432, "db"), tunnel(5433, "db")]).is_ok());
        assert!(with(vec![tunnel(5432, "db"), tunnel(5432, "other")]).is_err());
        assert!(with(vec![tunnel(5432, " ")]).is_err());
    }

    #[test]
    fn rejects_jump_hosts_that_cannot_work() {
        let with = |id: &str, jump: &str, kind| {
            let mut node = node(id, None, kind);
            node.jump = Some(jump.into());
            node
        };
        let (a, b) = (with("a", "b", NodeKind::Ssh), with("b", "a", NodeKind::Ssh));
        assert!(doc(vec![a.clone(), b])
            .validate()
            .unwrap_err()
            .contains("circle"));
        assert!(doc(vec![a.clone(), node("b", None, NodeKind::Rdp)])
            .validate()
            .unwrap_err()
            .contains("stay an SSH connection"));
        assert!(doc(vec![a]).validate().is_err());
        assert!(doc(vec![with("folder", "gone", NodeKind::Folder)])
            .validate()
            .is_err());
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
    fn rejects_a_password_in_a_web_address_without_leaking_it() {
        let mut web = node("web", None, NodeKind::Web);
        web.host = "https://me:hunter2@nas.test/".into();
        let err = doc(vec![web.clone()]).validate().unwrap_err();
        assert!(!err.contains("hunter2"));
        web.host = "https://me@nas.test/".into();
        doc(vec![web]).validate().unwrap();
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

    #[test]
    fn a_gateway_comes_from_the_nearest_folder_that_says() {
        let gateway = |host: &str| {
            Some(Gateway {
                host: host.into(),
                ..Default::default()
            })
        };
        let mut site = node("site", None, NodeKind::Folder);
        site.gateway = gateway("gw");
        let mut direct = node("direct", Some("site"), NodeKind::Rdp);
        direct.gateway = gateway("");
        let mut other = node("other", Some("inner"), NodeKind::Rdp);
        other.gateway = gateway("gw2");
        let inner = node("inner", Some("site"), NodeKind::Folder);
        let rdp = node("rdp", Some("inner"), NodeKind::Rdp);
        let ssh = node("ssh", Some("site"), NodeKind::Ssh);
        let d = doc(vec![site, direct, inner, other, rdp, ssh]);
        let host = |id: &str| d.gateway(d.node(id).unwrap()).map(|g| g.host.as_str());
        assert_eq!(host("rdp"), Some("gw"));
        assert_eq!(host("other"), Some("gw2"));
        assert_eq!((host("direct"), host("ssh")), (None, None));
    }

    #[test]
    fn a_personal_sign_in_goes_before_what_is_shared() {
        let mut team = node("team", None, NodeKind::Folder);
        team.credential.mode = CredentialMode::OnePassword;
        team.credential.username = "shared".into();
        let mut own = node("own", Some("team"), NodeKind::Ssh);
        own.credential.mode = CredentialMode::Prompt;
        own.credential.username = "service".into();
        let mut d = doc(vec![team, own, node("ssh", Some("team"), NodeKind::Ssh)]);
        let mine = CredentialConfig {
            mode: CredentialMode::Prompt,
            username: "ana".into(),
            ..Default::default()
        };
        d.personal.insert("team".into(), mine);
        assert_eq!(d.effective_credential("ssh").username, "ana");
        // What has credentials of its own keeps them.
        assert_eq!(d.effective_credential("own").username, "service");
        assert!(!serde_json::to_string(&d).unwrap().contains("ana"));
    }
}
