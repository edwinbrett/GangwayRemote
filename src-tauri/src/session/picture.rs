//! Remote desktops on their way to the UI: changed rectangles, the pointer and sound. Shared by RDP
//! and VNC.

/// Frames sent to the UI and not yet drawn. The second is on its way while the first is drawn.
pub const MAX_IN_FLIGHT: usize = 2;

/// Both ends included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

impl Rect {
    pub fn whole((width, height): (u16, u16)) -> Self {
        Rect {
            left: 0,
            top: 0,
            right: width - 1,
            bottom: height - 1,
        }
    }

    fn area(self) -> u32 {
        u32::from(self.right - self.left + 1) * u32::from(self.bottom - self.top + 1)
    }

    fn union(self, other: Rect) -> Rect {
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// Adds a changed area. Close ones are joined. Distant ones stay apart, so that a blinking
/// cursor and a clock in the opposite corner don't resend everything in between.
pub fn add_dirty(dirty: &mut Vec<Rect>, mut rect: Rect) {
    while let Some(near) = dirty
        .iter()
        .position(|d| d.union(rect).area() <= (d.area() + rect.area()) / 4 * 5)
    {
        rect = rect.union(dirty.swap_remove(near));
    }
    dirty.push(rect);
    if dirty.len() > 32 {
        let all = dirty.drain(..).reduce(Rect::union);
        dirty.extend(all);
    }
}

/// Messages to the UI start with a little-endian u32 kind. The rest is little-endian u16 and RGBA.
const FRAME: u32 = 0;
const POINTER_IMAGE: u32 = 1;
const POINTER_HIDDEN: u32 = 2;
const POINTER_DEFAULT: u32 = 3;
const SOUND: u32 = 4;

/// Desktop `width, height`, then for each rectangle `x, y, width, height` and its rows.
pub fn encode_frame(data: &[u8], desktop: (u16, u16), stride: usize, rects: &[Rect]) -> Vec<u8> {
    let pixels: usize = rects.iter().map(|r| r.area() as usize).sum();
    let mut out = Vec::with_capacity(8 + rects.len() * 8 + pixels * 4);
    out.extend(FRAME.to_le_bytes());
    out.extend(desktop.0.to_le_bytes());
    out.extend(desktop.1.to_le_bytes());
    for rect in rects {
        let (width, height) = (rect.right - rect.left + 1, rect.bottom - rect.top + 1);
        for value in [rect.left, rect.top, width, height] {
            out.extend(value.to_le_bytes());
        }
        let first = out.len();
        for y in rect.top..=rect.bottom {
            let start = usize::from(y) * stride + usize::from(rect.left) * 4;
            out.extend_from_slice(&data[start..start + usize::from(width) * 4]);
        }
        // The desktop is opaque, but some codecs leave this byte unset.
        for pixel in out[first..].chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    out
}

/// `width, height, hotspot x, hotspot y`, then the rows.
pub fn encode_pointer(size: (u16, u16), hotspot: (u16, u16), pixels: &[u8]) -> Vec<u8> {
    let mut out = POINTER_IMAGE.to_le_bytes().to_vec();
    for value in [size.0, size.1, hotspot.0, hotspot.1] {
        out.extend(value.to_le_bytes());
    }
    out.extend_from_slice(pixels);
    out
}

/// The rate as u32 and `channels, 0`, then 16-bit samples.
pub fn encode_sound(rate: u32, channels: u16, eight_bits: bool, samples: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + samples.len() * 2);
    out.extend(SOUND.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    if eight_bits {
        // Unsigned, with silence in the middle.
        for sample in samples {
            out.extend([0, sample.wrapping_sub(128)]);
        }
    } else {
        out.extend_from_slice(&samples[..samples.len() / 2 * 2]);
    }
    out
}

pub fn hidden_pointer() -> Vec<u8> {
    POINTER_HIDDEN.to_le_bytes().into()
}

pub fn default_pointer() -> Vec<u8> {
    POINTER_DEFAULT.to_le_bytes().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: u16, top: u16, right: u16, bottom: u16) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn frame_holds_only_the_changed_rectangles() {
        // 3x2 image where each pixel's bytes equal its index.
        let data: Vec<u8> = (0..6u8).flat_map(|p| [p; 4]).collect();
        let frame = encode_frame(&data, (3, 2), 12, &[rect(1, 0, 2, 0), rect(0, 1, 0, 1)]);
        assert_eq!(&frame[..8], [0, 0, 0, 0, 3, 0, 2, 0]);
        assert_eq!(&frame[8..16], [1, 0, 0, 0, 2, 0, 1, 0]);
        assert_eq!(&frame[16..24], [1, 1, 1, 255, 2, 2, 2, 255]);
        assert_eq!(&frame[24..], [0, 0, 1, 0, 1, 0, 1, 0, 3, 3, 3, 255]);
    }

    #[test]
    fn sound_is_always_16_bits() {
        let sound = encode_sound(8000, 1, true, &[128, 255, 0]);
        assert_eq!(&sound[..12], [4, 0, 0, 0, 64, 31, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&sound[12..], [0, 0, 0, 127, 0, 128]);
        assert_eq!(&encode_sound(8000, 1, false, &[1, 2, 3])[12..], [1, 2]);
    }

    #[test]
    fn joins_close_changes_and_keeps_distant_ones_apart() {
        let mut dirty = Vec::new();
        add_dirty(&mut dirty, rect(0, 0, 63, 63));
        add_dirty(&mut dirty, rect(64, 0, 127, 63));
        assert_eq!(dirty, [rect(0, 0, 127, 63)]);
        add_dirty(&mut dirty, rect(1800, 1000, 1810, 1010));
        assert_eq!(dirty.len(), 2);
    }
}
