use std::{sync::Arc, time::Duration};

use russh::{
    client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse},
    keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
    AgentAuthError, ChannelMsg, MethodKind, MethodSet,
};
use tokio::sync::mpsc::UnboundedReceiver;
use zeroize::Zeroizing;

use super::{
    files,
    retry::Failure,
    route::{Place, Route, Wire},
    tunnels, Screen, SessionCommand, SessionIo, MAX_UNACKED,
};
use crate::{model::Tunnel, ssh_agent, trust, Credentials};

const PASSWORD_ATTEMPTS: usize = 3;
/// Servers usually hang up at the sixth refusal, so this leaves one for a password.
const AGENT_KEYS: usize = 5;

pub struct Client {
    io: SessionIo,
    place: Place,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        match trust::verify(&self.io, "ssh", &self.place, &fingerprint).await {
            Ok(trusted) => Ok(trusted),
            Err(message) => {
                self.io.status(message);
                Ok(false)
            }
        }
    }
}

fn lost(e: russh::Error) -> Failure {
    Failure::lost(format!("The connection was lost: {e}"))
}

fn sign_in_error(e: russh::Error) -> Failure {
    let broken = matches!(e, russh::Error::IO(_));
    Failure::signing_in(format!("Sign-in failed: {e}"), broken)
}

/// Keeps what was typed to sign in, for connecting again.
pub async fn sign_in(
    stream: Wire,
    place: Place,
    credentials: &mut Credentials,
    io: &SessionIo,
) -> Result<Handle<Client>, Failure> {
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(15));
    let handler = Client {
        io: io.clone(),
        place,
    };
    let mut handle = client::connect_stream(Arc::new(config), stream, handler)
        .await
        .map_err(|e| match e {
            russh::Error::UnknownKey => Failure::from("The server's identity was not trusted."),
            e => Failure::lost(format!("SSH connection failed: {e}")),
        })?;

    io.status("Signing in…");
    authenticate(&mut handle, credentials, io).await?;
    Ok(handle)
}

pub async fn run(
    route: &mut Route,
    forward: &[Tunnel],
    credentials: &mut Credentials,
    screen: &mut Screen,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let stream = route.open(io).await?;
    let handle = sign_in(stream, route.server(), credentials, io).await?;
    let handle = Arc::new(handle);
    let _files = files::share(io, handle.clone());

    let open = async {
        let channel = handle.channel_open_session().await?;
        channel
            .request_pty(
                false,
                "xterm-256color",
                screen.width.into(),
                screen.height.into(),
                0,
                0,
                &[],
            )
            .await?;
        channel.request_shell(true).await?;
        Ok::<_, russh::Error>(channel)
    };
    let mut channel = open
        .await
        .map_err(|e| Failure::lost(format!("The server didn't open a shell: {e}")))?;
    io.connected();
    let _tunnels = tunnels::open(forward, &handle, &credentials.name, io).await;

    let mut unacked = 0usize;
    let mut exited = false;
    loop {
        tokio::select! {
            message = channel.wait(), if unacked < MAX_UNACKED => match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    unacked += data.len();
                    io.data(data.to_vec())?;
                }
                Some(ChannelMsg::Failure) => return Err("The server refused to start a shell.".into()),
                Some(ChannelMsg::Close) => return Ok(()),
                Some(ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. }) => exited = true,
                Some(_) => {}
                None if exited => return Ok(()),
                None => return Err(Failure::lost("The connection was lost.")),
            },
            command = commands.recv() => match command {
                Some(SessionCommand::Input(data)) => {
                    channel.data_bytes(data).await.map_err(lost)?;
                }
                Some(SessionCommand::Resize(size)) => {
                    *screen = size.clone();
                    channel.window_change(size.width.into(), size.height.into(), 0, 0).await.map_err(lost)?;
                }
                Some(SessionCommand::Ack(n)) => unacked = unacked.saturating_sub(n),
                Some(SessionCommand::Attached) => unacked = 0,
                Some(SessionCommand::Desktop(_) | SessionCommand::Break | SessionCommand::Retry) => {}
                None => return Ok(()),
            }
        }
    }
}

async fn authenticate(
    handle: &mut Handle<Client>,
    credentials: &mut Credentials,
    io: &SessionIo,
) -> Result<(), Failure> {
    let error = sign_in_error;
    let user = credentials.username.as_str();
    let name = credentials.name.as_str();
    let title = format!("Sign in: {name}");

    // Finds out which methods the server offers, and succeeds if it needs none.
    let mut methods = match handle
        .authenticate_none(user.to_owned())
        .await
        .map_err(error)?
    {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };

    if let Some(choice) = &credentials.agent {
        if methods.contains(&MethodKind::PublicKey) {
            let fall_back = credentials.password.is_some();
            match agent_key(handle, user, choice, fall_back, io).await? {
                Some(remaining) => methods = remaining,
                None => return Ok(()),
            }
        }
    }

    if let Some(text) = &credentials.private_key {
        if methods.contains(&MethodKind::PublicKey) {
            let key = match decode_secret_key(text, None) {
                Ok(key) => key,
                Err(_) => {
                    // Either encrypted or damaged. Trying a passphrase tells them apart.
                    let passphrase = match credentials.passphrase.take() {
                        Some(passphrase) => passphrase,
                        None => io
                            .ask_text(&format!("Unlock private key: {name}"), "Passphrase", true)
                            .await
                            .map(Zeroizing::new)
                            .ok_or("Cancelled.")?,
                    };
                    let key = decode_secret_key(text, Some(&passphrase))
                        .map_err(|e| format!("The private key couldn't be opened: {e}"))?;
                    credentials.passphrase = Some(passphrase);
                    key
                }
            };
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(error)?
                .flatten();
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            match handle
                .authenticate_publickey(user.to_owned(), key)
                .await
                .map_err(error)?
            {
                AuthResult::Success => return Ok(()),
                AuthResult::Failure {
                    remaining_methods, ..
                } => methods = remaining_methods,
            }
        }
    }

    let mut saved = credentials.password.clone();
    if methods.contains(&MethodKind::KeyboardInteractive) {
        match keyboard_interactive(handle, user, name, &mut saved, io).await? {
            Some(remaining) => methods = remaining,
            None => {
                credentials.password = saved;
                return Ok(());
            }
        }
    }

    for _ in 0..PASSWORD_ATTEMPTS {
        if !methods.contains(&MethodKind::Password) {
            break;
        }
        let password = match saved.take() {
            Some(password) => password,
            None => io
                .ask_text(&title, &format!("Password for {user}"), true)
                .await
                .map(Zeroizing::new)
                .ok_or("Cancelled.")?,
        };
        match handle
            .authenticate_password(user.to_owned(), password.as_str().to_owned())
            .await
            .map_err(error)?
        {
            AuthResult::Success => {
                credentials.password = Some(password);
                return Ok(());
            }
            AuthResult::Failure {
                remaining_methods, ..
            } => methods = remaining_methods,
        }
    }
    Err("The server rejected the user name, password or key.".into())
}

