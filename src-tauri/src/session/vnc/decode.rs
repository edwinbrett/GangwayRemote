//! What the server sends once signed in. Sizes and positions come from the server, so each is
//! checked before it is used.

use std::io::{self, ErrorKind};

use flate2::{Decompress, FlushDecompress, Status};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::mpsc::Sender,
};

use crate::session::picture::{self, Rect};

const RAW: i32 = 0;
const COPY: i32 = 1;
const ZRLE: i32 = 16;
const LAST_RECT: i32 = -224;
const POINTER: i32 = -239;
const DESKTOP_SIZE: i32 = -223;

/// The best first.
pub const ENCODINGS: [i32; 6] = [COPY, ZRLE, RAW, POINTER, DESKTOP_SIZE, LAST_RECT];

/// Room for several large displays side by side.
const MAX_PIXELS: usize = 64 * 1024 * 1024;
/// Longer text from the server's clipboard is ignored.
const MAX_TEXT: u32 = 16 * 1024 * 1024;
/// Browsers don't show larger pointers.
const MAX_POINTER: u16 = 128;

#[derive(Debug, PartialEq)]
pub enum Message {
    Size(u16, u16),
    /// Rows of RGBA.
    Pixels(Rect, Vec<u8>),
    /// Fills the area with what is at `x, y`.
    Copy(Rect, u16, u16),
    /// Ready for the UI.
    Pointer(Vec<u8>),
    /// The end of what one request asked for.
    Done,
    Text(String),
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("the server sent {what}"))
}

pub fn check_size((width, height): (u16, u16)) -> io::Result<()> {
    match usize::from(width) * usize::from(height) {
        1..=MAX_PIXELS => Ok(()),
        _ => Err(invalid("an impossible desktop size")),
    }
}

/// Reads until the connection ends or the session goes away.
pub async fn read(
    mut stream: impl AsyncRead + Unpin,
    mut size: (u16, u16),
    messages: &Sender<io::Result<Message>>,
) -> io::Result<()> {
    let mut zlib = Decompress::new(true);
    let gone = |_| io::Error::from(ErrorKind::BrokenPipe);
    loop {
        match stream.read_u8().await? {
            0 => {
                stream.read_u8().await?;
                let count = stream.read_u16().await?;
                for _ in 0..count {
                    match rectangle(&mut stream, &mut size, &mut zlib).await? {
                        Some(message) => messages.send(Ok(message)).await.map_err(gone)?,
                        None => break,
                    }
                }
                messages.send(Ok(Message::Done)).await.map_err(gone)?;
            }
            // A colour map, which true colour has no use for.
            1 => {
                stream.read_u8().await?;
                stream.read_u16().await?;
                let count = stream.read_u16().await?;
                skip(&mut stream, u64::from(count) * 6).await?;
            }
            // The bell.
            2 => {}
            3 => {
                stream.read_exact(&mut [0; 3]).await?;
                let length = stream.read_u32().await?;
                if length > MAX_TEXT {
                    // Negative for an extension that wasn't asked for.
                    let length = u64::from((length as i32).unsigned_abs());
                    skip(&mut stream, length).await?;
                } else {
                    let mut text = vec![0; length as usize];
                    stream.read_exact(&mut text).await?;
                    // Latin-1, by the standard.
                    let text = text.into_iter().map(char::from).collect();
                    messages.send(Ok(Message::Text(text))).await.map_err(gone)?;
                }
            }
            _ => return Err(invalid("something unexpected")),
        }
    }
}

async fn skip(stream: &mut (impl AsyncRead + Unpin), length: u64) -> io::Result<()> {
    let skipped = tokio::io::copy(&mut stream.take(length), &mut tokio::io::sink()).await?;
    match skipped == length {
        true => Ok(()),
        false => Err(ErrorKind::UnexpectedEof.into()),
    }
}

