#![forbid(unsafe_code)]
mod concat;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "macincut",
    version,
    about = "Cut or join Dolby AC-4 and E-AC-3 without transcoding"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Emit a versioned machine-readable report.
    #[arg(long, global = true)]
    json: bool,
}
#[derive(Subcommand)]
enum Command {
    /// Inspect supported audio tracks and access points.
    Inspect {
        input: PathBuf,
        #[arg(long)]
        track_id: Option<u32>,
    },
    /// Copy a half-open interval in the source presentation timeline.
    Cut(Cut),
    /// Join compatible tracks by copying complete compressed packets.
    Concat(concat::Concat),
}
#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Exact,
    Aligned,
}
#[derive(Args)]
struct Cut {
    input: PathBuf,
    /// Destination .m4a, .mp4, .ac4, .ec3 or .eac3.
    #[arg(short, long)]
    output: PathBuf,
    /// Source MP4 track ID, required if ambiguous.
    #[arg(long)]
    track_id: Option<u32>,
    /// Defaults to exact for MP4, aligned for elementary streams.
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Seconds or HH:MM:SS.sss (default 0).
    #[arg(long, conflicts_with = "start_sample")]
    start: Option<String>,
    #[arg(long)]
    start_sample: Option<u64>,
    /// Exclusive end in seconds or HH:MM:SS.sss (default EOF).
    #[arg(long,conflicts_with_all=["duration","end_sample"])]
    end: Option<String>,
    #[arg(long, conflicts_with = "duration")]
    end_sample: Option<u64>,
    /// Length in seconds or HH:MM:SS.sss.
    #[arg(long)]
    duration: Option<String>,
    /// Abort if more than this much preceding audio is needed.
    #[arg(long)]
    max_preroll: Option<String>,
    /// Show the plan without creating an output.
    #[arg(long)]
    dry_run: bool,
    /// Atomically replace an existing destination. Never overwrites the input.
    #[arg(long)]
    force: bool,
}

use macincut_core::{
    self as cut, ClipRequest, ClipSummary, Error, Format, Monitor, Progress, Result, Stop, Time,
};
use std::{
    fs::File,
    io::{BufReader, IsTerminal},
    sync::atomic::{AtomicBool, Ordering},
};

fn time(text: &str) -> Result<Time> {
    let bad = || {
        Error::Request(format!(
            "invalid time {text:?}, use seconds or HH:MM:SS.sss"
        ))
    };
    let number = |s: &str| -> Result<u64> {
        if !s.bytes().all(|x| x.is_ascii_digit()) {
            return Err(bad());
        }
        s.parse().map_err(|_| bad())
    };
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if frac.len() > 9 || (text.contains('.') && frac.is_empty()) {
        return Err(bad());
    }
    let nanos = if frac.is_empty() {
        0
    } else {
        number(frac)? * 10u64.pow(9 - frac.len() as u32)
    };
    let seconds = if whole.contains(':') {
        let mut parts = whole.split(':');
        let h = number(parts.next().ok_or_else(bad)?)?;
        let m = number(parts.next().ok_or_else(bad)?)?;
        let s = number(parts.next().ok_or_else(bad)?)?;
        if parts.next().is_some() || m >= 60 || s >= 60 {
            return Err(bad());
        }
        h.checked_mul(3600)
            .and_then(|v| v.checked_add(60 * m + s))
            .ok_or_else(bad)?
    } else {
        number(whole)?
    };
    Ok(Time::Nanoseconds(
        seconds
            .checked_mul(1_000_000_000)
            .and_then(|n| n.checked_add(nanos))
            .ok_or_else(bad)?,
    ))
}

fn output_format(path: &std::path::Path) -> Result<Format> {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "ac4" => Ok(Format::RawAc4),
        "ec3" | "eac3" => Ok(Format::RawEc3),
        "mp4" | "m4a" => Ok(Format::Mp4),
        _ => Err(Error::Request(
            "output must be .mp4, .m4a, .ac4, .ec3 or .eac3".into(),
        )),
    }
}

