//! Planning and verified stream-copy editing of a single AC-4 or E-AC-3 track.
//! All public sample positions count PCM frames, not interleaved channel values.
#![forbid(unsafe_code)]
use serde::Serialize;

/// Recoverable diagnostics. The caller owns its input and output and handles publication.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid media: {0}")]
    Invalid(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("invalid request: {0}")]
    Request(String),
    #[error("multiple audio tracks {0:?}; specify --track-id")]
    Ambiguous(Vec<u32>),
    #[error("required preroll {needed} samples exceeds limit {limit}")]
    Preroll { needed: u64, limit: u64 },
    #[error(
        "frame alignment would fall back to the track start (requested sample {requested}, aligned sample {aligned}), {earlier_samples} samples ({seconds:.6} s) earlier. Choose a later safe point, select zero explicitly or use exact MP4/M4A",
        seconds = *earlier_samples as f64 / f64::from(*sample_rate)
    )]
    AlignedToStart {
        requested: u64,
        aligned: i64,
        earlier_samples: u64,
        sample_rate: u32,
    },
    #[error("decoder configuration: {0}")]
    Config(String),
    #[error("verification failed: {0}")]
    Verification(String),
    #[error("time, size or offset overflow")]
    Overflow,
    #[error("cancelled")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Ac4,
    Eac3,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Mp4,
    RawAc4,
    RawEc3,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Exact,
    Aligned,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Scan,
    Copy,
    CheckContainer,
    Compare,
}
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub phase: Phase,
    pub completed: u64,
    pub total: u64,
}
/// Return false to cancel at the next I/O boundary.
pub type Monitor<'a> = dyn FnMut(Progress) -> bool + 'a;

/// Nanoseconds are converted once on the selected audio clock.
#[derive(Debug, Clone, Copy)]
pub enum Time {
    Samples(u64),
    Nanoseconds(u64),
}
#[derive(Debug, Clone, Copy)]
pub enum Stop {
    End(Time),
    Duration(Time),
    Eof,
}
#[derive(Debug, Clone, Copy)]
pub struct ClipRequest {
    pub track_id: Option<u32>,
    pub output: Format,
    pub mode: Option<Mode>,
    pub start: Time,
    pub stop: Stop,
    pub max_preroll: Option<Time>,
}
impl ClipRequest {
    pub fn new(output: Format) -> Self {
        Self {
            track_id: None,
            output,
            mode: None,
            start: Time::Samples(0),
            stop: Stop::Eof,
            max_preroll: None,
        }
    }
}

/// Source presentation coordinates. Negative starts denote encoder priming or earlier edits.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start: i64,
    pub end: i64,
}
#[derive(Debug, Clone, Serialize)]
pub struct MediaInfo {
    pub format: Format,
    pub track_id: u32,
    pub codec: Codec,
    pub profile: String,
    /// Complexity index carried by E-AC-3 type A additional bitstream information.
    pub joc_complexity: Option<u8>,
    pub ac4_presentations: Option<u16>,
    pub sample_rate: u32,
    pub timescale: u32,
    pub duration_samples: u64,
    pub access_units: usize,
    pub safe_starts: usize,
    /// Up to the first 32 independently accessible packet starts, in samples.
    pub start_preview: Vec<i64>,
    pub language: String,
    pub tags: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipSummary {
    pub source: MediaInfo,
    pub output: Format,
    pub mode: Mode,
    pub requested: Span,
    pub copied: Span,
    pub presentation: Span,
    pub duration_samples: u64,
    pub preroll_samples: u64,
    pub postroll_samples: u64,
    pub earlier_samples: u64,
    pub later_samples: u64,
    pub first_unit: usize,
    pub unit_count: usize,
    pub basis: String,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ClipReport {
    pub plan: ClipSummary,
    pub payload_sha256: String,
    pub output_bytes: u64,
    pub verified: bool,
}

/// Optional adapter. Return the payload of dac4 or dec3, without a box header.
/// The complete first raw AU includes the Annex G header for AC-4.
pub trait ConfigProvider {
    fn config(&self, codec: Codec, first_raw_au: &[u8]) -> Result<Vec<u8>>;
}

mod binding;
mod index;
mod iso;
mod planner;
mod syntax;
pub use index::{IndexedTrack, Packet, index_tracks, inspect};
pub use planner::{ClipPlan, plan};

fn invalid(err: impl std::fmt::Display) -> Error {
    Error::Invalid(err.to_string())
}
fn tick(cb: &mut Monitor<'_>, phase: Phase, completed: u64, total: u64) -> Result<()> {
    if cb(Progress {
        phase,
        completed,
        total,
    }) {
        Ok(())
    } else {
        Err(Error::Cancelled)
    }
}

mod mux;
mod output;
pub use output::{execute, verify};

mod splice;
pub use splice::PacketJoin;
