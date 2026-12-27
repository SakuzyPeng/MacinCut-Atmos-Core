//! Conservative elementary-stream assembly. A join must be decodable
//! without rewriting a sequence counter, checksum, object or matrix.
use crate::{
    ClipPlan, ClipRequest, Codec, Error, Format, Mode, Monitor, Phase, Result, Stop, Time, invalid,
    output, planner, syntax, tick,
};
use macindecode_ac4_bitstream::{
    SequenceTransition,
    topology::{Ac4Topology, ConfigFingerprint},
};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};

#[derive(Default)]
pub struct PacketJoin {
    syntax: Option<syntax::Syntax>,
    ac4: Option<(u16, Box<ConfigFingerprint>)>,
    joc: Option<syntax::Joc>,
    count: usize,
    digest: Sha256,
    output: Option<(Format, Mode)>,
    preroll: u64,
    duration: u64,
    postroll: u64,
}

impl PacketJoin {
    /// Hash of the selected codec payloads, excluding Annex G framing.
    pub fn payload_sha256(&self) -> String {
        format!("{:x}", self.digest.clone().finalize())
    }

    /// Plan the next input. Keep original decoder history at the start and
    /// lookahead at the end of MP4 output, never at an internal join.
    pub fn plan_segment<R: Read + Seek>(
        &self,
        reader: &mut R,
        request: &ClipRequest,
        last: bool,
        cb: &mut Monitor<'_>,
    ) -> Result<ClipPlan> {
        planner::plan_edges(reader, request, self.count == 0, last, cb)
    }

    /// Index the completed elementary stream and compose the outer edit.
    pub fn output_plan<R: Read + Seek>(
        &self,
        stream: &mut R,
        cb: &mut Monitor<'_>,
    ) -> Result<ClipPlan> {
        let (format, mode) = self
            .output
            .ok_or_else(|| Error::Request("empty join".into()))?;
        let mut req = ClipRequest::new(format);
        req.mode = Some(mode);
        if mode == Mode::Exact {
            req.start = Time::Samples(self.preroll);
            req.stop = Stop::Duration(Time::Samples(self.duration));
        }
        let plan = planner::plan(stream, &req, cb)?;
        if plan.packets().len() != self.count || plan.summary().duration_samples != self.duration {
            return Err(Error::Verification(
                "joined timing or packet count changed".into(),
            ));
        }
        Ok(plan)
    }

    /// Append one planned clip to the same scratch stream. On any error,
    /// discard the scratch stream. Pass None for boundary checks only.
    pub fn append<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        plan: &ClipPlan,
        out: Option<&mut dyn Write>,
        cb: &mut Monitor<'_>,
    ) -> Result<()> {
        let info = &plan.summary().source;
        let packets = plan.packets();
        let summary = plan.summary();
        let output = (summary.output, summary.mode);
        if self.output.is_some_and(|previous| previous != output)
            || self.postroll != 0
            || (self.count != 0 && plan.media_start_ticks() != 0)
        {
            return Err(Error::Request(
                "incompatible output mode or hidden audio at join".into(),
            ));
        }
        if plan.leading_empty_samples() != 0
            || !plan.media_start_ticks().is_multiple_of(plan.index.factor())
        {
            return Err(Error::Unsupported(
                "join requires a whole-sample media start without an empty edit".into(),
            ));
        }
        if self.count + packets.len() > crate::index::MAX_UNITS {
            return Err(Error::Unsupported("too many joined access units".into()));
        }
        if self
            .syntax
            .as_ref()
            .is_some_and(|s| *s != plan.index.syntax)
        {
            return Err(Error::Unsupported(
                "incompatible codec configuration at join".into(),
            ));
        }
        let (scale, period) = plan.index.syntax.period()?;
        if packets.iter().any(|p| {
            u64::from(p.duration) * u64::from(scale)
                != u64::from(info.timescale) * u64::from(period)
        }) {
            return Err(Error::Unsupported(
                "packet join requires exact coded cadence".into(),
            ));
        }
        let mut data = Vec::new();
        let first = &packets[0];
        let last = &packets[packets.len() - 1];
        if info.codec == Codec::Ac4 {
            if let Some((counter, fingerprint)) = &self.ac4 {
                first.read(reader, false, &mut data)?;
                let t = Ac4Topology::parse(&data).map_err(invalid)?;
                if t.config_fingerprint() != **fingerprint
                    || t.toc.sequence_transition(Some(*counter)) != SequenceTransition::Continuous
                {
                    return Err(Error::Unsupported(
                        "AC-4 topology or sequence changes at join".into(),
                    ));
                }
            }
            last.read(reader, false, &mut data)?;
            let t = Ac4Topology::parse(&data).map_err(invalid)?;
            self.ac4 = Some((t.toc.sequence_counter, Box::new(t.config_fingerprint())));
        } else if plan.index.syntax.joc() {
            if self.count > 0 {
                first.read(reader, false, &mut data)?;
                let incoming = syntax::ec3(&data)?.joc;
                let valid = self.joc.as_ref().zip(incoming).is_some_and(|(old, new)| {
                    let next = if old.seq == 1023 { 1 } else { old.seq + 1 };
                    new.refresh && new.binding == old.binding && (new.seq == 0 || new.seq == next)
                });
                if !valid {
                    return Err(Error::Unsupported(
                        "unproven JOC refresh, binding or sequence at join".into(),
                    ));
                }
            }
            last.read(reader, false, &mut data)?;
            self.joc = syntax::ec3(&data)?.joc;
        }
        self.syntax = Some(plan.index.syntax.clone());
        self.output = Some(output);
        if self.count == 0 {
            self.preroll = summary.preroll_samples;
        }
        self.duration = self
            .duration
            .checked_add(summary.duration_samples)
            .ok_or(Error::Overflow)?;
        self.postroll = summary.postroll_samples;
        self.count += packets.len();
        if let Some(w) = out {
            plan.write_raw(reader, w, &mut self.digest, cb)?;
        }
        Ok(())
    }
}

impl ClipPlan {
    fn write_raw<R: Read + Seek>(
        &self,
        reader: &mut R,
        mut w: &mut dyn Write,
        digest: &mut Sha256,
        cb: &mut Monitor<'_>,
    ) -> Result<()> {
        let info = &self.summary().source;
        let packets = self.packets();
        let mut data = Vec::new();
        for (i, p) in packets.iter().enumerate() {
            tick(cb, Phase::Copy, i as u64, packets.len() as u64)?;
            p.read(reader, true, &mut data)?;
            if info.codec == Codec::Ac4 && info.format == Format::Mp4 {
                output::annex_g(&mut w, p.size)?;
            }
            w.write_all(&data)?;
            digest.update(&data[p.head as usize..p.head as usize + p.size as usize]);
        }
        tick(cb, Phase::Copy, packets.len() as u64, packets.len() as u64)
    }
}
