use crate::{
    syntax::{self, Evidence, Syntax},
    *,
};
use macindecode_ac4_bitstream::SyncFrameIter;
use macindecode_ac4_mp4::reader::read_sync_frame;
use openjoc_container::RawEac3AccessUnitReader;
use openjoc_eac3::MAX_SYNCFRAME_BYTES;
use std::io::{BufReader, Read, Seek, SeekFrom};

pub(crate) const MAX_UNITS: usize = 4_000_000;

/// A complete access unit. Offset/length exclude Annex G framing. Decode time
/// and duration use MediaInfo::timescale, before edits and before rebasing.
/// A shortened final E-AC-3 sample is restored to its full coded duration.
#[derive(Clone, Copy, Debug)]
pub struct Packet {
    pub offset: u64,
    pub size: u32,
    pub decode_time: u64,
    pub duration: u32,
    pub independent: bool,
    pub(crate) peak_kbps: u16,
    pub(crate) head: u8,
    pub(crate) tail: u8,
    pub(crate) warm: bool,
    pub(crate) latency: u16,
}
impl Packet {
    pub(crate) fn read<R: Read + Seek>(
        &self,
        r: &mut R,
        full: bool,
        buf: &mut Vec<u8>,
    ) -> Result<()> {
        let (pre, post) = if full { (self.head, self.tail) } else { (0, 0) };
        let pos = self.offset - u64::from(pre);
        if r.stream_position()? != pos {
            r.seek(SeekFrom::Start(pos))?;
        }
        buf.resize(self.size as usize + usize::from(pre + post), 0);
        r.read_exact(buf)?;
        Ok(())
    }
}

#[derive(Default, Debug)]
pub(crate) struct Metadata {
    pub entry: Vec<u8>,
    pub dsi: Vec<u8>,
    pub language: u16,
    pub handler: Vec<u8>,
    pub elng: Vec<u8>,
    pub track_names: Vec<u8>,
    pub tags: Vec<u8>,
    pub names: Vec<String>,
    pub dropped: Vec<String>,
    pub clock: u32,
    pub leading: u64,
    pub trim: u64,
    pub visible: Option<u64>,
    pub rounded_end: bool,
}
#[derive(Debug)]
pub(crate) struct Index {
    pub info: MediaInfo,
    pub meta: Metadata,
    pub syntax: Syntax,
    pub units: Vec<Packet>,
}
impl Index {
    pub fn ticks(&self, i: usize) -> u64 {
        self.units.get(i).map_or_else(
            || {
                let p = self.units.last().unwrap();
                p.decode_time + u64::from(p.duration)
            },
            |p| p.decode_time,
        )
    }
    pub fn factor(&self) -> u64 {
        u64::from(self.info.timescale / self.info.sample_rate)
    }
    pub fn pts(&self, i: usize) -> i64 {
        pts(&self.meta, self.factor(), self.ticks(i))
    }
}

fn pts(meta: &Metadata, k: u64, ts: u64) -> i64 {
    let dt = i128::from(ts) - i128::from(meta.trim);
    (i128::from(meta.leading) + (dt + dt.signum() * i128::from(k / 2)) / i128::from(k)) as i64
}

pub(crate) struct SampleTiming {
    pub delta: u32,
    pub sync: bool,
    pub final_input: bool,
}

