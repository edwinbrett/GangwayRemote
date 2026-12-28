//! The way to web pages behind a jump host: a SOCKS proxy on this computer, one for each way there,
//! which the pages' browser is told to use for everything. It only works while a page needs it.

use std::{
    collections::HashMap,
    io::{self, ErrorKind},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

use crate::{
    session::{
        route::{Gate, Route},
        SessionIo,
    },
    SignIn,
};

/// Pages ask for many things at once, and each would wait for a jump host that is gone.
const BETWEEN_TRIES: Duration = Duration::from_secs(3);

/// By the jump hosts it goes through. They stay for the life of the app, because browsers with the
/// same profile have to be given the same port.
static GATEWAYS: LazyLock<Mutex<HashMap<String, Arc<Gateway>>>> = LazyLock::new(Mutex::default);

struct Gateway {
    name: String,
    port: u16,
    /// For connecting again. Locked while connecting.
    route: tokio::sync::Mutex<Option<(Route, SessionIo)>>,
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    pages: usize,
    gate: Option<Arc<Gate>>,
    /// Dropping them cuts them off.
    connections: JoinSet<()>,
    failed: Option<Instant>,
}

/// Held by a page. The last one to go disconnects from the jump host.
pub struct Lease(Arc<Gateway>);

impl Lease {
    fn new(gateway: Arc<Gateway>) -> Self {
        gateway.live.lock().unwrap().pages += 1;
        Self(gateway)
    }

    pub fn port(&self) -> u16 {
        self.0.port
    }

    /// For the folder with cookies. The same address behind another jump host can be another
    /// computer, which must not get them.
    pub fn name(&self) -> &str {
        &self.0.name
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut live = self.0.live.lock().unwrap();
        live.pages -= 1;
        if live.pages == 0 {
            let ended = std::mem::take(&mut *live);
            drop(live);
            drop(ended);
            // What was typed to sign in.
            if let Ok(mut route) = self.0.route.try_lock() {
                *route = None;
            }
        }
    }
}

/// A name for the way there, and the port to try first. The same port again after a restart, in
/// case the browser of before is still closing.
fn identify(jumps: &[SignIn]) -> (String, u16) {
    let hops = jumps.iter().map(|(jump, _)| {
        let host = jump.host.trim().to_ascii_lowercase();
        format!("{host}:{}", jump.effective_port())
    });
    let hash = Sha256::digest(hops.collect::<Vec<_>>().join(" ").as_bytes());
    let name = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    (name, 20000 + u16::from_be_bytes([hash[8], hash[9]]) % 20000)
}

fn gateway(jumps: &[SignIn]) -> Result<Arc<Gateway>, String> {
    let (name, port) = identify(jumps);
    let mut gateways = GATEWAYS.lock().unwrap();
    if let Some(gateway) = gateways.get(&name) {
        return Ok(gateway.clone());
    }
    let bind = |port| std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let failed = |e: io::Error| format!("No port for web pages could be opened: {e}");
    let listener = bind(port).or_else(|_| bind(0)).map_err(failed)?;
    listener.set_nonblocking(true).map_err(failed)?;
    let gateway = Arc::new(Gateway {
        name: name.clone(),
        port: listener.local_addr().map_err(failed)?.port(),
        route: Default::default(),
        live: Default::default(),
    });
    let listener = TcpListener::from_std(listener).map_err(failed)?;
    tokio::spawn(listen(listener, gateway.clone()));
    gateways.insert(name, gateway.clone());
    Ok(gateway)
}

/// Signs in to the jump hosts, unless another page did, and checks that they reach the server.
pub async fn enter(
    jumps: Vec<SignIn>,
    host: &str,
    port: u16,
    io: SessionIo,
) -> Result<Lease, String> {
    let gateway = gateway(&jumps)?;
    let lease = Lease::new(gateway.clone());
    let gate = {
        let mut route = gateway.route.lock().await;
        match gateway.gate() {
            Some(gate) => gate,
            None => {
                let mut new = Route {
                    host: host.into(),
                    port,
                    hops: crate::resolve_hops(jumps, &io).await?,
                    gateway: None,
                };
                let gate = new.gate(&io).await.map_err(|f| f.message)?;
                *route = Some((new, io.clone()));
                gateway.keep(gate)
            }
        }
    };
    io.status(format!("Connecting to {host}…"));
    gate.reach(host, port).await.map_err(|f| f.message)?;
    Ok(lease)
}

impl Gateway {
    fn gate(&self) -> Option<Arc<Gate>> {
        let live = self.live.lock().unwrap();
        live.gate.clone().filter(|gate| !gate.is_closed())
    }

    fn keep(&self, gate: Gate) -> Arc<Gate> {
        let gate = Arc::new(gate);
        let mut live = self.live.lock().unwrap();
        // The page may have gone meanwhile.
        if live.pages > 0 {
            live.gate = Some(gate.clone());
        }
        gate
    }

    /// Connects again if the connection to the jump host was lost.
    async fn gate_again(&self) -> Option<Arc<Gate>> {
        if let Some(gate) = self.gate() {
            return Some(gate);
        }
        let mut route = self.route.lock().await;
        if let Some(gate) = self.gate() {
            return Some(gate);
        }
        let failed = self.live.lock().unwrap().failed;
        if failed.is_some_and(|at| at.elapsed() < BETWEEN_TRIES) {
            return None;
        }
        let (route, io) = route.as_mut()?;
        match timeout(Duration::from_secs(60), route.gate(io)).await {
            Ok(Ok(gate)) => Some(self.keep(gate)),
            _ => {
                self.live.lock().unwrap().failed = Some(Instant::now());
                None
            }
        }
    }
}

async fn listen(listener: TcpListener, gateway: Arc<Gateway>) {
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let mut live = gateway.live.lock().unwrap();
        while live.connections.try_join_next().is_some() {}
        if live.pages > 0 {
            let serving = serve(stream, peer, gateway.clone());
            live.connections.spawn(serving);
        }
    }
}

