//! Reader for classic, self-contained, single-description audio tracks.
use crate::{
    index::{Builder, Index, Metadata, SampleTiming},
    *,
};
use macindecode_ac4_mp4::{
    self as bmff, BoxIter, Mp4Box, SampleTable, find_box, find_path, parse_header_timing, reader,
};
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

pub(crate) struct Movie {
    bytes: Vec<u8>,
    len: u64,
    media: Vec<Range<u64>>,
}
fn num(b: &[u8], off: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        b.get(off..off + 4)
            .ok_or_else(|| invalid("truncated MP4 field"))?
            .try_into()
            .unwrap(),
    ))
}
fn get<'a>(b: &'a [u8], name: &[u8; 4]) -> Result<&'a [u8]> {
    find_box(b, name)
        .map(|item| item.payload)
        .ok_or_else(|| invalid(format!("missing {}", String::from_utf8_lossy(name))))
}
fn whole<'a>(b: &'a [u8], item: &Mp4Box<'_>) -> &'a [u8] {
    &b[item.offset..item.offset + item.total_len]
}
fn track_id(t: &[u8]) -> Result<u32> {
    let h = get(t, b"tkhd")?;
    match h.first() {
        Some(0) => num(h, 12),
        Some(1) => num(h, 20),
        _ => Err(invalid("invalid tkhd")),
    }
}
fn audio_table(t: &[u8]) -> Option<&[u8]> {
    let mdia = find_box(t, b"mdia")?.payload;
    if find_box(mdia, b"hdlr")?.payload.get(8..12)? != b"soun" {
        return None;
    }
    Some(find_path(mdia, &[*b"minf", *b"stbl"])?.payload)
}
fn samples(stbl: &[u8]) -> Result<&[u8]> {
    get(stbl, b"stsd")?
        .get(8..)
        .ok_or_else(|| invalid("short stsd"))
}

// SampleTable iterates up to stsz.sample_count. Validate declarations it
// needn't consult to yield those samples, including unused final runs.
fn rows<'a, const N: usize>(payload: &'a [u8], name: &[u8; 4]) -> Result<&'a [[u8; N]]> {
    let count = num(payload, 4)? as usize;
    let (entries, tail) = payload[8..].as_chunks::<N>();
    if !tail.is_empty() || entries.len() != count {
        return Err(invalid(format!(
            "invalid {} size",
            String::from_utf8_lossy(name)
        )));
    }
    Ok(entries)
}

fn validate_tables(stbl: &[u8], count: u64) -> Result<u64> {
    let mut sync_count = count; // No stss declares all samples synchronous.
    let mut seen = Vec::new();
    for item in BoxIter::new(stbl) {
        let item = item.map_err(invalid)?;
        let name = &item.box_type;
        match name {
            b"stsd" | b"stsz" | b"stsc" | b"stts" | b"ctts" | b"stss" | b"stco" | b"co64" => {
                if seen.contains(name) {
                    return Err(invalid("duplicate MP4 sample table"));
                }
                seen.push(*name);
            }
            _ => continue,
        }
        let data = item.payload;
        match name {
            b"stsz" => {
                let variable = num(data, 4)? == 0;
                let size = 12 + if variable { count * 4 } else { 0 };
                if data.len() as u64 != size {
                    return Err(invalid("invalid stsz size"));
                }
            }
            b"stts" | b"ctts" => {
                let mut total = 0;
                for row in rows::<8>(data, name)? {
                    let n = num(row, 0)?;
                    if n == 0 {
                        return Err(invalid("empty timing run"));
                    }
                    total += u64::from(n);
                }
                if total != count {
                    return Err(invalid("timing run count disagrees with stsz"));
                }
            }
            b"stss" => {
                let entries = rows::<4>(data, name)?;
                sync_count = entries.len() as u64;
                let mut prev = 0;
                for row in entries {
                    let next = u32::from_be_bytes(*row);
                    if next <= prev || u64::from(next) > count {
                        return Err(invalid("invalid stss index"));
                    }
                    prev = next;
                }
            }
            _ => (),
        }
    }
    let chunks = match (find_box(stbl, b"stco"), find_box(stbl, b"co64")) {
        (Some(t), None) => rows::<4>(t.payload, b"stco")?.len(),
        (None, Some(t)) => rows::<8>(t.payload, b"co64")?.len(),
        _ => return Err(invalid("expected exactly one chunk offset table")),
    };
    // Work backwards so the next first_chunk is known for every stsc run.
    let mut end = chunks as u64 + 1;
    let mut total = 0;
    for row in rows::<12>(get(stbl, b"stsc")?, b"stsc")?.iter().rev() {
        let first = u64::from(num(row, 0)?);
        let per_chunk = u64::from(num(row, 4)?);
        if first == 0 || first >= end || per_chunk == 0 || num(row, 8)? != 1 {
            return Err(invalid("invalid stsc run"));
        }
        total += (end - first) * per_chunk;
        end = first;
    }
    if end != 1 || total != count {
        return Err(invalid("chunk mapping disagrees with stsz"));
    }
    Ok(sync_count)
}

