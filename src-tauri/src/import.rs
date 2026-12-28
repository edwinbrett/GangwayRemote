//! Reads `.rdp` files, Royal TS documents and exports of Remote Desktop Manager. Passwords in them
//! are never read: all of them encrypt those, and this app only keeps references to secrets.
//!
//! Royal TS leaves out any value that equals its default. Its documents hold a flat list of
//! objects in one of two layouts, `RTSZDocument` or `NewDataSet`, sometimes inside a zip.

mod rdm;

use std::{
    collections::{BTreeMap, HashMap},
    io::{Cursor, Read},
};

use serde::Serialize;

use crate::model::{
    CredentialConfig, CredentialMode, Flow, Gateway, Node, NodeKind, Parity, Serial, Sound,
};

/// Far beyond any real document, but keeps a crafted zip from filling the memory.
const MAX_DOCUMENT: u64 = 256 << 20;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    /// An `.rdp` file has no name of its own, so its node's name is empty.
    pub nodes: Vec<Node>,
    /// What was left out or needs attention.
    pub notes: Vec<String>,
}

pub fn read(bytes: &[u8]) -> Result<Import, String> {
    if bytes.starts_with(b"PK") {
        return royal(&decode(&unzip(bytes)?));
    }
    let text = decode(bytes);
    if text.trim_start().starts_with('{') {
        return rdm::json(&text);
    }
    if text.trim_start().starts_with('<') {
        if let Ok(xml) = roxmltree::Document::parse(&text) {
            if rdm::is_export(xml.root_element().tag_name().name()) {
                return rdm::xml(xml.root_element());
            }
        }
        return royal(&text);
    }
    let settings = rdp_settings(&text);
    if settings.is_empty() {
        return Err("This isn't an .rdp file, or a readable document from Royal TS or Remote Desktop Manager. If it came from one of those, the whole file is probably encrypted. Save or export a copy without that, then import the copy.".into());
    }
    rdp(&settings)
}

fn decode(bytes: &[u8]) -> String {
    let utf16 = |order: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| order([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => utf16(u16::from_le_bytes),
        [0xfe, 0xff, ..] => utf16(u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into(),
        _ => String::from_utf8_lossy(bytes).into(),
    }
}

fn unzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let damaged = |e: zip::result::ZipError| {
        match e {
        zip::result::ZipError::UnsupportedArchive(_) | zip::result::ZipError::InvalidPassword => {
            "This document is locked with a password. In Royal TS, save a copy without lockdown, then import the copy.".to_string()
        }
        e => format!("The document can't be unpacked: {e}"),
    }
    };
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(damaged)?;
    let index = archive.index_for_name("Document.rtsz").unwrap_or(0);
    let entry = archive.by_index(index).map_err(damaged)?;
    let mut out = Vec::new();
    entry
        .take(MAX_DOCUMENT)
        .read_to_end(&mut out)
        .map_err(|e| format!("The document can't be unpacked: {e}"))?;
    Ok(out)
}

fn node(kind: NodeKind, name: &str, parent_id: Option<String>) -> Node {
    Node {
        id: uuid::Uuid::new_v4().to_string(),
        parent_id,
        name: name.trim().into(),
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

fn prompt(username: &str) -> CredentialConfig {
    CredentialConfig {
        mode: CredentialMode::Prompt,
        username: username.trim().into(),
        ..Default::default()
    }
}

/// Splits `host:port` and `[v6]:port`. A bare IPv6 address has several colons and no port.
pub fn split_port(address: &str) -> (String, Option<u16>) {
    let address = address.trim();
    if let Some((host, rest)) = address.strip_prefix('[').and_then(|a| a.split_once(']')) {
        let port = rest.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.into(), port);
    }
    match address.split_once(':') {
        Some((host, port)) if !port.contains(':') => match port.parse() {
            Ok(port) => (host.into(), Some(port)),
            Err(_) => (address.into(), None),
        },
        _ => (address.into(), None),
    }
}

/// `None` for the default port, so that it isn't shown as a choice someone made.
fn custom_port(kind: NodeKind, port: Option<u16>) -> Option<u16> {
    port.filter(|p| *p != 0 && *p != kind.default_port())
}

/// The address of a web page, and whether a password had to be taken out of it.
fn web_address(text: &str) -> (String, bool) {
    let text = text.trim();
    match crate::web::address(text) {
        Ok(mut url) if url.password().is_some() => {
            let _ = url.set_password(None);
            (url.into(), true)
        }
        // As it was written, which may have a placeholder.
        Ok(_) if text.contains("://") => (text.into(), false),
        Ok(_) => (format!("https://{text}"), false),
        Err(_) if text.contains('$') => (text.into(), false),
        Err(_) => (String::new(), false),
    }
}

/// Managing over HTTPS goes by its port here.
fn https_port(kind: NodeKind, port: Option<u16>, https: bool) -> Option<u16> {
    match port {
        None | Some(0 | 5985) if https && kind.is_managed() => Some(5986),
        _ => port,
    }
}

/// It signs in as at the server, which is what most are set up for.
fn gateway(host: &str) -> Option<Gateway> {
    Some(host.trim())
        .filter(|h| !h.is_empty())
        .map(|host| Gateway {
            host: host.into(),
            ..Default::default()
        })
}

/// By the numbers that Windows and Royal TS use.
fn sound(mode: &str) -> Sound {
    match mode.trim() {
        "1" => Sound::There,
        "2" => Sound::Off,
        _ => Sound::Here,
    }
}

/// Lines are `name:type:value`, and names are case-insensitive.
fn rdp_settings(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, ':');
            let (name, kind, value) = (parts.next()?, parts.next()?, parts.next()?);
            let known = matches!(kind.trim(), "s" | "i" | "b" | "S" | "I" | "B");
            known.then(|| (name.trim().to_lowercase(), value.trim().to_string()))
        })
        .collect()
}