/// `None` after the last one, for servers that don't count them first.
async fn rectangle(
    stream: &mut (impl AsyncRead + Unpin),
    size: &mut (u16, u16),
    zlib: &mut Decompress,
) -> io::Result<Option<Message>> {
    let (x, y) = (stream.read_u16().await?, stream.read_u16().await?);
    let (width, height) = (stream.read_u16().await?, stream.read_u16().await?);
    let encoding = stream.read_i32().await?;
    let pixels = usize::from(width) * usize::from(height);
    match encoding {
        LAST_RECT => return Ok(None),
        DESKTOP_SIZE => {
            check_size((width, height))?;
            *size = (width, height);
            return Ok(Some(Message::Size(width, height)));
        }
        POINTER => return pointer(stream, (x, y), (width, height)).await.map(Some),
        _ => {}
    }
    let fits = |x: u16, y: u16| {
        u32::from(x) + u32::from(width) <= size.0.into()
            && u32::from(y) + u32::from(height) <= size.1.into()
    };
    if !fits(x, y) {
        return Err(invalid("a picture outside the desktop"));
    }
    if pixels == 0 {
        // Nothing to draw, but its data still has to be read.
        match encoding {
            COPY => drop(stream.read_u32().await?),
            ZRLE => {
                let length = stream.read_u32().await?;
                skip(stream, length.into()).await?;
            }
            _ => {}
        }
        return Ok(Some(Message::Pixels(Rect::whole((1, 1)), Vec::new())));
    }
    let rect = Rect {
        left: x,
        top: y,
        right: x + (width - 1),
        bottom: y + (height - 1),
    };
    Ok(Some(match encoding {
        RAW => {
            let mut data = vec![0; pixels * 4];
            stream.read_exact(&mut data).await?;
            Message::Pixels(rect, data)
        }
        COPY => {
            let (from_x, from_y) = (stream.read_u16().await?, stream.read_u16().await?);
            if !fits(from_x, from_y) {
                return Err(invalid("a copy from outside the desktop"));
            }
            Message::Copy(rect, from_x, from_y)
        }
        ZRLE => {
            let length = stream.read_u32().await? as usize;
            if length > pixels * 8 + 65536 {
                return Err(invalid("too much for one picture"));
            }
            let mut compressed = vec![0; length];
            stream.read_exact(&mut compressed).await?;
            // The most that tiles can need: a palette each, and a colour and length per pixel.
            let tiles = usize::from(width).div_ceil(64) * usize::from(height).div_ceil(64);
            let plain = inflate(zlib, &compressed, pixels * 4 + tiles * 400)?;
            Message::Pixels(rect, zrle(&plain, width.into(), height.into())?)
        }
        _ => return Err(invalid("a picture in a format that wasn't asked for")),
    }))
}

/// Colours, then a mask with a bit for each pixel that shows.
async fn pointer(
    stream: &mut (impl AsyncRead + Unpin),
    hotspot: (u16, u16),
    (width, height): (u16, u16),
) -> io::Result<Message> {
    if width == 0 || height == 0 {
        return Ok(Message::Pointer(picture::hidden_pointer()));
    }
    let row = usize::from(width).div_ceil(8);
    let pixels = usize::from(width) * usize::from(height);
    if width > MAX_POINTER || height > MAX_POINTER {
        let length = pixels * 4 + row * usize::from(height);
        skip(stream, length as u64).await?;
        return Ok(Message::Pointer(picture::default_pointer()));
    }
    let mut data = vec![0; pixels * 4];
    stream.read_exact(&mut data).await?;
    let mut mask = vec![0; row * usize::from(height)];
    stream.read_exact(&mut mask).await?;
    for (i, pixel) in data.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % usize::from(width), i / usize::from(width));
        let shows = mask[y * row + x / 8] & (0x80 >> (x % 8)) != 0;
        pixel[3] = if shows { 255 } else { 0 };
    }
    let size = (width, height);
    Ok(Message::Pointer(picture::encode_pointer(
        size, hotspot, &data,
    )))
}

