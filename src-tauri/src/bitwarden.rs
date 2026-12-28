//! Bitwarden through its official `bw` CLI. Recent versions can be unlocked through the desktop app.
//! Otherwise this asks for the master password. Either way it keeps the session key it gets, in memory
//! only. The user signs in to the CLI themselves, with `bw login`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tokio::{io::AsyncReadExt, process::Command, sync::Mutex};
use zeroize::Zeroizing;

use crate::{model::is_bw_ref, session::SessionIo};

const TIMEOUT: Duration = Duration::from_secs(60);
/// The CLI works on a copy of the vault. Without a network, that copy has to do.
const SYNC_TIMEOUT: Duration = Duration::from_secs(15);
/// How old that copy may be before a password is read from it.
const FRESH: Duration = Duration::from_secs(15 * 60);
/// The CLI itself waits a minute for Windows Hello or Touch ID.
const APP_TIMEOUT: Duration = Duration::from_secs(75);
const JUST_NOW: Duration = Duration::from_secs(5);
/// Tells `bw` where to find the master password, which must not be on a command line.
const PASSWORD_VARIABLE: &str = "GANGWAY_BW_PASSWORD";
const SIGN_IN: &str = "The Bitwarden CLI isn't signed in. Run \"bw login\" in a terminal once, then try again. For a server of your own, run \"bw config server\" with its address first.";

struct State {
    session: Option<Zeroizing<String>>,
    synced: Option<Instant>,
}

/// Held while asking for the master password, so that several sessions ask only once.
static STATE: Mutex<State> = Mutex::const_new(State {
    session: None,
    synced: None,
});

/// The session that is asking for the master password, for the others that wait for it.
static ASKING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Also cleared if that session is closed instead.
struct Asking;

impl Asking {
    fn start(name: &str) -> Self {
        *ASKING.lock().unwrap() = Some(name.into());
        Self
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        *ASKING.lock().unwrap() = None;
    }
}

enum Problem {
    Locked,
    Other(String),
}

/// Something in the vault to sign in with. References only.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// The user name itself, to tell items with the same name apart.
    pub detail: String,
    pub username: String,
    pub password: String,
    pub private_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    name: String,
    /// Set if it is in the trash.
    #[serde(default)]
    deleted_date: Option<String>,
    #[serde(default)]
    login: Option<Login>,
    #[serde(default)]
    ssh_key: Option<SshKey>,
}

#[derive(Deserialize)]
struct Login {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<Zeroizing<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SshKey {
    #[serde(default)]
    private_key: Option<Zeroizing<String>>,
}

/// npm installs a `bw.cmd`, which Windows doesn't find by the name alone.
fn find(directories: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["bw.exe", "bw.cmd"]
    } else {
        &["bw"]
    };
    directories
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

fn bw_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Apps opened from the macOS Finder don't get the shell's PATH.
    let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/snap/bin"];
    let usual = usual.iter().filter(|_| cfg!(unix)).map(PathBuf::from);
    // An empty entry would mean the current folder.
    let path = std::env::split_paths(&path).filter(|d| Path::is_absolute(d));
    find(path.chain(usual))
}

fn command(args: &[&str]) -> Result<Command, String> {
    let path = bw_path().ok_or("The Bitwarden CLI (bw) isn't installed or isn't on the PATH.")?;
    let mut command = Command::new(path);
    command
        .args(args)
        .env_remove("BW_SESSION")
        .env("FORCE_COLOR", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    Ok(command)
}

async fn run(
    args: &[&str],
    session: Option<&str>,
    password: Option<&str>,
    timeout: Duration,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut command = command(&[&["--nointeraction"], args].concat())?;
    if let Some(session) = session {
        command.env("BW_SESSION", session);
    }
    if let Some(password) = password {
        command.env(PASSWORD_VARIABLE, password);
    }

    let output = tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| "The Bitwarden CLI didn't respond.")?
        .map_err(|e| format!("The Bitwarden CLI couldn't be started: {e}"))?;
    let stdout = Zeroizing::new(output.stdout);
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(complaint(&String::from_utf8_lossy(&output.stderr)))
    }
}

/// Warnings of Node.js come before the message itself.
fn complaint(stderr: &str) -> String {
    match stderr.lines().map(str::trim).rfind(|l| !l.is_empty()) {
        Some(line) => format!("Bitwarden: {line}"),
        None => "The Bitwarden CLI failed without saying why.".into(),
    }
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    // serde_json errors can quote input, so keep the detail out of the message.
    serde_json::from_slice(bytes).map_err(|_| "Bitwarden returned an unexpected response.".into())
}

