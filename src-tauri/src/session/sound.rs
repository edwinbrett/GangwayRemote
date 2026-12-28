//! What an RDP server plays, on its way to the UI.

use std::{borrow::Cow, time::Duration};

use ironrdp_rdpsnd::{
    client::RdpsndClientHandler,
    pdu::{AudioFormat, PitchPdu, VolumePdu, WaveFormat},
};

use super::{picture, SessionIo};

/// How far behind the UI plays, which it needs for sound without gaps.
const DELAY: Duration = Duration::from_millis(100);

pub struct Speaker(pub SessionIo);

impl std::fmt::Debug for Speaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Speaker")
    }
}

/// Every server has uncompressed sound, which needs no decoder here.
fn playable(format: &AudioFormat) -> bool {
    format.format == WaveFormat::PCM
        && matches!(format.n_channels, 1 | 2)
        && matches!(format.bits_per_sample, 8 | 16)
        && (8000..=96000).contains(&format.n_samples_per_sec)
}

fn best_first(offered: &[AudioFormat]) -> Vec<AudioFormat> {
    let mut formats: Vec<_> = offered.iter().filter(|f| playable(f)).cloned().collect();
    formats.sort_by_key(|f| {
        // More than 48 kHz can't be heard, and only takes longer to arrive.
        let rate = f.n_samples_per_sec;
        std::cmp::Reverse((rate <= 48000, f.bits_per_sample, rate, f.n_channels))
    });
    formats
}

impl RdpsndClientHandler for Speaker {
    fn get_formats(&self) -> &[AudioFormat] {
        &[]
    }

    fn choose_formats(&self, offered: &[AudioFormat]) -> Vec<AudioFormat> {
        best_first(offered)
    }

    fn wave(&mut self, format: &AudioFormat, _time: u32, data: Cow<'_, [u8]>) {
        if playable(format) {
            let eight = format.bits_per_sample == 8;
            let channels = format.n_channels;
            let sound = picture::encode_sound(format.n_samples_per_sec, channels, eight, &data);
            self.0.sound(sound);
        }
    }

    fn playback_latency(&self) -> Duration {
        DELAY
    }

    // Not asked for, so the server mixes the volume in itself.
    fn set_volume(&mut self, _: VolumePdu) {}

    fn set_pitch(&mut self, _: PitchPdu) {}

    fn close(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(format: WaveFormat, rate: u32, channels: u16, bits: u16) -> AudioFormat {
        AudioFormat {
            format,
            n_channels: channels,
            n_samples_per_sec: rate,
            n_avg_bytes_per_sec: rate * u32::from(channels * bits / 8),
            n_block_align: channels * bits / 8,
            bits_per_sample: bits,
            data: None,
        }
    }

    #[test]
    fn asks_for_the_best_sound_it_can_play() {
        let offered = [
            format(WaveFormat::ALAW, 44100, 2, 8),
            format(WaveFormat::PCM, 22050, 2, 8),
            format(WaveFormat::PCM, 44100, 1, 16),
            format(WaveFormat::PCM, 44100, 2, 16),
            format(WaveFormat::PCM, 96000, 2, 16),
            format(WaveFormat::PCM, 44100, 6, 16),
        ];
        let rates: Vec<_> = best_first(&offered)
            .iter()
            .map(|f| (f.n_samples_per_sec, f.n_channels))
            .collect();
        assert_eq!(rates, [(44100, 2), (44100, 1), (22050, 2), (96000, 2)]);
    }
}