async fn serve(mut stream: TcpStream, peer: SocketAddr, gateway: Arc<Gateway>) {
    let port = gateway.port;
    let ours = tokio::task::spawn_blocking(move || callers::is_ours(peer.port(), port));
    if !ours.await.unwrap_or(false) {
        return;
    }
    let _ = stream.set_nodelay(true);
    let Ok(Ok((host, port))) = timeout(Duration::from_secs(10), asked(&mut stream)).await else {
        return;
    };
    let reached = match gateway.gate_again().await {
        Some(gate) => gate.reach(&host, port).await.ok(),
        None => None,
    };
    let code = if reached.is_some() { 0 } else { 5 };
    let answer = stream.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    if let (Some(mut there), Ok(())) = (reached, answer) {
        // Either side may hang up whenever it likes.
        let _ = tokio::io::copy_bidirectional(&mut stream, &mut there).await;
    }
}

/// The part of SOCKS 5 (RFC 1928) that browsers use. Returns where to connect to.
async fn asked(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> io::Result<(String, u16)> {
    let odd = || io::Error::from(ErrorKind::InvalidData);
    if stream.read_u8().await? != 5 {
        return Err(odd());
    }
    let mut methods = vec![0; stream.read_u8().await?.into()];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        return Err(odd());
    }
    stream.write_all(&[5, 0]).await?;
    let mut request = [0; 4];
    stream.read_exact(&mut request).await?;
    let [5, 1, _, kind] = request else {
        return Err(odd());
    };
    let host = match kind {
        1 => Ipv4Addr::from(stream.read_u32().await?).to_string(),
        3 => {
            let mut name = vec![0; stream.read_u8().await?.into()];
            stream.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| odd())?
        }
        4 => Ipv6Addr::from(stream.read_u128().await?).to_string(),
        _ => return Err(odd()),
    };
    Ok((host, stream.read_u16().await?))
}

