// The graphics pipeline (H.264) and clipboard side of the test RDP server.
use ironrdp::{connector::DesktopSize, server::*};
use ironrdp_cliprdr::{backend::*, pdu::*};
use ironrdp_egfx::{
    encode::{EncodeFrame, H264Encoder, OpenH264Encoder},
    pdu::{Avc420Region, CapabilitiesAdvertisePdu, CapabilitySet},
    server::{GraphicsPipelineHandler, GraphicsPipelineServer},
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::mpsc::UnboundedSender;

type Events = Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>;

#[derive(Clone, Default, Debug)]
pub struct Remote {
    pub events: Events,
}

fn send(events: &Events, event: ServerEvent) {
    if let Some(tx) = events.lock().unwrap().as_ref() {
        let _ = tx.send(event);
    }
}

const REMOTE_TEXT: &str = "from the server \u{2713}\r\nline two";

impl Remote {
    fn clip(&self, message: ClipboardMessage) {
        send(&self.events, ServerEvent::Clipboard(message));
    }
    pub fn copy(&self, image: bool) {
        let id = if image { ClipboardFormatId::CF_DIB } else { ClipboardFormatId::CF_UNICODETEXT };
        self.clip(ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(id)]));
    }
}
impl ServerEventSender for Remote {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.events.lock().unwrap() = Some(sender);
    }
}

// ---- graphics
struct Handler;
impl GraphicsPipelineHandler for Handler {
    fn capabilities_advertise(&mut self, _: &CapabilitiesAdvertisePdu) {}
    fn on_ready(&mut self, negotiated: &CapabilitySet) {
        println!("rdp graphics ready {negotiated:?}");
    }
}
impl GfxServerFactory for Remote {
    fn build_gfx_handler(&self, _: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        Box::new(Handler)
    }
    fn build_server_with_handle(&self, _: GfxContext) -> Option<(GfxDvcBridge, GfxServerHandle)> {
        let server = Arc::new(Mutex::new(GraphicsPipelineServer::new(Box::new(Handler))));
        Some((GfxDvcBridge::new(server.clone()), server))
    }
}

pub struct Screen {
    server: GfxServerHandle,
    events: Events,
    surface: Option<(u16, DesktopSize, OpenH264Encoder)>,
    start: Instant,
}
impl Screen {
    pub fn new(server: GfxServerHandle, events: Events) -> Self {
        Screen { server, events, surface: None, start: Instant::now() }
    }
    pub fn ready(&self) -> bool {
        self.server.lock().unwrap().is_ready()
    }
    pub fn busy(&self) -> bool {
        self.server.lock().unwrap().should_backpressure()
    }
    pub fn paint(&mut self, size: DesktopSize, click: Option<(u16, u16)>, f: impl Fn(u16, u16) -> (u8, u8, u8)) {
        let began = Instant::now();
        let mut server = self.server.lock().unwrap();
        if self.surface.as_ref().is_none_or(|(_, s, _)| *s != size) {
            if let Some((id, ..)) = self.surface.take() {
                server.delete_surface(id);
            }
            server.resize(size.width, size.height);
            let id = server.create_surface(size.width, size.height).expect("surface");
            server.map_surface_to_output(id, 0, 0);
            println!("rdp surface {size:?}, H.264 {}", server.supports_avc420());
            self.surface = Some((id, size, OpenH264Encoder::new().expect("encoder")));
        }
        let (id, _, encoder) = self.surface.as_mut().unwrap();
        // H.264 needs even sizes. The spare row is outside the region below.
        let (w, h) = (size.width.next_multiple_of(2), size.height.next_multiple_of(2));
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                let marked = click.is_some_and(|(cx, cy)| x.abs_diff(cx) < 20 && y.abs_diff(cy) < 20);
                let (r, g, b) = if marked { (0, 0, 0) } else { f(x, y) };
                rgba.extend([r, g, b, 255]);
            }
        }
        let h264 = encoder.encode(EncodeFrame { data: &rgba, width: w.into(), height: h.into() }).expect("encode");
        if !h264.is_empty() {
            let time = self.start.elapsed().as_millis() as u32;
            let sent = server.try_send_avc420_frame(*id, &h264, &[Avc420Region::full_frame(size.width, size.height, 22)], time);
            if let Err(e) = sent {
                println!("rdp frame refused: {e:?}");
            }
        }
        if click.is_some() {
            println!("rdp click painted and encoded in {} ms", began.elapsed().as_millis());
        }
        let messages = server.drain_output();
        let channel = server.channel_id().expect("channel");
        drop(server);
        let messages = ironrdp_dvc::encode_dvc_messages(channel, messages, ironrdp_svc::ChannelFlags::empty()).expect("dvc");
        send(&self.events, ServerEvent::Egfx(EgfxServerMessage::SendMessages { messages }));
    }
}

// ---- clipboard
#[derive(Debug)]
struct Clip(Remote);
ironrdp_core::impl_as_any!(Clip);
impl CliprdrServerFactory for Remote {}
impl CliprdrBackendFactory for Remote {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Clip(self.clone()))
    }
}
impl CliprdrBackend for Clip {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::empty()
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        println!("rdp clip offered {:?}", formats.iter().map(|f| f.id().value()).collect::<Vec<_>>());
        if let Some(f) = formats.first() {
            self.0.clip(ClipboardMessage::SendInitiatePaste(f.id()));
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let data = if request.format == ClipboardFormatId::CF_DIB {
            // 3x2, 24-bit, solid orange.
            let mut dib = Vec::new();
            for v in [40u32, 3, 2, 1 | 24 << 16, 0, 24, 0, 0, 0, 0] {
                dib.extend(v.to_le_bytes());
            }
            for _ in 0..2 {
                dib.extend([0, 128, 255, 0, 128, 255, 0, 128, 255, 0, 0, 0]);
            }
            FormatDataResponse::new_data(dib)
        } else {
            FormatDataResponse::new_unicode_string(REMOTE_TEXT)
        };
        self.0.clip(ClipboardMessage::SendFormatData(data));
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let data = response.data();
        if data.first() == Some(&40) && data.len() > 40 {
            println!("rdp clip image {}x{} first {:?}", data[4], data[8], &data[40..44]);
        } else {
            println!("rdp clip text {:?}", response.to_unicode_string());
        }
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
