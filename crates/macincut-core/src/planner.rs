use crate::{index::Index, *};
use std::io::{Read, Seek};

impl Time {
    pub fn samples(self, rate: u32) -> Result<u64> {
        match self {
            Self::Samples(v) => Ok(v),
            Self::Nanoseconds(n) => {
                u64::try_from((u128::from(n) * u128::from(rate) + 500_000_000) / 1_000_000_000)
                    .map_err(|_| Error::Overflow)
            }
        }
    }
}

/// Valid only with the same immutable source used for planning.
#[derive(Debug)]
pub struct ClipPlan {
    pub(crate) index: std::sync::Arc<Index>,
    pub(crate) summary: ClipSummary,
    pub(crate) trim: u64,
    pub(crate) leading: u64,
}
impl ClipPlan {
    pub fn summary(&self) -> &ClipSummary {
        &self.summary
    }
    pub fn packets(&self) -> &[Packet] {
        &self.index.units[self.summary.first_unit..][..self.summary.unit_count]
    }
    /// Original MP4 sample entry, including size and fourcc. Absent for raw input.
    pub fn sample_entry(&self) -> Option<&[u8]> {
        (!self.index.meta.entry.is_empty()).then_some(&self.index.meta.entry)
    }
    pub fn media_start_ticks(&self) -> u64 {
        self.trim
    }
    pub fn leading_empty_samples(&self) -> u64 {
        self.leading
    }
    pub fn needs_config(&self) -> bool {
        self.summary.output == Format::Mp4 && self.sample_entry().is_none()
    }
    pub fn track_name(&self) -> &[u8] {
        self.index.meta.handler.get(24..).unwrap_or_default()
    }
    pub fn extended_language(&self) -> &[u8] {
        &self.index.meta.elng
    }
    /// Stream bare compressed AUs to a caller's own muxer without building an MP4.
    pub fn visit_packets<R: Read + Seek>(
        &self,
        r: &mut R,
        mut visit: impl FnMut(&Packet, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut data = Vec::new();
        for p in self.packets() {
            p.read(r, false, &mut data)?;
            visit(p, &data)?;
        }
        Ok(())
    }
}

fn anchor(index: &Index, target: usize, mode: Mode) -> Result<(usize, &'static str)> {
    let u = &index.units;
    let safe = |i: usize| u[i].independent;
    if mode == Mode::Aligned {
        return (0..=target)
            .rev()
            .find(|&i| safe(i))
            .map(|i| (i, "independent packet, rounded outwards"))
            .ok_or_else(|| Error::Unsupported("no safe start at or before selection".into()));
    }
    if index.syntax.joc() {
        // A refresh at the target itself cannot restore the matrix used
        // for interpolation into that target. Require three *preceding* AUs.
        if let Some(i) = (2..target).rev().find(|&i| u[i].warm && safe(i - 2)) {
            return Ok((i - 2, "three complete and consecutive JOC/OAMD refreshes"));
        }
    } else if index.info.codec == Codec::Eac3 {
        if let Some(i) = (0..target).rev().find(|&i| safe(i)) {
            return Ok((i, "E-AC-3 transform overlap"));
        }
    } else if safe(0) {
        // Full random access proves independent syntax, not identical DSP history.
        // On A-JOC the difference can persist across multiple I-frames.
        return Ok((0, "AC-4 source start (continuous synthesis history)"));
    }
    if safe(0) {
        return Ok((0, "source start (conservative history)"));
    }
    Err(Error::Unsupported(
        "cannot prove a complete recovery point before the selected audio".into(),
    ))
}

/// Select one track, validate it and plan in the source presentation clock.
pub fn plan<R: Read + Seek>(
    r: &mut R,
    req: &ClipRequest,
    cb: &mut Monitor<'_>,
) -> Result<ClipPlan> {
    plan_edges(r, req, true, true, cb)
}

// Only the two outside edges of a packet join can hide audio with a
// single edit. At every inner edge the media and presentation must agree.
pub(crate) fn plan_edges<R: Read + Seek>(
    r: &mut R,
    req: &ClipRequest,
    first_part: bool,
    last_part: bool,
    cb: &mut Monitor<'_>,
) -> Result<ClipPlan> {
    let mode = output_mode(req)?;
    let index = index::load(r, req.track_id, Phase::Scan, cb)?;
    plan_index(index.into(), req, mode, first_part, last_part)
}

impl IndexedTrack {
    /// Plan a clip without rescanning the source. An explicit track ID
    /// must refer to this track.
    pub fn plan(&self, req: &ClipRequest) -> Result<ClipPlan> {
        if req.track_id.is_some_and(|id| id != self.info().track_id) {
            return Err(Error::Request("track ID does not match the index".into()));
        }
        plan_index(self.0.clone(), req, output_mode(req)?, true, true)
    }
}

fn output_mode(req: &ClipRequest) -> Result<Mode> {
    let mode = req.mode.unwrap_or(if req.output == Format::Mp4 {
        Mode::Exact
    } else {
        Mode::Aligned
    });
    if mode == Mode::Exact && req.output != Format::Mp4 {
        return Err(Error::Request("exact mode requires MP4/M4A output".into()));
    }
    Ok(mode)
}

fn plan_index(
    index: std::sync::Arc<Index>,
    req: &ClipRequest,
    mode: Mode,
    first_part: bool,
    last_part: bool,
) -> Result<ClipPlan> {
    let info = &index.info;
    if matches!(
        (req.output, info.codec),
        (Format::RawAc4, Codec::Eac3) | (Format::RawEc3, Codec::Ac4)
    ) {
        return Err(Error::Request("output would require transcoding".into()));
    }
    let rate = info.sample_rate;
    let start = req.start.samples(rate)?;
    let end = match req.stop {
        Stop::End(v) => v.samples(rate)?,
        Stop::Duration(v) => start.checked_add(v.samples(rate)?).ok_or(Error::Overflow)?,
        Stop::Eof => info.duration_samples,
    };
    if start >= end || end > info.duration_samples {
        return Err(Error::Request(format!(
            "expected 0 <= start < end <= {} samples",
            info.duration_samples
        )));
    }
    let req_span = Span {
        start: start as i64,
        end: end as i64,
    };
    let m = &index.meta;
    if end <= m.leading || (start < m.leading && mode == Mode::Aligned) {
        return Err(Error::Unsupported(
            "empty edit has no physical audio for this selection".into(),
        ));
    }
    let k = index.factor();
    let ticks = |n: u64| {
        n.saturating_sub(m.leading)
            .checked_mul(k)
            .and_then(|t| t.checked_add(m.trim))
            .ok_or(Error::Overflow)
    };
    let a = ticks(start)?;
    let z = ticks(end)?;
    let target = index
        .units
        .partition_point(|u| u.decode_time <= a)
        .saturating_sub(1);
    // Some AC-4 streams need the original priming AU even when the first
    // visible AU is a sync point. Physical output has to expose that history.
    let head = match (first_part, last_part, info.codec) {
        (false, _, _) => Mode::Aligned,
        (true, false, Codec::Ac4) => Mode::Exact,
        _ => mode,
    };
    let (first, basis) = anchor(&index, target, head)?;
    let mut stop = index.units.partition_point(|u| u.decode_time < z);
    if stop <= first {
        return Err(invalid("no audio coverage"));
    }
    if mode == Mode::Exact && !first_part && (start < m.leading || index.ticks(first) != a) {
        return Err(Error::Request(
            "join must start at an independent packet boundary".into(),
        ));
    }
    if mode == Mode::Exact && !last_part && index.ticks(stop) != z {
        return Err(Error::Request("join must end at a packet boundary".into()));
    }
    if mode == Mode::Exact && last_part {
        let extra = u64::from(index.units[stop - 1].latency) * k;
        stop = index
            .units
            .partition_point(|u| u.decode_time < z.saturating_add(extra));
    }
    let copied = Span {
        start: index.pts(first),
        end: index.pts(stop),
    };
    let earlier = (start.max(m.leading) as i64 - copied.start).max(0) as u64;
    let later = (copied.end - req_span.end).max(0) as u64;
    // Treat a return to the first physical AU or presentation zero as
    // a failed trim. Starting in that AU is normal outward rounding.
    // Earlier nonzero access points remain valid, even across many AUs.
    if mode == Mode::Aligned && start > 0 && first < target && (first == 0 || copied.start == 0) {
        return Err(Error::AlignedToStart {
            requested: start,
            aligned: copied.start,
            earlier_samples: earlier,
            sample_rate: rate,
        });
    }
    if let Some(max) = req.max_preroll {
        let limit = max.samples(rate)?;
        if earlier > limit {
            return Err(Error::Preroll {
                needed: earlier,
                limit,
            });
        }
    }
    let mut warnings = info.warnings.clone();
    if mode == Mode::Exact && (earlier > 0 || later > 0) {
        warnings.push(
            "Hidden audio remains recoverable. Playback must honour edits and decode preroll."
                .into(),
        );
    }
    if mode == Mode::Aligned && earlier > 0 {
        warnings.push(format!(
            "Frame alignment moved the start earlier by {:.6} s ({earlier} samples).",
            earlier as f64 / f64::from(rate)
        ));
    }
    if mode == Mode::Aligned && (copied.start < 0 || copied.end > info.duration_samples as i64) {
        warnings.push("Physical cut includes audio outside the original presentation (priming or previously hidden audio).".into());
    }
    if mode == Mode::Aligned && first != 0 {
        warnings.push(
            "Independent entry does not guarantee the original transform history at the boundary."
                .into(),
        );
    }
    if !m.dropped.is_empty() {
        warnings.push(format!(
            "Skipped container metadata: {}",
            m.dropped.join(", ")
        ))
    }
    if req.output != Format::Mp4 && info.format == Format::Mp4 {
        warnings.push(
            "Elementary stream cannot carry MP4 tags, language, track name or presentation edits."
                .into(),
        )
    }
    // Raw streams carry no stts. Their actual duration follows the coded
    // cadence even if a source MP4 used a slightly different time grid.
    let physical_duration = if req.output == Format::Mp4 {
        (index.ticks(stop) - index.ticks(first) + k / 2) / k
    } else {
        let (clock, period) = index.syntax.period()?;
        let denominator = u64::from(clock / rate);
        ((stop - first) as u64 * u64::from(period) + denominator / 2) / denominator
    };
    let (presentation, preroll_samples, postroll_samples, trim, leading, duration_samples) =
        if mode == Mode::Exact {
            (
                req_span,
                earlier,
                later,
                a - index.ticks(first),
                m.leading.saturating_sub(start),
                end - start,
            )
        } else {
            (copied, 0, 0, 0, 0, physical_duration)
        };
    let summary = ClipSummary {
        source: info.clone(),
        mode,
        output: req.output,
        requested: req_span,
        copied,
        presentation,
        preroll_samples,
        postroll_samples,
        duration_samples,
        earlier_samples: earlier,
        later_samples: later,
        first_unit: first,
        unit_count: stop - first,
        basis: basis.into(),
        warnings,
    };
    Ok(ClipPlan {
        index,
        summary,
        trim,
        leading,
    })
}
