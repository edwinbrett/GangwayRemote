//! 1Password through the official `op` CLI. Unlocking is handled by the 1Password app.

use std::{path::PathBuf, process::Stdio, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use zeroize::Zeroizing;

use crate::model::is_op_ref;

/// Long enough for someone to answer the Windows Hello or Touch ID prompt.
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Serialize, Deserialize)]
pub struct Vault {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub category: String,
}

/// Deliberately has no `value`, so secrets in `op item get` output are dropped while parsing.
#[derive(Debug, Serialize, Deserialize)]
pub struct Field {
    #[serde(default)]
    pub label: String,
    #[serde(default, rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub reference: String,
}

fn op_path() -> PathBuf {
    // Apps opened from the macOS Finder don't get the shell's PATH.
    #[cfg(target_os = "macos")]
    for path in ["/opt/homebrew/bin/op", "/usr/local/bin/op"] {
        if std::path::Path::new(path).exists() {
            return path.into();
        }
    }
    "op".into()
}

async fn run(args: &[&str]) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut command = Command::new(op_path());
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let output = tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| {
            "1Password didn't respond. Unlock the 1Password app and try again.".to_string()
        })?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "The 1Password CLI (op) isn't installed or isn't on the PATH.".to_string()
            }
            _ => format!("The 1Password CLI couldn't be started: {e}"),
        })?;
    let stdout = Zeroizing::new(output.stdout);
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "1Password: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub async fn read(reference: &str) -> Result<Zeroizing<String>, String> {
    if !is_op_ref(reference) {
        return Err("Not a 1Password reference. It should start with op://".into());
    }
    let bytes = run(&["read", "--no-newline", reference]).await?;
    std::str::from_utf8(&bytes)
        .map(|s| Zeroizing::new(s.to_owned()))
        .map_err(|_| "1Password returned a value that isn't text.".into())
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    // serde_json errors can quote input, so keep the detail out of the message.
    serde_json::from_slice(bytes).map_err(|_| "1Password returned an unexpected response.".into())
}

/// Ids go on the command line, so never let one be read as a flag.
fn check_id(id: &str) -> Result<(), String> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err("Invalid 1Password id.".into())
    }
}

pub async fn vaults() -> Result<Vec<Vault>, String> {
    parse(&run(&["vault", "list", "--format", "json"]).await?)
}

pub async fn items(vault: &str) -> Result<Vec<Item>, String> {
    check_id(vault)?;
    parse(&run(&["item", "list", "--vault", vault, "--format", "json"]).await?)
}

pub async fn fields(vault: &str, item: &str) -> Result<Vec<Field>, String> {
    check_id(vault)?;
    check_id(item)?;
    parse_fields(&run(&["item", "get", item, "--vault", vault, "--format", "json"]).await?)
}

fn parse_fields(bytes: &[u8]) -> Result<Vec<Field>, String> {
    #[derive(Deserialize)]
    struct Detail {
        #[serde(default)]
        fields: Vec<Field>,
    }
    let detail: Detail = parse(bytes)?;
    Ok(detail
        .fields
        .into_iter()
        .filter(|f| is_op_ref(&f.reference))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_listing_drops_secret_values() {
        let json = br#"{"id":"x","fields":[
            {"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password",
             "value":"s3cret","reference":"op://V/I/password"},
            {"id":"notes","type":"STRING","label":"notes"}]}"#;
        let fields = parse_fields(json).unwrap();
        assert_eq!(fields.len(), 1);
        assert!(!serde_json::to_string(&fields).unwrap().contains("s3cret"));
    }

    #[test]
    fn ids_cannot_be_flags() {
        assert!(check_id("--help").is_err());
        assert!(check_id("abc123").is_ok());
    }
}