/// Browsers can't sign in to a SOCKS proxy, and without a check any program and any user of this
/// computer could go through it into the network behind the jump host.
#[cfg(windows)]
mod callers {
    use std::{collections::HashMap, mem::size_of, ptr::null_mut};

    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE, NO_ERROR},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
        },
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
    };

    const IPV4: u32 = 2;

    /// Whether the connection from this port was made by this app or a program it started.
    pub fn is_ours(from: u16, to: u16) -> bool {
        let Some(mut process) = owner(from, to) else {
            return false;
        };
        let parents = parents();
        // The browser's network part is started by its main part.
        for _ in 0..5 {
            if process == std::process::id() {
                return true;
            }
            match parents.get(&process) {
                Some(parent) => process = *parent,
                None => return false,
            }
        }
        false
    }

    fn owner(from: u16, to: u16) -> Option<u32> {
        let mut size = 0;
        let mut table: Vec<u32> = Vec::new();
        // It can grow between asking for its size and reading it.
        for _ in 0..8 {
            let start = if table.is_empty() {
                null_mut()
            } else {
                table.as_mut_ptr().cast()
            };
            // SAFETY: `size` is the size of `table` in bytes, or zero without one.
            let result = unsafe {
                GetExtendedTcpTable(
                    start,
                    &mut size,
                    0,
                    IPV4,
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            if result == NO_ERROR && !table.is_empty() {
                let count = table[0] as usize;
                // SAFETY: rows of numbers follow the count, as many as it says.
                let rows = unsafe {
                    let first = table.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>();
                    std::slice::from_raw_parts(first, count)
                };
                let port = |raw: u32| u16::from_be(raw as u16);
                return rows
                    .iter()
                    .find(|r| port(r.dwLocalPort) == from && port(r.dwRemotePort) == to)
                    .map(|r| r.dwOwningPid);
            }
            size += 4096;
            table = vec![0; (size as usize).div_ceil(4)];
            size = (table.len() * 4) as u32;
        }
        None
    }

    fn parents() -> HashMap<u32, u32> {
        let mut parents = HashMap::new();
        // SAFETY: the handle is checked, used and closed here, and the entry has its size set.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return parents;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        parents
    }
}

#[cfg(not(windows))]
mod callers {
    pub fn is_ours(_: u16, _: u16) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(bytes: &[u8]) -> io::Result<(String, u16)> {
        let (mut browser, mut here) = tokio::io::duplex(1024);
        browser.write_all(bytes).await?;
        browser.shutdown().await?;
        asked(&mut here).await
    }

    #[tokio::test]
    async fn understands_what_browsers_ask_for() {
        let name = [&[5, 1, 0, 5, 1, 0, 3, 8][..], b"nas.test", &[1, 187]].concat();
        assert_eq!(ask(&name).await.unwrap(), ("nas.test".into(), 443));
        let v4 = [5, 1, 0, 5, 1, 0, 1, 10, 0, 0, 7, 31, 144];
        assert_eq!(ask(&v4).await.unwrap(), ("10.0.0.7".into(), 8080));
        let mut v6 = vec![5, 2, 2, 0, 5, 1, 0, 4];
        v6.extend(Ipv6Addr::LOCALHOST.octets());
        v6.extend([0, 80]);
        assert_eq!(ask(&v6).await.unwrap(), ("::1".into(), 80));
    }

    #[tokio::test]
    async fn refuses_anything_else() {
        assert!(ask(b"GET http://nas.test/ HTTP/1.1\r\n\r\n").await.is_err());
        // Only a sign-in with a password, and listening for connections.
        assert!(ask(&[5, 1, 2]).await.is_err());
        assert!(ask(&[5, 1, 0, 5, 2, 0, 1, 10, 0, 0, 7, 0, 80])
            .await
            .is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn tells_its_own_connections_from_others() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let ours = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let from = ours.local_addr().unwrap().port();
        assert!(callers::is_ours(from, port));
        assert!(!callers::is_ours(from, port.wrapping_add(1)));
    }
}
