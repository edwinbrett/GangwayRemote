//! RDP through IronRDP. Pixels go to the UI as changed rectangles, one in flight at a time,
//! so a slow window gets fewer, larger updates instead of a growing backlog.

use ironrdp::{
    connector::{
        self, connection_activation::ConnectionActivationState, ClientConnector, ConnectionResult,
        Credentials as RdpCredentials, DesktopSize,
    },
    displaycontrol::client::DisplayControlClient,
    dvc::DrdynvcClient,
    graphics::image_processing::PixelFormat,
    input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations},
    pdu::{
        gcc::{ConnectionType, KeyboardType, RdpVersion},
        geometry::InclusiveRectangle,
        rdp::{
            capability_sets::{client_codecs_capabilities, MajorPlatformType, RailSupportLevel},
            client_info::{CompressionType, PerformanceFlags, TimezoneInfo},
        },
    },
    session::{image::DecodedImage, ActiveStageBuilder, ActiveStageOutput},
};
use ironrdp_cliprdr::CliprdrClient;
use ironrdp_egfx::{
    client::{GraphicsPipelineClient, GraphicsPipelineHandler},
    decode::H264Decoder,
};
use ironrdp_tokio::{FramedWrite, TokioFramed};
use tokio::sync::mpsc::UnboundedReceiver;
use zeroize::Zeroizing;

use super::{
    clipboard::Sharing,
    picture::{self, add_dirty, encode_frame, Rect, MAX_IN_FLIGHT},
    retry::{caused_by_io, Failure, Retry},
    route::{Route, Wire},
    tls, DesktopInput, Screen, SessionCommand, SessionIo,
};
use crate::Credentials;

type Stream = ironrdp_tls::TlsStream<Wire>;

struct GraphicsHandler;
impl GraphicsPipelineHandler for GraphicsHandler {}

/// Windows brings its own H.264 decoder. Without one, servers use RemoteFX Progressive.
#[cfg(windows)]
fn h264_decoder() -> Option<Box<dyn H264Decoder>> {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
    let decoder = MediaFoundationH264Decoder::new(YuvMatrix::Bt601Limited).ok()?;
    Some(Box::new(decoder))
}

#[cfg(not(windows))]
fn h264_decoder() -> Option<Box<dyn H264Decoder>> {
    None
}

/// Widths must be even, and both sides 200 to 8192.
fn desktop_size(width: u16, height: u16) -> DesktopSize {
    DesktopSize {
        width: width.clamp(200, 8192) & !1,
        height: height.clamp(200, 8192),
    }
}

/// Accepts `DOMAIN\user` when no separate domain is set.
fn split_user(credentials: &Credentials) -> (String, Option<String>) {
    if credentials.domain.is_empty() {
        if let Some((domain, user)) = credentials.username.split_once('\\') {
            return (user.into(), Some(domain.into()));
        }
    }
    (
        credentials.username.clone(),
        Some(credentials.domain.clone()).filter(|d| !d.is_empty()),
    )
}

