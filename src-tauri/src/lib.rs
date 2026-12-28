mod bitwarden;
mod import;
mod model;
mod onepassword;
mod session;
mod ssh_agent;
mod store;
mod trust;
mod web;
mod windows;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use model::{
    is_bw_ref, is_op_ref, AgentApp, CredentialConfig, CredentialMode, Document, Node, NodeKind,
};
use session::{
    retry,
    route::{Hop, Route},
    Answer, DesktopInput, Link, Running, Screen, Sent, SessionCommand, SessionEvent, SessionIo,
    Sessions,
};
use store::Store;
use tauri::{
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
    AppHandle, Manager, State, WebviewWindow, WindowEvent,
};
use tokio::sync::Notify;
use zeroize::Zeroizing;

const DOCUMENT_FILE: &str = "connections.json";
/// From when the app was called Session Manager.
const OLD_IDENTIFIER: &str = "app.sessionmanager.desktop";

struct CurrentDocument(Mutex<Document>);

/// Credentials ready to use, including what was typed, so that a dropped connection can be made
/// again. Dropped, and wiped, when the session ends.
#[derive(Default)]
pub struct Credentials {
    /// The server they are for, as shown when asking something.
    pub name: String,
    pub username: String,
    pub domain: String,
    pub password: Option<Zeroizing<String>>,
    pub private_key: Option<Zeroizing<String>>,
    /// For the private key.
    pub passphrase: Option<Zeroizing<String>>,
    /// Use an SSH agent.
    pub agent: Option<ssh_agent::Choice>,
}

#[tauri::command]
fn load_document(store: State<Store>, current: State<CurrentDocument>) -> Result<Document, String> {
    let document: Document = store.load(DOCUMENT_FILE)?.unwrap_or_default();
    document.validate()?;
    *current.0.lock().unwrap() = document.clone();
    Ok(document)
}

#[tauri::command]
fn save_document(
    document: Document,
    store: State<Store>,
    current: State<CurrentDocument>,
) -> Result<(), String> {
    document.validate()?;
    let mut current = current.0.lock().unwrap();
    store.save(DOCUMENT_FILE, &document)?;
    *current = document;
    Ok(())
}

/// What is saved now, for windows that don't hold it themselves.
#[tauri::command]
fn current_document(current: State<CurrentDocument>) -> Document {
    current.0.lock().unwrap().clone()
}

/// Reads a file's contents, sent as the raw body, without saving anything.
#[tauri::command]
async fn read_import(request: Request<'_>) -> Result<import::Import, String> {
    match request.body() {
        InvokeBody::Raw(bytes) => import::read(bytes),
        // Tauri falls back to JSON if its own protocol is unavailable.
        InvokeBody::Json(value) => {
            let bytes: Vec<u8> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            import::read(&bytes)
        }
    }
}

#[tauri::command]
async fn op_vaults() -> Result<Vec<onepassword::Vault>, String> {
    onepassword::vaults().await
}

#[tauri::command]
async fn op_items(vault: String) -> Result<Vec<onepassword::Item>, String> {
    onepassword::items(&vault).await
}

#[tauri::command]
async fn op_fields(vault: String, item: String) -> Result<Vec<onepassword::Field>, String> {
    onepassword::fields(&vault, &item).await
}

#[tauri::command]
async fn agent_keys(app: AgentApp) -> Result<Vec<ssh_agent::KeyInfo>, String> {
    ssh_agent::list(app).await
}

/// `None` if the vault has to be unlocked first.
#[tauri::command]
async fn bitwarden_items() -> Result<Option<Vec<bitwarden::Entry>>, String> {
    bitwarden::entries().await
}

#[tauri::command]
async fn bitwarden_unlock(password: String) -> Result<(), String> {
    bitwarden::unlock(&Zeroizing::new(password)).await
}

#[tauri::command]
async fn bitwarden_lock() {
    bitwarden::lock().await;
}

#[tauri::command]
fn bitwarden_unlocked() -> bool {
    bitwarden::unlocked()
}

/// `None` if it isn't a reference.
async fn read_reference(
    value: &str,
    bitwarden: &mut bitwarden::Reader<'_>,
) -> Result<Option<Zeroizing<String>>, String> {
    if is_op_ref(value) {
        onepassword::read(value).await.map(Some)
    } else if is_bw_ref(value) {
        bitwarden.read(value).await.map(Some)
    } else {
        Ok(None)
    }
}

