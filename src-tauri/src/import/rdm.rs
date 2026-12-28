//! Exports of Devolutions Remote Desktop Manager, `.rdm` and `.xml` (the same XML) or `.json`.
//!
//! Both hold a flat list of entries with the same names, except that XML spells out the values of
//! enumerations and JSON has their numbers. Values that equal their default are left out.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};

use super::{
    count, custom_port, https_port, left_out, missing_note, node, nothing_note, password_note,
    placeholder_note, plain, prompt, serial_note, split_port, web_address, Import,
};
use crate::model::{
    AgentApp, CredentialConfig, CredentialMode, Flow, NodeKind, Parity, Serial, Tunnel,
};

/// What stands in for the id of a credential entry when there is none.
const INHERITED: &str = "1310cf82-6fab-4b7a-9eea-3e2e451ca2cf";
const PARENT: &str = "e2cc9029-ca3a-4308-ba54-16d5029bc8ed";
const NONE: &str = "b87b29d9-9239-4d7b-86d8-9b53dcd3ba9f";
const PROMPT: &str = "45479560-173e-435d-8848-c22f863fdc96";
const CUSTOM: &str = "2904ecf2-d3b5-4912-95dc-93f091ca032d";
const EMBEDDED: &str = "0c0c8d0a-ce6d-40e7-84d0-343d488e2dba";

/// Real entries are three levels deep.
const DEEPEST: usize = 16;

pub fn is_export(root: &str) -> bool {
    matches!(root, "RDMExport" | "ArrayOfConnection")
}

pub fn xml(root: roxmltree::Node) -> Result<Import, String> {
    let list = if root.has_tag_name("RDMExport") {
        root.children().find(|n| n.has_tag_name("Connections"))
    } else {
        Some(root)
    };
    let entries = list
        .into_iter()
        .flat_map(|l| l.children())
        .filter(|n| n.has_tag_name("Connection"))
        .map(|n| value(n, 0))
        .collect();
    read(entries)
}

pub fn json(text: &str) -> Result<Import, String> {
    let mut document: Value = serde_json::from_str(text)
        .map_err(|_| "This .json file is damaged or isn't from Remote Desktop Manager.")?;
    match document.get_mut("Connections").map(Value::take) {
        Some(Value::Array(entries)) => read(entries),
        _ => Err("This .json file isn't from Remote Desktop Manager.".into()),
    }
}

/// An element as JSON would have it. Elements of the same name become a list.
fn value(element: roxmltree::Node, depth: usize) -> Value {
    let mut object = Map::new();
    if depth < DEEPEST {
        for child in element.children().filter(|n| n.is_element()) {
            let new = value(child, depth + 1);
            match object.get_mut(child.tag_name().name()) {
                None => drop(object.insert(child.tag_name().name().into(), new)),
                Some(Value::Array(list)) => list.push(new),
                Some(old) => *old = Value::Array(vec![old.take(), new]),
            }
        }
    }
    if object.is_empty() {
        Value::String(element.text().unwrap_or_default().into())
    } else {
        Value::Object(object)
    }
}

/// The text of a value such as `Terminal.Host`, or nothing.
fn get(entry: &Value, path: &str) -> String {
    let found = path.split('.').try_fold(entry, |at, name| at.get(name));
    match found {
        Some(Value::String(s)) => s.trim().into(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        _ => String::new(),
    }
}

fn yes(entry: &Value, path: &str) -> bool {
    get(entry, path).eq_ignore_ascii_case("true")
}

fn first(entry: &Value, paths: &[&str]) -> String {
    paths
        .iter()
        .map(|p| get(entry, p))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

/// The items of a list, which XML wraps in one more element.
fn items<'a>(entry: &'a Value, path: &str) -> Vec<&'a Value> {
    match path.split('.').try_fold(entry, |at, name| at.get(name)) {
        Some(Value::Array(list)) => list.iter().collect(),
        Some(Value::Object(object)) => object
            .values()
            .flat_map(|v| match v {
                Value::Array(list) => list.iter().collect(),
                v => vec![v],
            })
            .filter(|v| v.is_object())
            .collect(),
        _ => Vec::new(),
    }
}

/// They are encrypted, and only counted.
fn has_password(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(name, v)| {
            let named = matches!(
                name.as_str(),
                "Password" | "SafePassword" | "MsSafePassword"
            );
            named && v.as_str().is_some_and(|s| !s.trim().is_empty()) || has_password(v)
        }),
        Value::Array(list) => list.iter().any(has_password),
        _ => false,
    }
}