/// The compressed stream goes on from one picture to the next.
fn inflate(zlib: &mut Decompress, mut input: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        out.reserve(64 * 1024);
        let (before_in, before_out) = (zlib.total_in(), out.len());
        let status = zlib
            .decompress_vec(input, &mut out, FlushDecompress::Sync)
            .map_err(|_| invalid("a damaged picture"))?;
        input = &input[(zlib.total_in() - before_in) as usize..];
        if out.len() > limit {
            return Err(invalid("too much for one picture"));
        }
        // Full means that there may be more to come.
        let full = out.len() == out.capacity();
        let stuck = zlib.total_in() == before_in && out.len() == before_out;
        if status == Status::StreamEnd || stuck || (input.is_empty() && !full) {
            return match input.is_empty() {
                true => Ok(out),
                false => Err(invalid("a damaged picture")),
            };
        }
    }
}

/// Bytes of a decompressed picture.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| invalid("a damaged picture"))?;
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// Three bytes: the fourth is always unused in the format that was asked for.
    fn colour(&mut self) -> io::Result<[u8; 4]> {
        let c = self.take(3)?;
        Ok([c[0], c[1], c[2], 255])
    }

    fn run(&mut self) -> io::Result<usize> {
        let mut length = 1;
        loop {
            let byte = self.byte()?;
            length += usize::from(byte);
            if byte != 255 {
                return Ok(length);
            }
        }
    }
}

/// Tiles of up to 64 by 64, each packed in the way that suits it.
fn zrle(data: &[u8], width: usize, height: usize) -> io::Result<Vec<u8>> {
    let mut data = Bytes(data);
    let mut out = vec![0; width * height * 4];
    let mut tile: Vec<[u8; 4]> = Vec::with_capacity(64 * 64);
    for top in (0..height).step_by(64) {
        for left in (0..width).step_by(64) {
            let (w, h) = ((width - left).min(64), (height - top).min(64));
            tile.clear();
            unpack(&mut data, &mut tile, w, h)?;
            for (y, row) in tile.chunks_exact(w).enumerate() {
                let start = ((top + y) * width + left) * 4;
                out[start..start + w * 4].copy_from_slice(row.as_flattened());
            }
        }
    }
    Ok(out)
}

