// VNC test servers. 127.0.0.1:5900 is an independent library, with ZRLE and a VNC password ("pass").
// :5901 is written here for what that library lacks: a certificate with a user name and password
// (user/pass), pointer images, resizing, copied areas and text from the server.
//
// Both show the same quadrants as RDP and mark clicks with a black square. Keys on :5900: B repaints
// the whole desktop 60 times. On :5901: R resizes it, M copies the top left quadrant over the bottom
// right one, C copies text on the server.
use rustvncserver::{server::ServerEvent, VncServer};
use std::sync::Arc;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;

fn quadrant(w: u16, h: u16, x: u16, y: u16) -> [u8; 4] {
    match (x < w / 2, y < h / 2) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        _ => [255, 255, 255, 255],
    }
}
fn picture(w: u16, h: u16, f: impl Fn(u16, u16) -> [u8; 4]) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

const W: u16 = 1024;
const H: u16 = 768;

/// The library only listens on every address, so it connects to a local port here instead.
pub async fn library() {
    let l = TcpListener::bind("127.0.0.1:5900").await.unwrap();
    loop {
        let (mut client, _) = l.accept().await.unwrap();
        tokio::spawn(async move {
            let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = inner.local_addr().unwrap().port();
            let (server, mut events) = VncServer::new(W, H, "Library".into(), Some("pass".into()));
            let server = Arc::new(server);
            let quadrants = |x, y| quadrant(W, H, x, y);
            server.framebuffer().update_from_slice(&picture(W, H, quadrants)).await.unwrap();
            let connecting = server.clone();
            tokio::spawn(async move { connecting.connect_reverse("127.0.0.1".into(), port).await });
            let (mut stream, _) = inner.accept().await.unwrap();
            let _ = (client.set_nodelay(true), stream.set_nodelay(true));
            let (mut from_client, mut to_client) = client.split();
            let (mut from_server, mut to_server) = stream.split();
            let work = async {
                let mut buttons = 0;
                while let Some(event) = events.recv().await {
                    match event {
                        ServerEvent::ClientConnected { .. } => println!("vnc signed in"),
                        ServerEvent::KeyPress { down, key, .. } => {
                            println!("vnc key {key:x} {down}");
                            if key == 0x62 && down {
                                for i in (0..60u16).rev() {
                                    let noise = |x: u16, y: u16| match (x / 8 * 31 + (y + i * 7) / 16 * 17) % 5 < 2 {
                                        true => [30, 30, 30, 255],
                                        false => [245, 245, 245, 255],
                                    };
                                    let frame = if i > 0 { picture(W, H, noise) } else { picture(W, H, quadrants) };
                                    server.framebuffer().update_from_slice(&frame).await.unwrap();
                                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                                }
                                println!("vnc burst sent");
                            }
                        }
                        ServerEvent::PointerMove { x, y, button_mask, .. } => {
                            if button_mask != buttons {
                                println!("vnc buttons {button_mask} at {x},{y}");
                            }
                            if button_mask & 1 != 0 && buttons & 1 == 0 {
                                let (left, top) = (x.clamp(20, W - 21) - 20, y.clamp(20, H - 21) - 20);
                                server.framebuffer().update_cropped(&[0, 0, 0, 255].repeat(1600), left, top, 40, 40).await.unwrap();
                            }
                            buttons = button_mask;
                        }
                        ServerEvent::CutText { text, .. } => println!("vnc text {text:?}"),
                        _ => {}
                    }
                }
            };
            tokio::select! {
                // The library doesn't hang up by itself, so either end is enough.
                _ = tokio::io::copy(&mut from_client, &mut to_server) => {}
                _ = tokio::io::copy(&mut from_server, &mut to_client) => {}
                _ = work => {}
            }
            server.disconnect_all_clients().await;
            println!("vnc client left");
        });
    }
}

pub async fn own(tls: TlsAcceptor) {
    let l = TcpListener::bind("127.0.0.1:5901").await.unwrap();
    loop {
        let (client, _) = l.accept().await.unwrap();
        let tls = tls.clone();
        tokio::spawn(async move { println!("vnc own ended {:?}", serve(client, tls).await) });
    }
}

async fn serve(mut s: TcpStream, tls: TlsAcceptor) -> std::io::Result<()> {
    s.set_nodelay(true)?;
    s.write_all(b"RFB 003.008\n").await?;
    s.read_exact(&mut [0; 12]).await?;
    // VeNCrypt and a VNC password, which isn't what should be chosen.
    s.write_all(&[2, 2, 19]).await?;
    let kind = s.read_u8().await?;
    println!("vnc own security {kind}");
    if kind != 19 {
        return Ok(());
    }
    s.write_all(&[0, 2]).await?;
    s.read_exact(&mut [0; 2]).await?;
    s.write_all(&[0, 2]).await?;
    // TLSVnc and X509Plain.
    s.write_u32(258).await?;
    s.write_u32(262).await?;
    println!("vnc own kind {}", s.read_u32().await?);
    s.write_u8(1).await?;
    desktop(tls.accept(s).await?).await
}