enum Entry {
    Folder,
    Credential,
    Connection(NodeKind),
    Other(String),
}

fn kind(entry: &Value) -> Entry {
    let name = get(entry, "ConnectionType");
    Entry::Connection(match name.as_str() {
        "Group" | "25" => return Entry::Folder,
        "Credential" | "26" => return Entry::Credential,
        // What Remote Desktop Manager takes it for, too.
        "RDPConfigured" | "1" | "" => NodeKind::Rdp,
        "SSHShell" | "77" => NodeKind::Ssh,
        "Telnet" | "74" => NodeKind::Telnet,
        "VNC" | "4" => NodeKind::Vnc,
        "Serial" | "75" => NodeKind::Serial,
        "WebBrowser" | "5" => NodeKind::Web,
        "HyperV" | "17" => NodeKind::HyperV,
        "PowerShellRemoteConsole" | "90" => NodeKind::PowerShell,
        _ => {
            let known = match name.as_str() {
                "2" => "RDPFilename",
                "3" => "CommandLine",
                "7" => "TeamViewer",
                "8" => "Putty",
                "9" => "Ftp",
                "31" => "Contact",
                "40" => "PowerShell",
                "42" => "Shortcut",
                "45" => "Document",
                "64" => "AppleRemoteDesktop",
                "76" => "SSHTunnel",
                "95" => "Scp",
                "96" => "Sftp",
                other if other.parse::<u32>().is_ok() => {
                    return Entry::Other(format!("of type {other}"))
                }
                other => other,
            };
            return Entry::Other(known.into());
        }
    })
}

#[derive(Default)]
struct Found {
    skipped: BTreeMap<String, usize>,
    passwords: usize,
    missing: usize,
    gateways: usize,
    tunnels: usize,
    settings: usize,
    placeholders: usize,
}

