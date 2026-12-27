//! Agreeing on a version and signing in, up to where the server describes its desktop.

use std::{io, time::Duration};

use aes::Aes128;
use des::{
    cipher::{BlockCipherEncrypt, KeyInit},
    Des,
};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

use crate::{
    session::{
        retry::Failure,
        route::{Route, Stream},
        tls, SessionIo,
    },
    Credentials,
};

const NONE: u8 = 1;
const VNC: u8 = 2;
const VENCRYPT: u8 = 19;
/// A user name and password of the Mac itself.
const APPLE: u8 = 30;

/// Kinds of VeNCrypt that use a certificate. The others, without one, are encrypted but open to
/// anyone in between, and no TLS library here still speaks them.
const X509_NONE: u32 = 260;
const X509_VNC: u32 = 261;
const X509_PLAIN: u32 = 262;

/// Longer than any server's explanation.
const MAX_REASON: u32 = 4096;

pub type Connection = Box<dyn Stream>;

pub fn lost(e: io::Error) -> Failure {
    Failure::lost(match e.kind() {
        io::ErrorKind::UnexpectedEof => "The server closed the connection.".into(),
        _ => format!("The connection was lost: {e}"),
    })
}

/// For errors once a password may have been sent.
fn signing_in(e: io::Error) -> Failure {
    Failure::signing_in(lost(e).message, true)
}

/// What the server said, or `fallback` if that isn't fit to show.
async fn reason(stream: &mut Connection, fallback: &str) -> String {
    let read = async {
        let length = stream.read_u32().await?.min(MAX_REASON);
        let mut text = vec![0; length as usize];
        stream.read_exact(&mut text).await?;
        Ok::<_, io::Error>(String::from_utf8_lossy(&text).trim().to_string())
    };
    match tokio::time::timeout(Duration::from_secs(5), read).await {
        Ok(Ok(text)) if !text.is_empty() => format!("The server refused: {text}"),
        _ => fallback.into(),
    }
}

/// The minor version to speak, from a greeting such as `RFB 003.008\n`.
fn version(greeting: &[u8; 12]) -> Option<u32> {
    let text = std::str::from_utf8(greeting).ok()?;
    let (major, minor) = text.strip_prefix("RFB ")?.trim_end().split_once('.')?;
    match (major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?) {
        (3, 7) => Some(7),
        // macOS says 3.889, and RealVNC 4 and up.
        (3, 8..) | (4.., _) => Some(8),
        (3, _) => Some(3),
        _ => None,
    }
}

/// `named`: there is a user name, so an account is meant rather than a VNC password.
fn choose(offered: &[u8], named: bool, tls: bool) -> Result<u8, String> {
    let order = match named {
        true => [VENCRYPT, APPLE, VNC, NONE],
        false => [VENCRYPT, VNC, APPLE, NONE],
    };
    let usable = |kind: &u8| offered.contains(kind) && (tls || *kind != VENCRYPT);
    order.into_iter().find(usable).ok_or_else(|| {
        // RealVNC and UltraVNC have their own ways to sign in.
        if offered.iter().any(|k| matches!(k, 5 | 6 | 13 | 129 | 130 | 133)) {
            "This RealVNC server only allows its own kind of sign-in. In its options, set Authentication to \"VNC password\".".into()
        } else if offered.contains(&VENCRYPT) {
            "This server only allows encryption without a certificate, which isn't safe or supported. Give it a certificate (X509), or allow a VNC password.".into()
        } else {
            let list: Vec<String> = offered.iter().map(u8::to_string).collect();
            format!("This server only allows ways to sign in that aren't supported (types {}). Set it to use a VNC password.", list.join(", "))
        }
    })
}

/// Connects and signs in. What was typed is kept in `credentials` once the server accepts it.
pub async fn connect(
    route: &mut Route,
    credentials: &mut Credentials,
    io: &SessionIo,
) -> Result<Connection, Failure> {
    if let Some(connection) = attempt(route, credentials, true, io).await? {
        return Ok(connection);
    }
    // Encryption turned out not to work after the server was told to use it, so start over.
    let connection = attempt(route, credentials, false, io).await?;
    connection.ok_or_else(|| "The server has no usable way to sign in.".into())
}