async fn status(session: Option<&str>) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Status {
        status: String,
    }
    let bytes = run(&["status"], session, None, TIMEOUT).await?;
    Ok(parse::<Status>(&bytes)?.status)
}

/// Runs a command that needs the vault to be unlocked.
async fn vault(state: &mut State, args: &[&str]) -> Result<Zeroizing<Vec<u8>>, Problem> {
    let session = state.session.clone();
    let session = session.as_ref().map(|s| s.as_str());
    let failed = match session {
        Some(_) => match run(args, session, None, TIMEOUT).await {
            Ok(output) => return Ok(output),
            Err(e) => Some(e),
        },
        None => None,
    };
    // Unlocking or signing out in a terminal ends the session here.
    match (status(session).await, failed) {
        (Ok(status), Some(e)) if status == "unlocked" => Err(Problem::Other(e)),
        (Ok(status), _) => {
            state.session = None;
            Err(if status == "unauthenticated" {
                Problem::Other(SIGN_IN.into())
            } else {
                Problem::Locked
            })
        }
        (Err(e), failed) => Err(Problem::Other(failed.unwrap_or(e))),
    }
}

/// Fetches changes, if it can.
async fn sync(state: &mut State) {
    if let Some(session) = &state.session {
        let _ = run(&["sync"], Some(session), None, SYNC_TIMEOUT).await;
        state.synced = Some(Instant::now());
    }
}

/// Warnings and progress can come before it.
fn session_key(output: &[u8]) -> Option<Zeroizing<String>> {
    let output = std::str::from_utf8(output).ok()?;
    let key = output.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let base64 = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c);
    key.chars()
        .all(base64)
        .then(|| Zeroizing::new(key.to_owned()))
}

/// Has the desktop app unlock the CLI with Windows Hello or Touch ID, if both can do that and it is
/// turned on. If not, the CLI asks for the master password instead, and is stopped.
async fn unlock_through_app(state: &mut State) -> bool {
    let Ok(mut command) = command(&["unlock", "--raw"]) else {
        return false;
    };
    let spawned = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = spawned else { return false };
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return false;
    };
    let mut output = Zeroizing::new(Vec::with_capacity(1024));
    let asked = async {
        let (mut seen, mut buffer) = (Vec::new(), [0; 256]);
        while let Ok(n @ 1..) = stderr.read(&mut buffer).await {
            seen.extend_from_slice(&buffer[..n]);
            if String::from_utf8_lossy(&seen).contains("Master password") {
                return;
            }
        }
        std::future::pending().await
    };
    tokio::select! {
        () = asked => return false,
        () = tokio::time::sleep(APP_TIMEOUT) => return false,
        read = stdout.read_to_end(&mut output) => if read.is_err() { return false },
    }
    state.session = session_key(&output);
    if state.session.is_some() {
        sync(state).await;
    }
    state.session.is_some()
}

async fn unlock_with(state: &mut State, password: &str) -> Result<(), String> {
    let args = ["unlock", "--raw", "--passwordenv", PASSWORD_VARIABLE];
    let key = run(&args, None, Some(password), TIMEOUT).await?;
    let key = session_key(&key).ok_or("Bitwarden returned an unexpected response.")?;
    state.session = Some(key);
    sync(state).await;
    Ok(())
}

async fn ask(state: &mut State, name: &str, io: &SessionIo) -> Result<(), String> {
    if unlock_through_app(state).await {
        return Ok(());
    }
    let _asking = Asking::start(name);
    let mut label = "Master password".to_string();
    loop {
        let password = io
            .ask_text("Unlock Bitwarden", &label, true)
            .await
            .map(Zeroizing::new)
            .ok_or("Cancelled.")?;
        match unlock_with(state, &password).await {
            Ok(()) => return Ok(()),
            Err(e) => label = format!("{e} Try again:"),
        }
    }
}

/// Everything that can be used to sign in, or `None` if that takes the master password.
pub async fn entries() -> Result<Option<Vec<Entry>>, String> {
    let mut state = STATE.lock().await;
    // Someone choosing an item may have just added it.
    if state.synced.is_none_or(|at| at.elapsed() > JUST_NOW) {
        sync(&mut state).await;
    }
    let mut found = vault(&mut state, &["list", "items"]).await;
    if matches!(found, Err(Problem::Locked)) && unlock_through_app(&mut state).await {
        found = vault(&mut state, &["list", "items"]).await;
    }
    match found {
        Ok(bytes) => parse::<Vec<Item>>(&bytes).map(|items| Some(list(items))),
        Err(Problem::Locked) => Ok(None),
        Err(Problem::Other(e)) => Err(e),
    }
}