fn read(entries: Vec<Value>) -> Result<Import, String> {
    let mut found = Found {
        passwords: entries.iter().filter(|e| has_password(e)).count(),
        ..Default::default()
    };
    let credentials: HashMap<String, &Value> = entries
        .iter()
        .filter(|e| matches!(kind(e), Entry::Credential))
        .map(|e| (get(e, "ID").to_lowercase(), e))
        .collect();

    // By path in lower case, so that a folder comes before what is in it. Not every folder needs
    // to have an entry of its own.
    let mut folders: BTreeMap<String, (String, Option<&Value>)> = BTreeMap::new();
    for entry in &entries {
        let own = match kind(entry) {
            Entry::Folder => Some(entry),
            Entry::Connection(_) => None,
            _ => continue,
        };
        let path = path(entry);
        let ends = path.match_indices('\\').map(|(end, _)| end);
        for end in ends.chain([path.len()]).filter(|end| *end > 0) {
            let folder = folders
                .entry(path[..end].to_lowercase())
                .or_insert_with(|| (last(&path[..end]).into(), None));
            if end == path.len() {
                folder.1 = own.or(folder.1);
            }
        }
    }

    let mut nodes = Vec::new();
    // The id of each folder, and whether it or one around it says who signs in.
    let mut made: HashMap<String, (String, bool)> = HashMap::new();
    for (path, (name, entry)) in &folders {
        let parent = path.rfind('\\').and_then(|end| made.get(&path[..end]));
        let inherited = parent.is_some_and(|p| p.1);
        let mut folder = node(NodeKind::Folder, name, parent.map(|p| p.0.clone()));
        if let Some(entry) = entry {
            folder.credential = credential(entry, inherited, &credentials, &mut found);
            folder.notes = plain(&get(entry, "Description"));
        }
        let sets = inherited || folder.credential.mode != CredentialMode::Inherit;
        made.insert(path.clone(), (folder.id.clone(), sets));
        nodes.push(folder);
    }

    let mut connections = 0;
    for entry in &entries {
        let kind = match kind(entry) {
            Entry::Connection(kind) => kind,
            Entry::Other(name) => {
                *found.skipped.entry(name).or_default() += 1;
                continue;
            }
            Entry::Folder | Entry::Credential => continue,
        };
        let (host, port) = match kind {
            NodeKind::Serial => match get(entry, "Terminal.SerialLine") {
                line if line.is_empty() => ("COM1".into(), None),
                line => (line, None),
            },
            NodeKind::Web => {
                let (address, password) =
                    web_address(&first(entry, &["WebBrowserUrl", "Url", "Host"]));
                found.passwords += usize::from(password && !has_password(entry));
                (address, None)
            }
            NodeKind::Rdp => split_port(&first(entry, &["Url", "Host"])),
            NodeKind::Vnc => split_port(&first(entry, &["VNC.Host", "Host", "Url"])),
            NodeKind::HyperV => split_port(&first(entry, &["HyperV.Host", "Host", "Url"])),
            NodeKind::PowerShell => split_port(&first(
                entry,
                &["PowerShell.Host", "PowerShell.RemoteHost", "Host", "Url"],
            )),
            _ => split_port(&first(entry, &["Terminal.Host", "Host", "Url"])),
        };
        if host.is_empty() {
            *found
                .skipped
                .entry("without an address".into())
                .or_default() += 1;
            continue;
        }
        let parent = made.get(&path(entry).to_lowercase());
        let name = get(entry, "Name");
        let name = if name.is_empty() { &host } else { &name };
        let mut new = node(kind, name, parent.map(|p| p.0.clone()));
        new.notes = plain(&get(entry, "Description"));
        found.placeholders += usize::from(host.contains('$'));
        new.host = host;
        connections += 1;
        if kind == NodeKind::Serial {
            let (serial, exact) = serial(entry);
            new.serial = serial;
            found.settings += usize::from(!exact);
            nodes.push(new);
            continue;
        }
        let port = port.or_else(|| {
            let ports: &[&str] = match kind {
                NodeKind::Rdp => &["HostPort"],
                NodeKind::Vnc => &["VNC.Port"],
                NodeKind::Web | NodeKind::HyperV => &[],
                NodeKind::PowerShell => &["PowerShell.Port"],
                _ => &["Terminal.HostPort"],
            };
            first(entry, ports).parse().ok()
        });
        let https = yes(entry, "PowerShell.UseSSL") || yes(entry, "HyperV.UseSSL");
        new.port = custom_port(kind, https_port(kind, port, https));
        // Telnet signs in through the terminal.
        if kind != NodeKind::Telnet {
            let inherited = parent.is_some_and(|p| p.1);
            new.credential = credential(entry, inherited, &credentials, &mut found);
        }
        new.share_clipboard = !get(entry, "UsesClipboard").eq_ignore_ascii_case("false")
            && !yes(entry, "VNC.DisableClipboard");
        new.view_only = kind == NodeKind::Vnc && yes(entry, "VNC.ViewOnly");
        if kind == NodeKind::Ssh {
            for forward in items(entry, "Terminal.PortForwards") {
                match tunnel(forward) {
                    Some(t) if new.tunnels.iter().all(|o| o.local_port != t.local_port) => {
                        new.tunnels.push(t)
                    }
                    _ => found.tunnels += 1,
                }
            }
        }
        if kind == NodeKind::Rdp {
            new.gateway = super::gateway(&get(entry, "RDP.GatewayHostname"));
        }
        found.gateways += usize::from(goes_around(entry));
        nodes.push(new);
    }
    if connections == 0 {
        return Err(nothing_note());
    }

    let mut notes = Vec::new();
    if !found.skipped.is_empty() {
        notes.push(left_out(&found.skipped));
    }
    if found.passwords > 0 {
        notes.push(password_note(found.passwords));
    }
    if found.missing > 0 {
        notes.push(missing_note(found.missing));
    }
    if found.gateways > 0 {
        notes.push(format!(
            "{} an SSH gateway, VPN or proxy, which wasn't imported. It may only work from the same network, or with a jump host.",
            count(found.gateways, "connection uses", "connections use")
        ));
    }
    if found.tunnels > 0 {
        notes.push(format!(
            "{} not imported, because only local ones to one place are supported.",
            count(found.tunnels, "tunnel was", "tunnels were")
        ));
    }
    if found.settings > 0 {
        notes.push(serial_note(found.settings));
    }
    if found.placeholders > 0 {
        notes.push(placeholder_note(found.placeholders));
    }
    Ok(Import { nodes, notes })
}

/// The folders it is in, or for a folder also itself.
fn path(entry: &Value) -> String {
    let group = get(entry, "Group");
    let group = if group.is_empty() && matches!(kind(entry), Entry::Folder) {
        get(entry, "Name")
    } else {
        group
    };
    let parts: Vec<&str> = group
        .split('\\')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    parts.join("\\")
}

