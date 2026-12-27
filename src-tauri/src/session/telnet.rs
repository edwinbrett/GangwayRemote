use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc::UnboundedReceiver,
};

use super::{
    connect_tcp, retry::Failure, telnet_proto::Telnet, Screen, SessionCommand, SessionIo,
    MAX_UNACKED,
};

pub async fn run(
    host: &str,
    port: u16,
    screen: &mut Screen,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let lost = |e: std::io::Error| Failure::lost(format!("The connection was lost: {e}"));
    let stream: TcpStream = connect_tcp(host, port).await?;
    let (mut reader, mut writer) = stream.into_split();
    let mut telnet = Telnet::new(screen.width, screen.height);
    let mut buffer = vec![0u8; 16 * 1024];
    let mut unacked = 0usize;
    io.connected();

    loop {
        tokio::select! {
            read = reader.read(&mut buffer), if unacked < MAX_UNACKED => {
                let n = read.map_err(lost)?;
                if n == 0 {
                    return Ok(());
                }
                let (output, reply) = telnet.receive(&buffer[..n]);
                if !reply.is_empty() {
                    writer.write_all(&reply).await.map_err(lost)?;
                }
                if !output.is_empty() {
                    unacked += output.len();
                    io.data(output)?;
                }
            }
            command = commands.recv() => match command {
                Some(SessionCommand::Input(data)) => {
                    if telnet.local_echo() {
                        let echo = String::from_utf8_lossy(&data).replace('\r', "\r\n").into_bytes();
                        unacked += echo.len();
                        io.data(echo)?;
                    }
                    writer.write_all(&telnet.encode(&data)).await.map_err(lost)?;
                }
                Some(SessionCommand::Resize(size)) => {
                    *screen = size;
                    writer.write_all(&telnet.resize(size.width, size.height)).await.map_err(lost)?;
                }
                Some(SessionCommand::Ack(n)) => unacked = unacked.saturating_sub(n),
                Some(SessionCommand::Attached) => unacked = 0,
                Some(SessionCommand::Rdp(_) | SessionCommand::Retry) => {}
                None => return Ok(()),
            }
        }
    }
}
