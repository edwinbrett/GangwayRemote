//! Managing Windows computers: a PowerShell terminal, and the services, Hyper-V and events tabs. All of it
//! goes through Windows PowerShell on this computer, which knows how to reach the others.

#[cfg(windows)]
mod console;
#[cfg(windows)]
mod run;

use std::sync::Arc;

#[cfg(windows)]
use run::{shell, tools};
use tokio::sync::mpsc::UnboundedReceiver;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{retry::Failure, route::Route, Screen, SessionCommand, SessionIo};
use crate::{model::NodeKind, Credentials};

/// The computer to manage, as handed to the scripts.
#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
pub struct Target {
    #[zeroize(skip)]
    kind: NodeKind,
    host: String,
    port: u16,
    /// The port on this computer that leads there through a jump host, or zero without one.
    tunnel: u16,
    /// This computer. It needs no connection, and can't be managed as someone else.
    local: bool,
    /// Empty for the account that Windows is signed in with.
    username: String,
    password: String,
}

impl Target {
    /// Behind a jump host, "localhost" is the jump host.
    pub fn is_local(host: &str, jumps: bool) -> bool {
        if jumps {
            return false;
        }
        let named = std::env::var("COMPUTERNAME").unwrap_or_default();
        ["localhost", ".", "127.0.0.1", "::1"].contains(&host.to_lowercase().as_str())
            || host.eq_ignore_ascii_case(&named) && !named.is_empty()
    }

    pub async fn new(
        kind: NodeKind,
        host: &str,
        port: u16,
        jumps: bool,
        credentials: Option<Credentials>,
        io: &SessionIo,
    ) -> Result<Self, String> {
        let mut target = Self {
            kind,
            host: host.into(),
            port,
            tunnel: 0,
            local: Self::is_local(host, jumps),
            username: String::new(),
            password: String::new(),
        };
        let Some(credentials) = credentials.filter(|c| !c.username.is_empty()) else {
            return Ok(target);
        };
        target.username = full_name(&credentials.username, &credentials.domain);
        target.password = match &credentials.password {
            Some(password) => password.to_string(),
            None => {
                let title = format!("Sign in: {}", credentials.name);
                let label = format!("Password for {}", target.username);
                io.ask_text(&title, &label, true)
                    .await
                    .ok_or("Cancelled.")?
            }
        };
        Ok(target)
    }
}

/// Runs the tab until it is closed or loses its connection.
pub async fn run(
    target: &mut Target,
    route: &mut Route,
    screen: &mut Screen,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let way = if route.hops.is_empty() {
        None
    } else {
        let gate = Arc::new(route.gate(io).await?);
        // PowerShell couldn't say why nothing answers.
        gate.reach(&target.host, target.port).await?;
        let (port, tasks) = gate
            .forward(&target.host, target.port)
            .await
            .map_err(|e| format!("No port for PowerShell could be opened: {e}"))?;
        target.tunnel = port;
        Some((gate, tasks))
    };
    let target = &*target;
    let work = async {
        match target.kind {
            NodeKind::PowerShell => shell(target, screen, io, commands).await,
            _ => tools(target, io, commands).await,
        }
    };
    match way {
        None => work.await,
        Some((gate, _tasks)) => tokio::select! {
            result = work => result,
            lost = gate.closed() => Err(lost),
        },
    }
}

fn full_name(username: &str, domain: &str) -> String {
    if domain.is_empty() || username.contains(['\\', '@']) {
        username.into()
    } else {
        format!("{domain}\\{username}")
    }
}

/// Why a script couldn't connect, or lost its connection.
#[derive(Debug, Deserialize)]
struct Failed {
    /// PowerShell's name for the error, which is the same in every language.
    code: String,
    message: String,
}

#[derive(Deserialize)]
struct Reply {
    failed: Option<Failed>,
}

