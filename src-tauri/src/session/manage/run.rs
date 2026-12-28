//! Starts Windows PowerShell and passes on what it and the tab say to each other.

use std::{os::windows::io::AsRawHandle, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    process::Command,
    sync::mpsc::UnboundedReceiver,
    time::timeout,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use zeroize::Zeroizing;

use super::{console::Console, failure, Target};
use crate::session::{retry::Failure, Screen, SessionCommand, SessionIo, MAX_UNACKED};

const CONNECT: &str = include_str!("connect.ps1");
const SHELL: &str = include_str!("shell.ps1");
const TOOLS: &str = include_str!("tools.ps1");

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Longer than the script itself waits for the other computer.
const PATIENCE: Duration = Duration::from_secs(90);
/// How the shell says that its connection broke, rather than that someone left it.
const LOST: u32 = 3;

fn powershell() -> String {
    // Not whatever else is called that in the path.
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{windows}\System32\WindowsPowerShell\v1.0\powershell.exe")
}

/// A script that runs before the others, with which tests replace what they can't have.
fn before() -> String {
    match std::env::var("GANGWAY_POWERSHELL_SETUP") {
        Ok(path) => format!(". '{}'\n", path.replace('\'', "''")),
        Err(_) => String::new(),
    }
}

/// Quotes one argument the way programs take it apart again.
fn quote(argument: &str) -> String {
    let mut quoted = String::from('"');
    let mut slashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n('\\', slashes));
    quoted.push('"');
    quoted
}

fn line(target: &Target) -> Result<Zeroizing<String>, String> {
    let mut line = serde_json::to_string(target).map_err(|e| e.to_string())?;
    line.push('\n');
    Ok(Zeroizing::new(line))
}

/// Hands the target to the shell and waits for it to connect.
async fn introduce(
    mut pipe: NamedPipeServer,
    process: u32,
    target: &Target,
) -> Result<(), Failure> {
    let broken = |e: std::io::Error| format!("PowerShell didn't start properly: {e}");
    pipe.connect().await.map_err(broken)?;
    let mut client = 0;
    // SAFETY: the pipe is open.
    unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle() as _, &mut client) };
    if client != process {
        return Err("Another program tried to take PowerShell's place.".into());
    }
    pipe.write_all(line(target)?.as_bytes())
        .await
        .map_err(broken)?;
    let mut reply = String::new();
    BufReader::new(pipe)
        .read_line(&mut reply)
        .await
        .map_err(broken)?;
    if let Some(failure) = failure(&reply, target) {
        return Err(failure);
    }
    if reply.contains("ready") {
        Ok(())
    } else {
        Err("PowerShell ended before it was connected.".into())
    }
}

pub async fn shell(
    target: &Target,
    screen: &mut Screen,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let failed = |e: std::io::Error| format!("PowerShell couldn't be started: {e}");
    let program = quote(&powershell());
    let mut console;
    if target.local {
        console = Console::start(&format!("{program} -NoLogo"), screen).map_err(failed)?;
    } else {
        io.status(format!("Connecting to {}…", target.host));
        let name = format!("gangway-{}", uuid::Uuid::new_v4());
        let pipe = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .create(format!(r"\\.\pipe\{name}"))
            .map_err(failed)?;
        let script = format!("{}$PipeName = '{name}'\n{CONNECT}\n{SHELL}", before());
        let command = format!(
            "{program} -NoLogo -NoProfile -NoExit -Command {}",
            quote(&script)
        );
        console = Console::start(&command, screen).map_err(failed)?;
        let introduced = timeout(PATIENCE, introduce(pipe, console.id, target));
        tokio::pin!(introduced);
        loop {
            tokio::select! {
                done = &mut introduced => {
                    done.map_err(|_| Failure::lost(format!("{} didn't respond.", target.host)))??;
                    break;
                }
                command = commands.recv() => match command {
                    Some(SessionCommand::Resize(new)) => {
                        *screen = new;
                        console.resize(screen);
                    }
                    Some(_) => {}
                    None => return Ok(()),
                }
            }
        }
    }
    io.connected();

    let mut unacked = 0usize;
    let mut ended = None;
    loop {
        tokio::select! {
            // Input first, so that Ctrl+C gets through a flood. What it said last comes before
            // the fact that it ended.
            biased;
            command = commands.recv() => match command {
                Some(SessionCommand::Input(data)) => console.write(data),
                Some(SessionCommand::Resize(new)) => {
                    *screen = new;
                    console.resize(screen);
                }
                Some(SessionCommand::Ack(n)) => unacked = unacked.saturating_sub(n),
                Some(SessionCommand::Attached) => unacked = 0,
                Some(_) => {}
                None => return Ok(()),
            },
            data = console.output.recv(), if unacked < MAX_UNACKED => {
                let Some(data) = data else { return Ok(()) };
                unacked += data.len();
                io.data(data)?;
            }
            code = &mut console.exited, if ended.is_none() => ended = Some(code.unwrap_or(0)),
            // The console itself stays open, and may have a last word.
            _ = tokio::time::sleep(Duration::from_millis(150)), if ended.is_some() => {
                return match ended {
                    Some(LOST) => Err(Failure::lost(format!("The connection to {} was lost.", target.host))),
                    _ => Ok(()),
                };
            }
        }
    }
}

