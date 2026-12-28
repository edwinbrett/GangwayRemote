// Local-only test servers: SSH 127.0.0.1:2222, Telnet :2323, RDP (NLA) :3390 with the H.264
// graphics pipeline and clipboard, :3391 with neither. user/pass. Also an SSH agent on a named
// pipe, whose keys let in other SSH users. SSH passes connections on to anywhere but port 1.
//
// Keys pressed in RDP: B repaints the whole desktop 60 times, C copies text on the server,
// I copies an image, F copies files. Whatever the client copies is fetched and printed. See vnc.rs for VNC.
use crate::rich::{self, Remote};
use ironrdp::{connector::DesktopSize, server::*};
use russh::{
    server::{self, Auth, Msg, Server as _, Session},
    Channel, ChannelId, Pty,
};
use std::{
    collections::{HashMap, HashSet},
    num::{NonZeroU16, NonZeroUsize},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Default)]
struct Ssh {
    /// Opened, but not used for anything yet.
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// Handled elsewhere: SFTP, and connections passed on.
    files: HashSet<ChannelId>,
}
impl Drop for Ssh {
    fn drop(&mut self) {
        println!("ssh client left");
    }
}
impl server::Server for Ssh {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        Ssh::default()
    }
}
impl server::Handler for Ssh {
    type Error = russh::Error;
    async fn auth_password(&mut self, user: &str, pass: &str) -> Result<Auth, Self::Error> {
        let ok = user == "user" && pass == "pass";
        println!("ssh auth ok={ok}");
        Ok(if ok { Auth::Accept } else { Auth::Reject { proceed_with_methods: Some(russh::MethodSet::from(&[russh::MethodKind::Password][..])), partial_success: false } })
    }
    async fn auth_publickey_offered(&mut self, user: &str, offer: server::PublicKeyOffer<'_>) -> Result<Auth, Self::Error> {
        let (name, ok) = crate::agent::look_up(offer.public_key, user);
        println!("ssh key offered {name} for {user} ok={ok}");
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }
    async fn auth_publickey(&mut self, user: &str, key: server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let (name, ok) = crate::agent::look_up(key.public_key, user);
        println!("ssh key signed {name} for {user} {} ok={ok}", key.algorithm);
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }
    async fn channel_open_session(&mut self, c: Channel<Msg>, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        self.channels.insert(c.id(), c);
        reply.accept().await;
        Ok(())
    }
    async fn channel_open_direct_tcpip(&mut self, c: Channel<Msg>, host: &str, port: u32, _: &str, _: u32, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        use russh::ChannelOpenFailure::{AdministrativelyProhibited, ConnectFailed};
        if port == 1 {
            reply.reject(AdministrativelyProhibited).await;
            return Ok(());
        }
        println!("ssh forward {host}:{port}");
        self.files.insert(c.id());
        // Names that only this server knows.
        let host = if host.ends_with(".test") { "127.0.0.1" } else { host };
        let to = (host.to_owned(), port as u16);
        tokio::spawn(async move {
            match TcpStream::connect(to).await {
                Ok(mut stream) => {
                    let _ = stream.set_nodelay(true);
                    reply.accept().await;
                    let _ = tokio::io::copy_bidirectional(&mut c.into_stream(), &mut stream).await;
                }
                Err(_) => reply.reject(ConnectFailed).await,
            }
        });
        Ok(())
    }
    async fn pty_request(&mut self, _c: ChannelId, term: &str, w: u32, h: u32, _: u32, _: u32, _: &[(Pty, u32)], _s: &mut Session) -> Result<(), Self::Error> {
        println!("ssh pty {term} {w}x{h}");
        Ok(())
    }
    async fn subsystem_request(&mut self, c: ChannelId, name: &str, s: &mut Session) -> Result<(), Self::Error> {
        match self.channels.remove(&c) {
            Some(channel) if name == "sftp" => {
                self.files.insert(c);
                s.channel_success(c)?;
                russh_sftp::server::run(channel.into_stream(), crate::sftp::Remote::new()).await;
            }
            _ => s.channel_failure(c)?,
        }
        Ok(())
    }
    async fn shell_request(&mut self, c: ChannelId, s: &mut Session) -> Result<(), Self::Error> {
        self.channels.remove(&c);
        s.channel_success(c)?;
        s.data(c, b"SSH-READY\r\n$ ".to_vec())?;
        Ok(())
    }
    async fn window_change_request(&mut self, _c: ChannelId, w: u32, h: u32, _: u32, _: u32, _s: &mut Session) -> Result<(), Self::Error> {
        println!("ssh resize {w}x{h}");
        Ok(())
    }
    async fn data(&mut self, c: ChannelId, d: &[u8], s: &mut Session) -> Result<(), Self::Error> {
        if self.files.contains(&c) {
            return Ok(());
        }
        if d.len() > 1 {
            println!("ssh typed {:?}", String::from_utf8_lossy(d));
        }
        if d == b"P" {
            // As shells do that take pasted text as one piece.
            s.data(c, b"\x1b[?2004hPASTE-ON\r\n".to_vec())?;
        } else if d == b"Q" {
            // Asks the terminal what it is.
            s.data(c, b"\x1b[c".to_vec())?;
        } else if d == [4] {
            s.data(c, b"bye\r\n".to_vec())?;
            s.close(c)?;
        } else if d == b"F" {
            let h = s.handle();
            tokio::spawn(async move {
                for i in 0..60_000 {
                    let line = format!("flood line {i:06} ------------------------\r\n");
                    if h.data(c, line.into_bytes()).await.is_err() {
                        return;
                    }
                }
                let _ = h.data(c, b"FLOOD-DONE\r\n".to_vec()).await;
                println!("ssh flood sent");
            });
        } else {
            s.data(c, d.to_vec())?;
        }
        Ok(())
    }
}

