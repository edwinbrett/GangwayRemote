//! VNC. The next picture is only asked for once the UI keeps up, so a slow window or network gets
//! fewer, larger updates instead of a growing backlog.

mod auth;
mod decode;

use std::collections::BTreeSet;

use decode::Message;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinSet,
};

use super::{
    clipboard::local,
    picture::{self, add_dirty, encode_frame, Rect, MAX_IN_FLIGHT},
    retry::Failure,
    route::Route,
    DesktopInput, SessionCommand, SessionIo,
};
use crate::Credentials;

/// One turn of a wheel that clicks, as browsers and Windows count it.
const NOTCH: i32 = 120;

#[derive(Clone, Copy)]
pub struct Options {
    pub share_clipboard: bool,
    /// Sends nothing: no keys, mouse or clipboard.
    pub view_only: bool,
}

/// The desktop as last sent.
struct Image {
    size: (u16, u16),
    data: Vec<u8>,
}

impl Image {
    fn new(size: (u16, u16)) -> Self {
        let data = vec![0; usize::from(size.0) * usize::from(size.1) * 4];
        Self { size, data }
    }

    fn stride(&self) -> usize {
        usize::from(self.size.0) * 4
    }

    /// Where a row of `rect` is, for the same size of area at `x, y`.
    fn row(&self, rect: Rect, x: u16, y: u16) -> std::ops::Range<usize> {
        let start = usize::from(y) * self.stride() + usize::from(x) * 4;
        start..start + usize::from(rect.right - rect.left + 1) * 4
    }

    fn draw(&mut self, rect: Rect, pixels: &[u8]) {
        let width = usize::from(rect.right - rect.left + 1) * 4;
        for (y, row) in (rect.top..=rect.bottom).zip(pixels.chunks_exact(width)) {
            let to = self.row(rect, rect.left, y);
            self.data[to].copy_from_slice(row);
        }
    }

    fn copy(&mut self, rect: Rect, x: u16, y: u16) {
        let rows = rect.bottom - rect.top;
        for i in 0..=rows {
            // Away from where it is going, as the two may overlap.
            let i = if y < rect.top { rows - i } else { i };
            let from = self.row(rect, x, y + i);
            let to = self.row(rect, rect.left, rect.top + i).start;
            self.data.copy_within(from, to);
        }
    }
}

/// Keys and buttons that are down, and what to tell the server when that changes.
#[derive(Default)]
struct Input {
    keys: BTreeSet<u32>,
    buttons: u8,
    at: (u16, u16),
    /// Turns of the wheel too small to count so far, sideways and up.
    wheel: [i32; 2],
}

impl Input {
    fn key(&mut self, out: &mut Vec<u8>, keysym: u32, down: bool) {
        match down {
            true => drop(self.keys.insert(keysym)),
            false => drop(self.keys.remove(&keysym)),
        }
        out.extend([4, down.into(), 0, 0]);
        out.extend(keysym.to_be_bytes());
    }

    fn pointer(&self, out: &mut Vec<u8>, buttons: u8) {
        out.extend([5, buttons]);
        out.extend(self.at.0.to_be_bytes());
        out.extend(self.at.1.to_be_bytes());
    }

    fn apply(&mut self, input: DesktopInput) -> Vec<u8> {
        let mut out = Vec::new();
        match input {
            DesktopInput::Symbol { keysym, down } => self.key(&mut out, keysym, down),
            DesktopInput::MouseMove { x, y } => {
                self.at = (x, y);
                self.pointer(&mut out, self.buttons);
            }
            DesktopInput::MouseButton { button, down, x, y } => {
                self.at = (x, y);
                // Left, middle and right, in the same order as in browsers.
                if button < 3 {
                    match down {
                        true => self.buttons |= 1 << button,
                        false => self.buttons &= !(1 << button),
                    }
                }
                self.pointer(&mut out, self.buttons);
            }
            DesktopInput::Wheel { vertical, units } => {
                let turned = &mut self.wheel[usize::from(vertical)];
                *turned += i32::from(units);
                let notches = *turned / NOTCH;
                *turned %= NOTCH;
                // The wheel is four more buttons: up, down, left and right.
                let button = match (vertical, notches > 0) {
                    (true, true) => 3,
                    (true, false) => 4,
                    (false, false) => 5,
                    (false, true) => 6,
                };
                for _ in 0..notches.abs() {
                    self.pointer(&mut out, self.buttons | 1 << button);
                    self.pointer(&mut out, self.buttons);
                }
            }
            DesktopInput::ReleaseAll => {
                for keysym in std::mem::take(&mut self.keys) {
                    self.key(&mut out, keysym, false);
                }
                if self.buttons != 0 {
                    self.buttons = 0;
                    self.pointer(&mut out, 0);
                }
            }
            DesktopInput::Key { .. } | DesktopInput::Focus => {}
        }
        out
    }
}