#[derive(Default)]
pub(crate) struct Builder {
    pub meta: Metadata,
    syntax: Option<Syntax>,
    units: Vec<Packet>,
    ticks: u64,
    profile: Option<syntax::Binding>,
    seq: Option<u16>,
    streak: u8,
    jitter: bool,
    missing_joc: bool,
    opaque: usize,
    resets: usize,
}
impl Builder {
    pub fn count(&self) -> usize {
        self.units.len()
    }
    pub fn time(&self) -> u64 {
        self.ticks
    }
    pub fn new(meta: Metadata) -> Self {
        Self {
            meta,
            ..Self::default()
        }
    }
    pub fn push(
        &mut self,
        evidence: Evidence,
        offset: u64,
        size: usize,
        framing: (u8, u8),
        timing: Option<SampleTiming>,
    ) -> Result<()> {
        let mut independent = evidence.independent;
        let s = evidence.syntax;
        if self.units.len() >= MAX_UNITS {
            return Err(Error::Unsupported(
                "more than four million access units".into(),
            ));
        }
        if self.syntax.as_ref().is_some_and(|prev| *prev != s) {
            return Err(Error::Unsupported(format!(
                "codec configuration changed at AU {}",
                self.units.len()
            )));
        }
        let (scale, period) = s.period()?;
        if self.syntax.is_none() {
            if timing.is_none() {
                self.meta.clock = scale
            }
            if self.meta.clock == 0 || !self.meta.clock.is_multiple_of(s.rate()) {
                return Err(invalid("media timescale is not a multiple of sample rate"));
            }
            if timing.is_some() {
                self.missing_joc = s.check_dsi(&self.meta.dsi, None)?;
            }
            self.profile = evidence.joc.as_ref().map(|j| j.binding);
        }
        let duration = if let Some(t) = &timing {
            let delta = t.delta;
            independent &= t.sync;
            // Allow exactly the floor or ceiling of a fractional AC-4 period.
            let numerator = u64::from(period) * u64::from(self.meta.clock);
            let difference = (u64::from(delta) * u64::from(scale)).abs_diff(numerator);
            // A 44.1 kHz E-AC-3 track imported on a coarse stream clock
            // can carry one-sample timestamp jitter. Preserve original stts.
            if s.codec() == Codec::Eac3 && difference == u64::from(self.meta.clock) {
                self.jitter = true;
                delta
            } else if t.final_input
                && s.codec() == Codec::Eac3
                && delta > 0
                && delta.is_multiple_of(self.meta.clock / scale)
                && u64::from(delta) * u64::from(scale) < numerator
            {
                // FFmpeg may trim padding via the final stts delta. The
                // six-block AU is intact. Expose all its samples to muxers.
                period * (self.meta.clock / scale)
            } else if difference >= u64::from(scale) || delta == 0 {
                return Err(invalid(format!(
                    "sample duration {delta} disagrees with codec clock"
                )));
            } else {
                delta
            }
        } else {
            period
        };
        let mut latency = 0;
        let mut warm = false;
        if s.joc() {
            if let Some(j) = evidence.joc.filter(|j| Some(j.binding) == self.profile) {
                if self
                    .seq
                    .is_some_and(|last| j.seq != if last == 1023 { 1 } else { last + 1 })
                {
                    self.streak = 0;
                    self.resets += 1;
                }
                self.seq = Some(j.seq);
                self.streak = if j.refresh {
                    self.streak.saturating_add(1)
                } else {
                    0
                };
                warm = self.streak >= 3;
                latency = j.latency;
            } else {
                self.streak = 0;
                self.seq = None;
                self.opaque += 1;
                latency = openjoc_joc::FLAT7_QMF_LATENCY_SAMPLES as u16;
                independent = false;
            }
            // A complete source still retains its original decoder entry, even
            // for an unfamiliar object layout or non-zero EMDF time origin.
            if self.units.is_empty() && timing.as_ref().is_none_or(|t| t.sync) {
                independent = true
            }
        }
        self.units.push(Packet {
            offset,
            size: u32::try_from(size).map_err(invalid)?,
            head: framing.0,
            tail: framing.1,
            decode_time: self.ticks,
            duration,
            independent,
            peak_kbps: evidence.peak_kbps,
            warm,
            latency,
        });
        // Validate mdhd and presentation bounds against the original stts,
        // even when the final packet's coded duration was restored above.
        self.ticks = self
            .ticks
            .checked_add(u64::from(timing.map_or(duration, |t| t.delta)))
            .ok_or(Error::Overflow)?;
        self.syntax = Some(s);
        Ok(())
    }
    pub fn finish(self, format: Format, id: u32) -> Result<Index> {
        let syntax = self.syntax.ok_or_else(|| invalid("empty track"))?;
        let k = u64::from(self.meta.clock / syntax.rate());
        let available = self
            .ticks
            .checked_sub(self.meta.trim)
            .ok_or_else(|| invalid("edit past end of track"))?;
        let visible = self.meta.visible.unwrap_or((available + k / 2) / k);
        if visible == 0 || visible > available.div_ceil(k) {
            return Err(invalid("presentation outside media bounds"));
        }
        let duration_samples = self
            .meta
            .leading
            .checked_add(visible)
            .filter(|&n| n <= i64::MAX as u64 / 2)
            .ok_or(Error::Overflow)?;
        let safe_starts = self.units.iter().filter(|p| p.independent).count();
        let start_preview = self
            .units
            .iter()
            .filter(|p| p.independent)
            .take(32)
            .map(|p| pts(&self.meta, k, p.decode_time))
            .collect();
        let mut warnings = Vec::new();
        if self
            .units
            .last()
            .is_some_and(|p| p.decode_time + u64::from(p.duration) > self.ticks)
        {
            warnings.push("Short final E-AC-3 duration in MP4. The complete packet contains 1536 samples. Exact cuts preserve the presentation end.".into());
        }
        if self.meta.rounded_end {
            warnings.push(
                "The source edit rounds past available audio; limited to the original media end"
                    .into(),
            )
        }
        if self.jitter {
            warnings.push("One-sample E-AC-3 timestamp jitter. MP4 keeps original timing; raw access units always contain 1536 samples".into())
        }
        if self.missing_joc {
            warnings.push("JOC identified in packets but not flagged in the original dec3; preserving source signalling".into())
        }
        if self.profile.is_some_and(|binding| binding.relaxed) {
            warnings.push("JOC uses the player's relaxed warp-3 compatibility rule. OpenJOC has not validated this carrier's object mapping.".into());
        }
        if self.opaque > 0 {
            warnings.push(format!(
                "{} JOC units with unproven object binding; conservative recovery",
                self.opaque
            ))
        }
        if self.resets > 0 {
            warnings.push(format!("{} JOC sequence discontinuities", self.resets))
        }
        if safe_starts == 0 {
            warnings.push("no independent access point".into())
        }
        let language = if self.meta.language == 0 {
            "und".to_owned()
        } else {
            [10, 5, 0]
                .into_iter()
                .map(|n| char::from(((self.meta.language >> n) & 31) as u8 + 96))
                .collect()
        };
        let info = MediaInfo {
            format,
            track_id: id,
            codec: syntax.codec(),
            profile: syntax.label(),
            joc_complexity: match syntax {
                Syntax::Ec3 { complexity, .. } => complexity,
                _ => None,
            },
            ac4_presentations: match syntax {
                Syntax::Ac4 { presentations, .. } => Some(presentations),
                _ => None,
            },
            sample_rate: syntax.rate(),
            timescale: self.meta.clock,
            duration_samples,
            access_units: self.units.len(),
            safe_starts,
            start_preview,
            language,
            tags: self.meta.names.clone(),
            warnings,
        };
        Ok(Index {
            info,
            meta: self.meta,
            syntax,
            units: self.units,
        })
    }
}