fn list(items: Vec<Item>) -> Vec<Entry> {
    let mut entries: Vec<Entry> = items
        .into_iter()
        .filter_map(|item| {
            let reference = |field: &str, there: bool| {
                // The name is for people, and for messages when the item is gone.
                let name = item.name.replace(char::is_control, " ");
                if there {
                    format!("bw://{}/{field}#{name}", item.id)
                } else {
                    String::new()
                }
            };
            let login = item.login.as_ref();
            let username = login.and_then(|l| l.username.clone()).unwrap_or_default();
            let has = |secret: Option<&Zeroizing<String>>| secret.is_some_and(|s| !s.is_empty());
            let entry = Entry {
                username: reference("username", !username.is_empty()),
                password: reference("password", has(login.and_then(|l| l.password.as_ref()))),
                private_key: reference(
                    "privateKey",
                    has(item.ssh_key.as_ref().and_then(|k| k.private_key.as_ref())),
                ),
                detail: username,
                name: item.name.clone(),
                id: item.id.clone(),
            };
            (!entry.password.is_empty() || !entry.private_key.is_empty()).then_some(entry)
        })
        .collect();
    entries.sort_by_key(|e| (e.name.to_lowercase(), e.detail.to_lowercase()));
    entries
}

pub async fn unlock(password: &str) -> Result<(), String> {
    unlock_with(&mut *STATE.lock().await, password).await
}

/// For something outside a session, which can't ask for the master password.
pub async fn read_unlocked(reference: &str) -> Result<Zeroizing<String>, String> {
    let (id, field, name) = split(reference).ok_or("Not a Bitwarden reference.")?;
    let mut state = STATE.lock().await;
    let mut found = vault(&mut state, &["get", "item", id]).await;
    if matches!(found, Err(Problem::Locked)) && unlock_through_app(&mut state).await {
        found = vault(&mut state, &["get", "item", id]).await;
    }
    match found {
        Ok(bytes) => value(&parse::<Item>(&bytes)?, field)
            .ok_or_else(|| format!("The Bitwarden item \"{name}\" has no {}.", label(field))),
        Err(Problem::Locked) => Err("Bitwarden is locked.".into()),
        Err(Problem::Other(e)) => Err(format!("\"{name}\": {e}")),
    }
}

/// Forgets the session key, without which the vault can't be read. Sessions that are open stay so.
pub async fn lock() {
    STATE.lock().await.session = None;
}

pub fn unlocked() -> bool {
    STATE.try_lock().is_ok_and(|s| s.session.is_some())
}

/// The item's id, the field, and what the item was called.
fn split(reference: &str) -> Option<(&str, &str, &str)> {
    let rest = reference.strip_prefix("bw://")?;
    let (rest, name) = rest.split_once('#').unwrap_or((rest, ""));
    let (id, field) = rest.split_once('/')?;
    // The id goes on the command line, so never let one be read as a flag.
    let valid = !id.is_empty()
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    valid.then_some((id, field, if name.is_empty() { id } else { name }))
}

/// Reads references for one sign-in, and each item only once.
pub struct Reader<'a> {
    /// What the sign-in is for, as shown on its tab.
    name: &'a str,
    io: &'a SessionIo,
    items: HashMap<String, Item>,
}

impl<'a> Reader<'a> {
    pub fn new(name: &'a str, io: &'a SessionIo) -> Self {
        Self {
            name,
            io,
            items: HashMap::new(),
        }
    }

    pub async fn read(&mut self, reference: &str) -> Result<Zeroizing<String>, String> {
        let (id, field, name) = split(reference)
            .filter(|_| is_bw_ref(reference))
            .ok_or("Not a Bitwarden reference. Choose the item again in the connection.")?;
        if !self.items.contains_key(id) {
            let item = self.item(id, name).await?;
            self.items.insert(id.into(), item);
        }
        value(&self.items[id], field)
            .ok_or_else(|| format!("The Bitwarden item \"{name}\" has no {}.", label(field)))
    }