fn track_duration(trak: &[u8]) -> Result<u64> {
    let tkhd = get(trak, b"tkhd")?;
    match tkhd.first() {
        Some(0) => Ok(u64::from(num(tkhd, 20)?)),
        Some(1) => Ok((u64::from(num(tkhd, 28)?) << 32) | u64::from(num(tkhd, 32)?)),
        _ => Err(invalid("invalid tkhd")),
    }
}
impl Movie {
    pub fn read<R: Read + Seek>(r: &mut R) -> Result<Self> {
        let len = r.seek(SeekFrom::End(0))?;
        let mut at = 0;
        let mut media = Vec::new();
        let mut moov = None;
        while at < len {
            r.seek(SeekFrom::Start(at))?;
            let mut h = [0; 8];
            r.read_exact(&mut h)?;
            let (size, head) = match num(&h, 0)? {
                1 => {
                    let mut n = [0; 8];
                    r.read_exact(&mut n)?;
                    (u64::from_be_bytes(n), 16)
                }
                0 => (len - at, 8),
                n => (u64::from(n), 8),
            };
            if size < head || size > len - at {
                return Err(invalid("bad top-level MP4 box length"));
            }
            match &h[4..] {
                b"moof" => return Err(Error::Unsupported("fragmented MP4".into())),
                b"moov" => {
                    if moov.is_some() || size > reader::MAX_METADATA_BYTES as u64 {
                        return Err(invalid("duplicate moov or moov exceeds 64 MiB"));
                    }
                    let mut bytes = vec![0; (size - head) as usize];
                    r.read_exact(&mut bytes)?;
                    if find_box(&bytes, b"mvex").is_some() {
                        return Err(Error::Unsupported("fragmented MP4".into()));
                    }
                    moov = Some(bytes);
                }
                b"mdat" => {
                    if media.len() >= 65536 {
                        return Err(invalid("too many mdat boxes"));
                    }
                    media.push(at + head..at + size);
                }
                _ => (),
            }
            at += size;
        }
        Ok(Self {
            bytes: moov.ok_or_else(|| invalid("no moov"))?,
            len,
            media,
        })
    }
    pub fn ids(&self) -> Result<Vec<u32>> {
        let mut ids = Vec::new();
        let mut encrypted = false;
        for t in BoxIter::new(&self.bytes) {
            let t = t.map_err(invalid)?;
            if !t.is(b"trak") {
                continue;
            }
            let Some(stbl) = audio_table(t.payload) else {
                continue;
            };
            for entry in BoxIter::new(samples(stbl)?) {
                let entry = entry.map_err(invalid)?;
                encrypted |= entry.is(b"enca");
                if !entry.is(b"ac-4") && !entry.is(b"ec-3") {
                    continue;
                }
                let id = track_id(t.payload)?;
                if id == 0 || ids.contains(&id) || ids.len() >= 256 {
                    return Err(invalid(
                        "ambiguous or excessive audio tracks/sample descriptions",
                    ));
                }
                ids.push(id);
                break;
            }
        }
        if encrypted && ids.is_empty() {
            return Err(Error::Unsupported("encrypted audio".into()));
        }
        Ok(ids)
    }
    pub fn index<R: Read + Seek>(
        &self,
        r: &mut R,
        id: u32,
        phase: Phase,
        cb: &mut Monitor<'_>,
    ) -> Result<Index> {
        let trak = BoxIter::new(&self.bytes)
            .flatten()
            .find(|t| t.is(b"trak") && track_id(t.payload).ok() == Some(id))
            .ok_or_else(|| invalid("missing trak"))?
            .payload;
        let stbl = audio_table(trak).ok_or_else(|| invalid("missing audio table"))?;
        let mdia = get(trak, b"mdia")?;
        let dref = find_path(mdia, &[*b"minf", *b"dinf", *b"dref"])
            .ok_or_else(|| invalid("missing data reference"))?;
        let references = dref.payload.get(8..).ok_or_else(|| invalid("short dref"))?;
        let url = BoxIter::new(references)
            .next()
            .ok_or_else(|| invalid("no data reference"))?
            .map_err(invalid)?;
        if !url.is(b"url ") || num(url.payload, 0)? & 1 == 0 {
            return Err(Error::Unsupported("external media reference".into()));
        }
        let entries = samples(stbl)?;
        let entry = BoxIter::new(entries)
            .next()
            .ok_or_else(|| invalid("empty stsd"))?
            .map_err(invalid)?;
        if num(get(stbl, b"stsd")?, 4)? != 1
            || entries.len() != entry.total_len
            || entry.payload.get(6..10) != Some(&[0, 1, 0, 0])
        {
            return Err(Error::Unsupported(
                "requires one local v0 audio sample description".into(),
            ));
        }
        let ac4 = entry.is(b"ac-4");
        if !ac4 && !entry.is(b"ec-3") {
            return Err(invalid("unexpected codec"));
        }
        let rate = num(entry.payload, 24)? >> 16;
        let dsi = get(&entry.payload[28..], if ac4 { b"dac4" } else { b"dec3" })?;
        let movie = parse_header_timing(*b"mvhd", get(&self.bytes, b"mvhd")?).map_err(invalid)?;
        let mdhd = get(mdia, b"mdhd")?;
        let header = parse_header_timing(*b"mdhd", mdhd).map_err(invalid)?;
        let language = (num(mdhd, if mdhd[0] == 1 { 32 } else { 20 })? >> 16) as u16;
        let clock = header.timescale;
        if movie.timescale == 0 || clock == 0 || rate == 0 {
            return Err(invalid("zero MP4 clock"));
        }
        let mut meta = Metadata {
            clock,
            entry: whole(entries, &entry).to_vec(),
            dsi: dsi.to_vec(),
            language,
            handler: get(mdia, b"hdlr")?.to_owned(),
            elng: find_box(mdia, b"elng").map_or_else(Vec::new, |v| v.payload.to_vec()),
            ..Metadata::default()
        };
        if let Some(boxes) = find_box(trak, b"edts") {
            let mut edits = [bmff::EditListEntry {
                segment_duration: 0,
                media_time: 0,
                media_rate: (1, 0),
            }; 8];
            let n =
                bmff::parse_edit_list(get(boxes.payload, b"elst")?, &mut edits).map_err(invalid)?;
            let mut empty = 0u64;
            for edit in &edits[..n] {
                if meta.visible.is_some() || edit.media_rate != (1, 0) {
                    return Err(Error::Unsupported(
                        "requires a single unit-rate media edit with optional leading silence"
                            .into(),
                    ));
                }
                if edit.is_empty_edit() {
                    empty = empty
                        .checked_add(edit.segment_duration)
                        .ok_or(Error::Overflow)?;
                    continue;
                }
                meta.leading =
                    bmff::rescale_u64_round(empty, movie.timescale, rate).map_err(invalid)?;
                meta.trim = u64::try_from(edit.media_time).map_err(invalid)?;
                meta.visible = Some(
                    bmff::rescale_u64_round(edit.segment_duration, movie.timescale, rate)
                        .map_err(invalid)?,
                );
            }
            if n != 0 && meta.visible.is_none() {
                return Err(invalid("only empty edits"));
            }
        }
        // At an integral movie tick the declared edit may round up slightly
        // beyond the final media sample. Never manufacture audio to fill it.
        if let Some(n) = meta.visible {
            let available = header
                .duration
                .checked_sub(meta.trim)
                .ok_or_else(|| invalid("edit outside media"))?;
            let end = bmff::rescale_u64_round(available, clock, rate).map_err(invalid)?;
            if n > end
                && movie.timescale < rate
                && n - end <= u64::from(rate.div_ceil(movie.timescale))
            {
                meta.rounded_end = true;
                meta.visible = Some(end);
            }
        }
        collect_tags(&self.bytes, trak, &mut meta)?;
        let mut b = Builder::new(meta);
        let table = SampleTable::parse(stbl).map_err(invalid)?;
        let mut data = Vec::new();
        let count = u64::from(table.sample_count());
        if count > crate::index::MAX_UNITS as u64 {
            return Err(invalid("excessive sample count"));
        }
        let sync_count = validate_tables(stbl, count)?;
        let mut topology = Default::default();
        for item in table.iter() {
            let p = item.map_err(invalid)?;
            tick(cb, phase, u64::from(p.index), count)?;
            if p.sample_description_index != 1
                || p.decode_time != b.time()
                || i64::try_from(p.decode_time).ok() != Some(p.composition_time)
            {
                return Err(Error::Unsupported(
                    "nonlinear composition or changing sample description".into(),
                ));
            }
            let slot = self.media.partition_point(|m| m.end <= p.offset);
            if self.media.get(slot).is_none_or(|m| {
                p.offset < m.start
                    || p.offset
                        .checked_add(p.size.into())
                        .is_none_or(|end| end > m.end)
            }) {
                return Err(invalid(format!("sample {} outside mdat", p.index)));
            }
            reader::read_access_unit(r, p, self.len, &mut data).map_err(invalid)?;
            let evidence = if ac4 {
                syntax::ac4(&data, &mut topology)
            } else {
                syntax::ec3(&data)
            }
            .map_err(|e| invalid(format!("track {id} AU {}: {e}", p.index)))?;
            if evidence.syntax.rate() != rate {
                return Err(invalid("sample rate disagrees with stsd"));
            }
            b.push(
                evidence,
                p.offset,
                data.len(),
                (0, 0),
                Some(SampleTiming {
                    delta: p.duration,
                    sync: p.is_sync,
                    final_input: phase == Phase::Scan && u64::from(p.index) + 1 == count,
                }),
            )?;
        }
        if b.count() as u64 != count || b.time() != header.duration {
            return Err(invalid("MP4 duration or sample count mismatch"));
        }
        tick(cb, phase, count, count)?;
        let index = b.finish(Format::Mp4, id)?;
        // Independent packets are a subset of declared sync points. An
        // extra declaration would disappear when intersecting with the codec.
        if phase == Phase::CheckContainer && sync_count != index.info.safe_starts as u64 {
            return Err(Error::Verification("invalid output sync points".into()));
        }
        // Source movies can have longer video tracks and a coarse movie
        // clock. Our output has one track and a sample-accurate movie clock.
        if phase == Phase::CheckContainer
            && (movie.timescale != rate
                || movie.duration != index.info.duration_samples
                || track_duration(trak)? != movie.duration
                || BoxIter::new(&self.bytes)
                    .flatten()
                    .filter(|t| t.is(b"trak"))
                    .count()
                    != 1)
        {
            return Err(Error::Verification(
                "movie or track timeline changed".into(),
            ));
        }
        Ok(index)
    }
}