async fn head(s: &mut (impl AsyncWrite + Unpin), at: [u16; 4], encoding: i32) -> std::io::Result<()> {
    for v in at {
        s.write_u16(v).await?;
    }
    s.write_i32(encoding).await
}

async fn desktop(mut s: impl AsyncRead + AsyncWrite + Unpin) -> std::io::Result<()> {
    let (user, pass) = (s.read_u32().await?, s.read_u32().await?);
    let mut both = vec![0; (user + pass) as usize];
    s.read_exact(&mut both).await?;
    let ok = both == b"userpass";
    println!("vnc own auth ok={ok}");
    if !ok {
        s.write_u32(1).await?;
        s.write_u32(12).await?;
        s.write_all(b"Wrong again.").await?;
        return s.flush().await;
    }
    s.write_u32(0).await?;
    s.flush().await?;
    println!("vnc own shared {}", s.read_u8().await?);
    let (mut w, mut h) = (800u16, 600u16);
    s.write_u16(w).await?;
    s.write_u16(h).await?;
    s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]).await?;
    s.write_u32(3).await?;
    s.write_all(b"Own").await?;
    s.flush().await?;

    let (mut pointer, mut asked, mut full) = (true, false, false);
    let (mut resize, mut copy) = (false, false);
    let mut mark: Option<(u16, u16)> = None;
    let mut buttons = 0;
    loop {
        match s.read_u8().await? {
            0 => drop(s.read_exact(&mut [0; 19]).await?),
            2 => {
                s.read_u8().await?;
                for _ in 0..s.read_u16().await? {
                    s.read_i32().await?;
                }
            }
            3 => {
                full |= s.read_u8().await? == 0;
                s.read_exact(&mut [0; 8]).await?;
                asked = true;
            }
            4 => {
                let down = s.read_u8().await? == 1;
                s.read_u16().await?;
                let key = s.read_u32().await?;
                println!("vnc own key {key:x} {down}");
                match (key, down) {
                    (0x72, true) => resize = true,
                    (0x6d, true) => copy = true,
                    (0x63, true) => {
                        // Latin-1.
                        s.write_all(&[3, 0, 0, 0, 0, 0, 0, 13]).await?;
                        s.write_all(b"caf\xe9\nline two").await?;
                    }
                    _ => {}
                }
            }
            5 => {
                let mask = s.read_u8().await?;
                let (x, y) = (s.read_u16().await?, s.read_u16().await?);
                if mask != buttons {
                    println!("vnc own buttons {mask} at {x},{y}");
                }
                if mask & 1 != 0 && buttons & 1 == 0 {
                    mark = Some((x.clamp(20, w - 21) - 20, y.clamp(20, h - 21) - 20));
                }
                buttons = mask;
            }
            6 => {
                s.read_exact(&mut [0; 3]).await?;
                let mut text = vec![0; s.read_u32().await? as usize];
                s.read_exact(&mut text).await?;
                println!("vnc own text {text:?}");
            }
            other => panic!("vnc own got message {other}"),
        }
        if asked && (full || resize || copy || mark.is_some()) {
            asked = false;
            // Ends with a marker instead of counting first.
            s.write_all(&[0, 0, 255, 255]).await?;
            if std::mem::take(&mut resize) {
                (w, h) = (1000, 500);
                println!("vnc own resize");
                head(&mut s, [0, 0, w, h], -223).await?;
            } else if std::mem::take(&mut full) {
                head(&mut s, [0, 0, w, h], 0).await?;
                s.write_all(&picture(w, h, |x, y| quadrant(w, h, x, y))).await?;
            }
            if std::mem::take(&mut pointer) {
                // 16x16 magenta with its hotspot at 5,6. Only the left half shows.
                head(&mut s, [5, 6, 16, 16], -239).await?;
                s.write_all(&[255, 0, 255, 0].repeat(256)).await?;
                s.write_all(&[255, 0].repeat(16)).await?;
            }
            if std::mem::take(&mut copy) {
                head(&mut s, [w / 2, h / 2, w / 2, h / 2], 1).await?;
                s.write_all(&[0; 4]).await?;
            }
            if let Some((x, y)) = mark.take() {
                head(&mut s, [x, y, 40, 40], 0).await?;
                s.write_all(&[0; 6400]).await?;
            }
            head(&mut s, [0; 4], -224).await?;
        }
        s.flush().await?;
    }
}
