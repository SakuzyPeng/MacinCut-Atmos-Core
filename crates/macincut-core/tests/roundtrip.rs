use macincut_core::*;
use std::io::Cursor;

fn run(input: &[u8], req: &ClipRequest) -> (Vec<u8>, ClipReport) {
    let mut src = Cursor::new(input);
    let p = plan(&mut src, req, &mut |_| true).unwrap();
    let mut out = Cursor::new(Vec::new());
    let report = execute(&mut src, &mut out, &p, None, &mut |_| true).unwrap();
    assert!(report.verified);
    assert_eq!(
        verify(&mut src, &mut out, &p, &mut |_| true)
            .unwrap()
            .payload_sha256,
        report.payload_sha256
    );
    (out.into_inner(), report)
}

#[test]
fn compose_edits_repeatedly_to_one_sample() {
    let mut req = ClipRequest::new(Format::Mp4);
    let sample = include_bytes!("fixtures/edited-screen-joc.m4a");
    req.start = Time::Samples(47);
    let (bytes, report) = run(sample, &req);
    assert_eq!(report.plan.duration_samples, 1049);
    req.start = Time::Samples(1048);
    let (one, report) = run(&bytes, &req);
    assert_eq!(report.plan.duration_samples, 1);
    assert_eq!(report.plan.preroll_samples, 1199);
    assert_eq!(report.plan.unit_count, 2);
    let (again, _) = run(&one, &ClipRequest::new(Format::Mp4));
    assert_eq!(again, one);
}
#[test]
fn aligned_raw_and_invalid_output() {
    let src = include_bytes!("fixtures/48000-2ch.ec3");
    let mut req = ClipRequest::new(Format::RawEc3);
    req.start = Time::Samples(1537);
    req.stop = Stop::End(Time::Samples(3073));
    let (mut raw, report) = run(src, &req);
    assert_eq!(raw, &src[768..2304]);
    assert_eq!(report.plan.duration_samples, 3072);
    let mut original = Cursor::new(src);
    let p = plan(&mut original, &req, &mut |_| true).unwrap();
    raw[..768].copy_from_slice(&src[..768]);
    assert!(matches!(
        verify(&mut original, &mut Cursor::new(raw), &p, &mut |_| true),
        Err(Error::Verification(_))
    ));
    assert!(matches!(
        execute(
            &mut original,
            &mut Cursor::new(Vec::new()),
            &p,
            None,
            &mut |p| p.phase != Phase::Copy
        ),
        Err(Error::Cancelled)
    ));
}
#[test]
fn writes_independent_aligned_mp4_and_extracts_raw() {
    let sample = include_bytes!("fixtures/edited-screen-joc.m4a");
    let mut req = ClipRequest::new(Format::Mp4);
    req.mode = Some(Mode::Aligned);
    req.start = Time::Samples(100);
    let (movie, report) = run(sample, &req);
    assert_eq!(
        report.plan.copied,
        Span {
            start: -104,
            end: 1432
        }
    );
    assert!(!movie.windows(4).any(|b| b == b"elst"));
    let (raw, r) = run(&movie, &ClipRequest::new(Format::RawEc3));
    assert_eq!(r.payload_sha256, report.payload_sha256);
    assert!(raw.starts_with(&[11, 119]));
}