fn raw<R: Read + Seek>(
    r: &mut R,
    format: Format,
    phase: Phase,
    cb: &mut Monitor<'_>,
) -> Result<Index> {
    let size = r.seek(SeekFrom::End(0))?;
    r.rewind()?;
    let mut r = BufReader::new(r);
    let mut pos = 0;
    let mut b = Builder::default();
    if format == Format::RawAc4 {
        let mut buf = Vec::new();
        let mut topology = Default::default();
        while read_sync_frame(&mut r, &mut buf).map_err(invalid)? {
            tick(cb, phase, pos, size)?;
            let sf = SyncFrameIter::new(&buf)
                .next()
                .ok_or_else(|| invalid("missing AC-4 frame"))?
                .map_err(invalid)?;
            if sf.verify_crc(&buf) == Some(false) {
                return Err(invalid(format!("AC-4 CRC at byte {pos}")));
            }
            let tail = if sf.crc_word.is_some() { 2 } else { 0 };
            let head = buf.len() - sf.raw_frame.len() - tail;
            b.push(
                syntax::ac4(sf.raw_frame, &mut topology)
                    .map_err(|e| invalid(format!("AU {} at {pos}: {e}", b.count())))?,
                pos + head as u64,
                sf.raw_frame.len(),
                (head as u8, tail as u8),
                None,
            )?;
            pos += buf.len() as u64;
        }
    } else {
        let mut cursor = RawEac3AccessUnitReader::new(r, MAX_SYNCFRAME_BYTES);
        while let Some(au) = cursor.next_access_unit().map_err(invalid)? {
            tick(cb, phase, pos, size)?;
            b.push(
                syntax::ec3(&au.bytes)
                    .map_err(|e| invalid(format!("AU {} at {pos}: {e}", b.count())))?,
                pos,
                au.bytes.len(),
                (0, 0),
                None,
            )?;
            pos += au.bytes.len() as u64;
        }
    }
    if pos != size {
        return Err(invalid("raw input length changed or contains a partial AU"));
    }
    tick(cb, phase, size, size)?;
    b.finish(format, 1)
}