fn rdp(settings: &HashMap<String, String>) -> Result<Import, String> {
    let get = |name: &str| settings.get(name).map_or("", String::as_str);
    let (host, port) = split_port(get("full address"));
    if host.is_empty() {
        return Err("This .rdp file has no computer address.".into());
    }
    let mut node = node(NodeKind::Rdp, "", None);
    node.host = host;
    node.port = custom_port(
        NodeKind::Rdp,
        port.or_else(|| get("server port").parse().ok()),
    );
    if !get("username").is_empty() {
        node.credential = prompt(get("username"));
        node.credential.domain = get("domain").into();
    }
    node.share_clipboard = get("redirectclipboard") != "0";
    node.sound = sound(get("audiomode"));
    node.all_displays = get("use multimon") == "1";
    let mut notes = Vec::new();
    // 0 and 4 mean that no gateway is used.
    if !get("gatewayhostname").is_empty() && matches!(get("gatewayusagemethod"), "1" | "2" | "3") {
        node.gateway = gateway(get("gatewayhostname"));
    }
    if get("remoteapplicationmode") == "1" {
        notes.push("It opens a single app. Here it opens the whole desktop.".into());
    }
    if settings.contains_key("password 51") {
        notes.push(password_note(1));
    }
    Ok(Import {
        nodes: vec![node],
        notes,
    })
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn gateway_note(n: usize) -> String {
    format!(
        "{} a secure gateway or tunnel, which wasn't imported. It may only work from the same network, or with a jump host.",
        count(n, "connection uses", "connections use")
    )
}

fn password_note(n: usize) -> String {
    format!(
        "{} not imported. You'll be asked when you connect, or can choose a 1Password or Bitwarden item.",
        count(n, "saved password was", "saved passwords were")
    )
}

fn left_out(skipped: &BTreeMap<String, usize>) -> String {
    let list: Vec<String> = skipped.iter().map(|(k, n)| format!("{n} {k}")).collect();
    format!("Left out: {}.", list.join(", "))
}

fn missing_note(n: usize) -> String {
    format!(
        "{} credentials that aren't in this document. You'll be asked who to sign in as.",
        count(n, "item uses", "items use")
    )
}

fn serial_note(n: usize) -> String {
    format!(
        "{} parity, stop bits or flow control that aren't supported. Check the settings.",
        count(n, "serial connection uses", "serial connections use")
    )
}

fn placeholder_note(n: usize) -> String {
    format!(
        "{} a $placeholder$ in the address, which you need to replace.",
        count(n, "connection has", "connections have")
    )
}

fn nothing_note() -> String {
    "There are no connections in this document that Gangway Remote can open.".into()
}

type Object = HashMap<String, String>;

/// Both layouts as objects, with the kind of object under `RoyalObjectType`.
fn royal_objects(text: &str) -> Result<Vec<Object>, String> {
    let xml = roxmltree::Document::parse(text)
        .map_err(|e| format!("The document is damaged or isn't from Royal TS: {e}"))?;
    let root = xml.root_element();
    let value = |n: roxmltree::Node| -> String {
        n.descendants()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect()
    };
    match root.tag_name().name() {
        "RTSZDocument" => Ok(root
            .children()
            .filter(|n| n.is_element())
            .map(|object| {
                let mut out: Object = object
                    .children()
                    .filter(|n| n.is_element())
                    .map(|n| (n.tag_name().name().to_string(), value(n)))
                    .collect();
                out.insert("RoyalObjectType".into(), object.tag_name().name().into());
                out
            })
            .collect()),
        "NewDataSet" => {
            let mut order = Vec::new();
            let mut objects: HashMap<String, Object> = HashMap::new();
            for pair in root.children().filter(|n| n.has_tag_name("KeyValuePairs")) {
                let get = |name| {
                    pair.children()
                        .find(|n| n.has_tag_name(name))
                        .map(value)
                        .unwrap_or_default()
                };
                let id = get("ObjectID");
                let object = objects.entry(id.clone()).or_insert_with(|| {
                    order.push(id);
                    Object::new()
                });
                object.insert(get("Key"), get("Value"));
            }
            Ok(order.iter().filter_map(|id| objects.remove(id)).collect())
        }
        _ => Err("This isn't a Royal TS document.".into()),
    }
}

fn royal(text: &str) -> Result<Import, String> {
    let objects = royal_objects(text)?;
    fn get<'a>(object: &'a Object, name: &str) -> &'a str {
        object.get(name).map_or("", |v| v.trim())
    }
    let yes = |object: &Object, name: &str| get(object, name).eq_ignore_ascii_case("true");
    let id = |object: &Object, name: &str| get(object, name).to_lowercase();

    let kinds: HashMap<String, &str> = objects
        .iter()
        .map(|o| (id(o, "ID"), get(o, "RoyalObjectType")))
        .collect();
    let credentials: Vec<&Object> = objects
        .iter()
        .filter(|o| get(o, "RoyalObjectType") == "RoyalCredential")
        .collect();
    let document = objects
        .iter()
        .find(|o| get(o, "RoyalObjectType") == "RoyalDocument");
    let top = document.map(|o| id(o, "ID")).unwrap_or_default();

    let mut children: HashMap<String, Vec<&Object>> = HashMap::new();
    for object in &objects {
        if document.is_some_and(|d| std::ptr::eq(d, object)) {
            continue;
        }
        let parent = id(object, "ParentID");
        let known = parent != id(object, "ID") && kinds.contains_key(&parent);
        children
            .entry(if known { parent } else { top.clone() })
            .or_default()
            .push(object);
    }

    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let (mut passwords, mut gateways, mut lists, mut placeholders) = (0, 0, 0, 0);
    let mut missing = 0;
    let mut web_passwords = 0;
    let mut settings = 0;

    // `inherited`: an enclosing folder says who signs in.
    let mut credential = |object: &Object, inherited: bool| -> CredentialConfig {
        if yes(object, "CredentialFromParent") {
            return CredentialConfig::default();
        }
        let by_name = || {
            credentials
                .iter()
                .find(|c| get(c, "Name").eq_ignore_ascii_case(get(object, "CredentialName")))
        };
        let by_id = || {
            credentials
                .iter()
                .find(|c| id(c, "ID") == id(object, "CredentialId"))
        };
        let shared = match get(object, "CredentialMode") {
            "2" => {
                passwords += usize::from(!get(object, "CredentialPassword").is_empty());
                return CredentialConfig {
                    private_key: get(object, "CredentialKeyFile").into(),
                    ..prompt(get(object, "CredentialUsername"))
                };
            }
            "3" => by_id(),
            "4" => by_id().or_else(by_name),
            // Nobody is set. Only say so where it would otherwise be inherited.
            _ if inherited => return prompt(""),
            _ => return CredentialConfig::default(),
        };
        let Some(shared) = shared else {
            missing += 1;
            return prompt("");
        };
        CredentialConfig {
            private_key: get(shared, "PrivateKeyPath").into(),
            ..prompt(get(shared, "UserName"))
        }
    };

    let mut root = node(
        NodeKind::Folder,
        document.map_or("", |d| get(d, "Name")),
        None,
    );
    if let Some(document) = document {
        root.credential = credential(document, false);
    }
    let root_sets = root.credential.mode != CredentialMode::Inherit;
    let mut open = vec![(top, root.id.clone(), root_sets)];
    let mut nodes = vec![root];
    while let Some((royal_id, parent, inherited)) = open.pop() {
        for object in children.remove(&royal_id).unwrap_or_default() {
            let name = get(object, "Name");
            let kind = match get(object, "RoyalObjectType") {
                "RoyalFolder" | "RoyalDynamicFolder" => {
                    let mut folder = node(NodeKind::Folder, name, Some(parent.clone()));
                    folder.credential = credential(object, inherited);
                    let sets = inherited || folder.credential.mode != CredentialMode::Inherit;
                    open.push((id(object, "ID"), folder.id.clone(), sets));
                    nodes.push(folder);
                    continue;
                }
                "RoyalTrash" | "RoyalCredential" | "RoyalDocument" => continue,
                _ if yes(object, "IsConnectionTemplate") => {
                    *skipped.entry("template".into()).or_default() += 1;
                    continue;
                }
                "RoyalSSHConnection" if yes(object, "IsSerialPortConnection") => NodeKind::Serial,
                "RoyalRDSConnection" => NodeKind::Rdp,
                "RoyalSSHConnection" if yes(object, "IsTelnetConnection") => NodeKind::Telnet,
                "RoyalSSHConnection" => NodeKind::Ssh,
                "RoyalVNCConnection" => NodeKind::Vnc,
                "RoyalWebConnection" => NodeKind::Web,
                "RoyalPowerShellConnection" => NodeKind::PowerShell,
                "RoyalHyperVConnection" => NodeKind::HyperV,
                "RoyalWindowsServicesConnection" => NodeKind::Services,
                "RoyalWindowsEventsConnection" => NodeKind::Events,
                other => {
                    let short = other.strip_prefix("Royal").unwrap_or(other);
                    let short = short.strip_suffix("Connection").unwrap_or(short);
                    *skipped.entry(short.into()).or_default() += 1;
                    continue;
                }
            };
            // Several addresses may be given, separated by semicolons.
            let uri = get(object, "URI");
            let mut addresses = uri.split(';').map(str::trim).filter(|a| !a.is_empty());
            let (host, port_in_address) = match kind {
                NodeKind::Serial => match get(object, "PortName") {
                    "" => ("COM1".into(), None),
                    name => (name.into(), None),
                },
                NodeKind::Web => {
                    let (address, had_password) = web_address(uri);
                    web_passwords += usize::from(had_password);
                    (address, None)
                }
                _ => split_port(addresses.next().unwrap_or_default()),
            };
            if host.is_empty() {
                *skipped.entry("without an address".into()).or_default() += 1;
                continue;
            }
            let mut new = node(
                kind,
                if name.is_empty() { &host } else { name },
                Some(parent.clone()),
            );
            let mut notes: Vec<String> = [get(object, "Description"), get(object, "Notes")]
                .into_iter()
                .map(plain)
                .filter(|n| !n.is_empty())
                .collect();
            // A semicolon can be part of a web address.
            if !matches!(kind, NodeKind::Serial | NodeKind::Web) && addresses.next().is_some() {
                lists += 1;
                notes.push(format!("Addresses in Royal TS: {uri}"));
            }
            new.notes = notes.join("\n\n");
            placeholders += usize::from(host.contains('$'));
            new.host = host;
            if kind == NodeKind::Serial {
                let (serial, exact) = royal_serial(|name| get(object, name));
                new.serial = serial;
                settings += usize::from(!exact);
                nodes.push(new);
                continue;
            }
            let port = get(object, "RDPPort").parse().ok();
            let port = port.filter(|_| kind == NodeKind::Rdp);
            let port = port.or_else(|| {
                get(object, "Port")
                    .parse()
                    .ok()
                    .filter(|_| kind != NodeKind::Rdp)
            });
            // Royal TS leaves out 22, even for Telnet.
            let royal_default = Some(22).filter(|_| kind == NodeKind::Telnet);
            let port = port_in_address.or(port).or(royal_default);
            new.port = custom_port(kind, https_port(kind, port, yes(object, "UseHTTPS")));
            new.credential = credential(object, inherited);
            new.share_clipboard = !get(object, "RedirectClipboard").eq_ignore_ascii_case("false")
                && !yes(object, "DisableClipboardTransfer");
            new.view_only = kind == NodeKind::Vnc && yes(object, "ViewOnly");
            new.sound = sound(get(object, "AudioRedirectionMode"));
            if kind == NodeKind::Rdp {
                new.gateway = gateway(get(object, "RDSGatewayName"))
                    .or_else(|| gateway(get(object, "GatewayHostName")));
            }
            let goes_around =
                !get(object, "SecureGatewayName").is_empty() || yes(object, "SSHTunnelEnabled");
            gateways += usize::from(goes_around);
            nodes.push(new);
        }
    }

    passwords += credentials
        .iter()
        .filter(|c| !get(c, "Password").is_empty())
        .count();
    passwords += web_passwords;
    let mut notes = Vec::new();
    if !skipped.is_empty() {
        notes.push(left_out(&skipped));
    }
    if passwords > 0 {
        notes.push(password_note(passwords));
    }
    if missing > 0 {
        notes.push(missing_note(missing));
    }
    if gateways > 0 {
        notes.push(gateway_note(gateways));
    }
    if lists > 0 {
        notes.push(format!(
            "{} several addresses. The first is used, and the rest are in the notes.",
            count(lists, "connection has", "connections have")
        ));
    }
    if settings > 0 {
        notes.push(serial_note(settings));
    }
    if placeholders > 0 {
        notes.push(placeholder_note(placeholders));
    }
    if nodes.iter().all(|n| n.kind == NodeKind::Folder) {
        return Err(nothing_note());
    }
    Ok(Import { nodes, notes })
}

