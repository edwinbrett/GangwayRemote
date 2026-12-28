//! Reaching a server, directly or through SSH servers in front of it.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use russh::{client::Handle, ChannelOpenFailure};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    task::JoinSet,
};

use super::{
    connect_tcp,
    gateway::Gateway,
    retry::Failure,
    ssh::{self, Client},
    SessionIo,
};
use crate::Credentials;

/// A server, and what it was reached through. The same address behind two jump hosts can be two
/// different machines, so an identity is only trusted for the way it was reached.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub host: String,
    pub port: u16,
    /// Addresses of the jump hosts, nearest to this computer first.
    pub via: Vec<String>,
}

/// An SSH server to go through.
pub struct Hop {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub credentials: Credentials,
}

pub struct Route {
    pub host: String,
    pub port: u16,
    /// Nearest to this computer first.
    pub hops: Vec<Hop>,
    /// For RDP, instead of `hops`.
    pub gateway: Option<Gateway>,
}

impl Route {
    /// The jump host at `index`, or after the last one the server itself.
    fn stop(&self, index: usize) -> Place {
        let (host, port) = match self.hops.get(index) {
            Some(hop) => (&hop.host, hop.port),
            None => (&self.host, self.port),
        };
        let before = self.hops.iter().take(index);
        let mut via: Vec<_> = before.map(|h| format!("{}:{}", h.host, h.port)).collect();
        via.extend(self.gateway.as_ref().map(|g| {
            let Place { host, port, .. } = g.place();
            format!("{host}:{port}")
        }));
        Place {
            host: host.clone(),
            port,
            via,
        }
    }

    pub fn server(&self) -> Place {
        self.stop(self.hops.len())
    }

    /// Connects to the server, signing in to the jump hosts on the way. What is typed for that is
    /// kept for connecting again.
    pub async fn open(&mut self, io: &SessionIo) -> Result<Wire, Failure> {
        if self.hops.is_empty() {
            return self.first(io).await;
        }
        let gate = self.gate(io).await?;
        let server = self.server();
        connecting(&server, io);
        Wire::through(gate, &server).await
    }

    async fn first(&self, io: &SessionIo) -> Result<Wire, Failure> {
        let first = self.stop(0);
        connecting(&first, io);
        let stream = connect_tcp(&first.host, first.port).await?;
        let address = stream.local_addr();
        let address = address.map_err(|e| Failure::lost(e.to_string()))?;
        Ok(Wire::new(Box::new(stream), address))
    }

    /// Signs in to the jump hosts only. There has to be one.
    pub async fn gate(&mut self, io: &SessionIo) -> Result<Gate, Failure> {
        let mut wire = self.first(io).await?;
        let last = self.hops.len() - 1;
        for index in 0.. {
            let (place, next) = (self.stop(index), self.stop(index + 1));
            let hop = &mut self.hops[index];
            let address = wire.address;
            let handle = ssh::sign_in(wire, place, &mut hop.credentials, io)
                .await
                .map_err(|f| Failure {
                    message: format!("Jump host \"{}\": {}", hop.name, f.message),
                    ..f
                })?;
            let gate = Gate {
                handle,
                address,
                name: hop.name.clone(),
            };
            if index == last {
                return Ok(gate);
            }
            connecting(&next, io);
            wire = Wire::through(gate, &next).await?;
        }
        unreachable!("the last one returns")
    }
}

fn connecting(place: &Place, io: &SessionIo) {
    io.status(format!("Connecting to {}…", place.host));
}

/// A connection to the last jump host, which can lead to many servers. Dropping it disconnects.
pub struct Gate {
    /// In turn owns the connection to the one before it.
    handle: Handle<Client>,
    address: SocketAddr,
    name: String,
}

impl Gate {
    pub async fn reach(&self, host: &str, port: u16) -> Result<Box<dyn Stream>, Failure> {
        let place = format!("{host}:{port}");
        // Servers log the originator, and are told nothing about this computer.
        let opening = self
            .handle
            .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0);
        let channel = tokio::time::timeout(Duration::from_secs(20), opening)
            .await
            .map_err(|_| Failure::lost(format!("{place} didn't respond to \"{}\".", self.name)))?
            .map_err(|e| refused(e, &self.name, &place))?;
        Ok(Box::new(channel.into_stream()))
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Waits until the connection to the jump host is lost.
    pub async fn closed(&self) -> Failure {
        while !self.is_closed() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Failure::lost(format!("The connection to \"{}\" was lost.", self.name))
    }