fn last(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

/// `inherited`: a folder around it says who signs in.
fn credential(
    entry: &Value,
    inherited: bool,
    credentials: &HashMap<String, &Value>,
    found: &mut Found,
) -> CredentialConfig {
    let linked = get(entry, "CredentialConnectionID").to_lowercase();
    if linked == INHERITED || linked == PARENT {
        return CredentialConfig::default();
    }
    let source = credentials.get(&linked).copied();
    let from = source.unwrap_or(entry);
    let mut config = prompt(&first(
        from,
        &[
            "RDP.UserName",
            "Terminal.Username",
            "VNC.MsUser",
            "Web.UserName",
            "PowerShell.UserName",
            "HyperV.UserName",
            "GroupDetails.UserName",
            "Credentials.UserName",
        ],
    ));
    config.domain = first(
        from,
        &[
            "RDP.Domain",
            "Terminal.Domain",
            "VNC.MsDomain",
            "Web.Domain",
            "PowerShell.Domain",
            "HyperV.Domain",
            "GroupDetails.Domain",
            "Credentials.Domain",
        ],
    );
    let key_link = get(entry, "PrivateKeyConnectionID").to_lowercase();
    let key = "Credentials.PrivateKeyFileName";
    config.private_key = match credentials.get(&key_link) {
        Some(entry) => get(entry, key),
        None => first(from, &["Terminal.PrivateKeyFileName", key]),
    };
    if yes(entry, "Terminal.UseOnePasswordKeyAgent") {
        config.ssh_agent = true;
        config.agent_app = AgentApp::OnePassword;
        config.private_key.clear();
    }
    let known = matches!(linked.as_str(), "" | NONE | PROMPT | CUSTOM | EMBEDDED);
    if source.is_none() && !known {
        found.missing += 1;
        return config;
    }
    // Nobody is set. Only say so where it would otherwise be inherited.
    if linked.is_empty() && !inherited && config == prompt("") {
        return CredentialConfig::default();
    }
    config
}

fn tunnel(forward: &Value) -> Option<Tunnel> {
    if !matches!(get(forward, "Mode").as_str(), "" | "Local" | "0") {
        return None;
    }
    let port = |name| get(forward, name).parse().ok().filter(|p: &u16| *p != 0);
    let host = get(forward, "Destination");
    Some(Tunnel {
        local_port: port("SourcePort")?,
        port: port("DestinationPort")?,
        host: Some(host).filter(|h| !h.is_empty())?,
    })
}

/// It isn't reached directly.
fn goes_around(entry: &Value) -> bool {
    let mode = get(entry, "Terminal.SSHGatewayMode");
    !matches!(mode.as_str(), "" | "None" | "0")
        || yes(entry, "Terminal.UseSSHGateway")
        || !items(entry, "Terminal.SSHGateways").is_empty()
        || !get(entry, "Terminal.ProxyHost").is_empty()
        || yes(entry, "Web.ProxyEnabled")
        || yes(entry, "UseVPN")
        || yes(entry, "VPN.Enabled")
}

/// False if something had to be replaced.
fn serial(entry: &Value) -> (Serial, bool) {
    let number = |name: &str| get(entry, &format!("Terminal.{name}")).parse::<u32>().ok();
    let default = Serial::default();
    let (parity, known_parity) = match get(entry, "Terminal.SerialParity").as_str() {
        "" | "Default" | "None" | "0" | "1" => (Parity::None, true),
        "Odd" | "2" => (Parity::Odd, true),
        "Even" | "3" => (Parity::Even, true),
        _ => (Parity::None, false),
    };
    let (flow, known_flow) = match get(entry, "Terminal.SerialFlowControl").as_str() {
        "" | "Default" | "None" | "0" | "1" => (Flow::None, true),
        "XONXOFF" | "2" => (Flow::XonXoff, true),
        "RTSCTS" | "3" => (Flow::RtsCts, true),
        _ => (Flow::None, false),
    };
    let stop_bits = number("SerialStopBits").filter(|b| *b > 0).unwrap_or(1);
    let serial = Serial {
        baud: number("SerialSpeed")
            .filter(|b| *b > 0)
            .unwrap_or(default.baud),
        data_bits: number("SerialDataBits")
            .filter(|b| (5..=8).contains(b))
            .map_or(default.data_bits, |b| b as u8),
        parity,
        stop_bits: if stop_bits == 2 { 2 } else { 1 },
        flow,
    };
    (serial, known_parity && known_flow && stop_bits <= 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Document, Node};

    /// As exported by version 2027.1, with other names and addresses.
    const XML: &str = include_str!("../../../e2e/import/sample.rdm");
    const JSON: &str = include_str!("../../../e2e/import/sample.json");

    fn find<'a>(import: &'a Import, name: &str) -> &'a Node {
        import.nodes.iter().find(|n| n.name == name).unwrap()
    }

    /// The names of the folders around it, outermost first.
    fn folders(import: &Import, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = find(import, name).parent_id.clone();
        while let Some(id) = at {
            let folder = import.nodes.iter().find(|n| n.id == id).unwrap();
            out.insert(0, folder.name.clone());
            at = folder.parent_id.clone();
        }
        out
    }

    fn check(import: Import) -> Import {
        let document = Document {
            nodes: import.nodes.clone(),
            ..Default::default()
        };
        document.validate().unwrap();
        import
    }

    #[test]
    fn reads_both_kinds_of_export() {
        for bytes in [XML, JSON] {
            let import = check(super::super::read(bytes.as_bytes()).unwrap());
            assert_eq!(import.notes, Vec::<String>::new());
            assert_eq!(import.nodes.len(), 9);
            assert_eq!(folders(&import, "Inner"), ["Office"]);
            assert_eq!(folders(&import, "Files"), ["Office"]);
            assert_eq!(folders(&import, "Linux"), ["Office", "Inner"]);
            let of = |name: &str| {
                let n = find(&import, name);
                (n.kind, n.host.clone(), n.port)
            };
            let host = |h: &str| h.to_string();
            assert_eq!(
                of("Files"),
                (NodeKind::Rdp, host("files.example.test"), None)
            );
            assert_eq!(
                of("Custom port"),
                (NodeKind::Rdp, host("files.example.test"), Some(65535))
            );
            assert_eq!(
                of("Linux"),
                (NodeKind::Ssh, host("linux.example.test"), None)
            );
            assert_eq!(of("Switch"), (NodeKind::Telnet, host("10.0.0.2"), None));
            assert_eq!(of("Kiosk"), (NodeKind::Vnc, host("10.0.0.3"), None));
            assert_eq!(
                find(&import, "Files").credential,
                CredentialConfig::default()
            );
        }
    }

    fn entries(list: Value) -> Import {
        let text = serde_json::json!({ "Connections": list, "Version": 2 }).to_string();
        check(json(&text).unwrap())
    }

    #[test]
    fn finds_who_signs_in() {
        let import = entries(serde_json::json!([
            { "ConnectionType": 26, "ID": "AAAA", "Name": "Admin",
              "Credentials": { "UserName": "admin", "Domain": "CORP", "SafePassword": "x9" } },
            { "ConnectionType": 25, "Group": "Site", "Name": "Site", "CredentialConnectionID": "aaaa" },
            { "ConnectionType": 1, "Group": "Site", "Name": "linked", "Url": "a", "CredentialConnectionID": INHERITED },
            { "ConnectionType": 1, "Group": "Site", "Name": "nobody", "Url": "a" },
            { "ConnectionType": 1, "Group": "Site", "Name": "own", "Url": "a",
              "RDP": { "UserName": "me", "Domain": "HOME" } },
            { "ConnectionType": 77, "Name": "lost", "Terminal": { "Host": "a" }, "CredentialConnectionID": "bbbb" },
            { "ConnectionType": 77, "Name": "key",
              "Terminal": { "Host": "a", "HostPort": 2222, "Username": "root", "PrivateKeyFileName": "C:\\keys\\id" } }
        ]));
        let who = |name: &str| {
            let c = &find(&import, name).credential;
            (c.mode, c.username.as_str(), c.domain.as_str())
        };
        assert_eq!(who("Site"), (CredentialMode::Prompt, "admin", "CORP"));
        assert_eq!(who("linked"), (CredentialMode::Inherit, "", ""));
        assert_eq!(who("nobody"), (CredentialMode::Prompt, "", ""));
        assert_eq!(who("own"), (CredentialMode::Prompt, "me", "HOME"));
        assert_eq!(who("lost"), (CredentialMode::Prompt, "", ""));
        assert_eq!(who("key"), (CredentialMode::Prompt, "root", ""));
        assert_eq!(find(&import, "key").credential.private_key, "C:\\keys\\id");
        assert_eq!(find(&import, "key").port, Some(2222));
        assert_eq!(import.notes.len(), 2);
        assert!(import.notes[0].starts_with("1 saved password was"));
        assert!(!format!("{import:?}").contains("x9"));
    }

    #[test]
    fn keeps_settings_and_says_what_is_left_out() {
        let import = check(
            super::super::read(
                br#"<ArrayOfConnection>
                <Connection><ConnectionType>Serial</ConnectionType><Name>console</Name><Group>Not\Listed</Group>
                  <Terminal><SerialLine>COM4</SerialLine><SerialSpeed>115200</SerialSpeed><SerialParity>Even</SerialParity>
                  <SerialFlowControl>DSRDTR</SerialFlowControl></Terminal></Connection>
                <Connection><ConnectionType>VNC</ConnectionType><Name>vnc</Name><Description>Second floor</Description>
                  <VNC><Host>v</Host><Port>5901</Port><ViewOnly>true</ViewOnly><DisableClipboard>true</DisableClipboard></VNC></Connection>
                <Connection><ConnectionType>SSHShell</ConnectionType><Name>ssh</Name><Terminal><Host>s</Host>
                  <SSHGatewayMode>Custom</SSHGatewayMode><PortForwards>
                    <PortForward><SourcePort>8080</SourcePort><Destination>web</Destination><DestinationPort>80</DestinationPort></PortForward>
                    <PortForward><Mode>Dynamic</Mode><SourcePort>1080</SourcePort></PortForward>
                  </PortForwards></Terminal></Connection>
                <Connection><ConnectionType>WebBrowser</ConnectionType><Name>web</Name><Url>http://me:s3cret@nas.test:5000/ui;a=1</Url>
                  <Web><UserName>admin</UserName></Web></Connection>
                <Connection><ConnectionType>PowerShell</ConnectionType><Name>script</Name></Connection>
                <Connection><ConnectionType>PowerShellRemoteConsole</ConnectionType><Name>remote shell</Name>
                  <PowerShell><Host>srv9</Host><UseSSL>true</UseSSL><UserName>ana</UserName><Domain>CORP</Domain></PowerShell></Connection>
                <Connection><ConnectionType>HyperV</ConnectionType><Name>machines</Name><HyperV><Host>hv9</Host></HyperV></Connection>
                <Connection><ConnectionType>RDPConfigured</ConnectionType><Name>empty</Name></Connection>
                </ArrayOfConnection>"#,
            )
            .unwrap(),
        );
        assert_eq!(folders(&import, "console"), ["Not", "Listed"]);
        let console = find(&import, "console");
        assert_eq!(
            (console.host.as_str(), console.serial.baud),
            ("COM4", 115_200)
        );
        assert_eq!(console.serial.parity, Parity::Even);
        let vnc = find(&import, "vnc");
        assert_eq!((vnc.port, vnc.notes.as_str()), (Some(5901), "Second floor"));
        assert!(vnc.view_only && !vnc.share_clipboard);
        let console = find(&import, "remote shell");
        assert_eq!(
            (console.kind, console.host.as_str(), console.port),
            (NodeKind::PowerShell, "srv9", Some(5986))
        );
        assert_eq!(console.credential.domain, "CORP");
        let machines = find(&import, "machines");
        assert_eq!(
            (machines.kind, machines.host.as_str()),
            (NodeKind::HyperV, "hv9")
        );
        let web = find(&import, "web");
        assert_eq!((web.kind, web.port), (NodeKind::Web, None));
        assert_eq!(web.host, "http://me@nas.test:5000/ui;a=1");
        assert_eq!(web.credential.username, "admin");
        assert!(!format!("{import:?}").contains("s3cret"));
        let tunnels = &find(&import, "ssh").tunnels;
        assert_eq!(tunnels.len(), 1);
        assert_eq!((tunnels[0].local_port, tunnels[0].port), (8080, 80));
        let notes = import.notes.join("\n");
        for part in [
            "Left out: 1 PowerShell, 1 without an address.",
            "1 saved password was not imported",
            "1 connection uses an SSH gateway, VPN or proxy",
            "1 tunnel was not imported",
            "1 serial connection uses parity",
        ] {
            assert!(notes.contains(part), "{part} in {notes}");
        }
    }

    #[test]
    fn explains_what_it_cannot_read() {
        for text in ["{\"a\":1}", "{broken", "{\"Connections\":[]}"] {
            assert!(super::super::read(text.as_bytes()).is_err(), "{text}");
        }
    }
}
