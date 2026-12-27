use macincut_core::*;
use std::io::Cursor;

#[test]
fn adjacent_ac4_at_a_refresh_rejoins_verbatim_and_counter_gaps_fail() {
    let input = include_bytes!("fixtures/moving.ac4");
    let mut src = Cursor::new(input);
    let mut output = Vec::new();
    let mut join = PacketJoin::default();
    for (a, z) in [(0, 8192), (8192, 20480)] {
        let mut req = ClipRequest::new(Format::RawAc4);
        req.start = Time::Samples(a);
        req.stop = Stop::End(Time::Samples(z));
        let p = plan(&mut src, &req, &mut |_| true).unwrap();
        join.append(&mut src, &p, Some(&mut output), &mut |_| true)
            .unwrap();
    }
    assert_eq!(output, input);
    let p = plan(&mut src, &ClipRequest::new(Format::RawAc4), &mut |_| true).unwrap();
    assert!(join.append(&mut src, &p, None, &mut |_| true).is_err());
}

#[test]
fn mp4_join_keeps_outer_history_and_tail_but_no_hidden_packets_at_the_seam() {
    let movie = include_bytes!("fixtures/moving.mp4");
    let original = include_bytes!("fixtures/moving.ac4");
    let mut src = Cursor::new(movie);
    let mut staged = Cursor::new(Vec::new());
    let mut join = PacketJoin::default();
    for (a, z, last) in [(0, 4800, false), (4800, 16000, true)] {
        let mut req = ClipRequest::new(Format::Mp4);
        req.start = Time::Samples(a);
        req.stop = Stop::End(Time::Samples(z));
        let p = join
            .plan_segment(&mut src, &req, last, &mut |_| true)
            .unwrap();
        assert_eq!(p.media_start_ticks(), if last { 0 } else { 3392 });
        assert_eq!(p.summary().postroll_samples, if last { 1088 } else { 0 });
        join.append(&mut src, &p, Some(&mut staged), &mut |_| true)
            .unwrap();
    }
    let p = join.output_plan(&mut staged, &mut |_| true).unwrap();
    assert_eq!(p.packets().len(), 10);
    assert_eq!(p.summary().duration_samples, 16000);
    assert_eq!(p.media_start_ticks(), 3392);
    let mut expected = macindecode_ac4_bitstream::SyncFrameIter::new(original);
    p.visit_packets(&mut staged, |_, bytes| {
        assert_eq!(bytes, expected.next().unwrap().unwrap().raw_frame);
        Ok(())
    })
    .unwrap();
    assert!(expected.next().is_none());
}

#[test]
fn mp4_join_rejects_interior_trims() {
    let mut src = Cursor::new(include_bytes!("fixtures/moving.mp4"));
    let mut req = ClipRequest::new(Format::Mp4);
    let mut join = PacketJoin::default();
    req.stop = Stop::End(Time::Samples(4799));
    assert!(
        join.plan_segment(&mut src, &req, false, &mut |_| true)
            .is_err()
    );
    req.stop = Stop::End(Time::Samples(4800));
    let first = join
        .plan_segment(&mut src, &req, false, &mut |_| true)
        .unwrap();
    join.append(&mut src, &first, None, &mut |_| true).unwrap();
    req.start = Time::Samples(4801);
    req.stop = Stop::Eof;
    assert!(
        join.plan_segment(&mut src, &req, true, &mut |_| true)
            .is_err()
    );
}