fn visit<R: Read + Seek, T>(
    r: &mut R,
    id: Option<u32>,
    all: bool,
    phase: Phase,
    cb: &mut Monitor<'_>,
    mut map: impl FnMut(Index) -> T,
) -> Result<Vec<T>> {
    tick(cb, phase, 0, 1)?;
    r.rewind()?;
    let mut prefix = [0; 2];
    r.read_exact(&mut prefix)?;
    let format = match u16::from_be_bytes(prefix) {
        0xac40 | 0xac41 => Format::RawAc4,
        0x0b77 => Format::RawEc3,
        _ => Format::Mp4,
    };
    if format != Format::Mp4 {
        if id.is_some_and(|t| t != 1) {
            return Err(Error::Request("raw input has track ID 1".into()));
        }
        return Ok(vec![map(raw(r, format, phase, cb)?)]);
    }
    let movie = iso::Movie::read(r)?;
    let ids = movie.ids()?;
    if ids.is_empty() {
        return Err(Error::Unsupported(
            "no clear AC-4 or E-AC-3 audio track".into(),
        ));
    }
    if id.is_none() && !all && ids.len() > 1 {
        return Err(Error::Ambiguous(ids));
    }
    let mut out = Vec::new();
    for track in ids.into_iter().filter(|&t| id.is_none_or(|i| t == i)) {
        out.push(map(movie.index(r, track, phase, cb)?));
    }
    if out.is_empty() {
        return Err(Error::Request("no supported track with this ID".into()));
    }
    Ok(out)
}

pub(crate) fn load<R: Read + Seek>(
    r: &mut R,
    id: Option<u32>,
    phase: Phase,
    cb: &mut Monitor<'_>,
) -> Result<Index> {
    visit(r, id, false, phase, cb, |t| t)?
        .pop()
        .ok_or_else(|| invalid("no audio"))
}
/// Enumerate all supported tracks, or inspect one track by its MP4 track ID.
pub fn inspect<R: Read + Seek>(
    r: &mut R,
    track_id: Option<u32>,
    cb: &mut Monitor<'_>,
) -> Result<Vec<MediaInfo>> {
    visit(r, track_id, true, Phase::Scan, cb, |t| t.info)
}

/// A validated track for interactive use. Clones and individual clip plans
/// share the packet table. Keep the underlying media unchanged until the
/// last visit or export completes.
#[derive(Debug, Clone)]
pub struct IndexedTrack(pub(crate) std::sync::Arc<Index>);

/// Like [`inspect`], but retain the packet tables for repeated planning.
/// Memory use is proportional to the total number of access units.
pub fn index_tracks<R: Read + Seek>(r: &mut R, cb: &mut Monitor<'_>) -> Result<Vec<IndexedTrack>> {
    visit(r, None, true, Phase::Scan, cb, |t| IndexedTrack(t.into()))
}

impl IndexedTrack {
    pub fn info(&self) -> &MediaInfo {
        &self.0.info
    }

    /// Visit the complete compressed track in decode order, including
    /// priming and trailing padding. The signed sample time accounts for
    /// the original edits and may lie outside the visible presentation.
    pub fn visit_packets<R: Read + Seek>(
        &self,
        r: &mut R,
        mut visit: impl FnMut(&Packet, i64, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut buf = Vec::new();
        for (i, packet) in self.0.units.iter().enumerate() {
            packet.read(r, false, &mut buf)?;
            visit(packet, self.0.pts(i), &buf)?;
        }
        Ok(())
    }
}
