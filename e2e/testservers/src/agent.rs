//! Stand-in for the 1Password SSH agent, on a named pipe, with keys made at start-up.
use russh::keys::{
    signature::Signer,
    ssh_encoding::Encode,
    ssh_key::{private::KeypairData, Signature},
    Algorithm, HashAlg, PrivateKey, PublicKey,
};
use std::sync::OnceLock;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
};

pub const PIPE: &str = r"\\.\pipe\gangway-test-agent";

struct Key {
    name: &'static str,
    /// The user the SSH server lets in with it.
    user: &'static str,
    key: PrivateKey,
}

fn keys() -> &'static [Key] {
    static KEYS: OnceLock<Vec<Key>> = OnceLock::new();
    KEYS.get_or_init(|| {
        [("Old laptop", ""), ("Work laptop", "agent"), ("Build server", "rsa"), ("Declined", "declined"), ("Spare 1", ""), ("Spare 2", ""), ("Spare 3", "last")]
            .into_iter()
            .map(|(name, user)| {
                let algorithm = if user == "rsa" { Algorithm::Rsa { hash: None } } else { Algorithm::Ed25519 };
                Key { name, user, key: PrivateKey::random(&mut rand::rng(), algorithm).unwrap() }
            })
            .collect()
    })
}

/// One that is in no agent, but in the vault of the stand-in for Bitwarden.
fn vault_key() -> &'static PrivateKey {
    static KEY: OnceLock<PrivateKey> = OnceLock::new();
    KEY.get_or_init(|| PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap())
}

pub fn write_vault_key() {
    if let Some(dir) = std::env::var_os("FAKE_BW") {
        let pem = vault_key().to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("key"), pem.as_bytes()).unwrap();
    }
}

/// The key's name, and whether it lets this user in.
pub fn look_up(key: &PublicKey, user: &str) -> (&'static str, bool) {
    if vault_key().public_key().key_data() == key.key_data() {
        return ("Vault key", user == "vault");
    }
    keys().iter().find(|k| k.key.public_key().key_data() == key.key_data()).map_or(("unknown", false), |k| (k.name, k.user == user))
}

fn blob(key: &PrivateKey) -> Vec<u8> {
    key.public_key().to_bytes().unwrap()
}

fn take<'a>(from: &mut &'a [u8]) -> &'a [u8] {
    let (len, rest) = from.split_at(4);
    let (value, rest) = rest.split_at(u32::from_be_bytes(len.try_into().unwrap()) as usize);
    *from = rest;
    value
}

fn answer(request: &[u8]) -> Vec<u8> {
    let mut reply = Vec::new();
    match request[0] {
        11 => {
            println!("agent listed");
            reply.push(12);
            (keys().len() as u32).encode(&mut reply).unwrap();
            for key in keys() {
                blob(&key.key).as_slice().encode(&mut reply).unwrap();
                key.name.encode(&mut reply).unwrap();
            }
        }
        13 => {
            let mut rest = &request[1..];
            let (wanted, data) = (take(&mut rest), take(&mut rest));
            let flags = u32::from_be_bytes(rest.try_into().unwrap());
            let key = keys().iter().find(|k| blob(&k.key) == wanted).unwrap();
            println!("agent asked to sign with {} flags {flags}", key.name);
            if key.name == "Declined" {
                return vec![5];
            }
            let hash = match flags {
                4 => Some(HashAlg::Sha512),
                2 => Some(HashAlg::Sha256),
                _ => None,
            };
            reply.push(14);
            let signature: Signature = match key.key.key_data() {
                KeypairData::Rsa(pair) => (pair, hash).sign(data),
                pair => pair.sign(data),
            };
            signature.encode_prefixed(&mut reply).unwrap();
        }
        _ => reply.push(5),
    }
    reply
}

async fn serve(mut pipe: NamedPipeServer) -> std::io::Result<()> {
    loop {
        let mut request = vec![0; pipe.read_u32().await? as usize];
        pipe.read_exact(&mut request).await?;
        let reply = answer(&request);
        pipe.write_u32(reply.len() as u32).await?;
        pipe.write_all(&reply).await?;
    }
}

pub async fn run() -> std::io::Result<()> {
    keys();
    let mut next = ServerOptions::new().first_pipe_instance(true).create(PIPE)?;
    loop {
        next.connect().await?;
        let pipe = std::mem::replace(&mut next, ServerOptions::new().create(PIPE)?);
        tokio::spawn(serve(pipe));
    }
}