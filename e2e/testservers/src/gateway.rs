// A Remote Desktop Gateway on :4443, over WebSocket. gwuser/gwpass, or user/pass as at the servers.
// It knows names that end in .test, and allows all of them but denied.test.
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    tungstenite::{protocol::Role, Message},
    WebSocketStream,
};

const ALLOWED: [&str; 2] = ["Basic Z3d1c2VyOmd3cGFzcw==", "Basic dXNlcjpwYXNz"];

fn packet(kind: u16, body: &[u8]) -> Message {
    let mut out = kind.to_le_bytes().to_vec();
    out.extend([0, 0]);
    out.extend((body.len() as u32 + 8).to_le_bytes());
    out.extend(body);
    Message::Binary(out.into())
}

pub async fn run(tls: TlsAcceptor) {
    let listener = TcpListener::bind("127.0.0.1:4443").await.unwrap();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let tls = tls.clone();
        tokio::spawn(async move {
            if serve(stream, tls).await.is_none() {
                println!("gateway connection ended");
            }
        });
    }
}

async fn serve(stream: TcpStream, tls: TlsAcceptor) -> Option<()> {
    let mut stream = tls.accept(stream).await.ok()?;
    loop {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.ok()?);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let sent = head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("authorization")));
        let fine = sent.is_some_and(|(_, value)| ALLOWED.contains(&value));
        if sent.is_some() {
            println!("gateway sign-in ok={fine}");
        }
        if fine {
            break;
        }
        stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"RDG\"\r\nContent-Length: 0\r\n\r\n").await.ok()?;
    }
    stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n").await.ok()?;
    let (mut out, mut messages) = WebSocketStream::from_raw_socket(stream, Role::Server, None).await.split();
    let server = loop {
        let message = messages.next().await?.ok()?.into_data();
        let body = &message[8..];
        let reply = match message[0] {
            1 => packet(2, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0]),
            4 => packet(5, &[0; 10]),
            6 => packet(7, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x80]),
            8 => {
                let port = u16::from_le_bytes([body[2], body[3]]);
                let name: Vec<u16> = body[8..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
                let name = String::from_utf16_lossy(&name);
                println!("gateway channel {name}:{port}");
                let error: u32 = if !name.ends_with(".test") || name == "denied.test" { 0x8007_59DA } else { 0 };
                let mut answer = error.to_le_bytes().to_vec();
                answer.extend([0; 4]);
                out.send(packet(9, &answer)).await.ok()?;
                if error != 0 {
                    return Some(());
                }
                let stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
                let _ = stream.set_nodelay(true);
                break stream;
            }
            _ => return None,
        };
        out.send(reply).await.ok()?;
    };
    let (mut from, mut to) = server.into_split();
    let down = async {
        let mut buffer = vec![0; 30_000];
        while let Ok(n @ 1..) = from.read(&mut buffer).await {
            let mut body = (n as u16).to_le_bytes().to_vec();
            body.extend(&buffer[..n]);
            if out.send(packet(0xA, &body)).await.is_err() {
                break;
            }
        }
    };
    let up = async {
        while let Some(Ok(message)) = messages.next().await {
            let data = message.into_data();
            if data.first() == Some(&0xA) && to.write_all(&data[10..]).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { _ = down => {}, _ = up => {} }
    println!("gateway channel closed");
    Some(())
}
