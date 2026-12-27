//! The 1Password SSH agent: it lists public keys and signs with them, after asking in the
//! 1Password app. Private keys never reach this app.

use std::{ffi::OsString, time::Duration};

use russh::keys::{
    agent::{
        client::{AgentClient, AgentStream},
        AgentIdentity,
    },
    Error, HashAlg, PublicKey,
};
use serde::Serialize;

/// Long enough for someone to unlock 1Password and approve.
pub const TIMEOUT: Duration = Duration::from_secs(120);

pub type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// Which key to sign in with.
#[derive(Debug, Clone)]
pub struct Choice {
    /// Empty for any key the server accepts.
    pub fingerprint: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct KeyInfo {
    pub fingerprint: String,
    pub name: String,
}

/// Where 1Password listens. The override is for tests.
fn address() -> OsString {
    if let Some(address) = std::env::var_os("GANGWAY_SSH_AGENT") {
        return address;
    }
    #[cfg(windows)]
    return r"\\.\pipe\openssh-ssh-agent".into();
    #[cfg(not(windows))]
    {
        let mut path = std::env::var_os("HOME").unwrap_or_default();
        path.push(if cfg!(target_os = "macos") {
            "/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"
        } else {
            "/.1password/agent.sock"
        });
        path
    }
}

pub async fn connect() -> Result<Agent, String> {
    let address = address();
    #[cfg(windows)]
    let connecting = AgentClient::connect_named_pipe(&address);
    #[cfg(not(windows))]
    let connecting = AgentClient::connect_uds(&address);
    match tokio::time::timeout(Duration::from_secs(5), connecting).await {
        Ok(Ok(agent)) => Ok(agent.dynamic()),
        _ => Err("The 1Password SSH agent isn't running. Open 1Password and turn on Settings > Developer > Use the SSH Agent.".into()),
    }
}

pub fn explain(error: Error) -> String {
    match error {
        Error::AgentFailure => "1Password didn't approve using the SSH key.".into(),
        e => format!("The 1Password SSH agent failed: {e}"),
    }
}

/// The public keys it offers, with their names, in its order.
pub async fn keys(agent: &mut Agent) -> Result<Vec<(PublicKey, String)>, String> {
    let identities = tokio::time::timeout(TIMEOUT, agent.request_identities())
        .await
        .map_err(|_| "1Password didn't respond. Unlock the 1Password app and try again.")?
        .map_err(explain)?;
    Ok(identities
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, comment } => Some((key, comment)),
            // 1Password holds no certificates.
            AgentIdentity::Certificate { .. } => None,
        })
        .collect())
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// For choosing one in the editor.
pub async fn list() -> Result<Vec<KeyInfo>, String> {
    let keys = keys(&mut connect().await?).await?;
    Ok(keys
        .into_iter()
        .map(|(key, name)| KeyInfo {
            fingerprint: fingerprint(&key),
            name,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn says_what_to_turn_on_when_the_agent_is_off() {
        std::env::set_var("GANGWAY_SSH_AGENT", r"\\.\pipe\gangway-no-such-agent");
        assert!(list().await.unwrap_err().contains("Use the SSH Agent"));
    }
}
