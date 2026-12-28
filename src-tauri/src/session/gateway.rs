//! Reaching an RDP server through a Remote Desktop Gateway, which is a tunnel over HTTPS.

use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use ironrdp_mstsgu::{gateway_code_label, GwClient, GwConnectTarget, GwErrorKind};
use ironrdp_tls::CertificateValidation;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use zeroize::Zeroizing;

use super::{
    retry::{caused_by_io, Failure},
    route::{Place, Wire},
    tls, SessionIo,
};
use crate::{trust, Credentials};

pub struct Gateway {
    /// With a port if it isn't 443.
    pub address: String,
    /// `None` to sign in as at the server.
    pub credentials: Option<Credentials>,
}

/// What a gateway doesn't let its users share.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Limits {
    pub no_clipboard: bool,
    pub no_drives: bool,
}

impl Limits {
    /// HTTP_TUNNEL_REDIR_* in MS-TSGU.
    fn of(flags: Option<u32>) -> Self {
        let flags = flags.unwrap_or(0);
        let all = flags & 0x8000_0000 != 0;
        let none = flags & 0x4000_0000 != 0;
        Self {
            no_clipboard: !all && (none || flags & 8 != 0),
            no_drives: !all && (none || flags & 1 != 0),
        }
    }
}

impl Gateway {
    pub fn place(&self) -> Place {
        let (host, port) = crate::import::split_port(&self.address);
        Place {
            host,
            port: port.unwrap_or(443),
            via: Vec::new(),
        }
    }

    /// Connects to `server` as the gateway sees it. A typed password is kept for connecting again.
    pub async fn open(
        &mut self,
        server: &Place,
        // Who signs in to the server.
        user: &Credentials,
        password: &str,
        io: &SessionIo,
    ) -> Result<(Wire, Limits), Failure> {
        let place = self.place();
        let own = self.credentials.as_ref();
        let user = own.unwrap_or(user);
        let password = match own.map(|own| &own.password) {
            Some(Some(password)) => password.clone(),
            Some(None) => io
                .ask_text(
                    &format!("Sign in: {}", user.name),
                    &format!("Password for {}", user.username),
                    true,
                )
                .await
                .map(Zeroizing::new)
                .ok_or("Cancelled.")?,
            None => Zeroizing::new(password.to_owned()),
        };
        io.status(format!("Connecting to the gateway {}\u{2026}", place.host));
        let target = GwConnectTarget {
            gw_endpoint: match place.host.contains(':') {
                true => format!("[{}]:{}", place.host, place.port),
                false => format!("{}:{}", place.host, place.port),
            },
            gw_user: match user.domain.is_empty() {
                true => user.username.clone(),
                false => format!("{}\\{}", user.domain, user.username),
            },
            gw_pass: password.to_string(),
            smart_card: None,
            server: server.host.clone(),
        };

        // The one certificate that nothing vouches for but the user.
        let mut accepted: Option<Vec<u8>> = None;
        let (client, address) = loop {
            let unknown: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
            let result = connect(&target, server.port, accepted.take(), unknown.clone()).await;
            let unknown = unknown.lock().unwrap().take();
            match (result, unknown) {
                (Ok(connected), _) => break connected,
                // Nothing was sent to it yet. Ask, then connect again.
                (Err(_), Some(certificate)) => {
                    let fingerprint = tls::fingerprint(&certificate);
                    if !trust::verify(io, "https", &place, &fingerprint).await? {
                        return Err("The gateway's certificate was not trusted.".into());
                    }
                    accepted = Some(certificate);
                }
                (Err(failure), None) => return Err(failure),
            }
        };
        if let Some(own) = &mut self.credentials {
            own.password = Some(password);
        }
        let limits = Limits::of(client.tunnel_policy().redirection_flags);
        Ok((Wire::new(Box::new(Tunnel(client)), address), limits))
    }
}