impl Cut {
    fn request(&self) -> Result<ClipRequest> {
        let output = output_format(&self.output)?;
        let start = self
            .start
            .as_deref()
            .map(time)
            .transpose()?
            .unwrap_or(Time::Samples(self.start_sample.unwrap_or(0)));
        let stop = if let Some(t) = &self.duration {
            Stop::Duration(time(t)?)
        } else if let Some(t) = &self.end {
            Stop::End(time(t)?)
        } else if let Some(n) = self.end_sample {
            Stop::End(Time::Samples(n))
        } else {
            Stop::Eof
        };
        Ok(ClipRequest {
            track_id: self.track_id,
            output,
            mode: self.mode.map(|m| match m {
                Mode::Exact => cut::Mode::Exact,
                Mode::Aligned => cut::Mode::Aligned,
            }),
            start,
            stop,
            max_preroll: self.max_preroll.as_deref().map(time).transpose()?,
        })
    }
}
fn json(kind: &str, value: impl serde::Serialize) {
    println!(
        "{}",
        serde_json::json!({"schema_version":1,"kind":kind,"data":value})
    );
}
fn summary(s: &ClipSummary) {
    println!(
        "Codec           {}\nMode            {:?}\nSample rate     {} Hz",
        s.source.profile, s.mode, s.source.sample_rate
    );
    for (label, span) in [
        ("Requested", s.requested),
        ("Presentation", s.presentation),
        ("Copied", s.copied),
    ] {
        println!(
            "{label:<16}{:.9} – {:.9} s  [{}..{})",
            span.start as f64 / s.source.sample_rate as f64,
            span.end as f64 / s.source.sample_rate as f64,
            span.start,
            span.end
        );
    }
    println!(
        "Duration        {} samples\nAccess units    {} from #{} (zero-based)\nBasis           {}",
        s.duration_samples, s.unit_count, s.first_unit, s.basis
    );
    println!(
        "Extra audio     {} earlier / {} later (samples)\nHidden audio    {} preroll / {} postroll (samples)",
        s.earlier_samples, s.later_samples, s.preroll_samples, s.postroll_samples
    );
    if s.output == Format::Mp4 {
        println!("Static tags     {}", s.source.tags.join(", "));
    }
    for message in &s.warnings {
        eprintln!("Warning: {message}")
    }
}
static STOP: AtomicBool = AtomicBool::new(false);
fn run(cli: &Cli, cb: &mut Monitor<'_>) -> Result<()> {
    match &cli.command {
        Command::Concat(args) => concat::run(args, cli.json, cb)?,
        Command::Inspect { input, track_id } => {
            let tracks = cut::inspect(&mut BufReader::new(File::open(input)?), *track_id, cb)?;
            if cli.json {
                json("inspect", tracks)
            } else {
                for t in tracks {
                    println!(
                        "Track {} · {} · {} Hz · {}\nDuration        {} samples ({:.9} s)\nAccess units    {}\nSafe starts     {} (first {} in samples: {:?})\nStatic tags     {}",
                        t.track_id,
                        t.profile,
                        t.sample_rate,
                        t.language,
                        t.duration_samples,
                        t.duration_samples as f64 / t.sample_rate as f64,
                        t.access_units,
                        t.safe_starts,
                        t.start_preview.len(),
                        t.start_preview,
                        t.tags.join(", ")
                    );
                    if let Some(index) = t.joc_complexity {
                        println!("JOC complexity  {index}")
                    }
                    if let Some(count) = t.ac4_presentations {
                        println!("Presentations   {count}")
                    }
                    for w in t.warnings {
                        eprintln!("Warning: {w}")
                    }
                }
            }
        }
        Command::Cut(args) => {
            let request = args.request()?;
            let (input, mut source) = macincut_files::Source::open(&args.input)?;
            let dest = macincut_files::Destination {
                path: &args.output,
                replace: args.force,
                inputs: &[&args.input],
            };
            if !args.dry_run {
                dest.check()?;
            }
            let plan = cut::plan(&mut source, &request, cb)?;
            if args.dry_run {
                if cli.json {
                    json("plan", plan.summary())
                } else {
                    summary(plan.summary());
                    println!("Dry run         No output written")
                };
            } else {
                let report = dest.publish(&input, &mut source, &plan, &STOP, cb)?;
                if cli.json {
                    json("cut", &report)
                } else {
                    summary(&report.plan);
                    println!(
                        "Payload SHA256  {}\nVerification    Passed ({} bytes)\nOutput          {}",
                        report.payload_sha256,
                        report.output_bytes,
                        args.output.display()
                    );
                }
            }
        }
    }
    Ok(())
}
fn main() {
    let cli = Cli::parse();
    let screen = std::io::stderr().is_terminal() && !cli.json;
    let mut last = None;
    let mut monitor = |p: Progress| {
        let percent = p.completed.saturating_mul(100) / p.total.max(1);
        if screen && last != Some((p.phase, percent)) {
            eprint!("\r{:?} {:3}%     \r", p.phase, percent);
            last = Some((p.phase, percent));
            if percent == 100 {
                eprintln!()
            }
        }
        !STOP.load(Ordering::Relaxed)
    };
    let result = ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))
        .map_err(|e| Error::Io(std::io::Error::other(e)))
        .and_then(|()| run(&cli, &mut monitor));
    if let Err(e) = result {
        if cli.json {
            json("error", e.to_string())
        }
        eprintln!("macincut: {e}");
        std::process::exit(match e {
            Error::Cancelled => 130,
            Error::Request(_) | Error::Ambiguous(_) | Error::AlignedToStart { .. } => 2,
            _ => 1,
        });
    }
}