/// `None` if the server's kind of TLS can't be used but something else can.
async fn attempt(
    route: &mut Route,
    credentials: &mut Credentials,
    tls: bool,
    io: &SessionIo,
) -> Result<Option<Connection>, Failure> {
    let mut stream: Connection = Box::new(route.open(io).await?);
    let mut greeting = [0; 12];
    tokio::time::timeout(Duration::from_secs(20), stream.read_exact(&mut greeting))
        .await
        .map_err(|_| Failure::lost("The server didn't say anything. It may not be a VNC server."))?
        .map_err(lost)?;
    let minor = version(&greeting).ok_or("This isn't a VNC server.")?;
    let ours = format!("RFB 003.{minor:03}\n");
    stream.write_all(ours.as_bytes()).await.map_err(lost)?;
    stream.flush().await.map_err(lost)?;

    const REFUSED: &str = "The server refused the connection.";
    let offered = if minor == 3 {
        // The server decides.
        match stream.read_u32().await.map_err(lost)? {
            0 => Vec::new(),
            kind => vec![u8::try_from(kind).unwrap_or(0)],
        }
    } else {
        let count = stream.read_u8().await.map_err(lost)?;
        let mut kinds = vec![0; count.into()];
        stream.read_exact(&mut kinds).await.map_err(lost)?;
        kinds
    };
    if offered.is_empty() {
        return Err(reason(&mut stream, REFUSED).await.into());
    }
    let named = !credentials.username.is_empty();
    let kind = choose(&offered, named, tls)?;
    if minor != 3 {
        stream.write_all(&[kind]).await.map_err(lost)?;
        stream.flush().await.map_err(lost)?;
    }

    io.status("Signing in…");
    let mut secret = None;
    let mut result_follows = minor == 8 || kind != NONE;
    match kind {
        VNC => {
            let password = password(credentials, false, io).await?;
            vnc(&mut stream, &password).await.map_err(signing_in)?;
            secret = Some(password);
        }
        APPLE => {
            let password = password(credentials, true, io).await?;
            apple(&mut stream, &credentials.username, &password)
                .await
                .map_err(signing_in)?;
            secret = Some(password);
        }
        VENCRYPT => {
            let Some(kind) = vencrypt(&mut stream, named).await? else {
                choose(&offered, named, false)?;
                return Ok(None);
            };
            let (secured, _) = tls::secure(stream, "vnc", &route.server(), io).await?;
            stream = Box::new(secured);
            result_follows = true;
            match kind {
                X509_VNC => {
                    let password = password(credentials, false, io).await?;
                    vnc(&mut stream, &password).await.map_err(signing_in)?;
                    secret = Some(password);
                }
                X509_PLAIN => {
                    let password = password(credentials, true, io).await?;
                    plain(&mut stream, &credentials.username, &password)
                        .await
                        .map_err(signing_in)?;
                    secret = Some(password);
                }
                _ => {}
            }
        }
        _ => {}
    }
    if result_follows && stream.read_u32().await.map_err(signing_in)? != 0 {
        let rejected = match secret {
            Some(_) => "The server rejected the user name or password.",
            None => REFUSED,
        };
        return Err(match minor {
            8 => reason(&mut stream, rejected).await,
            _ => rejected.into(),
        }
        .into());
    }
    if secret.is_some() {
        credentials.password = secret;
    }
    Ok(Some(stream))
}

/// The saved password, or the user's answer. Asks for a user name too if `named` and there is none.
async fn password(
    credentials: &mut Credentials,
    named: bool,
    io: &SessionIo,
) -> Result<Zeroizing<String>, Failure> {
    let title = format!("Sign in: {}", credentials.name);
    if named && credentials.username.is_empty() {
        credentials.username = io
            .ask_text(&title, "User name", false)
            .await
            .ok_or("Cancelled.")?;
    }
    if let Some(password) = &credentials.password {
        return Ok(password.clone());
    }
    let label = match named {
        true => format!("Password for {}", credentials.username),
        false => "VNC password".into(),
    };
    let typed = io.ask_text(&title, &label, true).await;
    Ok(typed.map(Zeroizing::new).ok_or("Cancelled.")?)
}

