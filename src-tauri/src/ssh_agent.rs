//! The SSH agent of 1Password or Bitwarden: it lists public keys and signs with them, after asking
//! in its own app. Private keys never reach this app.

use std::{ffi::OsString, time::Duration};

use russh::keys::{
    agent::{
        client::{AgentClient, AgentStream},
        AgentIdentity,
    },
    Error, HashAlg, PublicKey,
};
use serde::Serialize;

use crate::model::AgentApp;

/// Long enough for someone to unlock the app and approve.
pub const TIMEOUT: Duration = Duration::from_secs(120);

pub type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// Which key to sign in with.
#[derive(Debug, Clone)]
pub struct Choice {
    pub app: AgentApp,
    /// Empty for any key the server accepts.
    pub fingerprint: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct KeyInfo {
    pub fingerprint: String,
    pub name: String,
}

/// Where the app listens. The override is for tests.
#[cfg_attr(windows, allow(unused_variables))]
fn address(app: AgentApp) -> OsString {
    if let Some(address) = std::env::var_os("GANGWAY_SSH_AGENT") {
        return address;
    }
    // Both take the place of the one that comes with Windows.
    #[cfg(windows)]
    return r"\\.\pipe\openssh-ssh-agent".into();
    #[cfg(not(windows))]
    {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let places: &[&str] = match app {
            AgentApp::OnePassword if cfg!(target_os = "macos") => {
                &["Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"]
            }
            AgentApp::OnePassword => &[".1password/agent.sock"],
            // The App Store, Snap and Flatpak versions can't write elsewhere.
            AgentApp::Bitwarden => &[
                ".bitwarden-ssh-agent.sock",
                "Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock",
                "snap/bitwarden/current/.bitwarden-ssh-agent.sock",
                ".var/app/com.bitwarden.desktop/data/.bitwarden-ssh-agent.sock",
            ],
        };
        let mut paths = places.iter().map(|p| home.join(p));
        let found = paths.clone().find(|p| p.exists()).or_else(|| paths.next());
        found.unwrap_or_default().into()
    }
}

pub async fn connect(app: AgentApp) -> Result<Agent, String> {
    let address = address(app);
    #[cfg(windows)]
    let connecting = AgentClient::connect_named_pipe(&address);
    #[cfg(not(windows))]
    let connecting = AgentClient::connect_uds(&address);
    match tokio::time::timeout(Duration::from_secs(5), connecting).await {
        Ok(Ok(agent)) => Ok(agent.dynamic()),
        _ => Err(match app {
            AgentApp::OnePassword => "The 1Password SSH agent isn't running. Open 1Password and turn on Settings > Developer > Use the SSH Agent.",
            AgentApp::Bitwarden => "The Bitwarden SSH agent isn't running. Open the Bitwarden desktop app, sign in, and turn on Settings > App settings > Enable SSH agent.",
        }
        .into()),
    }
}

pub fn explain(app: AgentApp, error: Error) -> String {
    let app = app.name();
    match error {
        Error::AgentFailure => format!("{app} didn't approve using the SSH key."),
        e => format!("The {app} SSH agent failed: {e}"),
    }
}

/// The public keys it offers, with their names, in its order.
pub async fn keys(app: AgentApp, agent: &mut Agent) -> Result<Vec<(PublicKey, String)>, String> {
    let identities = tokio::time::timeout(TIMEOUT, agent.request_identities())
        .await
        .map_err(|_| {
            let app = app.name();
            format!("{app} didn't respond. Unlock the {app} app and try again.")
        })?
        .map_err(|e| explain(app, e))?;
    Ok(identities
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, comment } => Some((key, comment)),
            // Neither holds certificates.
            AgentIdentity::Certificate { .. } => None,
        })
        .collect())
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// For choosing one in the editor.
pub async fn list(app: AgentApp) -> Result<Vec<KeyInfo>, String> {
    let keys = keys(app, &mut connect(app).await?).await?;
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
        let error = list(AgentApp::OnePassword).await.unwrap_err();
        assert!(error.contains("Use the SSH Agent"));
        let error = list(AgentApp::Bitwarden).await.unwrap_err();
        assert!(error.contains("Enable SSH agent"));
    }
}