/// `None` on success, otherwise the methods still worth trying.
async fn agent_key(
    handle: &mut Handle<Client>,
    user: &str,
    choice: &ssh_agent::Choice,
    fall_back: bool,
    io: &SessionIo,
) -> Result<Option<MethodSet>, Failure> {
    let app = choice.app.name();
    io.status(format!("Waiting for {app}…"));
    let mut agent = ssh_agent::connect(choice.app).await?;
    let mut keys = ssh_agent::keys(choice.app, &mut agent).await?;
    if keys.is_empty() {
        return Err(format!("The {app} SSH agent offered no keys. Unlock {app}, and check that the key is an SSH key item in a vault the agent uses.").into());
    }
    if !choice.fingerprint.is_empty() {
        keys.retain(|(key, _)| ssh_agent::fingerprint(key) == choice.fingerprint);
        if keys.is_empty() {
            return Err(format!(
                "The key \"{}\" isn't in the {app} SSH agent. Choose another in the connection.",
                choice.name
            )
            .into());
        }
    }
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(sign_in_error)?
        .flatten();
    let left_out = keys.len().saturating_sub(AGENT_KEYS);
    let mut methods = MethodSet::empty();
    for (key, _) in keys.into_iter().take(AGENT_KEYS) {
        // The app is only asked to sign once the server has said it accepts the key.
        let signing = handle.authenticate_publickey_with(user.to_owned(), key, hash, &mut agent);
        let result = tokio::time::timeout(ssh_agent::TIMEOUT, signing)
            .await
            .map_err(|_| format!("Nobody approved the SSH key in {app}."))?
            .map_err(|e| match e {
                AgentAuthError::Key(e) => ssh_agent::explain(choice.app, e).into(),
                e => Failure::signing_in(format!("Sign-in failed: {e}"), true),
            })?;
        match result {
            AuthResult::Success => return Ok(None),
            AuthResult::Failure {
                remaining_methods,
                partial_success,
            } => {
                methods = remaining_methods;
                // The key was right, and the server wants something else too.
                if partial_success {
                    return Ok(Some(methods));
                }
                if !methods.contains(&MethodKind::PublicKey) {
                    break;
                }
            }
        }
    }
    if handle.is_closed() {
        return Err(format!("The server hung up after refusing keys from {app}. Choose this server's key in the connection.").into());
    }
    if left_out > 0 && !fall_back {
        return Err(format!(
            "The server refused the first {AGENT_KEYS} keys in {app}, and {left_out} more weren't tried because servers hang up after a few. Choose this server's key in the connection."
        )
        .into());
    }
    io.status("Signing in…");
    Ok(Some(methods))
}

/// `None` on success, otherwise the methods still worth trying. A password typed here goes into
/// `saved`.
async fn keyboard_interactive(
    handle: &mut Handle<Client>,
    user: &str,
    server: &str,
    saved: &mut Option<Zeroizing<String>>,
    io: &SessionIo,
) -> Result<Option<MethodSet>, Failure> {
    let error = sign_in_error;
    // The saved password answers one hidden prompt that asks for it. Anything else, such as an MFA code, is asked.
    let mut unused = saved.clone();
    let mut typed = None;
    let mut response = handle
        .authenticate_keyboard_interactive_start(user.to_owned(), None::<String>)
        .await
        .map_err(error)?;
    loop {
        match response {
            KeyboardInteractiveAuthResponse::Success => {
                if typed.is_some() {
                    *saved = typed;
                }
                return Ok(None);
            }
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods, ..
            } => return Ok(Some(remaining_methods)),
            KeyboardInteractiveAuthResponse::InfoRequest { name, prompts, .. } => {
                let title = if name.is_empty() { "Sign in" } else { &name };
                let title = format!("{title}: {server}");
                let mut answers = Vec::with_capacity(prompts.len());
                for prompt in prompts {
                    let wants_password =
                        !prompt.echo && prompt.prompt.to_lowercase().contains("password");
                    let answer = match unused.take_if(|_| wants_password) {
                        Some(password) => password.to_string(),
                        None => {
                            let answer = io
                                .ask_text(&title, &prompt.prompt, !prompt.echo)
                                .await
                                .ok_or("Cancelled.")?;
                            if wants_password {
                                typed = Some(Zeroizing::new(answer.clone()));
                            }
                            answer
                        }
                    };
                    answers.push(answer);
                }
                response = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(error)?;
            }
        }
    }
}
