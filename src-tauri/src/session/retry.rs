//! Connecting again after a connection drops.

use std::{error::Error, io, time::Duration};

use tokio::sync::mpsc::UnboundedReceiver;

use super::{Screen, SessionCommand};

/// Whether trying again could help.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Retry {
    /// Someone or something decided it: a wrong password, a cancelled prompt.
    No,
    /// The connection broke while signing in. It may have been a refusal, and repeating those
    /// can lock an account.
    Few,
    Yes,
}

#[derive(Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    pub retry: Retry,
}

impl Failure {
    pub fn lost(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retry: Retry::Yes,
        }
    }

    /// A failure after the password may have been sent.
    pub fn signing_in(message: String, broken: bool) -> Self {
        Self {
            message,
            retry: if broken { Retry::Few } else { Retry::No },
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            retry: Retry::No,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// True if the network, rather than the other side's answer, is behind the error.
pub fn caused_by_io(error: &(dyn Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error.is::<io::Error>() {
            return true;
        }
        next = error.source();
    }
    false
}

/// A connection that lasts this long counts as working again.
const STABLE: Duration = Duration::from_secs(30);
const SIGN_IN_TRIES: usize = 3;
/// About a quarter of an hour, which covers a server installing updates.
const TRIES: usize = 30;

/// Decides whether, and when, a session connects again.
#[derive(Default)]
pub struct Policy {
    was_connected: bool,
    tries: usize,
    sign_ins: usize,
}

impl Policy {
    /// `connected` is how long the connection lasted, if it was made at all.
    pub fn next(&mut self, failure: &Failure, connected: Option<Duration>) -> Option<Duration> {
        self.was_connected |= connected.is_some();
        if connected.is_some() {
            self.sign_ins = 0;
        }
        if connected.is_some_and(|time| time >= STABLE) {
            self.tries = 0;
        }
        if failure.retry == Retry::Few {
            self.sign_ins += 1;
        }
        let allowed = failure.retry != Retry::No && self.sign_ins < SIGN_IN_TRIES;
        // A first connection that fails is for the user to look at.
        if !self.was_connected || !allowed || self.tries >= TRIES {
            return None;
        }
        let seconds = [2, 5, 10, 15].get(self.tries).copied().unwrap_or(30);
        self.tries += 1;
        Some(Duration::from_secs(seconds))
    }
}

/// Returns after the delay, or when asked to hurry. What was typed meanwhile is dropped: it was
/// meant for a session that is gone.
pub async fn wait(
    delay: Duration,
    commands: &mut UnboundedReceiver<SessionCommand>,
    screen: &mut Screen,
) {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return,
            command = commands.recv() => match command {
                Some(SessionCommand::Resize(size)) => *screen = size,
                Some(SessionCommand::Retry) | None => return,
                Some(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Option<Duration> = Some(Duration::from_secs(1));
    const LONG: Option<Duration> = Some(Duration::from_secs(60));

    fn seconds(delay: Option<Duration>) -> Option<u64> {
        delay.map(|d| d.as_secs())
    }

    #[test]
    fn only_retries_what_worked_and_then_dropped() {
        let lost = Failure::lost("lost");
        assert_eq!(Policy::default().next(&lost, None), None);
        assert_eq!(Policy::default().next(&"wrong password".into(), LONG), None);
        let mut policy = Policy::default();
        assert_eq!(seconds(policy.next(&lost, LONG)), Some(2));
        assert_eq!(seconds(policy.next(&lost, None)), Some(5));
        // The password was changed in the meantime.
        assert_eq!(policy.next(&"refused".into(), None), None);
    }

    #[test]
    fn slows_down_gives_up_and_starts_over_once_stable() {
        let lost = Failure::lost("lost");
        let mut policy = Policy::default();
        let delays: Vec<_> = (0..6)
            .map(|_| seconds(policy.next(&lost, SHORT)).unwrap())
            .collect();
        assert_eq!(delays, [2, 5, 10, 15, 30, 30]);
        assert_eq!(seconds(policy.next(&lost, LONG)), Some(2));
        let more = std::iter::from_fn(|| policy.next(&lost, None)).count();
        assert_eq!(more, TRIES - 1);
    }

    #[test]
    fn stops_early_when_signing_in_keeps_breaking() {
        let broken = Failure::signing_in("closed".into(), true);
        let mut policy = Policy::default();
        policy.next(&Failure::lost("lost"), LONG).unwrap();
        assert!(policy.next(&broken, None).is_some());
        assert!(policy.next(&broken, None).is_some());
        assert!(policy.next(&broken, None).is_none());
    }

    #[test]
    fn finds_network_errors_inside_others() {
        #[derive(Debug)]
        struct Outer(io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("outer")
            }
        }
        impl Error for Outer {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(&self.0)
            }
        }
        assert!(caused_by_io(&Outer(io::ErrorKind::UnexpectedEof.into())));
        assert!(!caused_by_io(&std::fmt::Error));
    }

    #[tokio::test]
    async fn waiting_keeps_the_size_and_drops_input() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut screen = Screen {
            width: 80,
            height: 24,
            scale: 100,
            displays: Vec::new(),
        };
        let size = Screen {
            width: 100,
            height: 30,
            scale: 150,
            displays: Vec::new(),
        };
        tx.send(SessionCommand::Input(b"rm -rf".to_vec())).unwrap();
        tx.send(SessionCommand::Resize(size.clone())).unwrap();
        tx.send(SessionCommand::Retry).unwrap();
        wait(Duration::from_secs(60), &mut rx, &mut screen).await;
        assert_eq!(screen, size);
        assert!(rx.try_recv().is_err());
    }
}