impl Failed {
    fn explain(self, target: &Target) -> Failure {
        let host = &target.host;
        let who = match target.username.as_str() {
            "" => "your own Windows account".to_string(),
            name => name.to_string(),
        };
        let lost = |message: String| Failure::lost(message);
        match self.code.as_str() {
            "ServerNotTrusted" => format!(
                "Windows only signs in to {host} if it is in the same domain, answers over HTTPS (port 5986), or is on this computer's list of trusted hosts. To add it, run this in PowerShell as administrator: Set-Item WSMan:\\localhost\\Client\\TrustedHosts -Value '{}' -Concatenate",
                host.replace('\'', "''")
            )
            .into(),
            "LogonFailure" => {
                format!("{host} didn't accept the user name or password of {who}.").into()
            }
            "AccessDenied" => format!(
                "{host} didn't let {who} in. The account needs to be an administrator or in the group Remote Management Users there."
            )
            .into(),
            "CannotConnect" | "WinRMOperationTimeout" | "WinRMHttpError" => lost(format!(
                "{host} doesn't answer on port {}. Remote management may be off there: turn it on by running Enable-PSRemoting as administrator on that computer.",
                target.port
            )),
            "NetworkPathNotFound" | "ComputerNotFound" => {
                lost(format!("There is no computer called {host} on the network."))
            }
            _ => lost(self.message.trim().to_string()),
        }
    }
}

/// What the script said about connecting, if this line is about that.
fn failure(line: &str, target: &Target) -> Option<Failure> {
    let reply: Reply = serde_json::from_str(line).ok()?;
    reply.failed.map(|failed| failed.explain(target))
}

#[cfg(not(windows))]
mod run {
    use super::*;

    const WINDOWS_ONLY: &str = "Managing Windows computers only works from Windows.";

    pub async fn shell(
        _: &Target,
        _: &mut Screen,
        _: &SessionIo,
        _: &mut UnboundedReceiver<SessionCommand>,
    ) -> Result<(), Failure> {
        Err(WINDOWS_ONLY.into())
    }

    pub async fn tools(
        _: &Target,
        _: &SessionIo,
        _: &mut UnboundedReceiver<SessionCommand>,
    ) -> Result<(), Failure> {
        Err(WINDOWS_ONLY.into())
    }
}
#[cfg(not(windows))]
use run::{shell, tools};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::retry::Retry;

    fn target(username: &str) -> Target {
        Target {
            kind: NodeKind::Services,
            host: "srv'1".into(),
            port: 5985,
            tunnel: 0,
            local: false,
            username: username.into(),
            password: "hunter2".into(),
        }
    }

    #[test]
    fn knows_this_computer() {
        for host in ["localhost", "LocalHost", ".", "127.0.0.1", "::1"] {
            assert!(Target::is_local(host, false), "{host}");
            assert!(!Target::is_local(host, true), "{host}");
        }
        assert!(!Target::is_local("srv1", false) && !Target::is_local("", false));
    }

    #[test]
    fn puts_the_domain_in_front_only_once() {
        assert_eq!(full_name("ana", "CORP"), "CORP\\ana");
        assert_eq!(full_name("CORP\\ana", "CORP"), "CORP\\ana");
        assert_eq!(full_name("ana@corp.test", "CORP"), "ana@corp.test");
        assert_eq!(full_name("ana", ""), "ana");
    }

    #[test]
    fn explains_failures_without_the_password() {
        let explain = |code: &str| {
            let line = format!(r#"{{"failed":{{"code":"{code}","message":"Said PowerShell. "}}}}"#);
            failure(&line, &target("CORP\\ana")).unwrap()
        };
        let trust = explain("ServerNotTrusted");
        assert!(trust.message.contains("-Value 'srv''1'") && trust.retry == Retry::No);
        assert!(explain("LogonFailure").message.contains("CORP\\ana"));
        assert_eq!(explain("CannotConnect").retry, Retry::Yes);
        assert_eq!(explain("Else").message, "Said PowerShell.");
        assert!(!trust.message.contains("hunter2"));
        assert!(failure(r#"{"ready":true}"#, &target("")).is_none());
    }
}