/// The console of a virtual machine, for serial sessions. X breaks the connection.
#[cfg(windows)]
async fn console() {
    use tokio::net::windows::named_pipe::ServerOptions;
    const PIPE: &str = r"\\.\pipe\gangway-test-console";
    // One at a time, like a port.
    let mut c = ServerOptions::new().max_instances(1).create(PIPE).unwrap();
    loop {
        c.connect().await.unwrap();
        println!("console opened");
        let mut b = [0u8; 512];
        'open: while let Ok(n) = c.read(&mut b).await {
            if n == 0 {
                break;
            }
            println!("console got {:?}", String::from_utf8_lossy(&b[..n]));
            for byte in &b[..n] {
                let reply: Vec<u8> = match byte {
                    b'X' => break 'open,
                    b'\r' => b"\r\nswitch> ".to_vec(),
                    b'F' => {
                        let mut flood: Vec<u8> = (0..20_000).flat_map(|i| format!("log line {i:05}\r\n").into_bytes()).collect();
                        flood.extend(b"LOG-DONE\r\n");
                        flood
                    }
                    other => vec![*other],
                };
                if c.write_all(&reply).await.is_err() {
                    break 'open;
                }
            }
        }
        println!("console closed");
        c.disconnect().unwrap();
    }
}

async fn telnet() {
    let l = TcpListener::bind("127.0.0.1:2323").await.unwrap();
    loop {
        let (mut c, _) = l.accept().await.unwrap();
        tokio::spawn(async move {
            let _ = c.write_all(&[255, 251, 1, 255, 251, 3, 255, 253, 31, 255, 253, 24]).await;
            let _ = c.write_all(b"TELNET-READY\r\nlogin: ").await;
            let mut b = [0u8; 512];
            while let Ok(n) = c.read(&mut b).await {
                if n == 0 {
                    break;
                }
                println!("telnet got {:?}", &b[..n]);
                if b[0] != 255 && c.write_all(&b[..n]).await.is_err() {
                    break;
                }
            }
        });
    }
}

