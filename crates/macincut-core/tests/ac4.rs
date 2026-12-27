use macincut_core::*;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

const MP4: &[u8] = include_bytes!("fixtures/moving.mp4");
const RAW: &[u8] = include_bytes!("fixtures/moving.ac4");
fn at(b: &[u8], name: &[u8; 4]) -> usize {
    b.windows(4).position(|v| v == name).unwrap()
}
fn put(b: &mut [u8], offset: usize, n: u32) {
    b[offset..offset + 4].copy_from_slice(&n.to_be_bytes())
}
fn output(b: &[u8], req: &ClipRequest) -> (Vec<u8>, ClipReport) {
    let mut r = Cursor::new(b);
    let p = plan(&mut r, req, &mut |_| true).unwrap();
    let mut w = Cursor::new(Vec::new());
    let report = execute(&mut r, &mut w, &p, None, &mut |_| true).unwrap();
    (w.into_inner(), report)
}

#[test]
fn preserves_ac41_and_rounds_outwards_in_presentation_time() {
    let mut req = ClipRequest::new(Format::RawAc4);
    assert_eq!(output(RAW, &req).0, RAW);
    req.start = Time::Samples(5040);
    req.stop = Stop::End(Time::Samples(8400));
    let (data, r) = output(MP4, &req);
    assert_eq!(
        r.plan.copied,
        Span {
            start: 4800,
            end: 8896
        }
    );
    assert_eq!((r.plan.earlier_samples, r.plan.later_samples), (240, 496));
    assert!(data.starts_with(&[0xac, 0x40]));
    req.start = Time::Samples(5040 + 3392);
    req.stop = Stop::End(Time::Samples(8400 + 3392));
    let (with_crc, raw) = output(RAW, &req);
    assert!(with_crc.starts_with(&[0xac, 0x41]));
    assert_eq!(r.payload_sha256, raw.payload_sha256);
    let mut damaged = with_crc;
    damaged[21] ^= 4;
    assert!(
        inspect(&mut Cursor::new(damaged), None, &mut |_| true)
            .unwrap_err()
            .to_string()
            .contains("CRC")
    );
}

#[test]
fn rejects_missing_ac4_history_and_midstream_reconfiguration() {
    let frames: Vec<_> = macindecode_ac4_bitstream::SyncFrameIter::new(RAW)
        .map(|f| f.unwrap().raw_frame)
        .collect();
    // Drop AU 2 intact, leaving valid AC41 checksums but no history for AU 3.
    let mut lost = RAW.to_vec();
    let offset = frames[0].len() + frames[1].len() + 12;
    lost.drain(offset..offset + frames[2].len() + 6);
    let err = inspect(&mut Cursor::new(lost), None, &mut |_| true).unwrap_err();
    assert!(err.to_string().contains("sequence discontinuity"));

    let mut changed = MP4.to_vec();
    let second = at(MP4, b"mdat") + 4 + frames[0].len();
    assert_eq!(&changed[second..second + frames[1].len()], frames[1]);
    // Change the A-JOC object count from one to two without changing the
    // sequence, scene type, frame rate or number of presentations.
    changed[second + 9] ^= 0x04;
    let err = inspect(&mut Cursor::new(changed), None, &mut |_| true).unwrap_err();
    assert!(err.to_string().contains("topology changed"));
}

#[test]
fn accepts_ac4_counter_wrap_and_splice_restart() {
    let mut bytes = output(MP4, &ClipRequest::new(Format::RawAc4)).0;
    // The first counter is zero, so the next frame can start at 1020.
    let mut pos = 0;
    for counter in [0u16, 1020, 1, 2] {
        let n = usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        bytes[pos + 4] = (bytes[pos + 4] & 0xc0) | (counter >> 4) as u8;
        bytes[pos + 5] = (bytes[pos + 5] & 0x0f) | ((counter as u8) << 4);
        pos += n + 4;
    }
    bytes.truncate(pos);
    assert_eq!(
        inspect(&mut Cursor::new(bytes), None, &mut |_| true).unwrap()[0].access_units,
        4
    );
}

#[test]
fn independent_syntax_and_sync_table_must_agree() {
    let mut bytes = MP4.to_vec();
    // Remove AU 4 and incorrectly mark dependent AU 3 as a sync point.
    let i = at(MP4, b"stss");
    put(&mut bytes, i + 20, 4);
    let tracks = inspect(&mut Cursor::new(bytes), None, &mut |_| true).unwrap();
    assert_eq!(tracks[0].start_preview, [-3392, -1344, 12992]);
}