/// Latin-1 with bare line feeds, which is all that every server understands.
fn encode_text(text: &str) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let bytes: Vec<u8> = text
        .chars()
        .map(|c| u8::try_from(c).unwrap_or(b'?'))
        .collect();
    let mut out = vec![6, 0, 0, 0];
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
    out
}

fn update_request(size: (u16, u16), incremental: bool) -> Vec<u8> {
    let mut out = vec![3, incremental.into(), 0, 0, 0, 0];
    out.extend(size.0.to_be_bytes());
    out.extend(size.1.to_be_bytes());
    out
}

/// Red, green, blue and an unused byte, in that order, which is what the UI draws.
fn preferences() -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0];
    out.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0]);
    out.extend([2, 0]);
    out.extend((decode::ENCODINGS.len() as u16).to_be_bytes());
    for encoding in decode::ENCODINGS {
        out.extend(encoding.to_be_bytes());
    }
    out
}

/// Keeps a typed user name and password in `credentials`, for connecting again.
pub async fn run(
    route: &mut Route,
    credentials: &mut Credentials,
    options: Options,
    io: &SessionIo,
    commands: &mut UnboundedReceiver<SessionCommand>,
) -> Result<(), Failure> {
    let lost = auth::lost;
    let mut stream = auth::connect(route, credentials, io).await?;
    // Others who are connected stay so.
    stream.write_all(&[1]).await.map_err(lost)?;
    stream.flush().await.map_err(lost)?;
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let size = async {
        let size = (reader.read_u16().await?, reader.read_u16().await?);
        decode::check_size(size)?;
        // Its own pixel format, which is about to change, and its name.
        reader.read_exact(&mut [0; 16]).await?;
        let length = reader.read_u32().await?;
        let mut name = (&mut reader).take(length.into());
        tokio::io::copy(&mut name, &mut tokio::io::sink()).await?;
        Ok(size)
    };
    let size = size.await.map_err(lost)?;
    let mut start = preferences();
    start.extend(update_request(size, false));
    writer.write_all(&start).await.map_err(lost)?;
    writer.flush().await.map_err(lost)?;

    // Reading has to go on by itself: stopping in the middle of a message would lose the place.
    let (tx, mut messages) = mpsc::channel(8);
    let mut reading = JoinSet::new();
    reading.spawn(async move {
        if let Err(e) = decode::read(reader, size, &tx).await {
            let _ = tx.send(Err(e)).await;
        }
    });

    let mut image = Image::new(size);
    let mut input = Input::default();
    let mut dirty: Vec<Rect> = Vec::new();
    let mut in_flight = 0usize;
    // An update may hold several pictures that belong together, so none is shown until it ends.
    let mut updating = false;
    let mut asked = true;
    let mut resized = false;
    // The last pointer sent, for the next window to show this session.
    let mut pointer = picture::default_pointer();
    let mut known_clipboard = None;
    io.connected();

    loop {
        let mut out = Vec::new();
        tokio::select! {
            message = messages.recv() => match message {
                Some(Ok(Message::Pixels(_, pixels))) if pixels.is_empty() => {}
                Some(Ok(Message::Pixels(rect, pixels))) => {
                    updating = true;
                    image.draw(rect, &pixels);
                    add_dirty(&mut dirty, rect);
                }
                Some(Ok(Message::Copy(rect, x, y))) => {
                    updating = true;
                    image.copy(rect, x, y);
                    add_dirty(&mut dirty, rect);
                }
                // Some servers repeat it every time.
                Some(Ok(Message::Size(width, height))) if (width, height) == image.size => {}
                Some(Ok(Message::Size(width, height))) => {
                    updating = true;
                    image = Image::new((width, height));
                    dirty.clear();
                    resized = true;
                }
                Some(Ok(Message::Pointer(image))) => {
                    pointer = image;
                    io.data(pointer.clone())?;
                }
                Some(Ok(Message::Done)) => (updating, asked) = (false, false),
                Some(Ok(Message::Text(text))) => {
                    if options.share_clipboard {
                        local::set_text(text);
                        // Offering it back would take the clipboard away from the remote app.
                        known_clipboard = Some(local::fingerprint());
                    }
                }
                Some(Err(e)) => return Err(lost(e)),
                None => return Err(Failure::lost("The connection was lost.")),
            },
            command = commands.recv() => match command {
                Some(SessionCommand::Desktop(DesktopInput::Focus)) => {
                    let now = local::fingerprint();
                    if options.share_clipboard && !options.view_only && known_clipboard != Some(now) {
                        known_clipboard = Some(now);
                        if let Some(text) = local::text() {
                            out = encode_text(&text);
                        }
                    }
                }
                Some(SessionCommand::Desktop(event)) if !options.view_only => out = input.apply(event),
                Some(SessionCommand::Ack(_)) => in_flight = in_flight.saturating_sub(1),
                Some(SessionCommand::Attached) => {
                    in_flight = 0;
                    dirty = vec![Rect::whole(image.size)];
                    io.data(pointer.clone())?;
                }
                Some(_) => {}
                None => return Ok(()),
            },
        }

        if !updating && in_flight < MAX_IN_FLIGHT {
            if !dirty.is_empty() {
                io.data(encode_frame(
                    &image.data,
                    image.size,
                    image.stride(),
                    &dirty,
                ))?;
                dirty.clear();
                in_flight += 1;
            }
            if !asked {
                // At a new size everything has to be sent again.
                out.extend(update_request(image.size, !std::mem::take(&mut resized)));
                asked = true;
            }
        }
        if !out.is_empty() {
            writer.write_all(&out).await.map_err(lost)?;
            writer.flush().await.map_err(lost)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(left: u16, top: u16, right: u16, bottom: u16) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn copies_overlapping_areas_both_ways() {
        // One column, four rows.
        let column = |rows: [u8; 4]| rows.iter().flat_map(|r| [*r; 4]).collect::<Vec<_>>();
        let mut image = Image::new((1, 4));
        image.draw(at(0, 0, 0, 3), &column([1, 2, 3, 4]));
        image.copy(at(0, 1, 0, 3), 0, 0);
        assert_eq!(image.data, column([1, 1, 2, 3]));
        image.copy(at(0, 0, 0, 2), 0, 1);
        assert_eq!(image.data, column([1, 2, 3, 3]));
    }

    #[test]
    fn small_turns_of_the_wheel_add_up() {
        let mut input = Input::default();
        let turn = |units| DesktopInput::Wheel {
            vertical: true,
            units,
        };
        assert!(input.apply(turn(50)).is_empty());
        assert_eq!(input.apply(turn(80)), [5, 8, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0]);
        assert_eq!(input.apply(turn(-255)).len(), 24);
    }

    #[test]
    fn lets_go_of_everything_when_the_focus_leaves() {
        let mut input = Input::default();
        for keysym in [0xffe9, 0x61] {
            input.apply(DesktopInput::Symbol { keysym, down: true });
        }
        input.apply(DesktopInput::Symbol {
            keysym: 0x61,
            down: false,
        });
        input.apply(DesktopInput::MouseButton {
            button: 2,
            down: true,
            x: 1,
            y: 258,
        });
        assert_eq!(
            input.apply(DesktopInput::ReleaseAll),
            [4, 0, 0, 0, 0, 0, 0xff, 0xe9, 5, 0, 0, 1, 1, 2]
        );
        assert!(input.apply(DesktopInput::ReleaseAll).is_empty());
    }

    #[test]
    fn text_goes_out_as_latin_1() {
        assert_eq!(
            encode_text("é\r\n✓"),
            [6, 0, 0, 0, 0, 0, 0, 3, 0xe9, b'\n', b'?']
        );
    }
}