/// Requests and answers are single lines of JSON, which only the tab and the script read.
pub async fn tools(
    target: &Target,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let gone = || Failure::lost("PowerShell ended unexpectedly.");
    if !target.local {
        io.status(format!("Connecting to {}…", target.host));
    }
    let mut child = Command::new(powershell())
        .args(["-NoLogo", "-NoProfile", "-NonInteractive"])
        .args(["-InputFormat", "None", "-Command"])
        .arg(format!("{}{CONNECT}\n{TOOLS}", before()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("PowerShell couldn't be started: {e}"))?;
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(gone());
    };
    let mut lines = BufReader::new(output).lines();
    input
        .write_all(line(target)?.as_bytes())
        .await
        .map_err(|_| gone())?;
    let mut ready = false;
    let deadline = tokio::time::sleep(PATIENCE);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            said = lines.next_line() => {
                let Ok(Some(said)) = said else { return Err(gone()) };
                if let Some(failure) = failure(&said, target) {
                    return Err(failure);
                }
                if said.starts_with("{\"request\"") {
                    io.data(said.into_bytes())?;
                } else if said.starts_with("{\"ready\"") {
                    ready = true;
                    io.connected();
                }
            }
            command = commands.recv() => match command {
                Some(SessionCommand::Input(data)) if ready => {
                    // Whatever it is, it stays on one line.
                    let request: serde_json::Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
                    input.write_all(format!("{request}\n").as_bytes()).await.map_err(|_| gone())?;
                }
                Some(_) => {}
                None => return Ok(()),
            },
            _ = &mut deadline, if !ready => {
                return Err(Failure::lost(format!("{} didn't respond.", target.host)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments() {
        assert_eq!(quote(r#"a "b" c\"#), r#""a \"b\" c\\""#);
        assert_eq!(quote(r#"\\x\"y"#), r#""\\x\\\"y""#);
    }

    #[tokio::test]
    async fn a_console_shows_output_takes_input_and_says_how_it_ended() {
        let screen = Screen {
            width: 80,
            height: 25,
            scale: 100,
            displays: Vec::new(),
        };
        let mut console = Console::start("cmd.exe /q /k prompt $g", &screen).unwrap();
        console.write(b"echo one%OS%two\r".to_vec());
        let mut seen = String::new();
        while !seen.contains("oneWindows_NTtwo") {
            let data = timeout(Duration::from_secs(10), console.output.recv()).await;
            seen += &String::from_utf8_lossy(&data.expect(&seen).unwrap());
        }
        console.write(b"exit 3\r".to_vec());
        let code = timeout(Duration::from_secs(10), &mut console.exited).await;
        assert_eq!(code.unwrap().unwrap(), 3);
    }

    /// What the real script says on this computer.
    async fn ask(requests: &str) -> Vec<serde_json::Value> {
        let mut child = Command::new(powershell())
            .args(["-NoProfile", "-NonInteractive", "-InputFormat", "None"])
            .arg("-Command")
            .arg(format!("{CONNECT}\n{TOOLS}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(requests.as_bytes()).await.unwrap();
        drop(input);
        let output = timeout(Duration::from_secs(60), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn the_script_reads_events() {
        let lines = ask(concat!(
            r#"{"kind":"events","host":"localhost","port":5985,"local":true}"#,
            "\n",
            r#"{"request":1,"action":"logs"}"#,
            "\n",
            r#"{"request":2,"action":"list","id":"System","value":"{\"show\":\"\",\"hours\":0,\"max\":3}"}"#,
            "\n",
            r#"{"request":3,"action":"list","id":"No such log","value":"{\"show\":\"errors\",\"hours\":1,\"max\":3}"}"#,
            "\n"
        ))
        .await;
        let logs = lines[1]["answer"]["logs"].as_array().unwrap();
        assert!(logs.iter().any(|l| l == "System"));
        let answer = &lines[2]["answer"];
        let events = answer["events"].as_array().unwrap();
        assert_eq!((events.len(), &answer["more"]), (3, &true.into()));
        assert!(events[0]["time"].as_i64() >= events[2]["time"].as_i64());
        assert!(events[0]["time"].as_i64().unwrap() > 1_600_000_000_000);
        assert!(lines[3]["answer"]["error"].is_string());
    }

    /// Needs no rights.
    #[tokio::test]
    async fn the_script_lists_services() {
        let lines = ask(concat!(
            r#"{"kind":"services","host":"localhost","port":5985,"local":true}"#,
            "\n",
            r#"{"request":7,"action":"list"}"#,
            "\n",
            r#"{"request":8,"action":"start","id":"no such*"}"#,
            "\n"
        ))
        .await;
        assert_eq!(lines[0]["ready"], true);
        assert_eq!(lines[1]["request"], 7);
        let items = lines[1]["answer"]["items"].as_array().unwrap();
        assert!(items
            .iter()
            .any(|i| i["id"] == "EventLog" && i["state"] == "Running"));
        assert!(lines[2]["answer"]["error"].is_string());
    }
}
