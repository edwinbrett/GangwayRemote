//! TLS for RDP and VNC, where most servers made their own certificate.

use std::sync::{Arc, Mutex};

use ironrdp_tls::TlsStream;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use super::{retry::Failure, route::Place, SessionIo};
use crate::trust;

pub fn fingerprint(certificate: &[u8]) -> String {
    let digest = Sha256::digest(certificate);
    let hex: Vec<String> = digest.iter().map(|b| format!("{b:02X}")).collect();
    format!("SHA256 {}", hex.join(":"))
}

/// Sets up TLS, and asks the user about a certificate that nothing vouches for. The second part is
/// the server's public key.
pub async fn secure<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    protocol: &str,
    server: &Place,
    io: &SessionIo,
) -> Result<(TlsStream<S>, Vec<u8>), Failure> {
    // The callback can't wait for the user, so it notes the untrusted certificate and lets the
    // handshake finish. Nothing secret is sent until the certificate has been checked below.
    let untrusted: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
    let seen = untrusted.clone();
    let (tls, certificate) = ironrdp_tls::upgrade_with_certificate_validation_callback(
        stream,
        &server.host,
        Arc::new(move |der, _, _| {
            *seen.lock().unwrap() = Some(der.to_vec());
            true
        }),
    )
    .await
    .map_err(|e| Failure::lost(format!("A secure connection couldn't be set up: {e}")))?;
    let untrusted = untrusted.lock().unwrap().take();
    if let Some(der) = untrusted {
        if !trust::verify(io, protocol, server, &fingerprint(&der)).await? {
            return Err("The server's certificate was not trusted.".into());
        }
    }
    let public_key = ironrdp_tls::extract_tls_server_public_key(&certificate)
        .ok_or("The server's certificate has no public key.")?
        .to_owned();
    Ok((tls, public_key))
}