#[derive(Clone)]
struct Desktop {
    size: Arc<Mutex<DesktopSize>>,
    /// Where the displays are in it. Empty for a single one.
    parts: Arc<Mutex<Vec<rich::Part>>>,
    resized: Arc<Mutex<bool>>,
    clicks: Arc<Mutex<Vec<(u16, u16)>>>,
    burst: Arc<Mutex<u32>>,
    remote: Option<Remote>,
}
impl RdpServerInputHandler for Desktop {
    fn keyboard(&mut self, e: KeyboardEvent) {
        println!("rdp key {e:?}");
        if let KeyboardEvent::Pressed { code, extended: false, .. } = e {
            match (code, &self.remote) {
                (48, _) => *self.burst.lock().unwrap() = 60,
                (46, Some(r)) => r.copy(false),
                (23, Some(r)) => r.copy(true),
                (33, Some(r)) => r.copy_files(),
                (31, Some(r)) => r.play(),
                (32, Some(r)) => r.use_drives(),
                _ => {}
            }
        }
    }
    fn mouse(&mut self, e: MouseEvent) {
        if !matches!(e, MouseEvent::Move { .. }) {
            println!("rdp mouse {e:?}");
        }
        if let MouseEvent::Button { x, y, pressed: true, .. } = e {
            self.clicks.lock().unwrap().push((x, y));
        }
    }
}
struct Updates {
    d: Desktop,
    first: bool,
    pointer: bool,
    gfx: Option<rich::Screen>,
}
fn quadrant(size: DesktopSize, x: u16, y: u16) -> (u8, u8, u8) {
    // Red top-left, green top-right, blue bottom-left, white bottom-right.
    match (x < size.width / 2, y < size.height / 2) {
        (true, true) => (255, 0, 0),
        (false, true) => (0, 255, 0),
        (true, false) => (0, 0, 255),
        _ => (255, 255, 255),
    }
}
fn bitmap(x: u16, y: u16, w: u16, h: u16, f: impl Fn(u16, u16) -> (u8, u8, u8)) -> DisplayUpdate {
    let mut v = Vec::with_capacity(w as usize * h as usize * 4);
    for j in 0..h {
        for i in 0..w {
            let (r, g, b) = f(x + i, y + j);
            v.extend([b, g, r, 255]);
        }
    }
    DisplayUpdate::Bitmap(BitmapUpdate {
        x,
        y,
        width: NonZeroU16::new(w).unwrap(),
        height: NonZeroU16::new(h).unwrap(),
        format: PixelFormat::BgrA32,
        data: v.into(),
        stride: NonZeroUsize::new(w as usize * 4).unwrap(),
    })
}
/// Something like a page of text scrolling: high contrast and different every frame.
fn noise(x: u16, y: u16, shade: u32) -> (u8, u8, u8) {
    let (row, column) = ((y as u32 + shade * 7) / 16, x as u32 / 8);
    let ink = (row * 31 + column * 17 + row * column) % 5 < 2 && (y as u32 + shade * 7) % 16 < 11 && x % 8 < 6;
    if ink { (30, 30, 30) } else { (245, 245, 245) }
}
#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        loop {
            let size = *self.d.size.lock().unwrap();
            if std::mem::take(&mut self.pointer) {
                // A 32x32 opaque magenta square with its hotspot at 5,6.
                return Ok(Some(DisplayUpdate::RGBAPointer(RGBAPointer { cache_index: 0, width: 32, height: 32, hot_x: 5, hot_y: 6, data: [255, 0, 255, 255].repeat(32 * 32) })));
            }
            if let Some(gfx) = &mut self.gfx {
                if !gfx.ready() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
                if std::mem::take(&mut *self.d.resized.lock().unwrap()) {
                    println!("rdp resize to {size:?}");
                    self.first = true;
                }
                let click = self.d.clicks.lock().unwrap().pop();
                let shade = {
                    let mut burst = self.d.burst.lock().unwrap();
                    *burst = burst.saturating_sub(1);
                    *burst
                };
                if std::mem::take(&mut self.first) || click.is_some() || (shade > 0 && !gfx.busy()) {
                    let mut parts = self.d.parts.lock().unwrap().clone();
                    if parts.is_empty() {
                        parts.push((0, 0, size.width, size.height));
                    }
                    gfx.paint(size, &parts, click, |x, y| if shade > 1 { noise(x, y, shade) } else { quadrant(size, x, y) });
                    if shade == 1 {
                        println!("rdp burst sent");
                    }
                } else if shade > 0 {
                    *self.d.burst.lock().unwrap() += 1;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
                continue;
            }
            if std::mem::take(&mut self.first) {
                return Ok(Some(bitmap(0, 0, size.width, size.height, |x, y| quadrant(size, x, y))));
            }
            let shade = {
                let mut burst = self.d.burst.lock().unwrap();
                *burst = burst.saturating_sub(1);
                *burst
            };
            if shade > 0 {
                return Ok(Some(bitmap(0, 0, size.width, size.height, |x, y| if shade > 1 { noise(x, y, shade) } else { quadrant(size, x, y) })));
            }
            if std::mem::take(&mut *self.d.resized.lock().unwrap()) {
                println!("rdp resize to {size:?}");
                return Ok(Some(DisplayUpdate::Resize(size)));
            }
            let click = self.d.clicks.lock().unwrap().pop();
            if let Some((x, y)) = click {
                // A black square marks each click.
                let left = x.clamp(20, size.width - 21) - 20;
                let top = y.clamp(20, size.height - 21) - 20;
                return Ok(Some(bitmap(left, top, 40, 40, |_, _| (0, 0, 0))));
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}
#[async_trait::async_trait]
impl RdpServerDisplay for Desktop {
    async fn size(&mut self) -> DesktopSize {
        *self.size.lock().unwrap()
    }
    async fn monitor_count(&mut self) -> u32 {
        if self.remote.is_some() { 4 } else { 1 }
    }
    async fn request_initial_size(&mut self, s: DesktopSize) -> DesktopSize {
        println!("rdp initial {s:?}");
        *self.size.lock().unwrap() = s;
        self.parts.lock().unwrap().clear();
        s
    }
    async fn updates(&mut self, context: DisplayContext) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let gfx = self.remote.as_ref().zip(context.gfx_handle).map(|(r, h)| rich::Screen::new(h, r.events.clone()));
        println!("rdp display, graphics pipeline {}", gfx.is_some());
        Ok(Box::new(Updates { d: self.clone(), first: true, pointer: true, gfx }))
    }
    fn request_layout(&mut self, l: ironrdp::displaycontrol::pdu::DisplayControlMonitorLayout) {
        println!("rdp monitors {:?}", l.monitors().iter().map(|m| (m.position().unwrap_or_default(), m.dimensions(), m.desktop_scale_factor().unwrap_or(0))).collect::<Vec<_>>());
        {
            let (w, h) = l.desktop_size();
            let at = |m: &ironrdp::displaycontrol::pdu::MonitorLayoutEntry| m.position().unwrap_or_default();
            let left = l.monitors().iter().map(|m| at(m).0).min().unwrap_or(0);
            let top = l.monitors().iter().map(|m| at(m).1).min().unwrap_or(0);
            *self.parts.lock().unwrap() = l.monitors().iter().map(|m| ((at(m).0 - left) as u16, (at(m).1 - top) as u16, m.dimensions().0 as u16, m.dimensions().1 as u16)).collect();
            *self.size.lock().unwrap() = DesktopSize { width: w as u16, height: h as u16 };
            *self.resized.lock().unwrap() = true;
        }
    }
}