async fn resolve_credentials(
    config: CredentialConfig,
    name: String,
    // Ask for a user name if there is none.
    named: bool,
    io: &SessionIo,
) -> Result<Credentials, String> {
    if config.mode == CredentialMode::OnePassword {
        io.status("Waiting for 1Password…");
    }
    let mut bitwarden = bitwarden::Reader::new(&name, io);
    let mut username = match read_reference(&config.username, &mut bitwarden).await? {
        Some(username) => username.to_string(),
        None => config.username,
    };
    let password = match config.mode {
        CredentialMode::OnePassword | CredentialMode::Bitwarden => {
            read_reference(&config.password_ref, &mut bitwarden).await?
        }
        _ => None,
    };
    let private_key = if config.ssh_agent || config.private_key.is_empty() {
        None
    } else if let Some(key) = read_reference(&config.private_key, &mut bitwarden).await? {
        Some(key)
    } else {
        let text = tokio::fs::read_to_string(&config.private_key)
            .await
            .map_err(|e| format!("The private key {} can't be read: {e}", config.private_key))?;
        Some(Zeroizing::new(text))
    };
    if named && username.is_empty() {
        username = io
            .ask_text(&format!("Sign in: {name}"), "User name", false)
            .await
            .ok_or("Cancelled.")?;
    }
    Ok(Credentials {
        name,
        username,
        domain: config.domain,
        password,
        private_key,
        passphrase: None,
        agent: config.ssh_agent.then_some(ssh_agent::Choice {
            app: config.agent_app,
            fingerprint: config.agent_key,
            name: config.agent_key_name,
        }),
    })
}

/// Leaves whatever a full-screen program had set up, so that the next shell starts out usable:
/// the alternate screen, mouse reporting, then the other modes. Leaving the alternate screen
/// restores the saved cursor even if it wasn't in use, so the cursor is saved first.
const RESET_TERMINAL: &[u8] =
    b"\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[!p\r\n";

/// Runs a session until it ends, connecting again if the connection drops.
async fn run_session(
    node: Node,
    credential: CredentialConfig,
    // SSH connections to go through, nearest to this computer first.
    jumps: Vec<(Node, CredentialConfig)>,
    mut screen: Screen,
    io: &SessionIo,
    commands: &mut tokio::sync::mpsc::UnboundedReceiver<SessionCommand>,
) -> Result<(), String> {
    if node.kind.is_managed() {
        if let Some((jump, _)) = jumps.last() {
            return Err(format!(
                "Managing a Windows computer can't go through a jump host yet, and this one is set to use \"{}\". Set its jump host to none to connect directly.",
                jump.name
            ));
        }
    }
    let mut route = Route {
        host: node.host.trim().into(),
        port: node.effective_port(),
        hops: Vec::new(),
    };
    for (jump, credential) in jumps {
        let name = format!("{} (jump host)", jump.name);
        route.hops.push(Hop {
            credentials: resolve_credentials(credential, name, true, io).await?,
            host: jump.host.trim().into(),
            port: jump.effective_port(),
            name: jump.name,
        });
    }
    let mut credentials = match node.kind {
        NodeKind::Folder => return Err("Folders can't be opened.".into()),
        NodeKind::Web => return Err("Web pages have no session.".into()),
        NodeKind::Telnet | NodeKind::Serial => None,
        kind if kind.is_managed() && session::manage::Target::is_local(node.host.trim()) => None,
        _ => {
            let name = if node.name.is_empty() {
                &node.host
            } else {
                &node.name
            };
            // Most VNC servers have a password and no users. Windows computers can be managed with
            // the account that is signed in here.
            let named = matches!(node.kind, NodeKind::Ssh | NodeKind::Rdp);
            Some(resolve_credentials(credential, name.clone(), named, io).await?)
        }
    };
    let target = if node.kind.is_managed() {
        let (host, port) = (node.host.trim(), node.effective_port());
        let credentials = credentials.take();
        Some(session::manage::Target::new(node.kind, host, port, credentials, io).await?)
    } else {
        None
    };
    let mut policy = retry::Policy::default();
    loop {
        let result = match &mut credentials {
            _ if target.is_some() && node.kind == NodeKind::PowerShell => {
                let target = target.as_ref().expect("checked");
                session::manage::shell(target, &mut screen, io, commands).await
            }
            _ if target.is_some() => {
                let target = target.as_ref().expect("checked");
                session::manage::tools(target, io, commands).await
            }
            None if node.kind == NodeKind::Serial => {
                session::serial::run(node.host.trim(), &node.serial, io, commands).await
            }
            None => session::telnet::run(&mut route, &mut screen, io, commands).await,
            Some(credentials) if node.kind == NodeKind::Ssh => {
                let tunnels = &node.tunnels;
                session::ssh::run(&mut route, tunnels, credentials, &mut screen, io, commands).await
            }
            Some(credentials) if node.kind == NodeKind::Vnc => {
                let options = session::vnc::Options {
                    share_clipboard: node.share_clipboard,
                    view_only: node.view_only,
                };
                session::vnc::run(&mut route, credentials, options, io, commands).await
            }
            Some(credentials) => {
                let share = node.share_clipboard;
                session::rdp::run(&mut route, credentials, &mut screen, share, io, commands).await
            }
        };
        let Err(failure) = result else {
            return Ok(());
        };
        let connected = io.take_connected();
        let delay = policy
            .next(&failure, connected)
            .filter(|_| node.auto_reconnect);
        let Some(delay) = delay else {
            return Err(failure.message);
        };
        if connected.is_some()
            && matches!(
                node.kind,
                NodeKind::Ssh | NodeKind::Telnet | NodeKind::Serial | NodeKind::PowerShell
            )
        {
            io.data(RESET_TERMINAL.into())?;
        }
        io.event(SessionEvent::Waiting {
            error: failure.message,
            seconds: delay.as_secs(),
        });
        retry::wait(delay, commands, &mut screen).await;
    }
}

