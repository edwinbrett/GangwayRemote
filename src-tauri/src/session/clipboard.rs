//! Two-way clipboard for RDP: text and images here, and files through `clipboard_files` on
//! Windows. VNC uses `local` for its text.
//!
//! What the server copies is fetched straight away. What is copied here is only offered, and is
//! read when the server asks for it. The UI says when the desktop gets the focus, which is when
//! a local change starts to matter, so nothing has to watch the clipboard. Files the server
//! copied stay there until someone pastes them here.

use std::{collections::VecDeque, io::Cursor, sync::Mutex};

use arboard::ImageData;
use image::{codecs::bmp::BmpDecoder, DynamicImage, ImageDecoder};
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
        FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest,
        FormatDataResponse, LockDataId,
    },
    Client, CliprdrClient, CliprdrSvcMessages,
};
use ironrdp_core::impl_as_any;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{clipboard_files, files::safe_name};

const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;
const IMAGE: ClipboardFormatId = ClipboardFormatId::CF_DIB;

/// The most the server may send in one go, and the largest image accepted from it.
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;

#[derive(Debug)]
enum Event {
    /// The channel opened and needs to know what is on the local clipboard.
    Opened,
    /// Files can be offered from now on.
    Ready,
    /// Whether the server accepted the oldest offer it hadn't answered.
    Answered(bool),
    Copied(ClipboardFormatId),
    /// The files are on the local clipboard now, or about to be.
    CopiedFiles,
    /// The names of the server's files arrived, and went where they were wanted.
    Listed,
    /// From the part that deals with files.
    Files(ClipboardMessage),
    Requested(ClipboardFormatId),
    /// `None` if the server couldn't supply it.
    Received(Option<FormatDataResponse<'static>>),
}

/// Runs inside the RDP channel, so it only passes on what happened.
#[derive(Debug)]
struct Backend {
    events: UnboundedSender<Event>,
    files: Option<Box<dyn CliprdrBackend>>,
    /// The server can do files too.
    agreed: bool,
}

impl_as_any!(Backend);

impl Backend {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

fn is_file_list(format: &ClipboardFormat) -> bool {
    format.name().map(ClipboardFormatName::value) == Some(ClipboardFormatName::FILE_LIST.value())
}

/// Names that Windows can store. The channel has already taken out what leads elsewhere.
fn safe_names(files: &[FileDescriptor]) -> Vec<FileDescriptor> {
    let safe = |file: &FileDescriptor| {
        let mut file = file.clone();
        file.name = safe_name(&file.name);
        file.relative_path = file.relative_path.map(|path| {
            let parts: Vec<_> = path.split('\\').map(safe_name).collect();
            parts.join("\\")
        });
        file
    };
    files.iter().map(safe).collect()
}

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(MAX_BYTES)
    }

    fn temporary_directory(&self) -> &str {
        // Only used for files, and not by any way of copying them that this app offers.
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        let files = self.files.as_ref();
        files.map_or(ClipboardGeneralCapabilityFlags::empty(), |files| {
            files.client_capabilities()
        })
    }

    fn on_ready(&mut self) {
        if let Some(files) = &mut self.files {
            files.on_ready();
        }
        self.send(Event::Ready);
    }

    fn on_request_format_list(&mut self) {
        self.send(Event::Opened);
    }

    fn on_format_list_response(&mut self, ok: bool) {
        self.send(Event::Answered(ok));
    }

    fn on_process_negotiated_capabilities(&mut self, flags: ClipboardGeneralCapabilityFlags) {
        self.agreed = flags.contains(ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED);
        if let Some(files) = &mut self.files {
            files.on_process_negotiated_capabilities(flags);
        }
    }

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if let Some(files) = &mut self.files {
            if self.agreed && formats.iter().any(is_file_list) {
                // Some programs copy a file together with its text or picture.
                let known =
                    |f: &&ClipboardFormat| is_file_list(f) || [TEXT, IMAGE].contains(&f.id());
                let formats: Vec<_> = formats.iter().filter(known).cloned().collect();
                files.on_remote_copy(&formats);
                return self.send(Event::CopiedFiles);
            }
            // Those from before can't be had any more.
            files.on_remote_copy(&[]);
        }
        // Text first: spreadsheets offer a picture of the cells as well.
        let wanted = [TEXT, IMAGE]
            .into_iter()
            .find(|id| formats.iter().any(|f| f.id() == *id));
        if let Some(format) = wanted {
            self.send(Event::Copied(format));
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.send(Event::Requested(request.format));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let data = (!response.is_error())
            .then(|| FormatDataResponse::new_data(response.into_data().into_owned()));
        self.send(Event::Received(data));
    }

    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        if let Some(files) = &mut self.files {
            files.on_file_contents_request(request);
        }
    }

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        if let Some(files) = &mut self.files {
            files.on_file_contents_response(response);
        }
    }

    fn on_lock(&mut self, id: LockDataId) {
        if let Some(files) = &mut self.files {
            files.on_lock(id);
        }
    }

    fn on_unlock(&mut self, id: LockDataId) {
        if let Some(files) = &mut self.files {
            files.on_unlock(id);
        }
    }

    fn on_remote_file_list(&mut self, list: &[FileDescriptor], id: Option<u32>) {
        if let Some(files) = &mut self.files {
            files.on_remote_file_list(&safe_names(list), id);
        }
        self.send(Event::Listed);
    }

    fn on_outgoing_locks_cleared(&mut self, ids: &[LockDataId]) {
        if let Some(files) = &mut self.files {
            files.on_outgoing_locks_cleared(ids);
        }
    }
}

