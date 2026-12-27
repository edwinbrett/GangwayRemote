//! Ports on this computer that lead through an SSH session to somewhere its server can reach.

use std::{
    io::{self, ErrorKind},
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};

use russh::client::Handle;
use serde::Serialize;
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

use super::{route, ssh::Client, SessionEvent, SessionIo};
use crate::model::Tunnel;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    #[serde(flatten)]
    tunnel: Tunnel,
    /// Why it isn't open, or why the last connection through it failed.
    error: Option<String>,
}

/// The tunnels of one session, as last told to the UI.
struct Board {
    states: Mutex<Vec<State>>,
    io: SessionIo,
}

impl Board {
    fn set(&self, index: usize, error: Option<String>) {
        let mut states = self.states.lock().unwrap();
        if states[index].error != error {
            states[index].error = error;
            self.tell(&states);
        }
    }

    fn tell(&self, states: &[State]) {
        self.io.event(SessionEvent::Tunnels {
            tunnels: states.to_vec(),
        });
    }
}

/// Opens the tunnels until the result is dropped, which also cuts what goes through them. One that
/// can't be opened says so and leaves the session and the others alone.
pub async fn open(
    tunnels: &[Tunnel],
    handle: &Arc<Handle<Client>>,
    server: &str,
    io: &SessionIo,
) -> JoinSet<()> {
    let mut running = JoinSet::new();
    if tunnels.is_empty() {
        return running;
    }
    let mut listeners = Vec::new();
    let mut states = Vec::new();
    for tunnel in tunnels {
        // Only programs on this computer may use it, not others on the network.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, tunnel.local_port)).await;
        states.push(State {
            tunnel: tunnel.clone(),
            error: listener
                .as_ref()
                .err()
                .map(|e| explain(e, tunnel.local_port)),
        });
        listeners.push(listener.ok());
    }
    let board = Arc::new(Board {
        states: Mutex::new(states),
        io: io.clone(),
    });
    board.tell(&board.states.lock().unwrap());
    for (index, (listener, tunnel)) in listeners.into_iter().zip(tunnels).enumerate() {
        if let Some(listener) = listener {
            let end = End {
                index,
                tunnel: tunnel.clone(),
                handle: handle.clone(),
                server: server.into(),
                board: board.clone(),
            };
            running.spawn(listen(listener, Arc::new(end)));
        }
    }
    running
}

fn explain(error: &io::Error, port: u16) -> String {
    match error.kind() {
        ErrorKind::AddrInUse => format!(
            "Port {port} is already in use on this computer, perhaps by another tab with this tunnel."
        ),
        ErrorKind::PermissionDenied => {
            format!("This computer doesn't allow programs to use port {port}. Choose another.")
        }
        _ => format!("Port {port} couldn't be opened: {error}"),
    }
}

/// The far side of a tunnel.
struct End {
    index: usize,
    tunnel: Tunnel,
    handle: Arc<Handle<Client>>,
    server: String,
    board: Arc<Board>,
}

async fn listen(listener: TcpListener, end: Arc<End>) {
    // Dropped along with this, which ends them.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    connections.spawn(carry(stream, end.clone()));
                }
                // Such as a caller that gave up already, or too many open files.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

async fn carry(mut stream: TcpStream, end: Arc<End>) {
    let _ = stream.set_nodelay(true);
    let Tunnel { host, port, .. } = &end.tunnel;
    let opening = end
        .handle
        .channel_open_direct_tcpip(host, (*port).into(), "127.0.0.1", 0);
    match opening.await {
        Ok(channel) => {
            end.board.set(end.index, None);
            // Either side may hang up whenever it likes.
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut channel.into_stream()).await;
        }
        Err(e) => {
            let failure = route::refused(e, &end.server, &format!("{host}:{port}"));
            end.board.set(end.index, Some(failure.message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explains_a_port_that_is_taken() {
        let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = first.local_addr().unwrap().port();
        let error = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap_err();
        assert!(explain(&error, port).contains("already in use"));
    }
}