type SignIn = (Node, CredentialConfig);

/// A connection with who signs in, and the jump hosts on the way to it.
fn find_node(
    app: &AppHandle,
    id: &str,
    // A connection that isn't saved, from quick connect.
    quick: Option<Node>,
) -> Result<(Node, CredentialConfig, Vec<SignIn>), String> {
    let state = app.state::<CurrentDocument>();
    let document = state.0.lock().unwrap();
    let (node, credential) = match (document.node(id), quick) {
        (Some(node), _) => (node.clone(), document.effective_credential(id)),
        (None, Some(node)) => (node.clone(), node.credential),
        (None, None) => return Err("That connection no longer exists.".into()),
    };
    let jumps = document
        .jumps(&node)?
        .into_iter()
        .map(|jump| (jump.clone(), document.effective_credential(&jump.id)))
        .collect();
    Ok((node, credential, jumps))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Each one is a named argument in the UI's call.
async fn open_session(
    app: AppHandle,
    window: WebviewWindow,
    session_id: String,
    node_id: String,
    quick: Option<Node>,
    width: u16,
    height: u16,
    scale: u16,
    events: Channel<SessionEvent>,
    data: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    let (node, credential, jumps) = find_node(&app, &node_id, quick)?;
    if node.host.trim().is_empty() {
        return Err("This connection has no host name.".into());
    }
    if let Some((jump, _)) = jumps.iter().find(|(n, _)| n.host.trim().is_empty()) {
        return Err(format!("The jump host \"{}\" has no host name.", jump.name));
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cancel = Arc::new(Notify::new());
    let link = Arc::new(Mutex::new(Link::new((events, data))));
    let running = Running {
        commands: tx,
        cancel: cancel.clone(),
        link: link.clone(),
        window: window.label().into(),
        finished: false,
    };
    app.state::<Sessions>()
        .running
        .lock()
        .unwrap()
        .insert(session_id.clone(), running);
    let io = SessionIo::new(session_id.clone(), app.clone(), link);
    let screen = Screen {
        width,
        height,
        scale,
    };

    // A thread each: IronRDP's futures can't move between threads, and decoding its graphics
    // would otherwise hold up other sessions.
    std::thread::spawn(move || {
        tauri::async_runtime::block_on(async move {
            let work = run_session(node, credential, jumps, screen, &io, &mut rx);
            let result = tokio::select! {
                result = work => result,
                _ = cancel.notified() => Ok(()),
            };
            io.event(SessionEvent::Closed {
                error: result.err(),
            });
            app.state::<Sessions>().finish(&session_id);
        })
    });
    Ok(())
}

#[tauri::command]
fn session_input(id: String, data: String, sessions: State<Sessions>) {
    sessions.send(&id, SessionCommand::Input(data.into_bytes()));
}

/// Each character is one byte. Older mouse reports aren't valid text.
#[tauri::command]
fn session_input_bytes(id: String, data: String, sessions: State<Sessions>) {
    let bytes = data.chars().map(|c| c as u8).collect();
    sessions.send(&id, SessionCommand::Input(bytes));
}

#[tauri::command]
fn session_resize(id: String, width: u16, height: u16, scale: u16, sessions: State<Sessions>) {
    let screen = Screen {
        width,
        height,
        scale,
    };
    sessions.send(&id, SessionCommand::Resize(screen));
}

#[tauri::command]
fn session_break(id: String, sessions: State<Sessions>) {
    sessions.send(&id, SessionCommand::Break);
}

#[tauri::command]
async fn serial_ports() -> Vec<String> {
    session::serial::ports()
}

#[tauri::command]
fn session_retry(id: String, sessions: State<Sessions>) {
    sessions.send(&id, SessionCommand::Retry);
}

#[tauri::command]
fn session_ack(id: String, bytes: usize, sessions: State<Sessions>) {
    sessions.send(&id, SessionCommand::Ack(bytes));
}

#[tauri::command]
fn session_desktop_input(id: String, input: DesktopInput, sessions: State<Sessions>) {
    sessions.send(&id, SessionCommand::Desktop(input));
}

/// Read here because the browser would ask for permission first.
#[tauri::command]
async fn clipboard_text() -> Option<String> {
    session::clipboard::local::text()
}

#[tauri::command]
fn hold_session(id: String, sessions: State<Sessions>) -> Option<Sent> {
    sessions.hold(&id)
}

#[tauri::command]
fn attach_session(
    id: String,
    events: Channel<SessionEvent>,
    data: Channel<InvokeResponseBody>,
    window: WebviewWindow,
    sessions: State<Sessions>,
) -> bool {
    sessions.attach(&id, window.label(), (events, data))
}

#[tauri::command]
fn close_session(id: String, sessions: State<Sessions>) {
    sessions.close(&id);
}

#[tauri::command]
fn answer_prompt(id: String, answer: Answer, sessions: State<Sessions>) {
    sessions.answer(&id, answer);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // The override keeps test data away from real connections.
            let other = std::env::var_os("GANGWAY_DATA_DIR").map(PathBuf::from);
            let browsing = match &other {
                Some(dir) => dir.clone(),
                None => app.path().app_local_data_dir()?,
            };
            app.manage(web::Profile(browsing.join("web")));
            app.manage(windows::UiProfile(other.as_ref().map(|d| d.join("ui"))));
            let dir = match other {
                Some(dir) => dir,
                None => {
                    let dir = app.path().app_config_dir()?;
                    store::carry_over(dir.with_file_name(OLD_IDENTIFIER), dir, DOCUMENT_FILE)
                }
            };
            app.manage(Store::new(dir)?);
            app.manage(CurrentDocument(Mutex::default()));
            app.manage(Sessions::default());
            app.manage(windows::Handoffs::default());
            app.manage(trust::TrustLock::default());
            // Last, because it uses all of these.
            windows::open_main(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Destroyed => {
                window.state::<Sessions>().window_gone(window.label());
                web::window_gone(window.label());
                // The other windows have no connection list of their own.
                if window.label() == windows::MAIN {
                    window.app_handle().exit(0);
                }
            }
            WindowEvent::Moved(_) => web::window_moved(window.label()),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            load_document,
            save_document,
            current_document,
            read_import,
            op_vaults,
            op_items,
            op_fields,
            agent_keys,
            open_session,
            session_input,
            session_resize,
            session_retry,
            session_ack,
            session_desktop_input,
            session_input_bytes,
            bitwarden_items,
            bitwarden_unlock,
            bitwarden_lock,
            bitwarden_unlocked,
            session_break,
            serial_ports,
            clipboard_text,
            hold_session,
            attach_session,
            close_session,
            session::files::files_list,
            session::files::files_make_folder,
            session::files::files_rename,
            session::files::files_delete,
            session::files::files_upload,
            session::files::files_download,
            session::files::files_cancel,
            session::files::show_local,
            session::files::pick_files,
            session::files::pick_folder,
            windows::hand_off,
            windows::take_handoffs,
            windows::window_under_cursor,
            windows::other_windows,
            answer_prompt,
            web::web_open,
            web::web_attach,
            web::web_place,
            web::web_go,
            web::web_fill,
            web::web_close,
        ])
        .run(tauri::generate_context!())
        .expect("Gangway Remote failed to start");
}