#[test]
fn exact_recut_preserves_priming_and_dsi() {
    let mut req = ClipRequest::new(Format::Mp4);
    req.start = Time::Samples(5000);
    req.stop = Stop::End(Time::Samples(16000));
    let (data, report) = output(MP4, &req);
    assert_eq!(report.plan.preroll_samples, 8392);
    assert_eq!(report.plan.first_unit, 0);
    req.start = Time::Samples(10999);
    req.stop = Stop::Eof;
    let (recut, r) = output(&data, &req);
    assert_eq!(r.plan.duration_samples, 1);
    req.start = Time::Samples(15999);
    assert_eq!(output(MP4, &req).0, recut);
    req.max_preroll = Some(Time::Samples(100));
    assert!(matches!(
        plan(&mut Cursor::new(MP4), &req, &mut |_| true),
        Err(Error::Preroll { .. })
    ));
}

#[test]
fn rejects_untrusted_tables_and_non_local_media() {
    for (name, offset, value) in [
        (b"stsz", 12, u32::MAX),
        (b"stco", 12, 24),
        (b"stss", 8, u32::MAX),
        (b"url ", 4, 0),
        (b"elst", 20, 0),
        (b"moov", 0, 0),
    ] {
        let mut b = MP4.to_vec();
        put(&mut b, at(MP4, name) + offset, value);
        assert!(
            inspect(&mut Cursor::new(b), None, &mut |_| true).is_err(),
            "{name:?}"
        );
    }
    for code in [b"moof", b"enca"] {
        let mut b = MP4.to_vec();
        let i = at(&b, if code == b"moof" { b"moov" } else { b"ac-4" });
        b[i..i + 4].copy_from_slice(code);
        assert!(matches!(
            inspect(&mut Cursor::new(b), None, &mut |_| true),
            Err(Error::Unsupported(_))
        ));
    }
}

#[test]
fn verify_rejects_corrupted_output_tables_and_durations() {
    let mut src = Cursor::new(MP4);
    let plan = plan(&mut src, &ClipRequest::new(Format::Mp4), &mut |_| true).unwrap();
    let mut out = Cursor::new(Vec::new());
    execute(&mut src, &mut out, &plan, None, &mut |_| true).unwrap();
    let original = out.into_inner();
    for (name, offset, value) in [
        (b"co64", 8, 0), // leave an offset beyond the declared table
        (b"co64", 8, 2),
        (b"stsc", 16, 11),   // extra sample in the last chunk
        (b"stts", 12, 9999), // excessive final timing run
        (b"stts", 8, 2),
        (b"mvhd", 32, 1), // low words of the version-1 durations
        (b"tkhd", 36, 1),
        (b"stss", 0, u32::from_be_bytes(*b"free")),
    ] {
        let mut corrupt = original.clone();
        put(&mut corrupt, at(&original, name) + offset, value);
        assert!(
            verify(&mut src, &mut Cursor::new(corrupt), &plan, &mut |_| true).is_err(),
            "accepted {name:?} +{offset} = {value}"
        );
    }
}

#[test]
fn explicit_track_selection_and_correct_offsets() {
    let mut b = MP4.to_vec();
    let i = at(MP4, b"trak") - 4;
    let z = at(MP4, b"mdat") - 4;
    let len = z - i;
    put(&mut b, at(MP4, b"stco") + 12, (z + 8 + len) as u32);
    let mut second = b[i..z].to_vec();
    let tk = at(&second, b"tkhd");
    put(&mut second, tk + 16, 7);
    b.splice(z..z, second);
    let moov = at(MP4, b"moov") - 4;
    put(&mut b, moov, (z + len - moov) as u32);
    let mut req = ClipRequest::new(Format::Mp4);
    assert!(
        matches!(plan(&mut Cursor::new(&b),&req,&mut |_|true),Err(Error::Ambiguous(v)) if v==vec![1,7])
    );
    req.track_id = Some(7);
    let (single, r) = output(&b, &req);
    assert_eq!(r.plan.source.track_id, 7);
    assert_eq!(
        inspect(&mut Cursor::new(single), None, &mut |_| true)
            .unwrap()
            .len(),
        1
    );
}

