use macincut_core::*;
use std::io::Cursor;

struct Config(&'static [u8]);
impl ConfigProvider for Config {
    fn config(&self, _: Codec, _: &[u8]) -> Result<Vec<u8>> {
        Ok(self.0.to_vec())
    }
}

fn dec3(movie: &[u8]) -> usize {
    movie.windows(4).position(|t| t == b"dec3").unwrap() + 4
}

fn set_field(movie: &mut [u8], tag: &[u8; 4], offset: usize, value: u32) {
    let at = movie.windows(4).position(|t| t == tag).unwrap() + offset;
    movie[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

#[test]
fn shortened_final_delta_preserves_eof_but_copies_the_complete_packet() {
    let raw = include_bytes!("fixtures/48000-2ch.ec3");
    let config = Config(&[6, 0, 0x20, 4, 0]);
    let mut aligned = ClipRequest::new(Format::Mp4);
    aligned.mode = Some(Mode::Aligned);
    let movie = |count: usize, delta: u32| {
        let mut src = Cursor::new(&raw[..768 * count]);
        let p = plan(&mut src, &aligned, &mut |_| true).unwrap();
        let mut out = Cursor::new(Vec::new());
        execute(&mut src, &mut out, &p, Some(&config), &mut |_| true).unwrap();
        let mut data = out.into_inner();
        set_field(&mut data, b"stts", 16, delta);
        for (tag, offset) in [(b"mdhd", 32), (b"mvhd", 32), (b"tkhd", 36)] {
            set_field(&mut data, tag, offset, delta * count as u32);
        }
        Cursor::new(data)
    };
    let mut src = movie(1, 384);
    let exact = ClipRequest::new(Format::Mp4);
    let p = plan(&mut src, &exact, &mut |_| true).unwrap();
    assert_eq!(p.summary().duration_samples, 384);
    assert_eq!(p.summary().postroll_samples, 1152);
    assert_eq!(p.packets()[0].duration, 1536);
    let mut out = Cursor::new(Vec::new());
    execute(&mut src, &mut out, &p, None, &mut |_| true).unwrap();
    assert_eq!(
        inspect(&mut out, None, &mut |_| true).unwrap()[0].duration_samples,
        384
    );
    // A generated MP4 must signal its trim via elst, never a shortened stts.
    set_field(out.get_mut(), b"stts", 16, 384);
    set_field(out.get_mut(), b"mdhd", 32, 384);
    assert!(verify(&mut src, &mut out, &p, &mut |_| true).is_err());
    for req in [aligned, ClipRequest::new(Format::RawEc3)] {
        let p = plan(&mut src, &req, &mut |_| true).unwrap();
        assert_eq!(p.summary().duration_samples, 1536);
        assert_eq!(p.summary().later_samples, 1152);
        execute(
            &mut src,
            &mut Cursor::new(Vec::new()),
            &p,
            None,
            &mut |_| true,
        )
        .unwrap();
    }
    for (n, delta) in [(2, 384), (1, 0), (1, 1538)] {
        assert!(inspect(&mut movie(n, delta), None, &mut |_| true).is_err());
    }
}

#[test]
fn carries_service_mode_from_the_stream_and_verifies_it() {
    let vi = include_bytes!("fixtures/service-vi.ec3");
    let hi = include_bytes!("fixtures/service-hi.ec3");
    let config = Config(&[3, 0, 0x20, 4, 0]);
    for (frame, mode) in [(vi, 2), (hi, 3)] {
        let mut src = Cursor::new(frame);
        let plan = plan(&mut src, &ClipRequest::new(Format::Mp4), &mut |_| true).unwrap();
        let mut out = Cursor::new(Vec::new());
        execute(&mut src, &mut out, &plan, Some(&config), &mut |_| true).unwrap();
        let bytes = out.get_mut();
        let pos = dec3(bytes) + 3;
        assert_eq!(bytes[pos], (mode << 4) | 4);
        bytes[pos] = 4;
        assert!(verify(&mut src, &mut out, &plan, &mut |_| true).is_err());
    }
    let mixed = [vi.as_slice(), hi.as_slice()].concat();
    assert!(inspect(&mut Cursor::new(mixed), None, &mut |_| true).is_err());
}

#[test]
fn dec3_peak_covers_only_the_copied_programme_sets() {
    // The provider sees a 550-byte I0+D0 AU. AU 77 needs 556 bytes.
    let config = Config(&[0x04, 0x48, 0x20, 0x0f, 2, 0x40, 1, 16]);
    let mut src = Cursor::new(include_bytes!("fixtures/seek-history.ec3"));
    for (stop, expected) in [(Stop::Eof, 139), (Stop::End(Time::Samples(1)), 138)] {
        let mut request = ClipRequest::new(Format::Mp4);
        request.stop = stop;
        let plan = plan(&mut src, &request, &mut |_| true).unwrap();
        let mut out = Cursor::new(Vec::new());
        execute(&mut src, &mut out, &plan, Some(&config), &mut |_| true).unwrap();
        let bytes = out.get_mut();
        let pos = dec3(bytes);
        assert_eq!(
            u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) >> 3,
            expected
        );
        assert_eq!(&bytes[pos + 2..pos + 8], &config.0[2..]);
        bytes[pos + 1] ^= 8;
        assert!(verify(&mut src, &mut out, &plan, &mut |_| true).is_err());
    }
}