    /// Another session may be asking for the master password, in a tab that isn't in front.
    async fn wait(&self) -> tokio::sync::MutexGuard<'static, State> {
        let mut waiting = std::pin::pin!(STATE.lock());
        let mut shown = None;
        loop {
            tokio::select! {
                state = &mut waiting => {
                    if shown.is_some() {
                        self.io.status("Waiting for Bitwarden…");
                    }
                    return state;
                }
                () = tokio::time::sleep(Duration::from_millis(200)) => {
                    let asking = ASKING.lock().unwrap().clone();
                    if asking.is_some() && asking != shown {
                        let name = asking.as_deref().unwrap_or_default();
                        self.io.status(format!("Bitwarden is locked. Enter your master password in the tab that is opening \"{name}\"."));
                        shown = asking;
                    }
                }
            }
        }
    }

    async fn item(&self, id: &str, name: &str) -> Result<Item, String> {
        let gone = || {
            format!("The item \"{name}\" isn't in Bitwarden any more. Choose another in the connection.")
        };
        self.io.status("Waiting for Bitwarden…");
        let mut state = self.wait().await;
        if state.synced.is_none_or(|at| at.elapsed() > FRESH) {
            sync(&mut state).await;
        }
        loop {
            match vault(&mut state, &["get", "item", id]).await {
                Ok(bytes) => {
                    let item: Item = parse(&bytes)?;
                    return match item.deleted_date {
                        Some(_) => Err(gone()),
                        None => Ok(item),
                    };
                }
                Err(Problem::Locked) => ask(&mut state, self.name, self.io).await?,
                Err(Problem::Other(e)) if e.ends_with("Not found.") => return Err(gone()),
                Err(Problem::Other(e)) => return Err(e),
            }
        }
    }
}

fn label(field: &str) -> &str {
    match field {
        "username" => "user name",
        "privateKey" => "SSH key",
        field => field,
    }
}

fn value(item: &Item, field: &str) -> Option<Zeroizing<String>> {
    let login = item.login.as_ref();
    match field {
        "username" => login?.username.clone().map(Zeroizing::new),
        "password" => login?.password.clone(),
        "privateKey" => item.ssh_key.as_ref()?.private_key.clone(),
        _ => None,
    }
    .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: &str = r#"[
        {"id":"a-1","type":1,"name":"Web","login":{"username":"root","password":"s3cret","totp":null}},
        {"id":"a-2","type":5,"name":"key","login":null,"sshKey":{"privateKey":"PEM","publicKey":"x"}},
        {"id":"a-3","type":2,"name":"Note","secureNote":{"type":0}},
        {"id":"a-4","type":1,"name":"Empty","login":{"username":null,"password":null}}]"#;

    #[test]
    fn lists_references_and_no_secrets() {
        let entries = list(parse(ITEMS.as_bytes()).unwrap());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].private_key, "bw://a-2/privateKey#key");
        assert_eq!(entries[1].password, "bw://a-1/password#Web");
        assert_eq!(entries[1].username, "bw://a-1/username#Web");
        let json = serde_json::to_string(&entries).unwrap();
        assert!(!json.contains("s3cret") && !json.contains("PEM"));
    }

    #[test]
    fn reads_the_field_a_reference_names() {
        let items: Vec<Item> = parse(ITEMS.as_bytes()).unwrap();
        assert_eq!(value(&items[0], "password").unwrap().as_str(), "s3cret");
        assert_eq!(value(&items[1], "privateKey").unwrap().as_str(), "PEM");
        assert!(value(&items[1], "password").is_none());
        assert!(value(&items[3], "username").is_none());
    }

    #[test]
    fn takes_references_apart() {
        let name = "a/b # c";
        let reference = format!("bw://a-1/password#{name}");
        assert_eq!(split(&reference), Some(("a-1", "password", name)));
        assert_eq!(split("bw://a-1/password").unwrap().2, "a-1");
        for bad in [
            "bw://--session/password",
            "bw:///password",
            "bw://a 1/x",
            "op://a/b",
        ] {
            assert_eq!(split(bad), None, "{bad}");
        }
    }

    #[test]
    fn repeats_the_message_and_not_the_warnings_before_it() {
        let stderr = "(node:1) DeprecationWarning: punycode\nInvalid master password.\n\n";
        assert_eq!(complaint(stderr), "Bitwarden: Invalid master password.");
    }

    #[test]
    fn finds_the_session_key_after_other_output() {
        let key = |text: &str| session_key(text.as_bytes()).map(|k| k.to_string());
        assert_eq!(key("Ab+/9=="), Some("Ab+/9==".into()));
        let output = "Unlocking with biometrics...\r\nAb+/9==\r\n";
        assert_eq!(key(output), Some("Ab+/9==".into()));
        assert_eq!(key("Something went wrong."), None);
        assert_eq!(key(""), None);
    }

    #[cfg(windows)]
    #[test]
    fn finds_what_npm_installs() {
        let folder = std::env::temp_dir().join(format!("gangway-bw-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // npm puts a script for other shells next to it.
        std::fs::write(folder.join("bw"), "").unwrap();
        assert_eq!(find([folder.clone()].into_iter()), None);
        std::fs::write(folder.join("bw.cmd"), "").unwrap();
        assert_eq!(
            find([folder.clone()].into_iter()),
            Some(folder.join("bw.cmd"))
        );
        std::fs::remove_dir_all(folder).unwrap();
    }
}
