use macincut_core::*;
use std::io::Cursor;

const HISTORY: &[u8] = include_bytes!("fixtures/seek-history.ec3");

#[test]
fn history_before_inherited_matrices_and_overlapping_ramps() {
    for (i, anchor) in [(0, 0), (72, 2), (86, 2), (94, 91)] {
        let mut req = ClipRequest::new(Format::Mp4);
        req.start = Time::Samples(1536 * i + 23);
        req.stop = Stop::Duration(Time::Samples(1));
        let p = plan(&mut Cursor::new(HISTORY), &req, &mut |_| true).unwrap();
        assert_eq!(p.summary().first_unit, anchor);
        assert_eq!(p.summary().duration_samples, 1);
        if i == 72 {
            req.max_preroll = Some(Time::Samples(10000));
            assert!(matches!(
                plan(&mut Cursor::new(HISTORY), &req, &mut |_| true),
                Err(Error::Preroll { .. })
            ));
            req.output = Format::RawEc3;
            req.max_preroll = None;
            let a = plan(&mut Cursor::new(HISTORY), &req, &mut |_| true).unwrap();
            assert_eq!(a.summary().first_unit, 4);
            assert_eq!(a.summary().copied.end, 73 * 1536);
        }
    }
}

#[test]
fn uncertain_offset_binding_needs_original_start_and_flat7_tail() {
    let data = include_bytes!("fixtures/offset-flat7.ec3");
    let mut req = ClipRequest::new(Format::Mp4);
    req.start = Time::Samples(1900);
    req.stop = Stop::End(Time::Samples(2000));
    let p = plan(&mut Cursor::new(data), &req, &mut |_| true).unwrap();
    assert_eq!(p.summary().first_unit, 0);
    assert_eq!(p.packets().len(), 3);
}

#[test]
fn invalid_requests_crc_truncation_and_cancellation() {
    let mut req = ClipRequest::new(Format::RawEc3);
    req.mode = Some(Mode::Exact);
    assert!(matches!(
        plan(&mut Cursor::new(HISTORY), &req, &mut |_| true),
        Err(Error::Request(_))
    ));
    let mut bad = HISTORY.to_vec();
    bad[43] ^= 1;
    assert!(
        inspect(&mut Cursor::new(&bad), None, &mut |_| true)
            .unwrap_err()
            .to_string()
            .contains("CRC")
    );
    assert!(
        inspect(
            &mut Cursor::new(&HISTORY[..HISTORY.len() - 1]),
            None,
            &mut |_| true
        )
        .is_err()
    );
    assert!(matches!(
        inspect(&mut Cursor::new(HISTORY), None, &mut |_| false),
        Err(Error::Cancelled)
    ));
}

#[test]
fn existing_empty_and_media_edits() {
    let data = include_bytes!("fixtures/edited-screen-joc.m4a");
    let mut req = ClipRequest::new(Format::Mp4);
    req.start = Time::Samples(11);
    let p = plan(&mut Cursor::new(data), &req, &mut |_| true).unwrap();
    assert_eq!(
        (p.leading_empty_samples(), p.media_start_ticks()),
        (85, 200)
    );
    assert_eq!(p.summary().duration_samples, 1085);
    assert_eq!(p.packets().len(), 2);
}

#[test]
fn reusable_track_preserves_presentation_clock_and_planner_semantics() {
    let mut reader = Cursor::new(include_bytes!("fixtures/moving.mp4"));
    let tracks = index_tracks(&mut reader, &mut |_| true).unwrap();
    let track = &tracks[0];
    let mut times = Vec::new();
    track
        .visit_packets(&mut reader, |packet, pts, bytes| {
            assert_eq!(packet.size as usize, bytes.len());
            times.push(pts);
            Ok(())
        })
        .unwrap();
    assert_eq!(times[0], -3392);
    assert_eq!(times.len(), track.info().access_units);
    let mut req = ClipRequest::new(Format::Mp4);
    req.track_id = Some(track.info().track_id);
    req.start = Time::Samples(9600);
    req.stop = Stop::End(Time::Samples(14400));
    for mode in [Mode::Exact, Mode::Aligned] {
        req.mode = Some(mode);
        let from_scan = plan(&mut reader, &req, &mut |_| true).unwrap();
        let cached = track.plan(&req).unwrap();
        assert_eq!(cached.summary().copied, from_scan.summary().copied);
        assert_eq!(
            cached.summary().presentation,
            from_scan.summary().presentation
        );
        let mut output = Cursor::new(Vec::new());
        assert!(
            execute(&mut reader, &mut output, &cached, None, &mut |_| true)
                .unwrap()
                .verified
        );
    }
    req.track_id = Some(500);
    assert!(matches!(track.plan(&req), Err(Error::Request(_))));
}