fn unpack(data: &mut Bytes, tile: &mut Vec<[u8; 4]>, w: usize, h: usize) -> io::Result<()> {
    let damaged = || invalid("a damaged picture");
    let count = w * h;
    let kind = data.byte()?;
    let mut palette = Vec::new();
    let colours = match kind {
        2..=16 => kind,
        130..=255 => kind - 128,
        _ => 0,
    };
    for _ in 0..colours {
        palette.push(data.colour()?);
    }
    match kind {
        0 => {
            for _ in 0..count {
                tile.push(data.colour()?);
            }
        }
        1 => tile.resize(count, data.colour()?),
        2..=16 => {
            let bits = match kind {
                2 => 1,
                3..=4 => 2,
                _ => 4,
            };
            for _ in 0..h {
                let row = data.take((w * bits).div_ceil(8))?;
                for x in 0..w {
                    let shift = 8 - bits - (x * bits) % 8;
                    let index = usize::from(row[x * bits / 8] >> shift) & ((1 << bits) - 1);
                    tile.push(*palette.get(index).ok_or_else(damaged)?);
                }
            }
        }
        128 | 130..=255 => {
            while tile.len() < count {
                let (colour, run) = if kind == 128 {
                    (data.colour()?, data.run()?)
                } else {
                    let index = data.byte()?;
                    let colour = palette.get(usize::from(index & 127));
                    let run = if index & 128 != 0 { data.run()? } else { 1 };
                    (*colour.ok_or_else(damaged)?, run)
                };
                if run > count - tile.len() {
                    return Err(damaged());
                }
                tile.resize(tile.len() + run, colour);
            }
        }
        _ => return Err(damaged()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    const A: [u8; 4] = [1, 2, 3, 255];
    const B: [u8; 4] = [9, 8, 7, 255];

    fn picture(pixels: &[[u8; 4]]) -> Vec<u8> {
        pixels.as_flattened().to_vec()
    }

    #[test]
    fn unpacks_every_kind_of_tile() {
        let ab = picture(&[A, A, B, B]);
        for data in [
            &[0, 1, 2, 3, 1, 2, 3, 9, 8, 7, 9, 8, 7][..],
            // Rows of a packed palette start on a new byte.
            &[2, 1, 2, 3, 9, 8, 7, 0b0000_0000, 0b1100_0000],
            &[3, 1, 2, 3, 9, 8, 7, 0, 0, 0, 0b0000_0000, 0b0101_0000],
            &[128, 1, 2, 3, 1, 9, 8, 7, 1],
            &[130, 1, 2, 3, 9, 8, 7, 0, 0, 129, 1],
        ] {
            assert_eq!(zrle(data, 2, 2).unwrap(), ab, "{data:?}");
        }
        assert_eq!(zrle(&[1, 1, 2, 3], 2, 1).unwrap(), picture(&[A, A]));
        // Two tiles side by side, with a run longer than a byte can say.
        let wide = zrle(&[128, 1, 2, 3, 255, 0, 128, 9, 8, 7, 3], 65, 4).unwrap();
        assert_eq!(
            (&wide[63 * 4..64 * 4], &wide[64 * 4..65 * 4]),
            (&A[..], &B[..])
        );
    }

    #[test]
    fn refuses_tiles_that_lie() {
        for data in [
            &[][..],
            &[0, 1, 2],
            &[17],
            &[129],
            // A run past the end of the tile, and a colour that isn't in the palette.
            &[128, 1, 2, 3, 200],
            &[130, 1, 2, 3, 9, 8, 7, 5, 0, 0, 0],
            &[3, 1, 2, 3, 9, 8, 7, 0, 0, 0, 0b1100_0000, 0],
        ] {
            assert!(zrle(data, 2, 2).is_err(), "{data:?}");
        }
    }

    fn deflate(zlib: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 1024);
        zlib.compress_vec(data, &mut out, FlushCompress::Sync)
            .unwrap();
        out
    }

    #[test]
    fn compression_carries_on_between_pictures_and_has_a_limit() {
        let mut compress = Compress::new(Compression::default(), true);
        let mut zlib = Decompress::new(true);
        // The second is exactly as long as the space made for it.
        for length in [100, 64 * 1024, 300_000] {
            let data: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
            let packed = deflate(&mut compress, &data);
            assert_eq!(inflate(&mut zlib, &packed, length).unwrap(), data);
        }
        let bomb = deflate(&mut compress, &vec![0; 10_000_000]);
        assert!(bomb.len() < 100_000 && inflate(&mut zlib, &bomb, 1000).is_err());
    }

    async fn messages(bytes: &[u8]) -> (Vec<Message>, io::Error) {
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        let end = read(bytes, (4, 2), &tx).await.unwrap_err();
        drop(tx);
        let mut all = Vec::new();
        while let Some(message) = rx.recv().await {
            all.push(message.unwrap());
        }
        (all, end)
    }

    #[tokio::test]
    async fn reads_updates_and_text_and_skips_the_rest() {
        let mut bytes = vec![2, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        bytes.extend([3, 0, 0, 0, 0, 0, 0, 2, b'h', 0xe9]);
        bytes.extend([0, 0, 0, 3]);
        bytes.extend([0, 3, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 5, 6, 7, 0]);
        bytes.extend([0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 1, 0, 2, 0, 1]);
        bytes.extend([0, 0, 0, 0, 0, 8, 0, 6, 0xff, 0xff, 0xff, 0x21]);
        let (all, end) = messages(&bytes).await;
        let at = |left, top, right, bottom| Rect {
            left,
            top,
            right,
            bottom,
        };
        assert_eq!(
            all,
            [
                Message::Text("hé".into()),
                Message::Pixels(at(3, 1, 3, 1), vec![5, 6, 7, 0]),
                Message::Copy(at(0, 0, 1, 0), 2, 1),
                Message::Size(8, 6),
                Message::Done,
            ]
        );
        assert_eq!(end.kind(), ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn refuses_pictures_outside_the_desktop() {
        for rect in [
            [0, 4, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0],
            [0xff, 0xff, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0],
            [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x21],
        ] {
            let bytes = [&[0, 0, 0, 1][..], &rect, &[0; 64]].concat();
            let (_, end) = messages(&bytes).await;
            assert_eq!(end.kind(), ErrorKind::InvalidData, "{rect:?}");
        }
    }
}
