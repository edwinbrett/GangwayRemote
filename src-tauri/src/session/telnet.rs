use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc::UnboundedReceiver,
};

use super::{connect_tcp, telnet_proto::Telnet, SessionCommand, SessionIo, MAX_UNACKED};

pub async fn run(
    host: &str,
    port: u16,
    (cols, rows): (u16, u16),
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), String> {
    let stream: TcpStream = connect_tcp(host, port).await?;
    let (mut reader, mut writer) = stream.into_split();
    let mut telnet = Telnet::new(cols, rows);
    let mut buffer = vec![0u8; 16 * 1024];
    let mut unacked = 0usize;
    io.connected();

    loop {
        tokio::select! {
            read = reader.read(&mut buffer), if unacked < MAX_UNACKED => {
                let n = read.map_err(|e| format!("The connection was lost: {e}"))?;
                if n == 0 {
                    return Ok(());
                }
                let (output, reply) = telnet.receive(&buffer[..n]);
                if !reply.is_empty() {
                    writer.write_all(&reply).await.map_err(|e| e.to_string())?;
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
                    writer.write_all(&telnet.encode(&data)).await.map_err(|e| e.to_string())?;
                }
                Some(SessionCommand::Resize { width, height, .. }) => {
                    writer.write_all(&telnet.resize(width, height)).await.map_err(|e| e.to_string())?;
                }
                Some(SessionCommand::Ack(n)) => unacked = unacked.saturating_sub(n),
                Some(SessionCommand::Attached) => unacked = 0,
                Some(SessionCommand::Rdp(_)) => {}
                None => return Ok(()),
            }
        }
    }
}
