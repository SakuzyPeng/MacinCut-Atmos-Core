//! Editing state. Each row owns a range in samples, while all segments
//! from the same file share immutable track indexes and waveform peaks.
use crate::wave::Peaks;
use macincut_core::{
    self as core, ClipPlan, ClipRequest, Codec, Format, IndexedTrack, MediaInfo, Mode, Stop, Time,
};
use macincut_files::Source;
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct Media {
    pub source: Source,
    pub tracks: Vec<IndexedTrack>,
    pub waves: Vec<OnceLock<Result<Peaks, String>>>,
}

impl Media {
    pub fn load(path: &Path, stop: &AtomicBool) -> core::Result<Arc<Self>> {
        let (source, mut reader) = Source::open(path)?;
        let tracks = core::index_tracks(&mut reader, &mut |_| !stop.load(Ordering::Relaxed))?;
        source.validate(reader.get_ref())?;
        let waves = (0..tracks.len()).map(|_| OnceLock::new()).collect();
        Ok(Arc::new(Self {
            source,
            tracks,
            waves,
        }))
    }

    pub fn name(&self) -> String {
        self.source
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Container {
    M4a,
    Mp4,
    Raw,
}

impl Container {
    pub fn extension(self, codec: Codec) -> &'static str {
        match self {
            Self::M4a => "m4a",
            Self::Mp4 => "mp4",
            Self::Raw if codec == Codec::Ac4 => "ac4",
            Self::Raw => "ec3",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Edit {
    pub track: usize,
    pub span: Range<u64>,
    pub container: Container,
    pub mode: Mode,
}

impl Edit {
    pub fn effective_mode(&self) -> Mode {
        if self.container == Container::Raw {
            Mode::Aligned
        } else {
            self.mode
        }
    }

    /// Transfer time, not the sample number, across different audio clocks.
    pub fn apply_time(&mut self, span: Range<u64>, rate: u32, target: &MediaInfo) {
        let convert = |s: u64| {
            let t = u128::from(s) * u128::from(target.sample_rate);
            ((t + u128::from(rate / 2)) / u128::from(rate)).min(u128::from(target.duration_samples))
                as u64
        };
        let start = convert(span.start).min(target.duration_samples - 1);
        self.span = start..convert(span.end).max(start + 1);
    }
}

pub enum Status {
    Pending,
    Done { path: PathBuf, bytes: u64 },
    Failed(String),
}

pub struct Task {
    pub id: u64,
    pub media: Arc<Media>,
    pub edit: Edit,
    pub stem: String,
    pub auto_name: bool,
    pub status: Status,
    pub plan: core::Result<Arc<ClipPlan>>,
    pub payload: u64,
}

impl Task {
    pub fn new(id: u64, media: Arc<Media>) -> Self {
        let total = media.tracks[0].info().duration_samples;
        Self::from_edit(
            id,
            media,
            Edit {
                track: 0,
                span: 0..total,
                container: Container::M4a,
                mode: Mode::Exact,
            },
        )
    }

    fn from_edit(id: u64, media: Arc<Media>, edit: Edit) -> Self {
        let plan = Self::plan(&media, &edit).map(Arc::new);
        let mut task = Self {
            id,
            media,
            edit,
            stem: String::new(),
            auto_name: true,
            status: Status::Pending,
            plan,
            payload: 0,
        };
        task.update_summary();
        task
    }

    pub fn segment(&self, id: u64) -> Self {
        let mut edit = self.edit.clone();
        let total = self.info().duration_samples;
        let len = (edit.span.end - edit.span.start).min((total / 4).max(1));
        let start = edit.span.end + u64::from(self.info().sample_rate) * 5;
        let start = if start + len <= total {
            start
        } else {
            total / 10
        };
        edit.span = start..start + len;
        Self::from_edit(id, self.media.clone(), edit)
    }

    pub fn info(&self) -> &MediaInfo {
        self.media.tracks[self.edit.track].info()
    }

    pub fn set_track(&mut self, index: usize) {
        let from = self.info();
        let to = self.media.tracks[index].info();
        let mut edit = self.edit.clone();
        edit.track = index;
        if edit.span == (0..from.duration_samples) {
            edit.span = 0..to.duration_samples;
        } else {
            edit.apply_time(edit.span.clone(), from.sample_rate, to);
        }
        self.edit = edit;
    }

    fn plan(media: &Media, edit: &Edit) -> core::Result<ClipPlan> {
        let track = &media.tracks[edit.track];
        let output = match edit.container {
            Container::Raw if track.info().codec == Codec::Ac4 => Format::RawAc4,
            Container::Raw => Format::RawEc3,
            _ => Format::Mp4,
        };
        track.plan(&ClipRequest {
            track_id: Some(track.info().track_id),
            output,
            mode: Some(edit.effective_mode()),
            start: Time::Samples(edit.span.start),
            stop: Stop::End(Time::Samples(edit.span.end)),
            max_preroll: None,
        })
    }

    pub fn changed(&mut self) {
        self.status = Status::Pending;
        self.plan = Self::plan(&self.media, &self.edit).map(Arc::new);
        self.update_summary();
    }

    fn update_summary(&mut self) {
        self.payload = self
            .plan
            .as_ref()
            .map_or(0, |p| p.packets().iter().map(|p| u64::from(p.size)).sum());
        if self.auto_name {
            self.reset_name();
        }
    }

    pub fn reset_name(&mut self) {
        let base = self
            .media
            .source
            .path()
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let info = self.info();
        let tag = if self.edit.span == (0..info.duration_samples) {
            "copy".to_string()
        } else {
            let part = |s| clock(s, info.sample_rate).replace(':', "m");
            format!(
                "{}-{}",
                part(self.edit.span.start),
                part(self.edit.span.end)
            )
        };
        // IDs remain stable when a sibling is removed or given the same range.
        self.stem = format!("{base}_{tag}_{:02}", self.id);
        self.auto_name = true;
    }

    pub fn ext(&self) -> &'static str {
        self.edit.container.extension(self.info().codec)
    }

    pub fn destination(&self, dir: Option<&Path>) -> Result<PathBuf, &'static str> {
        let stem = self.stem.trim();
        if stem.is_empty()
            || matches!(stem, "." | "..")
            || stem.contains(['/', '\\', ':', '\0'])
            || stem.chars().any(char::is_control)
        {
            return Err("Invalid output name");
        }
        let folder =
            dir.unwrap_or_else(|| self.media.source.path().parent().unwrap_or(Path::new(".")));
        Ok(folder.join(format!("{stem}.{}", self.ext())))
    }
}

pub fn elapsed(samples: u64, rate: u32) -> String {
    let seconds = samples as f64 / f64::from(rate);
    let (value, unit) = if samples < u64::from(rate) {
        (seconds * 1000., "ms")
    } else {
        (seconds, "s")
    };
    let value = format!("{value:.3}");
    format!(
        "{} {unit}",
        value.trim_end_matches('0').trim_end_matches('.')
    )
}

pub fn clock(samples: u64, rate: u32) -> String {
    let ms = (u128::from(samples) * 1000 + u128::from(rate / 2)) / u128::from(rate);
    let h = ms / 3_600_000;
    let prefix = if h > 0 {
        format!("{h:02}:")
    } else {
        String::new()
    };
    format!(
        "{prefix}{:02}:{:02}.{:03}",
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub fn parse_clock(text: &str, rate: u32) -> Option<u64> {
    let text = text.trim();
    if let Some(samples) = text.strip_prefix('#') {
        return samples.parse::<u64>().ok();
    }
    let mut parts = text.rsplit(':');
    let seconds = parts.next()?;
    let (whole, decimal) = seconds.split_once('.').unwrap_or((seconds, ""));
    let number = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let s = number(whole)?;
    let mins = parts.next();
    let hours = parts.next();
    let m = number(mins.unwrap_or("0"))?;
    let h = number(hours.unwrap_or("0"))?;
    if parts.next().is_some()
        || (mins.is_some() && s >= 60)
        || (hours.is_some() && m >= 60)
        || decimal.len() > 9
    {
        return None;
    }
    let seconds = h
        .checked_mul(60)?
        .checked_add(m)?
        .checked_mul(60)?
        .checked_add(s)?;
    let ns = seconds
        .checked_mul(1_000_000_000)?
        .checked_add(number(&format!("{decimal:0<9}"))?)?;
    Time::Nanoseconds(ns).samples(rate).ok()
}

pub fn bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        format!("{:.2} MiB", n as f64 / 1048576.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_time_and_full_precision_input() {
        assert_eq!(parse_clock("00:01:02.125", 48000), Some(2_982_000));
        assert_eq!(parse_clock("01:02.125", 48000), Some(2_982_000));
        assert_eq!(parse_clock("#12345", 44100), Some(12345));
        assert_eq!(parse_clock("0.000011", 48000), Some(1));
        assert_eq!(clock(60 * 48000 - 1, 48000), "01:00.000");
        for invalid in [
            "",
            "-1",
            "1:65",
            "1:72:01",
            "0:0:1:2",
            "NaN",
            "1000000000000000000",
            "1.0000000001",
        ] {
            assert_eq!(parse_clock(invalid, 48000), None, "{invalid}");
        }
    }

    #[test]
    fn synchronize_by_time_and_preserve_name() {
        let load = |name| {
            Media::load(
                &Path::new("../macincut-core/tests/fixtures").join(name),
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        let mut t = Task::new(1, load("44100-2ch.ec3"));
        t.stem = "my cut".into();
        t.auto_name = false;
        t.edit
            .apply_time(4800..9600, 48000, t.media.tracks[0].info());
        t.edit.container = Container::Raw;
        t.changed();
        assert_eq!(t.edit.span, 4410..8820);
        assert_eq!(t.plan.unwrap().summary().mode, Mode::Aligned);
        assert_eq!(t.stem, "my cut");
        let mut t = Task::new(2, load("moving.mp4"));
        for bad in ["", ".", "/tmp/a", "..\\b", "../name", "C:stream"] {
            t.stem = bad.into();
            assert!(t.destination(None).is_err());
        }
    }
}