#[test]
fn aligned_warp3_subset_starts_at_requested_packet_and_keeps_binding_distinct() {
    // Six AUs with the full compatibility signature followed by six with
    // just the OAMD and JOC codec-data deviations. Both have the same warp.
    let data = include_bytes!("fixtures/seek-binding-change.ec3");
    let mut src = Cursor::new(data);
    let mut req = ClipRequest::new(Format::RawEc3);
    let both = plan(&mut src, &req, &mut |_| true).unwrap();
    assert_eq!(both.summary().source.safe_starts, 6);
    assert!(both.packets()[6..].iter().all(|p| !p.independent));
    let at = both.packets()[6].offset as usize;
    let mut subset = Cursor::new(&data[at..]);
    let track = index_tracks(&mut subset, &mut |_| true).unwrap().remove(0);
    assert_eq!(track.info().safe_starts, 6);
    assert!(track.info().warnings.iter().any(|w| w.contains("relaxed")));
    req.mode = Some(Mode::Aligned);
    req.start = Time::Samples(4 * 1536 + 960);
    let aligned = track.plan(&req).unwrap();
    assert_eq!(aligned.summary().first_unit, 4);
    assert_eq!(aligned.summary().earlier_samples, 960);
    assert_eq!(
        aligned.summary().presentation,
        Span {
            start: 6144,
            end: 9216
        }
    );
    let mut dst = Cursor::new(Vec::new());
    let report = execute(&mut subset, &mut dst, &aligned, None, &mut |_| true).unwrap();
    assert!(report.verified);
    assert_eq!(dst.into_inner(), data[both.packets()[10].offset as usize..]);

    req.output = Format::Mp4;
    req.mode = Some(Mode::Exact);
    let exact = track.plan(&req).unwrap();
    assert_eq!(exact.summary().first_unit, 1);
    assert_eq!(exact.summary().presentation, exact.summary().requested);
}

#[test]
fn aligned_refuses_a_jump_to_the_origin_but_keeps_normal_rounding() {
    let data = include_bytes!("fixtures/offset-flat7.ec3");
    let mut input = Cursor::new(data);
    let track = index_tracks(&mut input, &mut |_| true).unwrap().remove(0);
    assert_eq!(track.info().safe_starts, 1);
    for output in [Format::Mp4, Format::RawEc3] {
        let mut req = ClipRequest::new(output);
        req.mode = Some(Mode::Aligned);
        for start in [0, 1535] {
            req.start = Time::Samples(start);
            let p = track.plan(&req).unwrap();
            assert_eq!(p.summary().earlier_samples, start);
        }
        req.start = Time::Samples(1900);
        for result in [track.plan(&req), plan(&mut input, &req, &mut |_| true)] {
            assert!(matches!(
                result,
                Err(Error::AlignedToStart {
                    requested: 1900,
                    aligned: 0,
                    earlier_samples: 1900,
                    sample_rate: 48000
                })
            ));
        }
    }
    // Exact MP4 hides the history, so playback still starts at the requested sample.
    let mut req = ClipRequest::new(Format::Mp4);
    req.start = Time::Samples(1900);
    let exact = track.plan(&req).unwrap();
    assert_eq!(exact.summary().presentation.start, 1900);
    assert_eq!(exact.summary().preroll_samples, 1900);

    // A valid earlier refresh must still be used, regardless of the distance.
    let mut req = ClipRequest::new(Format::RawEc3);
    req.start = Time::Samples(72 * 1536 + 23);
    let p = plan(&mut Cursor::new(HISTORY), &req, &mut |_| true).unwrap();
    assert_eq!(p.summary().first_unit, 4);
    assert_eq!(p.summary().earlier_samples, 104471);
    assert!(
        p.summary()
            .warnings
            .iter()
            .any(|s| s.contains("104471 samples"))
    );
}