type Messages = CliprdrSvcMessages<Client>;

/// One session's side of the clipboard.
pub struct Sharing {
    events: UnboundedReceiver<Event>,
    /// Taken from `events`, and not dealt with yet.
    next: Option<Event>,
    /// Ends with the session.
    _files: Option<clipboard_files::Running>,
    /// The local clipboard as last offered to, or received from, this server.
    known: Option<u64>,
    /// What the server may ask for. Files aren't asked for this way.
    offered: Option<ClipboardFormatId>,
    /// Formats asked for and not yet received, oldest first. `None` for what someone who pastes
    /// files here is waiting for.
    awaiting: VecDeque<Option<ClipboardFormatId>>,
    /// Offers not answered yet, oldest first. Those of files have their number.
    unanswered: VecDeque<Option<usize>>,
    /// The part for files looks at the clipboard at every change, and counts on an answer for
    /// each time. This many it looked, and this many were answered.
    looked: usize,
    answered: usize,
    /// The next look is for the server. The others stay here.
    wanted: bool,
}

impl Sharing {
    pub fn new() -> (Self, CliprdrClient) {
        let (tx, events) = unbounded_channel();
        let messages = tx.clone();
        let (files, running) = clipboard_files::start(move |message| {
            let _ = messages.send(Event::Files(message));
        })
        .unzip();
        let sharing = Self {
            events,
            next: None,
            _files: running,
            known: None,
            offered: None,
            awaiting: VecDeque::new(),
            unanswered: VecDeque::new(),
            looked: 0,
            answered: 0,
            wanted: false,
        };
        let backend = Backend {
            events: tx,
            files,
            agreed: false,
        };
        (sharing, CliprdrClient::new(Box::new(backend)))
    }

    /// Waits until there is something for `next`.
    pub async fn ready(&mut self) {
        if self.next.is_none() {
            self.next = self.events.recv().await;
        }
    }

    /// To be called every few seconds. Gives up on what the server doesn't answer.
    pub fn tidy(channel: &mut CliprdrClient) -> Option<Messages> {
        channel.drive_timeouts().ok()
    }

    /// Offers the local clipboard if it changed since this server last saw it.
    pub fn focused(&mut self, channel: &mut CliprdrClient) -> Option<Messages> {
        if !channel.is_ready() || self.known == Some(local::fingerprint()) {
            return None;
        }
        self.offer(channel)
    }

    fn offer(&mut self, channel: &mut CliprdrClient) -> Option<Messages> {
        self.known = Some(local::fingerprint());
        let format = local::format();
        if format.is_none() && channel.is_ready() && local::has_files() {
            if let Some(files) = files(channel) {
                self.wanted = true;
                files.on_request_format_list();
                return None;
            }
        }
        self.offered = format;
        let formats: Vec<_> = format.into_iter().map(ClipboardFormat::new).collect();
        let messages = channel.initiate_copy(&formats).ok();
        if messages.is_some() {
            self.unanswered.push_back(None);
        }
        messages
    }

    fn answer(&mut self, channel: &mut CliprdrClient, ok: bool) {
        if !ok {
            self.known = None;
        }
        let (Some(Some(number)), Some(files)) = (self.unanswered.pop_front(), files(channel))
        else {
            return;
        };
        // Those in between never went to the server.
        for _ in self.answered + 1..number {
            files.on_format_list_response(false);
        }
        files.on_format_list_response(ok);
        self.answered = number;
    }

