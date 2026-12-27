//! Consoles on a serial port. On Windows also on a named pipe, which is how virtual machines offer
//! theirs; the port settings mean nothing there.

use std::{collections::VecDeque, io, time::Duration};

use serial2_tokio::{CharSize, FlowControl, Parity, SerialPort, Settings, StopBits};
use tokio::sync::mpsc::UnboundedReceiver;

use super::{retry::Failure, SessionCommand, SessionIo, MAX_UNACKED};
use crate::model::{self, Serial};

/// Written at a time. A slow port must not hold up what arrives, or a break.
const CHUNK: usize = 256;
/// Long enough at any speed for devices that wait for one.
const BREAK: Duration = Duration::from_millis(300);

enum Line {
    Port(SerialPort),
    #[cfg(windows)]
    Pipe(tokio::net::windows::named_pipe::NamedPipeClient),
}

impl Line {
    fn open(name: &str, serial: &Serial) -> io::Result<Self> {
        #[cfg(windows)]
        if is_pipe(name) {
            let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(name)?;
            return Ok(Self::Pipe(pipe));
        }
        let port = SerialPort::open(name, |settings: Settings| configure(settings, serial))?;
        // Some devices only talk to a terminal that says it is there.
        port.set_dtr(true)?;
        if serial.flow != model::Flow::RtsCts {
            port.set_rts(true)?;
        }
        Ok(Self::Port(port))
    }

    /// Nothing is lost if this is dropped before it finishes, and the same goes for `write`.
    async fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Port(port) => port.read(buffer).await,
            #[cfg(windows)]
            Self::Pipe(pipe) => loop {
                pipe.readable().await?;
                match pipe.try_read(buffer) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    result => return result,
                }
            },
        }
    }

    async fn write(&self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Port(port) => port.write(data).await,
            #[cfg(windows)]
            Self::Pipe(pipe) => loop {
                pipe.writable().await?;
                match pipe.try_write(data) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    result => return result,
                }
            },
        }
    }

    async fn send_break(&self) -> io::Result<()> {
        match self {
            Self::Port(port) => {
                port.set_break(true)?;
                tokio::time::sleep(BREAK).await;
                port.set_break(false)
            }
            #[cfg(windows)]
            Self::Pipe(_) => Ok(()),
        }
    }
}

fn is_pipe(name: &str) -> bool {
    cfg!(windows) && name.to_ascii_lowercase().starts_with(r"\\.\pipe\")
}

fn configure(mut settings: Settings, serial: &Serial) -> io::Result<Settings> {
    settings.set_raw();
    settings.set_baud_rate(serial.baud)?;
    settings.set_char_size(match serial.data_bits {
        5 => CharSize::Bits5,
        6 => CharSize::Bits6,
        7 => CharSize::Bits7,
        _ => CharSize::Bits8,
    });
    settings.set_parity(match serial.parity {
        model::Parity::None => Parity::None,
        model::Parity::Odd => Parity::Odd,
        model::Parity::Even => Parity::Even,
    });
    settings.set_stop_bits(match serial.stop_bits {
        2 => StopBits::Two,
        _ => StopBits::One,
    });
    settings.set_flow_control(match serial.flow {
        model::Flow::None => FlowControl::None,
        model::Flow::XonXoff => FlowControl::XonXoff,
        model::Flow::RtsCts => FlowControl::RtsCts,
    });
    Ok(settings)
}

/// The names of the ports on this computer.
pub fn ports() -> Vec<String> {
    let mut ports: Vec<String> = SerialPort::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    // COM10 after COM9.
    ports.sort_by_key(|p| (p.len(), p.clone()));
    ports
}

/// What Windows says when a pipe already has its one viewer.
const PIPE_BUSY: i32 = 231;

fn explain(name: &str, error: io::Error, ports: &[String]) -> String {
    match error.kind() {
        io::ErrorKind::NotFound if is_pipe(name) => {
            format!("There is no {name}. Is the virtual machine running?")
        }
        io::ErrorKind::PermissionDenied if is_pipe(name) => format!(
            "Windows didn't allow access to {name}. The console of a Hyper-V machine needs Gangway Remote to run as administrator."
        ),
        io::ErrorKind::NotFound if ports.is_empty() => {
            format!("There is no port {name}. This computer has no serial ports right now.")
        }
        io::ErrorKind::NotFound => {
            format!("There is no port {name}. Found: {}.", ports.join(", "))
        }
        io::ErrorKind::PermissionDenied if cfg!(windows) => {
            format!("{name} is in use by another program.")
        }
        io::ErrorKind::PermissionDenied => format!(
            "You aren't allowed to use {name}. On Linux, your user usually has to be in the group \"dialout\"."
        ),
        io::ErrorKind::ResourceBusy => format!("{name} is in use by another program."),
        _ if is_pipe(name) && error.raw_os_error() == Some(PIPE_BUSY) => {
            format!("{name} is in use by another program.")
        }
        _ => format!("{name} couldn't be opened with these settings: {error}"),
    }
}

pub async fn run(
    name: &str,
    serial: &Serial,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let lost = |e: io::Error| Failure::lost(format!("The connection to {name} was lost: {e}"));
    io.status(format!("Opening {name}…"));
    let line = Line::open(name, serial).map_err(|e| Failure::lost(explain(name, e, &ports())))?;
    let mut buffer = vec![0u8; 16 * 1024];
    let mut outgoing: VecDeque<u8> = VecDeque::new();
    let mut unacked = 0usize;
    io.connected();
    // Devices rarely say anything until they are spoken to.
    let hint = format!("\x1b[2m{name} is open. Press Enter if nothing appears.\x1b[22m\r\n");
    unacked += hint.len();
    io.data(hint.into())?;

    loop {
        outgoing.make_contiguous();
        let next = outgoing.as_slices().0;
        let next = &next[..next.len().min(CHUNK)];
        tokio::select! {
            read = line.read(&mut buffer), if unacked < MAX_UNACKED => {
                let n = read.map_err(lost)?;
                if n == 0 {
                    return Err(Failure::lost(format!("{name} went away.")));
                }
                unacked += n;
                io.data(buffer[..n].to_vec())?;
            }
            written = line.write(next), if !next.is_empty() => {
                let n = written.map_err(lost)?;
                outgoing.drain(..n);
            }
            command = commands.recv() => match command {
                Some(SessionCommand::Input(data)) => outgoing.extend(data),
                Some(SessionCommand::Break) => line.send_break().await.map_err(lost)?,
                Some(SessionCommand::Ack(n)) => unacked = unacked.saturating_sub(n),
                Some(SessionCommand::Attached) => unacked = 0,
                // A serial line has no way to tell the other end its size.
                Some(SessionCommand::Resize(_) | SessionCommand::Desktop(_) | SessionCommand::Retry) => {}
                None => return Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong_with_a_port() {
        let ports = ["COM3".to_string(), "COM10".to_string()];
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        assert!(explain("COM4", missing(), &ports).ends_with("Found: COM3, COM10."));
        assert!(explain("COM4", missing(), &[]).contains("no serial ports"));
        #[cfg(windows)]
        assert!(explain(r"\\.\PIPE\vm", missing(), &ports).contains("virtual machine"));
    }

    #[tokio::test]
    async fn a_port_that_does_not_exist_is_not_found() {
        let error = Line::open("COM250", &Serial::default()).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
