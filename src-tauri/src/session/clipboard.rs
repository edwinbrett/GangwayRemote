//! Two-way text and image clipboard for RDP. VNC uses `local` for its text.
//!
//! What the server copies is fetched straight away. What is copied here is only offered, and is
//! read when the server asks for it. The UI says when the desktop gets the focus, which is when
//! a local change starts to matter, so nothing has to watch the clipboard.

use std::{collections::VecDeque, io::Cursor, sync::Mutex};

use arboard::ImageData;
use image::{codecs::bmp::BmpDecoder, DynamicImage, ImageDecoder};
use ironrdp_cliprdr::{
    backend::CliprdrBackend,
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
        FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
    },
    Client, CliprdrClient, CliprdrSvcMessages,
};
use ironrdp_core::impl_as_any;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;
const IMAGE: ClipboardFormatId = ClipboardFormatId::CF_DIB;

/// The most the server may send in one go, and the largest image accepted from it.
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;

#[derive(Debug)]
enum Event {
    /// The channel opened and needs to know what is on the local clipboard.
    Opened,
    /// The server didn't accept the last offer.
    Refused,
    Copied(ClipboardFormatId),
    Requested(ClipboardFormatId),
    /// `None` if the server couldn't supply it.
    Received(Option<FormatDataResponse<'static>>),
}

/// Runs inside the RDP channel, so it only passes on what happened.
#[derive(Debug)]
struct Backend(UnboundedSender<Event>);

impl_as_any!(Backend);

impl Backend {
    fn send(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(MAX_BYTES)
    }

    fn temporary_directory(&self) -> &str {
        // Only used for files, which aren't supported.
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::empty()
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        self.send(Event::Opened);
    }

    fn on_format_list_response(&mut self, ok: bool) {
        if !ok {
            self.send(Event::Refused);
        }
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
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

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

type Messages = CliprdrSvcMessages<Client>;

/// One session's side of the clipboard.
pub struct Sharing {
    events: UnboundedReceiver<Event>,
    /// The local clipboard as last offered to, or received from, this server.
    known: Option<u64>,
    /// Formats asked for and not yet received, oldest first.
    awaiting: VecDeque<ClipboardFormatId>,
}

impl Sharing {
    pub fn new() -> (Self, CliprdrClient) {
        let (tx, events) = unbounded_channel();
        let sharing = Self {
            events,
            known: None,
            awaiting: VecDeque::new(),
        };
        (sharing, CliprdrClient::new(Box::new(Backend(tx))))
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
        let formats: Vec<_> = local::format()
            .into_iter()
            .map(ClipboardFormat::new)
            .collect();
        channel.initiate_copy(&formats).ok()
    }

    /// Deals with the next thing the server did. `None` when there is nothing left.
    pub fn next(&mut self, channel: &mut CliprdrClient) -> Option<Option<Messages>> {
        Some(match self.events.try_recv().ok()? {
            Event::Opened => self.offer(channel),
            Event::Refused => {
                self.known = None;
                None
            }
            Event::Copied(format) => {
                let messages = channel.initiate_paste(format).ok();
                if messages.is_some() {
                    self.awaiting.push_back(format);
                }
                messages
            }
            Event::Requested(format) => {
                let data = local::read(format).unwrap_or_else(FormatDataResponse::new_error);
                channel.submit_format_data(data).ok()
            }
            Event::Received(data) => {
                if let (Some(format), Some(data)) = (self.awaiting.pop_front(), data) {
                    if local::write(format, &data).is_some() {
                        // Offering it back would take the clipboard away from the remote app.
                        self.known = Some(local::fingerprint());
                    }
                }
                None
            }
        })
    }
}

/// This computer's clipboard.
pub mod local {
    use super::*;

    /// Kept for the life of the app: on Linux the contents go away with it.
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

    fn with<T>(
        work: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Option<T> {
        let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new().ok();
        }
        work(clipboard.as_mut()?).ok()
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

    pub fn text() -> Option<String> {
        with(|c| c.get_text())
    }

    /// Takes any line endings.
    pub fn set_text(text: String) {
        let mut text = text.replace("\r\n", "\n");
        if cfg!(windows) {
            text = text.replace('\n', "\r\n");
        }
        with(|c| c.set_text(text));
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
                with(|c| c.set_text(text))
            }
            IMAGE => {
                let image = from_dib(data.data())?;
                with(|c| c.set_image(image))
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
        Backend(tx).on_remote_copy(&[ClipboardFormat::new(IMAGE), ClipboardFormat::new(TEXT)]);
        assert!(matches!(rx.try_recv(), Ok(Event::Copied(TEXT))));
    }
}