/// The numbers are those of .NET's serial ports. False if something had to be replaced.
fn royal_serial<'a>(get: impl Fn(&str) -> &'a str) -> (Serial, bool) {
    let number = |name: &str| get(name).parse::<u32>().ok();
    let default = Serial::default();
    let mut exact = true;
    let mut other = |supported: bool| exact &= supported;
    let serial = Serial {
        baud: number("BaudRate")
            .filter(|b| *b > 0)
            .unwrap_or(default.baud),
        data_bits: number("DataBits")
            .filter(|b| (5..=8).contains(b))
            .map_or(default.data_bits, |b| b as u8),
        parity: match number("Parity").unwrap_or(0) {
            1 => Parity::Odd,
            2 => Parity::Even,
            // Mark and space.
            n => {
                other(n == 0);
                Parity::None
            }
        },
        stop_bits: match number("StopBits").unwrap_or(1) {
            2 => 2,
            // One and a half.
            n => {
                other(n == 1);
                1
            }
        },
        flow: match number("Handshake").unwrap_or(0) {
            1 => Flow::XonXoff,
            // Both at once, of which the wires are the more reliable.
            n @ 2..=3 => {
                other(n == 2);
                Flow::RtsCts
            }
            _ => Flow::None,
        },
    };
    (serial, exact)
}

