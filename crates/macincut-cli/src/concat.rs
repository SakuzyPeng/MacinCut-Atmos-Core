use super::{STOP, json, output_format, time};
use clap::Args;
use macincut_core::{
    self as cut, ClipRequest, Error, Mode, Monitor, PacketJoin, Result, Stop, Time,
};
use macincut_gpac::Gpac;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

#[derive(Args)]
pub(crate) struct Concat {
    /// Whole files in playback order. Use --manifest to specify ranges.
    #[arg(required_unless_present = "manifest")]
    inputs: Vec<PathBuf>,
    /// JSON with a segments array. Relative paths use the manifest's directory.
    #[arg(long, conflicts_with = "inputs")]
    manifest: Option<PathBuf>,
    #[arg(short, long)]
    output: PathBuf,
    /// Allow rounding of each interval outwards to independent packets.
    #[arg(long)]
    aligned: bool,
    /// Parent directory for temporary audio. Final publication stays on the destination volume.
    #[arg(long)]
    scratch_dir: Option<PathBuf>,
    /// Check ranges and join boundaries without writing output.
    #[arg(long)]
    dry_run: bool,
    /// Atomically replace an existing destination, never an input.
    #[arg(long)]
    force: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    segments: Vec<Segment>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Segment {
    input: PathBuf,
    track_id: Option<u32>,
    start: Option<Value>,
    end: Option<Value>,
    start_sample: Option<u64>,
    end_sample: Option<u64>,
}

fn point(seconds: &Option<Value>, samples: Option<u64>) -> Result<Option<Time>> {
    match (seconds, samples) {
        (None, n) => Ok(n.map(Time::Samples)),
        (Some(Value::String(s)), None) => time(s).map(Some),
        (Some(Value::Number(s)), None) => time(&s.to_string()).map(Some),
        _ => Err(Error::Request(
            "specify either a time or a sample number per endpoint".into(),
        )),
    }
}

impl Concat {
    fn segments(&self) -> Result<Vec<Segment>> {
        let parts = if let Some(path) = &self.manifest {
            let mut list: Manifest = serde_json::from_reader(BufReader::new(File::open(path)?))
                .map_err(|e| Error::Request(format!("manifest: {e}")))?;
            for part in &mut list.segments {
                part.input = path.parent().unwrap_or(Path::new(".")).join(&part.input);
            }
            list.segments
        } else {
            self.inputs
                .iter()
                .map(|input| Segment {
                    input: input.clone(),
                    ..Default::default()
                })
                .collect()
        };
        if parts.len() < 2 {
            return Err(Error::Request("concat needs at least two segments".into()));
        }
        Ok(parts)
    }