/// Agrees on a kind that uses a certificate. `None` if there isn't one.
async fn vencrypt(stream: &mut Connection, named: bool) -> Result<Option<u32>, Failure> {
    let agree = async {
        let _version = stream.read_u16().await?;
        stream.write_all(&[0, 2]).await?;
        stream.flush().await?;
        if stream.read_u8().await? != 0 {
            return Ok(None);
        }
        let count = stream.read_u8().await?;
        let mut kinds = Vec::new();
        for _ in 0..count {
            kinds.push(stream.read_u32().await?);
        }
        let order = match named {
            true => [X509_PLAIN, X509_VNC, X509_NONE],
            false => [X509_VNC, X509_PLAIN, X509_NONE],
        };
        let Some(kind) = order.into_iter().find(|k| kinds.contains(k)) else {
            return Ok(None);
        };
        stream.write_u32(kind).await?;
        stream.flush().await?;
        Ok((stream.read_u8().await? == 1).then_some(kind))
    };
    agree.await.map_err(lost)
}

/// Only used inside TLS.
async fn plain<S>(stream: &mut S, username: &str, password: &str) -> io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut out = Zeroizing::new(Vec::new());
    out.extend((username.len() as u32).to_be_bytes());
    out.extend((password.len() as u32).to_be_bytes());
    out.extend(username.as_bytes());
    out.extend(password.as_bytes());
    stream.write_all(&out).await?;
    stream.flush().await
}

/// The password, cut to eight characters as every server does, encrypts the server's challenge.
async fn vnc<S>(stream: &mut S, password: &str) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut challenge = [0; 16];
    stream.read_exact(&mut challenge).await?;
    stream.write_all(&respond(challenge, password)).await?;
    stream.flush().await
}

fn respond(mut challenge: [u8; 16], password: &str) -> [u8; 16] {
    let mut key = Zeroizing::new([0u8; 8]);
    for (byte, c) in key.iter_mut().zip(password.chars()) {
        // VNC has the bits of each byte the other way around.
        *byte = u8::try_from(c).unwrap_or(b'?').reverse_bits();
    }
    let des = Des::new_from_slice(&*key).expect("the key has the right size");
    for block in challenge.chunks_exact_mut(8) {
        des.encrypt_block(block.try_into().expect("the block has the right size"));
    }
    challenge
}

/// Diffie-Hellman, then the user name and password under the shared key.
async fn apple<S>(stream: &mut S, username: &str, password: &str) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid sign-in request");
    let generator = stream.read_u16().await?;
    let length = usize::from(stream.read_u16().await?);
    if !(16..=1024).contains(&length) {
        return Err(invalid());
    }
    let mut prime = vec![0; length];
    stream.read_exact(&mut prime).await?;
    let mut theirs = vec![0; length];
    stream.read_exact(&mut theirs).await?;
    let prime = BigUint::from_bytes_be(&prime);
    if prime < BigUint::from(5u8) {
        return Err(invalid());
    }

    let mut private = Zeroizing::new(vec![0; length]);
    let mut message = Zeroizing::new([0u8; 128]);
    getrandom::fill(&mut private).map_err(io::Error::other)?;
    getrandom::fill(&mut *message).map_err(io::Error::other)?;
    let private = BigUint::from_bytes_be(&private);
    let ours = padded(&BigUint::from(generator).modpow(&private, &prime), length);
    let shared = BigUint::from_bytes_be(&theirs).modpow(&private, &prime);
    let key = Md5::digest(padded(&shared, length));

    for (half, text) in message.chunks_exact_mut(64).zip([username, password]) {
        let text = &text.as_bytes()[..text.len().min(63)];
        half[..text.len()].copy_from_slice(text);
        half[text.len()] = 0;
    }
    let aes = Aes128::new_from_slice(&key).expect("the key has the right size");
    for block in message.chunks_exact_mut(16) {
        aes.encrypt_block(block.try_into().expect("the block has the right size"));
    }
    stream.write_all(&*message).await?;
    stream.write_all(&ours).await?;
    stream.flush().await
}

