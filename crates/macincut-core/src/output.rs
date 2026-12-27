use crate::*;
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};

pub(crate) fn annex_g(w: &mut impl Write, n: u32) -> Result<()> {
    w.write_all(&0xac40u16.to_be_bytes())?;
    if n < 0xffff {
        w.write_all(&(n as u16).to_be_bytes())?
    } else if n <= 0xff_ffff {
        w.write_all(&[255, 255])?;
        w.write_all(&n.to_be_bytes()[1..])?
    } else {
        return Err(invalid("AC-4 packet exceeds Annex G size"));
    }
    Ok(())
}

/// Write to an empty seekable scratch stream, then read it back and compare it
/// with the original. On any error the caller must discard the scratch stream.
pub fn execute<R: Read + Seek, W: Write + Read + Seek>(
    src: &mut R,
    out: &mut W,
    plan: &ClipPlan,
    provider: Option<&dyn ConfigProvider>,
    cb: &mut Monitor<'_>,
) -> Result<ClipReport> {
    if out.seek(SeekFrom::End(0))? != 0 {
        return Err(Error::Request("output stream is not empty".into()));
    }
    let format = plan.summary.output;
    let packets = plan.packets();
    let total = packets.len() as u64;
    tick(cb, Phase::Copy, 0, total)?;
    let entry = if format == Format::Mp4 {
        let entry = plan.mp4_sample_entry(src, provider)?;
        mux::header(out, plan, &entry)?;
        Some(entry)
    } else {
        None
    };
    let mut data = Vec::new();
    let raw_copy = format == Format::RawAc4 && plan.index.info.format == Format::RawAc4;
    {
        let mut w = BufWriter::with_capacity(256 * 1024, &mut *out);
        for (i, p) in packets.iter().enumerate() {
            p.read(src, raw_copy, &mut data)?;
            if !raw_copy && format == Format::RawAc4 {
                annex_g(&mut w, p.size)?
            }
            w.write_all(&data)?;
            tick(cb, Phase::Copy, i as u64 + 1, total)?;
        }
        w.flush()?;
    }
    check(src, out, plan, entry.as_deref(), cb)
}

/// Validate a completed cut against its source and immutable plan.
/// SHA-256 covers the concatenated codec AUs, excluding Annex G transport headers.
pub fn verify<R: Read + Seek, O: Read + Seek>(
    src: &mut R,
    out: &mut O,
    plan: &ClipPlan,
    cb: &mut Monitor<'_>,
) -> Result<ClipReport> {
    check(
        src,
        out,
        plan,
        plan.sample_entry()
            .filter(|_| plan.summary.output == Format::Mp4),
        cb,
    )
}

fn check<R: Read + Seek, O: Read + Seek>(
    src: &mut R,
    out: &mut O,
    plan: &ClipPlan,
    entry: Option<&[u8]>,
    cb: &mut Monitor<'_>,
) -> Result<ClipReport> {
    let dest = index::load(out, None, Phase::CheckContainer, cb)?;
    let expected = plan.packets();
    let mp4 = plan.summary.output == Format::Mp4;
    if dest.info.format != plan.summary.output
        || dest.units.len() != expected.len()
        || dest.syntax != plan.index.syntax
        || dest.info.duration_samples != plan.summary.duration_samples
        || !dest.units[0].independent
    {
        return Err(Error::Verification(
            "codec, packet count or start point changed".into(),
        ));
    }
    if mp4 {
        let a = &plan.index.meta;
        let b = &dest.meta;
        if b.clock != a.clock
            || b.leading != plan.leading
            || b.trim != plan.trim
            || b.visible.is_some() != (plan.summary.mode == Mode::Exact)
        {
            return Err(Error::Verification("presentation timeline changed".into()));
        }
        if entry.is_some_and(|e| e != b.entry)
            || a.tags != b.tags
            || a.track_names != b.track_names
            || (!a.entry.is_empty()
                && (a.handler != b.handler || a.language != b.language || a.elng != b.elng))
            || (a.entry.is_empty() && dest.syntax.check_dsi(&b.dsi, plan.ec3_peak_kbps())?)
        {
            return Err(Error::Verification(
                "track tags or decoder signalling changed".into(),
            ));
        }
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    let mut from = Sha256::new();
    let mut to = Sha256::new();
    let full = dest.info.format == Format::RawAc4 && plan.index.info.format == Format::RawAc4;
    for (i, (p, q)) in expected.iter().zip(&dest.units).enumerate() {
        p.read(src, full, &mut a)?;
        q.read(out, full, &mut b)?;
        if a != b || (mp4 && (p.duration != q.duration || p.independent != q.independent)) {
            return Err(Error::Verification(format!(
                "access unit {i} differs from source"
            )));
        }
        let head = if full { p.head as usize } else { 0 };
        let end = head + p.size as usize;
        from.update(&a[head..end]);
        to.update(&b[head..end]);
        tick(cb, Phase::Compare, i as u64 + 1, expected.len() as u64)?;
    }
    let sum = from.finalize();
    if sum != to.finalize() {
        return Err(Error::Verification("SHA-256 mismatch".into()));
    }
    Ok(ClipReport {
        plan: plan.summary.clone(),
        output_bytes: out.seek(SeekFrom::End(0))?,
        payload_sha256: format!("{sum:x}"),
        verified: true,
    })
}