/// Notes in Royal TS can be HTML. Keeps the words and line breaks.
fn plain(text: &str) -> String {
    if !(text.contains("</") || text.contains("<br")) {
        return text.trim().into();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(length) = rest[start..].find('>') else {
            rest = &rest[start..];
            break;
        };
        let tag = rest[start + 1..start + length].to_lowercase();
        rest = &rest[start + length + 1..];
        let name = tag.split([' ', '/']).find(|t| !t.is_empty()).unwrap_or("");
        let closes = tag.starts_with('/');
        if name == "br" || closes && matches!(name, "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3")
        {
            out.push('\n');
        } else if !closes && matches!(name, "style" | "script") {
            let end = rest.to_ascii_lowercase().find(&format!("</{name}"));
            rest = &rest[end.unwrap_or(rest.len())..];
        }
    }
    out.push_str(rest);
    for (from, to) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(from, to);
    }
    out.trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Document;

    /// Written by Royal TS 7's own document library.
    const SAMPLE: &[u8] = include_bytes!("../../e2e/import/sample.rtsz");

    fn find<'a>(import: &'a Import, name: &str) -> &'a Node {
        import.nodes.iter().find(|n| n.name == name).unwrap()
    }

    fn document(import: &Import) -> Document {
        let document = Document {
            nodes: import.nodes.clone(),
            ..Default::default()
        };
        document.validate().unwrap();
        document
    }

    fn check_sample(import: &Import) {
        let doc = document(import);
        let user = |name| doc.effective_credential(&find(import, name).id).username;
        assert_eq!(import.nodes[0].name, "Sample plain");
        assert_eq!(find(import, "Servers & more").kind, NodeKind::Folder);

        let dc = find(import, "DC1");
        assert_eq!(
            (dc.kind, dc.host.as_str()),
            (NodeKind::Rdp, "dc1.example.test")
        );
        assert_eq!((dc.port, dc.share_clipboard), (None, true));
        assert_eq!(dc.notes, "Domain controller\n\nLine one\nLine two");
        assert_eq!(user("DC1"), "CORP\\admin");

        let farm = find(import, "Farm");
        assert_eq!(
            (farm.host.as_str(), farm.port),
            ("a.example.test", Some(3390))
        );
        assert!(!farm.share_clipboard && farm.notes.contains("b.example.test"));
        // It doesn't take the folder's credentials in Royal TS either.
        assert_eq!(user("Farm"), "");

        let linux = find(import, "Linux");
        assert_eq!((linux.kind, linux.port), (NodeKind::Ssh, Some(2222)));
        assert_eq!(user("Linux"), "shareduser");
        let switch = find(import, "Switch");
        assert_eq!((switch.kind, switch.port), (NodeKind::Telnet, None));
        assert_eq!(user("Switch"), "shareduser");
        let vnc = find(import, "Vnc");
        assert_eq!(
            (vnc.kind, vnc.host.as_str(), vnc.port),
            (NodeKind::Vnc, "v.example.test", None)
        );
        assert!(vnc.share_clipboard && !vnc.view_only);
        assert_eq!(import.nodes.len(), 7);
        assert!(import.notes[0].contains("1 template") && !import.notes[0].contains("VNC"));
    }

    #[test]
    fn reads_a_document_from_royal_ts() {
        check_sample(&read(SAMPLE).unwrap());
    }

    /// The same objects in the other layout.
    fn other_layout() -> String {
        let escape = |v: &str| v.replace('&', "&amp;").replace('<', "&lt;");
        let mut xml = String::from("<RTSZDocument>");
        for object in royal_objects(&decode(SAMPLE)).unwrap() {
            let kind = &object["RoyalObjectType"];
            xml += &format!("<{kind}>");
            for (key, value) in object.iter().filter(|(k, _)| *k != "RoyalObjectType") {
                xml += &format!("<{key}>{}</{key}>", escape(value));
            }
            xml += &format!("</{kind}>");
        }
        xml + "</RTSZDocument>"
    }

    #[test]
    fn reads_the_other_layout_and_zips() {
        use std::io::Write;
        check_sample(&read(other_layout().as_bytes()).unwrap());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("Document.rtsz", options).unwrap();
        zip.write_all(SAMPLE).unwrap();
        check_sample(&read(&zip.finish().unwrap().into_inner()).unwrap());
    }

    #[test]
    fn leaves_out_the_trash_and_never_keeps_passwords() {
        let xml = "<RTSZDocument>
            <RoyalDocument><ID>D</ID><Name>Doc</Name></RoyalDocument>
            <RoyalTrash><ID>t</ID><ParentID>d</ParentID></RoyalTrash>
            <RoyalFolder><ID>tf</ID><ParentID>t</ParentID></RoyalFolder>
            <RoyalSSHConnection><ID>1</ID><ParentID>tf</ParentID><Name>gone</Name><URI>x</URI></RoyalSSHConnection>
            <RoyalSSHConnection><ID>2</ID><ParentID>nowhere</ParentID><Name>orphan</Name><URI>fe80::1</URI>
              <CredentialMode>2</CredentialMode><CredentialUsername>root</CredentialUsername>
              <CredentialPassword>QUJDREVG</CredentialPassword></RoyalSSHConnection>
            <RoyalSSHConnection><ID>3</ID><ParentID>d</ParentID><Name>tel</Name><URI>y</URI>
              <IsTelnetConnection>True</IsTelnetConnection><CredentialMode>3</CredentialMode></RoyalSSHConnection>
            <RoyalVNCConnection><ID>4</ID><ParentID>d</ParentID><Name>watch</Name><URI>z</URI><Port>5901</Port>
              <ViewOnly>True</ViewOnly><DisableClipboardTransfer>True</DisableClipboardTransfer></RoyalVNCConnection>
            </RTSZDocument>";
        let import = read(xml.as_bytes()).unwrap();
        document(&import);
        assert!(import.nodes.iter().all(|n| n.name != "gone"));
        let orphan = find(&import, "orphan");
        assert_eq!(orphan.parent_id.as_ref(), Some(&import.nodes[0].id));
        assert_eq!(orphan.host, "fe80::1");
        assert_eq!(find(&import, "tel").port, Some(22));
        let watch = find(&import, "watch");
        assert_eq!((watch.kind, watch.port), (NodeKind::Vnc, Some(5901)));
        assert!(watch.view_only && !watch.share_clipboard);
        let everything = serde_json::to_string(&import).unwrap();
        assert!(!everything.contains("QUJDREVG"));
        assert!(everything.contains("1 saved password was not imported"));
        assert!(everything.contains("1 item uses credentials"));
    }

    #[test]
    fn reads_management_connections() {
        let xml = "<RTSZDocument>
            <RoyalPowerShellConnection><ID>1</ID><Name>shell</Name><URI>srv1</URI><Port>5985</Port>
              <UseHTTPS>True</UseHTTPS></RoyalPowerShellConnection>
            <RoyalHyperVConnection><ID>2</ID><Name>host</Name><URI>hv1</URI></RoyalHyperVConnection>
            <RoyalWindowsServicesConnection><ID>3</ID><Name>svc</Name><URI>srv2</URI></RoyalWindowsServicesConnection>
            <RoyalWindowsEventsConnection><ID>4</ID><Name>evt</Name><URI>srv3</URI></RoyalWindowsEventsConnection>
            </RTSZDocument>";
        let import = read(xml.as_bytes()).unwrap();
        document(&import);
        let get = |name| {
            let n = find(&import, name);
            (n.kind, n.host.as_str(), n.port)
        };
        assert_eq!(get("shell"), (NodeKind::PowerShell, "srv1", Some(5986)));
        assert_eq!(get("host"), (NodeKind::HyperV, "hv1", None));
        assert_eq!(get("svc"), (NodeKind::Services, "srv2", None));
        assert_eq!(get("evt"), (NodeKind::Events, "srv3", None));
    }

    #[test]
    fn reads_web_pages() {
        let xml = "<RTSZDocument>
            <RoyalWebConnection><ID>1</ID><Name>nas</Name><URI>https://nas.test:5001/ui;a=1;b=2</URI>
              <CredentialMode>2</CredentialMode><CredentialUsername>admin</CredentialUsername></RoyalWebConnection>
            <RoyalWebConnection><ID>2</ID><Name>bare</Name><URI>router.test</URI></RoyalWebConnection>
            <RoyalWebConnection><ID>3</ID><Name>secret</Name><URI>http://me:s3cret@x.test/</URI></RoyalWebConnection>
            <RoyalWebConnection><ID>4</ID><Name>file</Name><URI>file:///c:/x</URI></RoyalWebConnection>
            </RTSZDocument>";
        let import = read(xml.as_bytes()).unwrap();
        document(&import);
        let nas = find(&import, "nas");
        assert_eq!((nas.kind, nas.port), (NodeKind::Web, None));
        assert_eq!(nas.host, "https://nas.test:5001/ui;a=1;b=2");
        assert_eq!(nas.credential.username, "admin");
        assert_eq!(find(&import, "bare").host, "https://router.test");
        assert_eq!(find(&import, "secret").host, "http://me@x.test/");
        let everything = serde_json::to_string(&import).unwrap();
        assert!(!everything.contains("s3cret"));
        assert!(everything.contains("1 saved password was not imported"));
        assert!(everything.contains("1 without an address"));
    }

    #[test]
    fn reads_serial_ports() {
        let xml = "<RTSZDocument>
            <RoyalSSHConnection><ID>1</ID><Name>plain</Name>
              <IsSerialPortConnection>True</IsSerialPortConnection></RoyalSSHConnection>
            <RoyalSSHConnection><ID>2</ID><Name>set</Name><PortName>COM7</PortName><URI>old;er</URI>
              <IsSerialPortConnection>True</IsSerialPortConnection><BaudRate>115200</BaudRate>
              <DataBits>7</DataBits><Parity>2</Parity><StopBits>2</StopBits><Handshake>1</Handshake></RoyalSSHConnection>
            <RoyalSSHConnection><ID>3</ID><Name>odd</Name><IsSerialPortConnection>True</IsSerialPortConnection>
              <Parity>3</Parity><Handshake>3</Handshake></RoyalSSHConnection>
            </RTSZDocument>";
        let import = read(xml.as_bytes()).unwrap();
        document(&import);
        let plain = find(&import, "plain");
        assert_eq!(
            (plain.kind, plain.host.as_str()),
            (NodeKind::Serial, "COM1")
        );
        assert_eq!((&plain.serial, plain.port), (&Serial::default(), None));
        let set = find(&import, "set");
        let expected = Serial {
            baud: 115_200,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow: Flow::XonXoff,
        };
        assert_eq!((set.host.as_str(), &set.serial), ("COM7", &expected));
        assert_eq!(find(&import, "odd").serial.flow, Flow::RtsCts);
        assert_eq!(import.notes.len(), 1);
        assert!(import.notes[0].starts_with("1 serial connection uses parity"));
    }

    #[test]
    fn reads_rdp_files() {
        let text = "screen mode id:i:2\r\nFull Address:s:srv.example.test:3390\r\nusername:s:CORP\\me\r\nredirectclipboard:i:0\r\npassword 51:b:01000000D08C\r\ngatewayhostname:s:gw.example.test\r\ngatewayusagemethod:i:1\r\nuse multimon:i:1\r\n";
        // mstsc saves UTF-16 with a byte order mark.
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        for bytes in [text.as_bytes(), &utf16] {
            let import = read(bytes).unwrap();
            let node = &import.nodes[0];
            assert_eq!(
                (node.host.as_str(), node.port),
                ("srv.example.test", Some(3390))
            );
            assert_eq!(node.credential, prompt("CORP\\me"));
            assert!(!node.share_clipboard && node.all_displays);
            assert_eq!(node.gateway, gateway("gw.example.test"));
            assert_eq!(import.notes.len(), 1);
            assert!(!serde_json::to_string(&import).unwrap().contains("D08C"));
        }
        let plain = read(b"full address:s:[2001:db8::1]\nserver port:i:3389").unwrap();
        assert_eq!(plain.nodes[0].host, "2001:db8::1");
        assert_eq!(plain.nodes[0].port, None);
        assert_eq!(plain.nodes[0].credential.mode, CredentialMode::Inherit);
        assert!(plain.notes.is_empty());
    }

    #[test]
    fn explains_files_it_cannot_read() {
        assert!(read(&[7, 1, 200, 3, 9]).unwrap_err().contains("encrypted"));
        assert!(read(b"<html></html>").is_err());
        assert!(read(b"PK not a zip").is_err());
        assert!(read(b"screen mode id:i:2").unwrap_err().contains("address"));
        assert!(read(b"").is_err());
    }
}