struct FullDisk(Cursor<Vec<u8>>);
impl Read for FullDisk {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}
impl Seek for FullDisk {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}
impl Write for FullDisk {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::StorageFull.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn missing_provider_and_full_disk_never_report_success() {
    let req = ClipRequest::new(Format::Mp4);
    let mut r = Cursor::new(RAW);
    let p = plan(&mut r, &req, &mut |_| true).unwrap();
    assert!(matches!(
        execute(&mut r, &mut Cursor::new(Vec::new()), &p, None, &mut |_| {
            true
        }),
        Err(Error::Config(_))
    ));
    let mut r = Cursor::new(MP4);
    let p = plan(&mut r, &req, &mut |_| true).unwrap();
    assert!(
        matches!(execute(&mut r,&mut FullDisk(Cursor::new(Vec::new())),&p,None,&mut |_|true),Err(Error::Io(e)) if e.kind()==io::ErrorKind::StorageFull)
    );
}

// No sparse disk file is needed. Insert an extended 'free' box before mdat.
struct Large {
    prefix: Vec<u8>,
    body: Vec<u8>,
    offset: u64,
    pos: u64,
}
impl Read for Large {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = if self.pos < self.prefix.len() as u64 {
            (&self.prefix[self.pos as usize..]).read(b)?
        } else if self.pos >= self.offset {
            (&self.body[(self.pos - self.offset) as usize..]).read(b)?
        } else {
            return Err(io::Error::other("unexpected read through a 4 GiB hole"));
        };
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Large {
    fn seek(&mut self, how: SeekFrom) -> io::Result<u64> {
        self.pos = match how {
            SeekFrom::Start(x) => x,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).unwrap(),
            SeekFrom::End(d) => (self.offset + self.body.len() as u64)
                .checked_add_signed(d)
                .unwrap(),
        };
        Ok(self.pos)
    }
}
#[test]
fn co64_over_four_gibibytes() {
    let (b, expected) = output(MP4, &ClipRequest::new(Format::Mp4));
    let mut prefix = b[..at(&b, b"mdat") - 4].to_vec();
    let offset = prefix.len() as u64 + (1u64 << 32);
    let body = b[prefix.len()..].to_vec();
    let i = at(&prefix, b"co64") + 12;
    prefix[i..i + 8].copy_from_slice(&(offset + 16).to_be_bytes());
    prefix.extend(1u32.to_be_bytes());
    prefix.extend(b"free");
    prefix.extend((1u64 << 32).to_be_bytes());
    let mut r = Large {
        prefix,
        body,
        offset,
        pos: 0,
    };
    let p = plan(&mut r, &ClipRequest::new(Format::Mp4), &mut |_| true).unwrap();
    let got = execute(&mut r, &mut Cursor::new(Vec::new()), &p, None, &mut |_| {
        true
    })
    .unwrap();
    assert_eq!(got.payload_sha256, expected.payload_sha256);
}

fn atom(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut b = ((data.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend(tag);
    b.extend(data);
    b
}

#[test]
fn preserves_static_tags_and_track_name_but_skips_gapless_and_lyrics() {
    let mut b = MP4.to_vec();
    let mut list = Vec::new();
    for (tag, value) in [
        (b"\xa9nam", b"SongTitle".as_slice()),
        (b"covr", b"opaqueArtwork"),
        (b"\xa9lyr", b"stale lyrics"),
    ] {
        let mut data = vec![0; 8];
        data.extend(value);
        list.extend(atom(tag, &atom(b"data", &data)));
    }
    list.extend(atom(b"----", &atom(b"name", b"\0\0\0\0iTunSMPB")));
    let mut meta = vec![0; 4];
    meta.extend(atom(b"ilst", &list));
    let global = atom(b"udta", &atom(b"meta", &meta));
    let track = atom(b"udta", &atom(b"name", b"Main Audio"));
    let cursor = at(MP4, b"mdat") - 4;
    let off = track.len() + global.len();
    let trak = at(MP4, b"trak") - 4;
    let moov = at(MP4, b"moov") - 4;
    put(&mut b, at(MP4, b"stco") + 12, (cursor + 8 + off) as u32);
    put(&mut b, trak, (cursor - trak + track.len()) as u32);
    put(&mut b, moov, (cursor - moov + off) as u32);
    b.splice(cursor..cursor, track.into_iter().chain(global));
    let (bytes, report) = output(&b, &ClipRequest::new(Format::Mp4));
    for value in [b"SongTitle".as_slice(), b"opaqueArtwork", b"Main Audio"] {
        assert!(bytes.windows(value.len()).any(|x| x == value))
    }
    for value in [b"stale lyrics".as_slice(), b"iTunSMPB"] {
        assert!(!bytes.windows(value.len()).any(|x| x == value))
    }
    assert!(
        report
            .plan
            .warnings
            .iter()
            .any(|s| s.contains("iTunSMPB") && s.contains("lyr"))
    );
}