    fn for_files(
        &mut self,
        channel: &mut CliprdrClient,
        message: ClipboardMessage,
    ) -> Option<Messages> {
        match message {
            ClipboardMessage::SendInitiateFileCopy(files) => {
                self.looked += 1;
                if !std::mem::take(&mut self.wanted) {
                    return None;
                }
                let messages = channel.initiate_file_copy(files).ok()?;
                self.offered = None;
                self.unanswered.push_back(Some(self.looked));
                Some(messages)
            }
            // No files, or none that can be sent, or they came from this server.
            ClipboardMessage::SendInitiateCopy(_) => {
                self.looked += 1;
                self.wanted = false;
                None
            }
            ClipboardMessage::SendInitiatePaste(format) => {
                let messages = channel.initiate_paste(format).ok();
                if messages.is_some() {
                    self.awaiting.push_back(None);
                }
                messages
            }
            ClipboardMessage::SendFileContentsRequest(request) => {
                channel.request_file_contents(request).ok()
            }
            ClipboardMessage::SendFileContentsResponse(response) => {
                channel.submit_file_contents(response).ok()
            }
            // Text and images aren't its business.
            ClipboardMessage::SendFormatData(_) => None,
            ClipboardMessage::Error(_) => {
                if std::mem::take(&mut self.wanted) {
                    self.known = None;
                }
                None
            }
        }
    }

    /// Deals with the next thing the server did. `None` when there is nothing left.
    pub fn next(&mut self, channel: &mut CliprdrClient) -> Option<Option<Messages>> {
        let event = self.next.take().or_else(|| self.events.try_recv().ok())?;
        Some(match event {
            Event::Opened => self.offer(channel),
            Event::Ready if local::format().is_none() && local::has_files() => self.offer(channel),
            Event::Ready => None,
            Event::Answered(ok) => {
                self.answer(channel, ok);
                None
            }
            Event::Files(message) => self.for_files(channel, message),
            Event::CopiedFiles => {
                self.offered = None;
                None
            }
            Event::Listed => {
                self.awaiting.pop_front();
                None
            }
            Event::Copied(format) => {
                self.offered = None;
                let messages = channel.initiate_paste(format).ok();
                if messages.is_some() {
                    self.awaiting.push_back(Some(format));
                }
                messages
            }
            Event::Requested(format) => {
                // Only what was offered. The clipboard may hold files of this very server, and
                // reading those here would wait for itself.
                let data = (self.offered == Some(format))
                    .then(|| local::read(format))
                    .flatten()
                    .unwrap_or_else(FormatDataResponse::new_error);
                channel.submit_format_data(data).ok()
            }
            Event::Received(data) => {
                match (self.awaiting.pop_front(), data) {
                    (Some(Some(format)), Some(data)) => {
                        if local::write(format, &data).is_some() {
                            // Offering it back would take the clipboard away from the remote app.
                            self.known = Some(local::fingerprint());
                        }
                    }
                    (Some(None), data) => {
                        if let Some(files) = files(channel) {
                            let data = data.unwrap_or_else(FormatDataResponse::new_error);
                            files.on_format_data_response(data);
                        }
                    }
                    _ => {}
                }
                None
            }
        })
    }
}

/// The part for files, behind the channel.
fn files(channel: &mut CliprdrClient) -> Option<&mut Box<dyn CliprdrBackend>> {
    let backend = channel.downcast_backend_mut::<Backend>()?;
    backend.files.as_mut().filter(|_| backend.agreed)
}

/// This computer's clipboard.
pub mod local {
    use super::*;

    /// Kept for the life of the app: on Linux the contents go away with it.
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

    /// Other programs look at the clipboard whenever it changes, so it is often busy just then.
    fn with<T>(work: impl Fn(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Option<T> {
        let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new().ok();
        }
        let clipboard = clipboard.as_mut()?;
        for _ in 0..15 {
            match work(clipboard) {
                Err(arboard::Error::ClipboardOccupied) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => return result.ok(),
            }
        }
        None
    }

    /// Changes whenever the clipboard does.
    #[cfg(windows)]
    pub fn fingerprint() -> u64 {
        clipboard_win::seq_num().map_or(0, |n| n.get().into())
    }

    #[cfg(not(windows))]
    pub fn fingerprint() -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        if let Some(text) = with(|c| c.get_text()) {
            text.hash(&mut hasher);
        } else if let Some(image) = with(|c| c.get_image()) {
            image.bytes.hash(&mut hasher);
        }
        hasher.finish()
    }

    #[cfg(windows)]
    pub fn format() -> Option<ClipboardFormatId> {
        [TEXT, IMAGE]
            .into_iter()
            .find(|f| clipboard_win::is_format_avail(f.value()))
    }

    #[cfg(not(windows))]
    pub fn format() -> Option<ClipboardFormatId> {
        if with(|c| c.get_text()).is_some() {
            Some(TEXT)
        } else {
            with(|c| c.get_image()).map(|_| IMAGE)
        }
    }