pub async fn run() -> anyhow::Result<()> {
    let mut cfg = server::Config::default();
    cfg.keys = vec![russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)?];
    cfg.auth_rejection_time = Duration::from_millis(200);
    let l = TcpListener::bind("127.0.0.1:2222").await?;
    tokio::spawn(async move { Ssh::default().run_on_socket(Arc::new(cfg), &l).await.unwrap() });
    crate::agent::write_vault_key();
    tokio::spawn(telnet());
    #[cfg(windows)]
    tokio::spawn(console());
    tokio::spawn(async { crate::agent::run().await.unwrap() });

    let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let dir = std::env::temp_dir().join("sm-testservers");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("c.pem"), ck.cert.pem())?;
    std::fs::write(dir.join("k.pem"), ck.signing_key.serialize_pem())?;
    let id = TlsIdentityCtx::init_from_paths(&dir.join("c.pem"), &dir.join("k.pem"))?;
    tokio::spawn(crate::gateway::run(id.make_acceptor()?));
    tokio::spawn(crate::vnc::library());
    tokio::spawn(crate::vnc::own(id.make_acceptor()?));
    let plain = serve(&id, 3391, None)?;
    let remote = Remote::default();
    let rich = serve(&id, 3390, Some(remote))?;
    println!("servers ready");
    tokio::task::LocalSet::new()
        .run_until(async { tokio::try_join!(plain.run_owned(), rich.run_owned()) })
        .await?;
    Ok(())
}

struct Ready(RdpServer);
impl Ready {
    async fn run_owned(mut self) -> anyhow::Result<()> {
        Ok(self.0.run().await?)
    }
}

fn serve(id: &TlsIdentityCtx, port: u16, remote: Option<Remote>) -> anyhow::Result<Ready> {
    let d = Desktop {
        size: Arc::new(Mutex::new(DesktopSize { width: 800, height: 600 })),
        parts: Default::default(),
        resized: Default::default(),
        clicks: Default::default(),
        burst: Default::default(),
        remote: remote.clone(),
    };
    let mut s = RdpServer::builder()
        .with_addr(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .with_hybrid(id.make_acceptor()?, id.pub_key.clone())
        .with_input_handler(d.clone())
        .with_display_handler(d)
        .with_honor_client_desktop_size(Some(DesktopSize { width: 8192, height: 8192 }))
        .with_gfx_factory(remote.clone().map(|r| Box::new(r) as _))
        .with_sound_factory(remote.clone().map(|r| Box::new(r) as _))
        .with_rdpdr_factory(remote.clone().map(|r| Box::new(r) as _))
        .with_cliprdr_factory(remote.map(|r| Box::new(r) as _))
        .build();
    s.set_credentials(Some(Credentials { username: "user".into(), password: "pass".into(), domain: None }));
    Ok(Ready(s))
}