#[allow(deprecated)] // `enable_audio_playback` still has to be initialised.
fn config(
    credentials: &Credentials,
    password: &str,
    desktop_size: DesktopSize,
    scale: u16,
) -> connector::Config {
    let (username, domain) = split_user(credentials);
    connector::Config {
        credentials: RdpCredentials::UsernamePassword {
            username,
            password: password.to_owned(),
        },
        domain,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        desktop_size,
        monitor_layout: None,
        desktop_scale_factor: scale.into(),
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        client_build: 0,
        client_name: "GangwayRemote".into(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: Some(connector::BitmapConfig {
            lossy_compression: true,
            color_depth: 32,
            // RemoteFX, for servers without the graphics pipeline.
            codecs: client_codecs_capabilities(&[]).unwrap_or_default(),
            drawing_orders: false,
        }),
        dig_product_id: String::new(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        hardware_id: None,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        performance_flags: PerformanceFlags::default(),
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: Some(CompressionType::K64),
        enable_server_pointer: true,
        // The UI draws the pointer, so it never waits for the server.
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: true,
        rdp_version: RdpVersion::V5_PLUS,
    }
}

async fn connect(
    route: &mut Route,
    credentials: &mut Credentials,
    size: DesktopSize,
    scale: u16,
    clipboard: Option<CliprdrClient>,
    io: &SessionIo,
) -> Result<(ConnectionResult, TokioFramed<Stream>), Failure> {
    let failed = |e: connector::ConnectorError| {
        Failure::signing_in(
            format!("RDP connection failed: {}", e.report()),
            caused_by_io(&e),
        )
    };

    let password = match &credentials.password {
        Some(password) => password.clone(),
        None => io
            .ask_text(
                &format!("Sign in: {}", credentials.name),
                &format!("Password for {}", credentials.username),
                true,
            )
            .await
            .map(Zeroizing::new)
            .ok_or("Cancelled.")?,
    };

    let stream = route.open(io).await?;
    let address = stream.address;
    let server = route.server();
    let host = server.host.as_str();
    let mut framed = TokioFramed::new(stream);
    let display = DisplayControlClient::new(|_| Ok(Vec::new()));
    let graphics = GraphicsPipelineClient::new(Box::new(GraphicsHandler), h264_decoder())
        .with_h264_decoder_factory(Box::new(h264_decoder));
    let channels = DrdynvcClient::new()
        .with_dynamic_channel(display)
        .with_dynamic_channel(graphics);
    let mut connector = ClientConnector::new(config(credentials, &password, size, scale), address)
        .with_static_channel(channels);
    if let Some(clipboard) = clipboard {
        connector = connector.with_static_channel(clipboard);
    }
    let upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| match failed(e) {
            // Nothing secret has been sent yet.
            Failure {
                message,
                retry: Retry::Few,
            } => Failure::lost(message),
            other => other,
        })?;

    let (tls, public_key) =
        tls::secure(framed.into_inner_no_leftover(), "rdp", &server, io).await?;

    io.status("Signing in…");
    let upgraded = ironrdp_tokio::mark_as_upgraded(upgrade, &mut connector);
    let mut framed = TokioFramed::new(tls);
    let result = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut ironrdp_tokio::reqwest::ReqwestNetworkClient::new(),
        host.to_owned().into(),
        public_key,
        None,
    )
    .await
    .and_then(connector::ConnectionOutcome::into_connected)
    .map_err(failed)?;
    credentials.password = Some(password);
    Ok((result, framed))
}

