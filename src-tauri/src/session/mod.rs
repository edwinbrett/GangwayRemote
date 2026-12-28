//! Running sessions. Each one is a task that owns its socket and takes commands from the UI.

pub mod clipboard;
mod clipboard_files;
pub mod drive;
pub mod files;
pub mod gateway;
pub mod manage;
mod monitors;
pub mod picture;
pub mod rdp;
pub mod retry;
pub mod route;
pub mod serial;
pub mod sound;
pub mod ssh;
pub mod telnet;
pub mod telnet_proto;
pub mod tls;
pub mod tunnels;
pub mod vnc;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use retry::Failure;
use serde::{Deserialize, Serialize};
use socket2::{SockRef, TcpKeepalive};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::{
    net::TcpStream,
    sync::{mpsc::UnboundedSender, oneshot, Notify},
};

use crate::displays::{around, Display};

/// Stop reading from the server while the UI is this many bytes behind.
pub const MAX_UNACKED: usize = 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DesktopInput {
    /// A key by its place on the keyboard, for RDP.
    Key {
        scancode: u16,
        down: bool,
    },
    /// A key by what it types, as an X11 keysym, for VNC.
    Symbol {
        keysym: u32,
        down: bool,
    },
    MouseMove {
        x: u16,
        y: u16,
    },
    MouseButton {
        button: u8,
        down: bool,
        x: u16,
        y: u16,
    },
    Wheel {
        vertical: bool,
        units: i16,
    },
    ReleaseAll,
    /// The desktop got the keyboard, so the local clipboard may need sharing.
    Focus,
}

/// Columns and rows for terminals, pixels for RDP.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub width: u16,
    pub height: u16,
    /// The display's scaling, in percent. Only for RDP.
    pub scale: u16,
    /// The displays it covers, if it is in full screen on several. Only for RDP.
    pub displays: Vec<Display>,
}

impl Screen {
    /// A desktop over all of the displays. `None` if there is only one.
    pub fn over(displays: Vec<Display>) -> Option<Self> {
        let (_, _, width, height) = around(&displays).filter(|_| displays.len() > 1)?;
        let main = displays.iter().find(|d| d.primary).unwrap_or(&displays[0]);
        Some(Self {
            width: width.try_into().unwrap_or(u16::MAX),
            height: height.try_into().unwrap_or(u16::MAX),
            scale: main.scale,
            displays,
        })
    }
}