async fn connect(
    target: &GwConnectTarget,
    port: u16,
    accepted: Option<Vec<u8>>,
    unknown: Arc<Mutex<Option<Vec<u8>>>>,
) -> Result<(GwClient, SocketAddr), Failure> {
    let target = target.clone();
    let server = target.server.clone();
    let check = Arc::new(move |certificate: &[u8], _: &str, _: &str| {
        let fine = accepted.as_deref() == Some(certificate);
        if !fine {
            *unknown.lock().unwrap() = Some(certificate.to_vec());
        }
        fine
    });
    // A task of its own, since the library panics on some answers it doesn't expect.
    let task = tokio::spawn(async move {
        let validation = CertificateValidation::Strict;
        GwClient::connect_with_port_and_certificate_validation(
            &target,
            "GangwayRemote",
            port,
            validation,
            Some(check),
        )
        .await
    });
    let stop = task.abort_handle();
    match tokio::time::timeout(Duration::from_secs(30), task).await {
        Ok(Ok(Ok(connected))) => Ok(connected),
        Ok(Ok(Err(e))) => Err(explain(&e, &server, caused_by_io(&e))),
        Ok(Err(_)) => Err("The gateway answered in a way that isn't understood.".into()),
        Err(_) => {
            stop.abort();
            Err(Failure::lost("The gateway didn't respond."))
        }
    }
}

fn explain(error: &ironrdp_error::Error<GwErrorKind>, server: &str, broken: bool) -> Failure {
    match error.kind() {
        GwErrorKind::HttpStatus(401 | 403) => "The gateway didn't accept the sign-in.".into(),
        GwErrorKind::HttpStatus(404) => {
            "There is no Remote Desktop Gateway at that address.".into()
        }
        // With and without the marker for a Windows error.
        GwErrorKind::GatewayCode(code) => match code & 0xffff {
            0x59DA => format!("The gateway doesn't allow you to connect to {server}.").into(),
            0x59DB | 0x59ED | 5 => "The gateway doesn't allow you to connect.".into(),
            0x59DD => Failure::lost(format!("The gateway couldn't connect to {server}.")),
            0x59E6 => Failure::lost("The gateway has too many connections."),
            _ => {
                let label = gateway_code_label(*code).unwrap_or("unknown");
                format!("The gateway refused the connection: {label} (0x{code:08x}).").into()
            }
        },
        _ => Failure::signing_in(
            format!("The gateway connection failed: {}", error.report()),
            broken,
        ),
    }
}

/// The library puts each write into one message, and fails if it is longer than 8 KB.
const LONGEST: usize = 8000;

struct Tunnel(GwClient);

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, &data[..data.len().min(LONGEST)])
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::retry::Retry;

    #[test]
    fn goes_by_what_the_gateway_allows() {
        assert_eq!(Limits::of(None), Limits::default());
        assert_eq!(Limits::of(Some(0x8000_0009)), Limits::default());
        assert!(Limits::of(Some(8)).no_clipboard && !Limits::of(Some(8)).no_drives);
        assert!(Limits::of(Some(0x4000_0000)).no_clipboard);
        assert!(Limits::of(Some(0x4000_0001)).no_drives);
    }

    #[test]
    fn a_server_that_is_down_is_tried_again_and_a_refusal_is_not() {
        let error = |code| ironrdp_error::Error::new("", GwErrorKind::GatewayCode(code));
        let explain = |code| explain(&error(code), "db", false).retry;
        assert_eq!(explain(0x8007_59DD), Retry::Yes);
        assert_eq!(explain(0x8007_59DA), Retry::No);
        assert_eq!(explain(0x0000_59DA), Retry::No);
    }

    #[test]
    fn finds_the_port() {
        let place = |address: &str| {
            let place = Gateway {
                address: address.into(),
                credentials: None,
            }
            .place();
            (place.host, place.port)
        };
        assert_eq!(place("gw.example.test"), ("gw.example.test".into(), 443));
        assert_eq!(place("gw:8443"), ("gw".into(), 8443));
        assert_eq!(place("[::1]:8443"), ("::1".into(), 8443));
    }
}