impl From<InclusiveRectangle> for Rect {
    fn from(r: InclusiveRectangle) -> Self {
        Rect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

fn operations(input: DesktopInput) -> Vec<Operation> {
    match input {
        DesktopInput::Key { scancode, down } => {
            let key = Scancode::from_u16(scancode);
            vec![if down {
                Operation::KeyPressed(key)
            } else {
                Operation::KeyReleased(key)
            }]
        }
        DesktopInput::MouseMove { x, y } => vec![Operation::MouseMove(MousePosition { x, y })],
        DesktopInput::MouseButton { button, down, x, y } => {
            let mut operations = vec![Operation::MouseMove(MousePosition { x, y })];
            if let Some(button) = MouseButton::from_web_button(button) {
                operations.push(if down {
                    Operation::MouseButtonPressed(button)
                } else {
                    Operation::MouseButtonReleased(button)
                });
            }
            operations
        }
        DesktopInput::Wheel { vertical, units } => {
            vec![Operation::WheelRotations(WheelRotations {
                is_vertical: vertical,
                rotation_units: units,
            })]
        }
        // The first two are handled in `run`. RDP takes scancodes, not symbols.
        DesktopInput::ReleaseAll | DesktopInput::Focus | DesktopInput::Symbol { .. } => Vec::new(),
    }
}

/// Keeps a typed password in `credentials`, for connecting again.
pub async fn run(
    route: &mut Route,
    credentials: &mut Credentials,
    screen: &mut Screen,
    share_clipboard: bool,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let lost = |e: std::io::Error| Failure::lost(format!("The connection was lost: {e}"));
    let Screen {
        width,
        height,
        scale,
    } = *screen;
    let fail = |e: ironrdp::session::SessionError| format!("RDP error: {}", e.report());
    let (mut clipboard, channel) = share_clipboard.then(Sharing::new).unzip();
    let size = desktop_size(width, height);
    let (connection, framed) = connect(route, credentials, size, scale, channel, io).await?;

    let (mut reader, mut writer) = ironrdp_tokio::split_tokio_framed(framed);
    let size = connection.desktop_size;
    let activation = connection.activation_factory;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
    let mut stage = ActiveStageBuilder {
        static_channels: connection.static_channels,
        user_channel_id: connection.user_channel_id,
        io_channel_id: connection.io_channel_id,
        message_channel_id: connection.message_channel_id,
        share_id: connection.share_id,
        compression_type: connection.compression_type,
        enable_server_pointer: connection.enable_server_pointer,
        pointer_software_rendering: connection.pointer_software_rendering,
    }
    .build();
    let mut keys = Database::new();
    let mut dirty: Vec<Rect> = Vec::new();
    let mut in_flight = 0usize;
    // The last pointer sent, for the next window to show this session.
    let mut pointer = picture::default_pointer();
    let mut current_scale = scale;
    let mut redraw = (
        connection.refresh_rect_support,
        connection.suppress_output_support,
    );
    // Kept until the server is ready for it, which is some time after signing in.
    let mut resize: Option<(DesktopSize, u16)> = None;

    let mut tidy = tokio::time::interval(std::time::Duration::from_secs(5));

    io.connected();

    loop {
        let mut outputs = tokio::select! {
            pdu = reader.read_pdu() => {
                let (action, payload) = pdu.map_err(lost)?;
                stage.process(&mut image, action, &payload, reader.last_read_at())
                    .map_err(fail)?
            }
            command = commands.recv() => match command {
                Some(SessionCommand::Desktop(DesktopInput::Focus)) => {
                    let messages = clipboard.as_mut().and_then(|clipboard| {
                        clipboard.focused(stage.get_svc_processor_mut::<CliprdrClient>()?)
                    });
                    match messages {
                        Some(messages) => vec![ActiveStageOutput::ResponseFrame(
                            stage.process_svc_processor_messages(messages).map_err(fail)?,
                        )],
                        None => Vec::new(),
                    }
                }
                Some(SessionCommand::Desktop(input)) => {
                    let events = match input {
                        DesktopInput::ReleaseAll => keys.release_all(),
                        input => keys.apply(operations(input)),
                    };
                    stage.process_fastpath_input(&mut image, &events).map_err(fail)?
                }
                Some(SessionCommand::Resize(size)) => {
                    *screen = size;
                    resize = Some((desktop_size(size.width, size.height), size.scale));
                    Vec::new()
                }
                Some(SessionCommand::Ack(_)) => {
                    in_flight = in_flight.saturating_sub(1);
                    Vec::new()
                }
                Some(SessionCommand::Attached) => {
                    in_flight = 0;
                    dirty = vec![Rect::whole((image.width(), image.height()))];
                    io.data(pointer.clone())?;
                    Vec::new()
                }
                Some(SessionCommand::Input(_) | SessionCommand::Break | SessionCommand::Retry) => Vec::new(),
                None => return Ok(()),
            },
            // Someone pastes files here, for example. Dealt with below.
            _ = async {
                match &mut clipboard {
                    Some(clipboard) => clipboard.ready().await,
                    None => std::future::pending().await,
                }
            } => Vec::new(),
            _ = tidy.tick(), if clipboard.is_some() => {
                match stage.get_svc_processor_mut::<CliprdrClient>().and_then(Sharing::tidy) {
                    Some(messages) => vec![ActiveStageOutput::ResponseFrame(
                        stage.process_svc_processor_messages(messages).map_err(fail)?,
                    )],
                    None => Vec::new(),
                }
            }
        };

        // Servers that can't resize never take this. The UI scales the picture instead.
        if let Some((size, scale)) = resize {
            let (width, height) = (size.width.into(), size.height.into());
            let unchanged =
                (size.width, size.height, scale) == (image.width(), image.height(), current_scale);
            if unchanged {
                resize = None;
            } else if let Some(frame) = stage.encode_resize(width, height, Some(scale.into()), None)
            {
                resize = None;
                current_scale = scale;
                outputs.push(ActiveStageOutput::ResponseFrame(frame.map_err(fail)?));
            }
        }
        if let Some(clipboard) = &mut clipboard {
            while let Some(messages) = stage
                .get_svc_processor_mut::<CliprdrClient>()
                .and_then(|channel| clipboard.next(channel))
            {
                if let Some(messages) = messages {
                    outputs.push(ActiveStageOutput::ResponseFrame(
                        stage
                            .process_svc_processor_messages(messages)
                            .map_err(fail)?,
                    ));
                }
            }
        }
        if stage.take_bitmap_recovery_request() {
            let frames = stage
                .request_full_redraw(image.width(), image.height(), redraw.0, redraw.1)
                .map_err(fail)?;
            outputs.extend(frames.into_iter().map(ActiveStageOutput::ResponseFrame));
        }
        if stage.take_graphics_output_reset().is_some() {
            dirty.clear();
        }
        // More precise than the single rectangle in `GraphicsUpdate`, where available.
        let damage = stage.take_damage_regions();
        let precise = !damage.is_empty();
        for region in damage {
            add_dirty(&mut dirty, region.into());
        }

        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) if !frame.is_empty() => {
                    writer.write_all(&frame).await.map_err(lost)?;
                }
                ActiveStageOutput::GraphicsUpdate(region) if !precise => {
                    add_dirty(&mut dirty, region.into());
                }
                ActiveStageOutput::PointerBitmap(image) => {
                    pointer = picture::encode_pointer(
                        (image.width, image.height),
                        (image.hotspot_x, image.hotspot_y),
                        &image.bitmap_data,
                    );
                    io.data(pointer.clone())?;
                }
                ActiveStageOutput::PointerHidden => {
                    pointer = picture::hidden_pointer();
                    io.data(pointer.clone())?;
                }
                ActiveStageOutput::PointerDefault => {
                    pointer = picture::default_pointer();
                    io.data(pointer.clone())?;
                }
                ActiveStageOutput::DeactivateAll => {
                    // The server is changing the desktop, usually after a resize.
                    let mut sequence = activation.create();
                    let mut buffer = ironrdp::core::WriteBuf::new();
                    loop {
                        buffer.clear();
                        let written = ironrdp_tokio::single_sequence_step_read(
                            &mut reader,
                            &mut sequence,
                            &mut buffer,
                        )
                        .await
                        .map_err(|e| {
                            let message =
                                format!("The desktop couldn't be resized: {}", e.report());
                            if caused_by_io(&e) {
                                Failure::lost(message)
                            } else {
                                message.into()
                            }
                        })?;
                        if written.size().is_some() {
                            writer.write_all(buffer.filled()).await.map_err(lost)?;
                        }
                        if let ConnectionActivationState::Finalized {
                            desktop_size,
                            share_id,
                            static_channel_chunk_size,
                            enable_server_pointer,
                            pointer_software_rendering,
                            refresh_rect_support,
                            suppress_output_support,
                            ..
                        } = sequence.connection_activation_state()
                        {
                            image = DecodedImage::new(
                                PixelFormat::RgbA32,
                                desktop_size.width,
                                desktop_size.height,
                            );
                            if !stage.reactivate(
                                activation.io_channel_id(),
                                activation.user_channel_id(),
                                share_id,
                                enable_server_pointer,
                                pointer_software_rendering,
                                static_channel_chunk_size,
                            ) {
                                return Err(
                                    "The server sent invalid settings while resizing.".into()
                                );
                            }
                            dirty.clear();
                            redraw = (refresh_rect_support, suppress_output_support);
                            break;
                        }
                    }
                }
                ActiveStageOutput::Terminate(reason) => {
                    io.status(reason.description());
                    return Ok(());
                }
                _ => {}
            }
        }

        if in_flight < MAX_IN_FLIGHT && !dirty.is_empty() {
            let desktop = (image.width(), image.height());
            let rects: Vec<Rect> = dirty
                .drain(..)
                .map(|r| Rect {
                    right: r.right.min(desktop.0 - 1),
                    bottom: r.bottom.min(desktop.1 - 1),
                    ..r
                })
                .filter(|r| r.left <= r.right && r.top <= r.bottom)
                .collect();
            if !rects.is_empty() {
                io.data(encode_frame(image.data(), desktop, image.stride(), &rects))?;
                in_flight += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_in_range() {
        let size = desktop_size(1281, 10);
        assert_eq!((size.width, size.height), (1280, 200));
    }

    #[test]
    fn splits_domain_from_user() {
        let credentials = Credentials {
            username: "CORP\\ana".into(),
            ..Default::default()
        };
        assert_eq!(
            split_user(&credentials),
            ("ana".into(), Some("CORP".into()))
        );
    }
}