#[derive(Debug)]
pub enum SessionCommand {
    Input(Vec<u8>),
    Resize(Screen),
    Ack(usize),
    Desktop(DesktopInput),
    /// Holds a serial line in its break state for a moment.
    Break,
    /// Another window took over. It has none of the picture, and owes no acknowledgements.
    Attached,
    /// Connect again now instead of when the wait is over.
    Retry,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SessionEvent {
    Status {
        message: String,
    },
    Connected,
    /// The connection dropped, and will be tried again.
    Waiting {
        error: String,
        seconds: u64,
    },
    Prompt {
        id: String,
        prompt: Prompt,
    },
    /// A file on its way. Sent again as it progresses.
    Transfer(files::Transfer),
    /// All of a session's tunnels, once connected and whenever one of them changes.
    Tunnels {
        tunnels: Vec<tunnels::State>,
    },
    Closed {
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Prompt {
    /// Answered with `Answer::Text`.
    Text {
        title: String,
        label: String,
        secret: bool,
    },
    /// Answered with `Answer::Confirm`.
    Trust {
        title: String,
        message: String,
        fingerprint: String,
        changed: bool,
    },
    /// Answered with `Answer::Confirm`.
    Confirm {
        title: String,
        message: String,
        /// What the buttons say.
        yes: String,
        no: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Text(String),
    Confirm(bool),
}

pub struct Running {
    pub commands: UnboundedSender<SessionCommand>,
    /// Ends the session at any point, including while connecting or prompting.
    pub cancel: Arc<Notify>,
    pub link: Arc<Mutex<Link>>,
    /// The window that shows it. The session ends if that window goes away.
    pub window: String,
    /// It ended while no window was attached, and the next one still has to hear about it.
    pub finished: bool,
}

type Channels = (Channel<SessionEvent>, Channel<InvokeResponseBody>);

enum Message {
    Event(SessionEvent),
    Data(Vec<u8>),
}

/// Where a session's output goes. While a tab moves between windows it goes nowhere, and waits.
/// Terminals stop at `MAX_UNACKED` and desktops after two frames, so little can pile up.
#[derive(Default)]
pub struct Link {
    channels: Option<Channels>,
    waiting: Vec<Message>,
    sent: Sent,
}

/// How much the attached window has been sent, so that it can tell when it has it all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Sent {
    events: usize,
    data: usize,
}

impl Link {
    pub fn new(channels: Channels) -> Self {
        Self {
            channels: Some(channels),
            ..Default::default()
        }
    }

    fn send(&mut self, message: Message) -> Result<(), String> {
        let Some((events, data)) = &self.channels else {
            self.waiting.push(message);
            return Ok(());
        };
        let result = match message {
            Message::Event(event) => {
                self.sent.events += 1;
                events.send(event)
            }
            Message::Data(bytes) => {
                self.sent.data += 1;
                data.send(InvokeResponseBody::Raw(bytes))
            }
        };
        result.map_err(|e| e.to_string())
    }

    fn hold(&mut self) -> Sent {
        self.channels = None;
        std::mem::take(&mut self.sent)
    }

    fn attach(&mut self, channels: Channels) {
        self.channels = Some(channels);
        self.sent = Sent::default();
        for message in std::mem::take(&mut self.waiting) {
            let _ = self.send(message);
        }
    }
}

#[derive(Default)]
pub struct Sessions {
    pub running: Mutex<HashMap<String, Running>>,
    pub prompts: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
    /// Connected SSH sessions, by id.
    pub files: Mutex<HashMap<String, Arc<files::Files>>>,
}

impl Sessions {
    pub fn send(&self, id: &str, command: SessionCommand) {
        // The session may have just ended, which the UI learns from `Closed`.
        if let Some(session) = self.running.lock().unwrap().get(id) {
            let _ = session.commands.send(command);
        }
    }

    pub fn close(&self, id: &str) {
        if let Some(session) = self.running.lock().unwrap().get(id) {
            session.cancel.notify_one();
        }
        self.running
            .lock()
            .unwrap()
            .retain(|key, session| key != id || !session.finished);
    }

    /// Stops output so that the tab can move. `None` if the session has ended.
    pub fn hold(&self, id: &str) -> Option<Sent> {
        let running = self.running.lock().unwrap();
        let sent = running.get(id)?.link.lock().unwrap().hold();
        Some(sent)
    }

    /// Sends output, and whatever is waiting, to another window. False if there is no session.
    pub fn attach(&self, id: &str, window: &str, channels: Channels) -> bool {
        let mut running = self.running.lock().unwrap();
        let Some(session) = running.get_mut(id) else {
            return false;
        };
        session.window = window.into();
        session.link.lock().unwrap().attach(channels);
        let _ = session.commands.send(SessionCommand::Attached);
        if session.finished {
            running.remove(id);
        }
        true
    }

    /// Makes a window responsible for a session before it attaches.
    pub fn give(&self, id: &str, window: &str) {
        if let Some(session) = self.running.lock().unwrap().get_mut(id) {
            session.window = window.into();
        }
    }

    /// Called once the last event has been sent.
    pub fn finish(&self, id: &str) {
        let mut running = self.running.lock().unwrap();
        if let Some(session) = running.get_mut(id) {
            session.finished = session.link.lock().unwrap().channels.is_none();
            if !session.finished {
                running.remove(id);
            }
        }
    }

    pub fn window_gone(&self, window: &str) {
        let mut running = self.running.lock().unwrap();
        running.retain(|_, session| session.window != window || !session.finished);
        for session in running.values().filter(|s| s.window == window) {
            session.cancel.notify_one();
        }
    }

    pub fn answer(&self, id: &str, answer: Answer) {
        if let Some(tx) = self.prompts.lock().unwrap().remove(id) {
            let _ = tx.send(answer);
        }
    }
}

/// A session's connection back to its tab.
#[derive(Clone)]
pub struct SessionIo {
    pub id: String,
    pub app: tauri::AppHandle,
    pub link: Arc<Mutex<Link>>,
    connected_at: Arc<Mutex<Option<Instant>>>,
}

impl SessionIo {
    pub fn new(id: String, app: tauri::AppHandle, link: Arc<Mutex<Link>>) -> Self {
        Self {
            id,
            app,
            link,
            connected_at: Arc::default(),
        }
    }

    /// How long the connection that just ended lasted, if it was made.
    pub fn take_connected(&self) -> Option<Duration> {
        let at = self.connected_at.lock().unwrap().take();
        at.map(|at| at.elapsed())
    }

    pub fn event(&self, event: SessionEvent) {
        let _ = self.link.lock().unwrap().send(Message::Event(event));
    }

    pub fn status(&self, message: impl Into<String>) {
        self.event(SessionEvent::Status {
            message: message.into(),
        });
    }

    pub fn connected(&self) {
        *self.connected_at.lock().unwrap() = Some(Instant::now());
        self.event(SessionEvent::Connected);
    }

    pub fn data(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.link.lock().unwrap().send(Message::Data(bytes))
    }

    /// Left out while the tab moves to another window, as nobody wants to hear it later.
    pub fn sound(&self, bytes: Vec<u8>) {
        let mut link = self.link.lock().unwrap();
        if link.channels.is_some() {
            let _ = link.send(Message::Data(bytes));
        }
    }

    async fn ask(&self, prompt: Prompt) -> Option<Answer> {
        use tauri::Manager;
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.app
            .state::<Sessions>()
            .prompts
            .lock()
            .unwrap()
            .insert(id.clone(), tx);
        self.event(SessionEvent::Prompt { id, prompt });
        rx.await.ok()
    }

    /// `None` if the user cancelled.
    pub async fn ask_text(&self, title: &str, label: &str, secret: bool) -> Option<String> {
        let prompt = Prompt::Text {
            title: title.into(),
            label: label.into(),
            secret,
        };
        match self.ask(prompt).await {
            Some(Answer::Text(text)) => Some(text),
            _ => None,
        }
    }

    pub async fn ask_confirm(&self, title: &str, message: String, yes: &str, no: &str) -> bool {
        let prompt = Prompt::Confirm {
            title: title.into(),
            message,
            yes: yes.into(),
            no: no.into(),
        };
        matches!(self.ask(prompt).await, Some(Answer::Confirm(true)))
    }

    pub async fn ask_trust(
        &self,
        title: &str,
        message: String,
        fingerprint: &str,
        changed: bool,
    ) -> bool {
        let prompt = Prompt::Trust {
            title: title.into(),
            message,
            fingerprint: fingerprint.into(),
            changed,
        };
        matches!(self.ask(prompt).await, Some(Answer::Confirm(true)))
    }
}

pub async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, Failure> {
    let stream = tokio::time::timeout(
        Duration::from_secs(20),
        TcpStream::connect((host.to_owned(), port)),
    )
    .await
    .map_err(|_| Failure::lost(format!("{host}:{port} didn't respond.")))?
    .map_err(|e| Failure::lost(format!("Couldn't connect to {host}:{port}: {e}")))?;
    let _ = stream.set_nodelay(true);
    // Otherwise an idle session never notices that the network is gone.
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(5));
    let _ = SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Channels that note what they carry.
    fn channels(log: &Arc<Mutex<Vec<String>>>, name: &'static str) -> Channels {
        let (a, b) = (log.clone(), log.clone());
        let events = Channel::new(move |_| {
            a.lock().unwrap().push(format!("{name} event"));
            Ok(())
        });
        let data = Channel::new(move |body| {
            if let InvokeResponseBody::Raw(bytes) = body {
                b.lock().unwrap().push(format!("{name} {bytes:?}"));
            }
            Ok(())
        });
        (events, data)
    }

    #[test]
    fn moving_between_windows_loses_and_repeats_nothing() {
        let log = Arc::default();
        let mut link = Link::new(channels(&log, "old"));
        link.send(Message::Data(vec![1])).unwrap();
        assert_eq!(link.hold(), Sent { events: 0, data: 1 });
        link.send(Message::Data(vec![2])).unwrap();
        link.send(Message::Event(SessionEvent::Closed { error: None }))
            .unwrap();
        link.attach(channels(&log, "new"));
        link.send(Message::Data(vec![3])).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            ["old [1]", "new [2]", "new event", "new [3]"]
        );
        assert_eq!(link.hold(), Sent { events: 1, data: 2 });
    }

    fn running(link: Arc<Mutex<Link>>) -> Running {
        Running {
            commands: tokio::sync::mpsc::unbounded_channel().0,
            cancel: Arc::default(),
            link,
            window: "main".into(),
            finished: false,
        }
    }

    #[test]
    fn a_session_that_ends_while_moving_is_kept_until_the_new_window_hears() {
        let log = Arc::default();
        let sessions = Sessions::default();
        let link = Arc::new(Mutex::new(Link::new(channels(&log, "old"))));
        let insert = |id: &str| {
            let mut all = sessions.running.lock().unwrap();
            all.insert(id.into(), running(link.clone()));
        };
        insert("a");
        sessions.finish("a");
        assert!(sessions.hold("a").is_none());

        insert("b");
        sessions.hold("b").unwrap();
        sessions.finish("b");
        assert!(sessions.attach("b", "other", channels(&log, "new")));
        assert!(!sessions.attach("b", "other", channels(&log, "new")));
    }
}
