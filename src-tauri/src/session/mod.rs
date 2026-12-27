//! Running sessions. Each one is a task that owns its socket and takes commands from the UI.

pub mod clipboard;
pub mod rdp;
pub mod ssh;
pub mod telnet;
pub mod telnet_proto;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::{
    net::TcpStream,
    sync::{mpsc::UnboundedSender, oneshot, Notify},
};

/// Stop reading from the server while the UI is this many bytes behind.
pub const MAX_UNACKED: usize = 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RdpInput {
    Key {
        scancode: u16,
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

#[derive(Debug)]
pub enum SessionCommand {
    Input(Vec<u8>),
    /// Columns and rows for terminals, pixels for RDP.
    Resize {
        width: u16,
        height: u16,
        /// The display's scaling, in percent. Only for RDP.
        scale: u16,
    },
    Ack(usize),
    Rdp(RdpInput),
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SessionEvent {
    Status { message: String },
    Connected,
    Prompt { id: String, prompt: Prompt },
    Closed { error: Option<String> },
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
}

#[derive(Default)]
pub struct Sessions {
    pub running: Mutex<HashMap<String, Running>>,
    pub prompts: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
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
    pub app: tauri::AppHandle,
    pub events: Channel<SessionEvent>,
    pub data: Channel<InvokeResponseBody>,
}

impl SessionIo {
    pub fn event(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    pub fn status(&self, message: impl Into<String>) {
        self.event(SessionEvent::Status {
            message: message.into(),
        });
    }

    pub fn connected(&self) {
        self.event(SessionEvent::Connected);
    }

    pub fn data(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.data
            .send(InvokeResponseBody::Raw(bytes))
            .map_err(|e| e.to_string())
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

pub async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let stream = tokio::time::timeout(
        Duration::from_secs(20),
        TcpStream::connect((host.to_owned(), port)),
    )
    .await
    .map_err(|_| format!("{host}:{port} didn't respond."))?
    .map_err(|e| format!("Couldn't connect to {host}:{port}: {e}"))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}