    /// Files of a folder, or ones that a program such as a mail reader would write.
    #[cfg(windows)]
    pub fn has_files() -> bool {
        clipboard_win::is_format_avail(ClipboardFormatId::CF_HDROP.value())
            || clipboard_win::register_format(ClipboardFormatName::FILE_LIST.value())
                .is_some_and(|id| clipboard_win::is_format_avail(id.get()))
    }

    #[cfg(not(windows))]
    pub fn has_files() -> bool {
        false
    }

    pub fn text() -> Option<String> {
        with(|c| c.get_text())
    }

    /// Takes any line endings.
    pub fn set_text(text: String) {
        let mut text = text.replace("\r\n", "\n");
        if cfg!(windows) {
            text = text.replace('\n', "\r\n");
        }
        with(|c| c.set_text(text.as_str()));
    }

    pub fn read(format: ClipboardFormatId) -> Option<FormatDataResponse<'static>> {
        match format {
            TEXT => with(|c| c.get_text())
                .map(|text| FormatDataResponse::new_unicode_string(&to_remote(text))),
            IMAGE => {
                with(|c| c.get_image()).map(|image| FormatDataResponse::new_data(to_dib(&image)))
            }
            _ => None,
        }
    }

    pub fn write(format: ClipboardFormatId, data: &FormatDataResponse<'_>) -> Option<()> {
        match format {
            TEXT => {
                let text = to_local(data.to_unicode_string().ok()?);
                with(|c| c.set_text(text.as_str()))
            }
            IMAGE => {
                let image = from_dib(data.data())?;
                with(|c| c.set_image(image.clone()))
            }
            _ => None,
        }
    }
}

/// RDP uses Windows line endings.
fn to_remote(text: String) -> String {
    if cfg!(windows) {
        text
    } else {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    }
}

fn to_local(text: String) -> String {
    if cfg!(windows) {
        text
    } else {
        text.replace("\r\n", "\n")
    }
}

/// `CF_DIB`: a bitmap file without its file header. 32-bit rows, bottom row first.
fn to_dib(image: &ImageData) -> Vec<u8> {
    let (width, height) = (image.width as u32, image.height as u32);
    let mut dib = Vec::with_capacity(40 + image.bytes.len());
    dib.extend(40u32.to_le_bytes());
    dib.extend(width.to_le_bytes());
    dib.extend(height.to_le_bytes());
    dib.extend(1u16.to_le_bytes()); // Planes
    dib.extend(32u16.to_le_bytes()); // Bits per pixel
    dib.extend(0u32.to_le_bytes()); // Uncompressed
    dib.extend((width * height * 4).to_le_bytes());
    dib.extend([0; 16]); // Resolution and palette
    for row in image.bytes.chunks_exact(image.width.max(1) * 4).rev() {
        for pixel in row.chunks_exact(4) {
            dib.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    dib
}

fn from_dib(dib: &[u8]) -> Option<ImageData<'static>> {
    let decoder = BmpDecoder::new_without_file_header(Cursor::new(dib)).ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let rgba = DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    Some(ImageData {
        width: width as usize,
        height: height as usize,
        bytes: rgba.into_raw().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> ImageData<'static> {
        // 1x2: red above blue.
        ImageData {
            width: 1,
            height: 2,
            bytes: vec![255, 0, 0, 255, 0, 0, 255, 255].into(),
        }
    }

    #[test]
    fn images_survive_the_trip() {
        let back = from_dib(&to_dib(&picture())).unwrap();
        assert_eq!((back.width, back.height), (1, 2));
        assert_eq!(back.bytes, picture().bytes);
    }

    #[test]
    fn refuses_broken_and_oversized_images() {
        assert!(from_dib(&[1, 2, 3]).is_none());
        let mut huge = to_dib(&picture());
        huge[4..8].copy_from_slice(&60_000u32.to_le_bytes());
        huge[8..12].copy_from_slice(&60_000u32.to_le_bytes());
        assert!(from_dib(&huge).is_none());
    }

    #[test]
    fn prefers_text_over_a_picture_of_it() {
        let (tx, mut rx) = unbounded_channel();
        let mut backend = Backend {
            events: tx,
            files: None,
            agreed: false,
        };
        backend.on_remote_copy(&[ClipboardFormat::new(IMAGE), ClipboardFormat::new(TEXT)]);
        assert!(matches!(rx.try_recv(), Ok(Event::Copied(TEXT))));
    }

    #[test]
    fn names_from_a_server_are_made_safe() {
        let file = FileDescriptor::new("a:b.txt").with_relative_path("NUL\\fine");
        let safe = safe_names(&[file, FileDescriptor::new("con.txt")]);
        assert_eq!(safe[0].name, "a_b.txt");
        assert_eq!(safe[0].relative_path.as_deref(), Some("_NUL\\fine"));
        assert_eq!(safe[1].name, "_con.txt");
    }
}