fn collect_tags(moov: &[u8], trak: &[u8], meta: &mut Metadata) -> Result<()> {
    if let Some(udta) = find_box(trak, b"udta") {
        for item in BoxIter::new(udta.payload) {
            let item = item.map_err(invalid)?;
            if item.is(b"name") || item.is(b"\xa9nam") {
                meta.track_names.extend(whole(udta.payload, &item));
            }
        }
        if !meta.track_names.is_empty() {
            meta.names.push("track name".into())
        }
    }
    for src in [moov, trak] {
        if find_path(src, &[*b"udta", *b"chpl"]).is_some()
            || find_path(src, &[*b"tref", *b"chap"]).is_some()
        {
            meta.dropped.push("chapters".into());
        }
        let Some(m) = find_path(src, &[*b"udta", *b"meta"]).or_else(|| find_box(src, b"meta"))
        else {
            continue;
        };
        let Some(list) = m.payload.get(4..).and_then(|data| find_box(data, b"ilst")) else {
            continue;
        };
        for item in BoxIter::new(list.payload) {
            let item = item.map_err(invalid)?;
            if meta.names.len() + meta.dropped.len() > 4096 {
                return Err(invalid("too many tags"));
            }
            let name: String = item.box_type.iter().map(|&v| char::from(v)).collect();
            match &item.box_type {
                b"\xa9nam" | b"\xa9alb" | b"\xa9ART" | b"aART" | b"covr" | b"\xa9day"
                | b"\xa9gen" | b"gnre" | b"cprt" | b"\xa9cpy" | b"trkn" | b"disk" | b"\xa9wrt"
                | b"\xa9cmt" | b"cpil" | b"rtng" | b"labl" | b"\xa9too" => {
                    if find_box(item.payload, b"data").is_some() {
                        meta.tags.extend(whole(list.payload, &item));
                        meta.names.push(name);
                    } else {
                        meta.dropped.push(name)
                    }
                }
                b"----" => meta.dropped.push(
                    find_box(item.payload, b"name")
                        .and_then(|n| n.payload.get(4..))
                        .map_or(name, |x| {
                            String::from_utf8_lossy(&x[..x.len().min(128)]).into_owned()
                        }),
                ),
                _ => meta.dropped.push(name),
            }
        }
    }
    Ok(())
}