fn padded(number: &BigUint, length: usize) -> Vec<u8> {
    let bytes = number.to_bytes_be();
    let mut out = vec![0; length.saturating_sub(bytes.len())];
    out.extend(bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockCipherDecrypt;

    #[test]
    fn knows_the_versions_in_use() {
        assert_eq!(version(b"RFB 003.003\n"), Some(3));
        assert_eq!(version(b"RFB 003.005\n"), Some(3));
        assert_eq!(version(b"RFB 003.007\n"), Some(7));
        assert_eq!(version(b"RFB 003.889\n"), Some(8));
        assert_eq!(version(b"RFB 005.000\n"), Some(8));
        assert_eq!(version(b"SSH-2.0-Open"), None);
    }

    #[test]
    fn prefers_what_protects_more_and_fits_the_credentials() {
        assert_eq!(choose(&[NONE, VNC, VENCRYPT], false, true), Ok(VENCRYPT));
        assert_eq!(choose(&[NONE, VNC, VENCRYPT], false, false), Ok(VNC));
        // A Mac that also has a VNC password set.
        assert_eq!(choose(&[APPLE, 33, VNC], true, true), Ok(APPLE));
        assert_eq!(choose(&[APPLE, 33, VNC], false, true), Ok(VNC));
        assert!(choose(&[5, 129], false, true)
            .unwrap_err()
            .contains("RealVNC"));
        assert!(choose(&[VENCRYPT], false, false)
            .unwrap_err()
            .contains("X509"));
        assert!(choose(&[113], false, true).unwrap_err().contains("113"));
    }

    #[test]
    fn answers_a_challenge_as_the_des_standard_does() {
        // The standard's example has the key 133457799BBCDFF1. A VNC password holds the same key
        // with the bits of each byte reversed.
        let key = 0x1334_5779_9BBC_DFF1u64.to_be_bytes();
        let password: String = key.iter().map(|b| char::from(b.reverse_bits())).collect();
        let block = 0x0123_4567_89AB_CDEFu64.to_be_bytes();
        let answer = respond([block, block].concat().try_into().unwrap(), &password);
        let expected = 0x85E8_1354_0F0A_B405u64.to_be_bytes();
        assert_eq!(answer.to_vec(), [expected, expected].concat());
    }

    #[tokio::test]
    async fn a_mac_can_read_the_name_and_password() {
        let (mut client, mut server) = tokio::io::duplex(4096);
        // 2^127 - 1 is prime.
        let prime = (BigUint::from(1u8) << 127u32) - 1u8;
        let private = BigUint::from(123_456_789u32);
        let public = BigUint::from(3u8).modpow(&private, &prime);
        let mut hello = vec![0, 3, 0, 16];
        hello.extend(padded(&prime, 16));
        hello.extend(padded(&public, 16));
        server.write_all(&hello).await.unwrap();
        apple(&mut client, "ana", "s3cret").await.unwrap();

        let (mut message, mut theirs) = ([0u8; 128], [0u8; 16]);
        server.read_exact(&mut message).await.unwrap();
        server.read_exact(&mut theirs).await.unwrap();
        let shared = BigUint::from_bytes_be(&theirs).modpow(&private, &prime);
        let aes = Aes128::new_from_slice(&Md5::digest(padded(&shared, 16))).unwrap();
        for block in message.chunks_exact_mut(16) {
            aes.decrypt_block(block.try_into().unwrap());
        }
        assert!(message.starts_with(b"ana\0"));
        assert!(message[64..].starts_with(b"s3cret\0"));
    }
}
