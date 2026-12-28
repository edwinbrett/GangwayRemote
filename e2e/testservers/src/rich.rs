// The graphics pipeline (H.264) and clipboard side of the test RDP server.
use ironrdp::{connector::DesktopSize, server::*};
use ironrdp_cliprdr::{backend::*, pdu::*};
use ironrdp_egfx::{
    encode::{EncodeFrame, H264Encoder, OpenH264Encoder},
    pdu::{Avc420Region, CapabilitiesAdvertisePdu, CapabilitySet},
    server::{GraphicsPipelineHandler, GraphicsPipelineServer},
};
use ironrdp_rdpsnd::{
    pdu::{AudioFormat, WaveFormat},
    server::{NegotiatedFormat, RdpsndError, RdpsndServerHandler, RdpsndServerMessage},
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
    pub drives: Arc<Mutex<crate::drives::Shared>>,
}

pub fn send(events: &Events, event: ServerEvent) {
    if let Some(tx) = events.lock().unwrap().as_ref() {
        let _ = tx.send(event);
    }
}

/// What F copies: a folder, a large file in it, and names that must not be taken as they are.
const BIG: usize = 5_000_001;
fn remote_files() -> Vec<FileDescriptor> {
    let folder = FileDescriptor::new("Reports").with_attributes(ClipboardFileAttributes::DIRECTORY);
    let big = FileDescriptor::new("big.bin").with_relative_path("Reports").with_file_size(BIG as u64);
    let small = |name: &str| FileDescriptor::new(name).with_file_size(5);
    vec![folder, big, small("CON.txt"), small("..\\..\\up \u{fc}.txt")]
}
fn remote_contents(index: i32) -> Vec<u8> {
    match index {
        1 => (0..BIG).map(|i| (i * 7 % 251) as u8).collect(),
        _ => b"hello".to_vec(),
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
    pub fn copy_files(&self) {
        self.clip(ClipboardMessage::SendInitiateFileCopy(remote_files()));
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

/// Left, top, width and height of a part of the desktop.
pub type Part = (u16, u16, u16, u16);

pub struct Screen {
    server: GfxServerHandle,
    events: Events,
    /// One for each display, as Windows does it.
    surfaces: Vec<(u16, Part, OpenH264Encoder)>,
    size: Option<DesktopSize>,
    start: Instant,
}
impl Screen {
    pub fn new(server: GfxServerHandle, events: Events) -> Self {
        Screen { server, events, surfaces: Vec::new(), size: None, start: Instant::now() }
    }
    pub fn ready(&self) -> bool {
        self.server.lock().unwrap().is_ready()
    }
    pub fn busy(&self) -> bool {
        self.server.lock().unwrap().should_backpressure()
    }
    pub fn paint(&mut self, size: DesktopSize, parts: &[Part], click: Option<(u16, u16)>, f: impl Fn(u16, u16) -> (u8, u8, u8)) {
        let began = Instant::now();
        let mut server = self.server.lock().unwrap();
        if self.size != Some(size) || self.surfaces.iter().map(|s| &s.1).ne(parts) {
            for (id, ..) in self.surfaces.drain(..) {
                server.delete_surface(id);
            }
            server.resize(size.width, size.height);
            for part in parts {
                let id = server.create_surface(part.2, part.3).expect("surface");
                server.map_surface_to_output(id, part.0.into(), part.1.into());
                self.surfaces.push((id, *part, OpenH264Encoder::new().expect("encoder")));
            }
            self.size = Some(size);
            println!("rdp surface {size:?} in {}, H.264 {}", parts.len(), server.supports_avc420());
        }
        for (id, (left, top, width, height), encoder) in &mut self.surfaces {
        // H.264 needs even sizes. The spare row is outside the region below.
        let (w, h) = (width.next_multiple_of(2), height.next_multiple_of(2));
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in *top..*top + h {
            for x in *left..*left + w {
                let marked = click.is_some_and(|(cx, cy)| x.abs_diff(cx) < 20 && y.abs_diff(cy) < 20);
                let (r, g, b) = if marked { (0, 0, 0) } else { f(x, y) };
                rgba.extend([r, g, b, 255]);
            }
        }
        let h264 = encoder.encode(EncodeFrame { data: &rgba, width: w.into(), height: h.into() }).expect("encode");
        if !h264.is_empty() {
            let time = self.start.elapsed().as_millis() as u32;
            let sent = server.try_send_avc420_frame(*id, &h264, &[Avc420Region::full_frame(*width, *height, 22)], time);
            if let Err(e) = sent {
                println!("rdp frame refused: {e:?}");
            }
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

// ---- sound
impl SoundServerFactory for Remote {
    fn build_backend(&self) -> Box<dyn RdpsndServerHandler> {
        Box::new(Player)
    }
}
#[derive(Debug)]
struct Player;
static PCM: std::sync::LazyLock<Vec<AudioFormat>> = std::sync::LazyLock::new(|| {
    let format = |format, bits: u16| AudioFormat {
        format,
        n_channels: 2,
        n_samples_per_sec: 44100,
        n_avg_bytes_per_sec: 44100 * u32::from(bits / 4),
        n_block_align: bits / 4,
        bits_per_sample: bits,
        data: None,
    };
    vec![format(WaveFormat::ALAW, 8), format(WaveFormat::PCM, 8), format(WaveFormat::PCM, 16)]
});
impl RdpsndServerHandler for Player {
    fn get_formats(&self) -> &[AudioFormat] {
        &PCM
    }
    fn choose_format<'a>(&mut self, common: &'a [NegotiatedFormat]) -> Option<&'a NegotiatedFormat> {
        println!("rdp sound formats {:?}", common.iter().map(|c| c.format().bits_per_sample).collect::<Vec<_>>());
        common.iter().find(|c| c.format().bits_per_sample == 16)
    }
    fn start(&mut self, _: &NegotiatedFormat) -> Result<(), Box<dyn RdpsndError>> {
        println!("rdp sound ready");
        Ok(())
    }
    fn stop(&mut self) {}
    fn wave_confirm(&mut self, block: u8, _: u16) {
        if block == 9 {
            println!("rdp sound confirmed");
        }
    }
}
impl Remote {
    /// Half a second, too quiet to notice: 1 on the left and -2 on the right.
    pub fn play(&self) {
        let events = self.events.clone();
        tokio::spawn(async move {
            for piece in 0..10u32 {
                let data = [1, 0, 0xfe, 0xff].repeat(2205);
                send(&events, ServerEvent::Rdpsnd(RdpsndServerMessage::Wave(data, piece * 50)));
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        });
    }
}

// ---- clipboard
#[derive(Debug)]
struct Clip(Remote, Fetching);

/// Files the client copied, fetched one after the other and printed.
#[derive(Debug, Default)]
struct Fetching {
    files: Vec<FileDescriptor>,
    lock: Option<u32>,
    index: usize,
    data: Vec<u8>,
}
impl Clip {
    fn fetch(&mut self) {
        let Fetching { files, lock, index, data } = &mut self.1;
        while let Some(file) = files.get(*index) {
            let name = format!("{}\\{}", file.relative_path.as_deref().unwrap_or("."), file.name);
            let size = file.file_size.unwrap_or(0);
            if (data.len() as u64) < size {
                self.0.clip(ClipboardMessage::SendFileContentsRequest(FileContentsRequest {
                    stream_id: 1,
                    index: *index as i32,
                    flags: FileContentsFlags::RANGE,
                    position: data.len() as u64,
                    requested_size: (size - data.len() as u64).min(1 << 20) as u32,
                    data_id: *lock,
                }));
                return;
            }
            let sum = data.iter().fold(0u32, |sum, b| sum.wrapping_mul(31).wrapping_add(u32::from(*b)));
            println!("rdp clip file {name:?} {} sum {sum}", data.len());
            data.clear();
            *index += 1;
        }
        println!("rdp clip files done");
    }
}
ironrdp_core::impl_as_any!(Clip);
impl CliprdrServerFactory for Remote {}
impl CliprdrBackendFactory for Remote {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Clip(self.clone(), Fetching::default()))
    }
}
impl CliprdrBackend for Clip {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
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
    fn on_file_contents_request(&mut self, r: FileContentsRequest) {
        let data = remote_contents(r.index);
        let from = (r.position as usize).min(data.len());
        let to = (from + r.requested_size as usize).min(data.len());
        println!("rdp clip read {} from {from} to {to}", r.index);
        let response = if r.flags.contains(FileContentsFlags::SIZE) {
            FileContentsResponse::new_size_response(r.stream_id, data.len() as u64)
        } else {
            FileContentsResponse::new_data_response(r.stream_id, data[from..to].to_vec())
        };
        self.0.clip(ClipboardMessage::SendFileContentsResponse(response));
    }
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], lock: Option<u32>) {
        self.1 = Fetching { files: files.to_vec(), lock, ..Default::default() };
        self.fetch();
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        if response.is_error() || response.data().is_empty() {
            println!("rdp clip file failed");
        } else {
            self.1.data.extend(response.data());
            self.fetch();
        }
    }
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