    fn check_destination(&self, segments: &[Segment]) -> Result<()> {
        if !self.output.try_exists()? {
            return Ok(());
        }
        for path in segments
            .iter()
            .map(|s| &s.input)
            .chain(self.manifest.iter())
        {
            if same_file::is_same_file(path, &self.output)? {
                return Err(Error::Request(
                    "output refers to an input or manifest".into(),
                ));
            }
        }
        if !self.force {
            return Err(Error::Request(
                "destination exists (use --force to replace)".into(),
            ));
        }
        Ok(())
    }
}

fn cancelled() -> Result<()> {
    if STOP.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn run(args: &Concat, as_json: bool, cb: &mut Monitor<'_>) -> Result<()> {
    let segments = args.segments()?;
    let format = output_format(&args.output)?;
    let folder = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut stream = if args.dry_run {
        None
    } else {
        args.check_destination(&segments)?;
        let scratch = args.scratch_dir.as_deref().unwrap_or(folder);
        Some(BufWriter::new(tempfile::tempfile_in(scratch)?))
    };
    let mut joined = PacketJoin::default();
    let mut timeline = Vec::new();
    let mut stamps = Vec::new();
    let mut total = 0u64;
    let mut rate = 0;
    let mut warnings = BTreeSet::new();
    warnings.insert("Packet joins may change transform history. File tags are omitted.".to_owned());
    for (i, s) in segments.iter().enumerate() {
        cancelled()?;
        let mut src = BufReader::new(File::open(&s.input)?);
        let before = src.get_ref().metadata()?;
        stamps.push((before.len(), before.modified().ok()));
        let mut req = ClipRequest::new(format);
        req.start = point(&s.start, s.start_sample)?.unwrap_or(Time::Samples(0));
        req.stop = point(&s.end, s.end_sample)?.map_or(Stop::Eof, Stop::End);
        req.track_id = s.track_id;
        if args.aligned {
            req.mode = Some(Mode::Aligned);
        }
        let job = joined.plan_segment(&mut src, &req, i + 1 == segments.len(), cb)?;
        let p = job.summary();
        rate = p.source.sample_rate;
        if p.mode == Mode::Aligned && p.requested != p.copied {
            let msg = format!(
                "Segment {} requires outward rounding to [{}..{})",
                i + 1,
                p.copied.start,
                p.copied.end
            );
            if !args.aligned {
                return Err(Error::Request(format!(
                    "{msg}. Use --aligned to include extra audio"
                )));
            }
            warnings.insert(msg);
        }
        joined.append(
            &mut src,
            &job,
            stream.as_mut().map(|w| w as &mut dyn Write),
            cb,
        )?;
        warnings.extend(p.warnings.iter().cloned());
        let end = total
            .checked_add(p.duration_samples)
            .ok_or(Error::Overflow)?;
        timeline.push(json!({
            "input": s.input.to_string_lossy(), "source": p.source.profile,
            "track_id": p.source.track_id, "requested": p.requested, "source_packets": p.copied,
            "output_start_sample": total, "output_end_sample": end,
        }));
        total = end;
    }
    let mut report = json!({
        "duration_samples": total, "sample_rate": rate, "segments": timeline,
        "output": args.output.to_string_lossy(), "dry_run": args.dry_run, "warnings": warnings,
    });
    if let Some(mut buf) = stream {
        buf.flush()?;
        let mut raw = buf.into_inner().map_err(|e| Error::Io(e.into_error()))?;
        let p = joined.output_plan(&mut raw, cb)?;
        let mut file = tempfile::Builder::new()
            .prefix(".macincut-join-")
            .tempfile_in(folder)?;
        let result = cut::execute(&mut raw, file.as_file_mut(), &p, Some(&Gpac::bundled()), cb)?;
        if result.payload_sha256 != joined.payload_sha256() || result.plan.duration_samples != total
        {
            return Err(Error::Verification(
                "joined payload or duration changed".into(),
            ));
        }
        file.as_file().sync_all()?;
        for (s, stamp) in segments.iter().zip(stamps) {
            let m = fs::metadata(&s.input)?;
            if (m.len(), m.modified().ok()) != stamp {
                return Err(Error::Verification("source changed during concat".into()));
            }
        }
        args.check_destination(&segments)?;
        cancelled()?;
        if args.force {
            file.persist(&args.output)
        } else {
            file.persist_noclobber(&args.output)
        }
        .map_err(|e| Error::Io(e.error))?;
        report["payload_sha256"] = json!(result.payload_sha256);
        report["output_bytes"] = json!(result.output_bytes);
        report["verified"] = json!(result.verified);
    }
    if as_json {
        json(
            if args.dry_run {
                "concat_plan"
            } else {
                "concat"
            },
            report,
        );
    } else {
        println!(
            "Packet copy     {} segments · {rate} Hz\nDuration        {total} samples",
            segments.len()
        );
        for (i, s) in timeline.iter().enumerate() {
            println!(
                "Segment {:<8}[{}..{})  {}",
                i + 1,
                s["output_start_sample"],
                s["output_end_sample"],
                segments[i].input.display()
            );
        }
        for w in warnings {
            eprintln!("Warning: {w}");
        }
        if args.dry_run {
            println!("Dry run         No output written");
        } else {
            println!("Output          {}", args.output.display());
        }
    }
    Ok(())
}