    /// Opens a port on this computer that leads to one server, until the tasks are dropped.
    pub async fn forward(
        self: &Arc<Self>,
        host: &str,
        port: u16,
    ) -> io::Result<(u16, JoinSet<()>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let local = listener.local_addr()?.port();
        let (gate, host) = (self.clone(), host.to_owned());
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            // Dropped along with this, which ends them.
            let mut connections = JoinSet::new();
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                while connections.try_join_next().is_some() {}
                let (gate, host) = (gate.clone(), host.clone());
                connections.spawn(async move {
                    let _ = stream.set_nodelay(true);
                    if let Ok(mut there) = gate.reach(&host, port).await {
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut there).await;
                    }
                });
            }
        });
        Ok((local, tasks))
    }
}

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// A connection to a server. Dropping it also disconnects from the jump hosts.
pub struct Wire {
    // Before `jump`, so that it closes while there still is a connection to close it on.
    // Never locked: it only makes this `Sync`, which IronRDP asks for.
    stream: Mutex<Box<dyn Stream>>,
    jump: Option<Gate>,
    /// This computer's end of the first connection.
    pub address: SocketAddr,
}

impl Wire {
    pub fn new(stream: Box<dyn Stream>, address: SocketAddr) -> Self {
        Self {
            stream: Mutex::new(stream),
            jump: None,
            address,
        }
    }

    fn stream(&mut self) -> Pin<&mut Box<dyn Stream>> {
        Pin::new(self.stream.get_mut().unwrap())
    }

    async fn through(jump: Gate, to: &Place) -> Result<Self, Failure> {
        let stream = jump.reach(&to.host, to.port).await?;
        Ok(Self {
            stream: Mutex::new(stream),
            address: jump.address,
            jump: Some(jump),
        })
    }
}

/// Why an SSH server didn't connect to `place`.
pub fn refused(error: russh::Error, name: &str, place: &str) -> Failure {
    match error {
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited) => {
            format!("\"{name}\" doesn't allow connections to {place}. Its SSH server may have TCP forwarding turned off.").into()
        }
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::UnknownChannelType) => {
            format!("\"{name}\" can't pass connections on to other servers.").into()
        }
        russh::Error::ChannelOpenFailure(_) => {
            Failure::lost(format!("\"{name}\" couldn't connect to {place}."))
        }
        e => Failure::lost(format!("The connection to \"{name}\" was lost: {e}")),
    }
}

impl AsyncRead for Wire {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = self.stream().poll_read(cx, buf);
        // Losing the jump host looks like the server hanging up, which wouldn't be retried.
        let ended = matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() == before;
        if ended && buf.remaining() > 0 && self.jump.as_ref().is_some_and(Gate::is_closed) {
            let message = "the jump host disconnected";
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionReset, message)));
        }
        result
    }
}

impl AsyncWrite for Wire {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.stream().poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.stream().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.stream().poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::retry::Retry;

    fn hop(host: &str) -> Hop {
        Hop {
            name: host.into(),
            host: host.into(),
            port: 22,
            credentials: Credentials::default(),
        }
    }

    #[test]
    fn each_stop_knows_what_it_was_reached_through() {
        let route = Route {
            host: "db".into(),
            port: 3389,
            hops: vec![hop("outer"), hop("inner")],
            gateway: None,
        };
        assert!(route.stop(0).via.is_empty());
        assert_eq!(route.stop(1).via, ["outer:22"]);
        let server = route.server();
        assert_eq!((server.host.as_str(), server.port), ("db", 3389));
        assert_eq!(server.via, ["outer:22", "inner:22"]);
    }

    #[test]
    fn only_a_refusal_by_policy_is_final() {
        let refusal =
            |reason| refused(russh::Error::ChannelOpenFailure(reason), "Bastion", "db:22").retry;
        assert_eq!(
            refusal(ChannelOpenFailure::AdministrativelyProhibited),
            Retry::No
        );
        // The server behind it may be restarting.
        assert_eq!(refusal(ChannelOpenFailure::ConnectFailed), Retry::Yes);
    }
}
