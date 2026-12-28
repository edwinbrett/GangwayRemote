//! How a shared file is encrypted: a line of JSON that says how the key is made from the password,
//! then a nonce, then everything else with AES-256-GCM. The line can be read but not changed.

use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit,
};
use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const VERSION: u32 = 1;
const NONCE: usize = 12;
pub const SHORTEST_PASSWORD: usize = 12;

/// What a file is, so that one can't be passed off as the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "gangway-shared")]
    Shared,
    /// This computer's copy of it.
    #[serde(rename = "gangway-copy")]
    Copy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub format: Kind,
    pub version: u32,
    /// The id of the shared folder.
    pub id: String,
    salt: String,
    /// Argon2id, in KiB.
    memory: u32,
    passes: u32,
    /// A copy with changes that aren't in the shared file yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsent: bool,
}

#[derive(Clone)]
pub struct Key {
    header: Header,
    key: Zeroizing<[u8; 32]>,
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}

pub fn random_name() -> String {
    hex(&random::<8>())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().take(4096).position(|b| *b == b'\n')?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

pub fn header(bytes: &[u8], kind: Kind) -> Result<Header, String> {
    let other = "This isn't a shared file of Gangway Remote, or it is damaged.";
    let (line, _) = split(bytes).ok_or(other)?;
    let header: Header = serde_json::from_slice(line).map_err(|_| other)?;
    if header.version > VERSION {
        return Err("This file needs a newer version of Gangway Remote.".into());
    }
    // Anyone can write a file, and it shouldn't be able to use up this computer's memory.
    let sane = (8 * 1024..=1024 * 1024).contains(&header.memory)
        && (1..=20).contains(&header.passes)
        && (16..=128).contains(&header.salt.len());
    if header.format != kind || header.id.is_empty() || !sane {
        return Err(other.into());
    }
    Ok(header)
}

impl Key {
    /// For a new file, or a new password.
    pub fn new(id: &str, password: &str) -> Result<Self, String> {
        if password.chars().count() < SHORTEST_PASSWORD {
            return Err(format!(
                "Use a password of at least {SHORTEST_PASSWORD} characters."
            ));
        }
        let header = Header {
            format: Kind::Shared,
            version: VERSION,
            id: id.into(),
            salt: hex(&random::<16>()),
            memory: 64 * 1024,
            passes: 3,
            unsent: false,
        };
        Self::derive(&header, password)
    }

    /// Slow on purpose, so that passwords can't be guessed quickly.
    pub fn derive(header: &Header, password: &str) -> Result<Self, String> {
        let failed = |_| "The key couldn't be made from the password.".to_string();
        let params = Params::new(header.memory, header.passes, 1, Some(32)).map_err(failed)?;
        let mut key = Zeroizing::new([0; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), header.salt.as_bytes(), &mut *key)
            .map_err(failed)?;
        Ok(Self {
            header: header.clone(),
            key,
        })
    }

    /// Whether this was made for the password that a file has now.
    pub fn fits(&self, header: &Header) -> bool {
        self.header.salt == header.salt
            && self.header.memory == header.memory
            && self.header.passes == header.passes
    }

    pub fn same(&self, other: &Self) -> bool {
        self.key == other.key
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&*self.key).expect("32 bytes")
    }

    pub fn seal(&self, format: Kind, unsent: bool, contents: &[u8]) -> Vec<u8> {
        let header = Header {
            format,
            unsent,
            ..self.header.clone()
        };
        let mut bytes = serde_json::to_vec(&header).expect("only text and numbers");
        let nonce = random::<NONCE>();
        let sealed = self
            .cipher()
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: contents,
                    aad: &bytes,
                },
            )
            .expect("far from the size limit");
        bytes.push(b'\n');
        bytes.extend(nonce);
        bytes.extend(sealed);
        bytes
    }

    /// `None` with another password, or if the file was damaged or changed.
    pub fn open(&self, bytes: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (aad, rest) = split(bytes)?;
        let (nonce, msg) = rest.split_first_chunk::<NONCE>()?;
        let opened = self
            .cipher()
            .decrypt(&(*nonce).into(), Payload { msg, aad });
        opened.ok().map(Zeroizing::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_the_password_and_nothing_else() {
        let key = Key::new("team", "correct horse").unwrap();
        let sealed = key.seal(Kind::Shared, false, b"db01.example");
        assert!(!sealed.windows(4).any(|w| w == b"db01"));
        // The same contents never look the same.
        assert_ne!(sealed, key.seal(Kind::Shared, false, b"db01.example"));

        let head = header(&sealed, Kind::Shared).unwrap();
        assert_eq!(head.id, "team");
        let again = Key::derive(&head, "correct horse").unwrap();
        assert_eq!(&**again.open(&sealed).unwrap(), b"db01.example");
        assert!(again.fits(&head));
        let wrong = Key::derive(&head, "correct horsf").unwrap();
        assert!(wrong.open(&sealed).is_none());
        let other = Key::new("team", "correct horse").unwrap();
        assert!(!other.fits(&head) && other.open(&sealed).is_none());
        assert!(Key::new("team", "too short").is_err());
    }

    #[test]
    fn notices_every_change() {
        let key = Key::new("team", "correct horse").unwrap();
        let sealed = key.seal(Kind::Shared, false, b"contents");
        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(key.open(&changed).is_none(), "byte {at}");
        }
        for end in 0..sealed.len() {
            assert!(key.open(&sealed[..end]).is_none());
        }
    }

    #[test]
    fn refuses_other_files_and_absurd_settings() {
        let key = Key::new("team", "correct horse").unwrap();
        let sealed = key.seal(Kind::Copy, true, b"");
        assert!(header(&sealed, Kind::Shared).is_err());
        assert!(header(&sealed, Kind::Copy).unwrap().unsent);
        assert!(header(b"PK\x03\x04", Kind::Shared).is_err());
        let text = String::from_utf8_lossy(&sealed).replace("65536", "4294967295");
        assert!(header(text.as_bytes(), Kind::Copy).is_err());
        let text = String::from_utf8_lossy(&sealed).replace("\"version\":1", "\"version\":2");
        assert!(header(text.as_bytes(), Kind::Copy)
            .unwrap_err()
            .contains("newer version"));
    }
}
