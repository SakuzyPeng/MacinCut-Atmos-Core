//! Visual analysis only. No decoded samples ever reach the output muxer.
use macincut_core::{Codec, Error, IndexedTrack, Result};
use macincut_files::Source;
use std::sync::{
    LazyLock,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

pub struct Peaks {
    bins: Vec<f32>,
    step: u64,
    length: u64,
}

impl Peaks {
    fn new(length: u64) -> Self {
        let step = length.div_ceil(32768).max(1);
        Self {
            bins: vec![0.; length.div_ceil(step) as usize],
            step,
            length,
        }
    }

    fn plane<T: Copy + Into<f64>>(&mut self, start: i64, pcm: &[T]) {
        // Decode the entire history, but drop samples hidden by the MP4 edit.
        let mut offset = start.min(0).unsigned_abs() as usize;
        let mut pos = start.max(0) as u64;
        while offset < pcm.len() && pos < self.length {
            let len = (self.step - pos % self.step).min(self.length - pos) as usize;
            let end = (offset + len).min(pcm.len());
            let peak = &mut self.bins[(pos / self.step) as usize];
            for &s in &pcm[offset..end] {
                *peak = peak.max(s.into().abs() as f32);
            }
            pos += (end - offset) as u64;
            offset = end;
        }
    }

    pub fn peak(&self, start: u64, end: u64) -> f32 {
        let first = (start / self.step) as usize;
        let after = end.div_ceil(self.step) as usize;
        self.bins
            .get(first..after)
            .unwrap_or_default()
            .iter()
            .copied()
            .fold(0., f32::max)
    }
}

// Repeatable dither as used in MacinDecode Spatial Player's OpenJOC adapter.
static DITHER: LazyLock<Vec<f64>> = LazyLock::new(|| {
    let mut x = 0x6d2b_79f5_u32;
    (0..32_768)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (f64::from(x) / f64::from(u32::MAX) - 0.5) * 0.5
        })
        .collect()
});

fn decode_error(e: impl std::fmt::Display) -> Error {
    Error::Unsupported(e.to_string())
}

pub fn build(
    source: &Source,
    track: &IndexedTrack,
    stop: &AtomicBool,
    percent: &AtomicUsize,
) -> Result<Peaks> {
    let mut reader = source.reader()?;
    let mut peaks = Peaks::new(track.info().duration_samples);
    let mut number = 0;
    let mut advance = || {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        percent.store(number * 100 / track.info().access_units, Ordering::Relaxed);
        number += 1;
        Ok(number - 1)
    };
    match track.info().codec {
        Codec::Eac3 => {
            use openjoc_eac3 as ec;
            let mut decoder = ec::JocAccessUnitPcmDecoder::new();
            track.visit_packets(&mut reader, |_, pts, bytes| {
                advance()?;
                let frames = ec::index_syncframes(bytes).map_err(decode_error)?;
                let units = ec::group_access_units(&frames).map_err(decode_error)?;
                let [unit] = units.as_slice() else {
                    return Err(decode_error("invalid EC-3 unit"));
                };
                let pcm = decoder
                    .decode_with_policy(
                        bytes,
                        &frames,
                        *unit,
                        &DITHER,
                        ec::InternalBasePolicy::CodecCore,
                    )
                    .map_err(decode_error)?;
                for channel in pcm.channels.iter().chain(&pcm.lfe) {
                    peaks.plane(pts, channel);
                }
                Ok(())
            })?;
        }
        #[cfg(feature = "ac4-waveform")]
        Codec::Ac4 => {
            use macindecode_ac4_scene::{
                Ac4DecoderConfig, Ac4DecoderSession, AccessUnit, AccessUnitContext, DecodeMode,
                PresentationSelection,
            };
            let mut decoder = Ac4DecoderSession::new(
                Ac4DecoderConfig::new(PresentationSelection::AutoUnique)
                    .with_decode_mode(DecodeMode::Full),
            );
            let mut decoded = false;
            track.visit_packets(&mut reader, |packet, pts, bytes| {
                let index = advance()?;
                let context = AccessUnitContext::new(index as u64)
                    .with_presentation_sample_start(pts)
                    .with_random_access_hint(packet.independent);
                let output = decoder
                    .decode_access_unit(AccessUnit::new(bytes, context))
                    .map_err(decode_error)?;
                for frame in output.frames() {
                    let time = frame.timeline().presentation_sample_start().unwrap_or(pts);
                    for object in frame.objects() {
                        for plane in object.pcm().planes() {
                            peaks.plane(time, plane.samples());
                            decoded = true;
                        }
                    }
                    for bed in frame.beds() {
                        for component in bed.components() {
                            peaks.plane(time, component.plane().samples());
                            decoded = true;
                        }
                    }
                }
                Ok(())
            })?;
            if !decoded {
                return Err(decode_error("No decoded AC-4 planes"));
            }
        }
        #[cfg(not(feature = "ac4-waveform"))]
        Codec::Ac4 => {
            return Err(decode_error(
                "Build with the ac4-waveform feature for AC-4 PCM",
            ));
        }
    }
    source.validate(reader.get_ref())?;
    Ok(peaks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Media;
    use std::path::Path;

    #[test]
    fn envelope_drops_hidden_audio_on_both_sides() {
        let mut peaks = Peaks::new(3);
        peaks.plane(-2, &[1.0, 1.0, 0.1, -0.2, 0.3, 1.0]);
        assert_eq!(peaks.peak(0, 3), 0.3);
        assert_eq!(peaks.peak(0, 1), 0.1);
    }

    #[test]
    fn actual_pcm() {
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(|| {
                for name in [
                    "48000-2ch.ec3",
                    "44100-2ch.ec3",
                    "seek-history.ec3",
                    #[cfg(feature = "ac4-waveform")]
                    "moving.mp4",
                    #[cfg(feature = "ac4-waveform")]
                    "moving.ac4",
                ] {
                    let stop = AtomicBool::new(false);
                    let path = Path::new("../macincut-core/tests/fixtures").join(name);
                    let media = Media::load(&path, &stop).unwrap();
                    let peaks = build(&media.source, &media.tracks[0], &stop, &AtomicUsize::new(0))
                        .unwrap();
                    let peak = peaks.peak(0, peaks.length);
                    assert!(peak.is_finite() && peak > 0., "{name} peak {peak}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
