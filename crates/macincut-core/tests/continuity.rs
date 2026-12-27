//! Independent OpenJOC reconstruction, including the synthesis tail. Decode a
//! cold copy of the planned AUs, never a saved state from the original pass.
use macincut_core::*;
use openjoc_container::RawEac3AccessUnitReader;
use openjoc_eac3::{
    DynamicRangeControl, InternalBasePolicy, JocAccessUnitPcmDecoder, MAX_SYNCFRAME_BYTES,
    extract_joc_access_unit,
};
use openjoc_joc::{AlignedReconstructionOutput, ReconstructionOutputTimeline};
use openjoc_scene::{
    JocFrameInput, MetadataUpdate, PayloadDecoder, PayloadDecoderConfig, metadata_updates_for_frame,
};
use std::io::Cursor;

struct Decoded {
    audio: Vec<AlignedReconstructionOutput>,
    events: Vec<Vec<MetadataUpdate>>,
}
fn decode(raw: &[u8]) -> Decoded {
    let mut seed = 0x6d2b79f5u32;
    let dither: Vec<_> = (0..32768)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (f64::from(seed) / f64::from(u32::MAX) - 0.5) * 0.5
        })
        .collect();
    let mut reader = RawEac3AccessUnitReader::new(raw, MAX_SYNCFRAME_BYTES);
    let mut pcm = JocAccessUnitPcmDecoder::new();
    let mut decoder = PayloadDecoder::streaming(PayloadDecoderConfig {
        reference_screen: None,
        oamd: Default::default(),
    });
    let mut timeline = ReconstructionOutputTimeline::new();
    let mut data = Decoded {
        audio: Vec::new(),
        events: Vec::new(),
    };
    let policy = InternalBasePolicy::DynamicRange(DynamicRangeControl::Disabled);
    while let Some(au) = reader.next_access_unit().unwrap() {
        let planes = pcm
            .decode_pcm_planes_with_policy(&au.bytes, &au.frames, au.unit, &dither, policy)
            .unwrap();
        let base = &planes.joc_input_pcm.channels;
        let lfe = planes.compatibility_pcm.lfe.as_deref();
        let m = extract_joc_access_unit(&au.bytes, &au.frames, au.unit)
            .unwrap()
            .unwrap();
        let i = data.events.len() as u64;
        let f = decoder
            .decode_frame(JocFrameInput {
                sample_rate: 48000,
                downmix_pcm: base,
                base_lfe_pcm: lfe,
                joc_payload: &m.joc,
                oamd_payload: &m.oamd,
                frame_index: i,
            })
            .unwrap();
        assert!(f.admitted_decoded_joc_binding().is_some());
        data.events
            .push(metadata_updates_for_frame(&f.oamd, 0, None).unwrap());
        timeline.set_flat7_qmf(f.uses_flat7_qmf()).unwrap();
        data.audio.extend(
            timeline
                .push_frame(
                    i,
                    48000,
                    1536 * i,
                    1536 * (i + 1),
                    base,
                    &f.decoded.reconstruction_basis,
                    lfe,
                    false,
                )
                .unwrap(),
        );
    }
    let (_, tail) = decoder.finish_streaming_with_reconstruction_tail().unwrap();
    data.audio.extend(timeline.finish(&tail).unwrap());
    data
}

// The 96-unit synthetic stream uses one fixed sample description. GPAC itself
// is exercised separately by the packaged CLI smoke suite.
struct History;
impl ConfigProvider for History {
    fn config(&self, _: Codec, _: &[u8]) -> Result<Vec<u8>> {
        Ok(vec![4, 80, 32, 15, 2, 64, 1, 16])
    }
}

#[test]
fn independent_decodes_match_objects_lfe_gains_positions_and_ramps() {
    let src = include_bytes!("fixtures/seek-history.ec3");
    let reference = decode(src);
    assert_eq!(reference.audio.len(), 96);
    assert!(reference.events[80].iter().any(|e| e.ramp_duration == 2048));
    assert!(
        reference.events[72]
            .iter()
            .zip(&reference.events[73])
            .any(|(a, b)| a.position != b.position)
    );
    for (a, z) in [
        (72 * 1536 + 101, 87 * 1536 + 1431),
        (94 * 1536 + 11, 96 * 1536),
    ] {
        let mut request = ClipRequest::new(Format::Mp4);
        request.start = Time::Samples(a);
        request.stop = Stop::End(Time::Samples(z));
        let mut input = Cursor::new(src);
        let p = plan(&mut input, &request, &mut |_| true).unwrap();
        let mut out = Cursor::new(Vec::new());
        execute(&mut input, &mut out, &p, Some(&History), &mut |_| true).unwrap();
        // Read the emitted mdat directly so no second planner can shorten its preroll.
        let bytes = out.into_inner();
        let start = bytes.windows(4).position(|v| v == b"mdat").unwrap() + 12;
        let cold = decode(&bytes[start..]);
        let first = p.summary().first_unit;
        assert_ne!(first, 0);
        let mut compared = 0;
        for i in a as usize / 1536..(z as usize).div_ceil(1536) {
            let j = i - first;
            // Include the previous two AU updates, which define the entry
            // gain and position even when an interpolation crosses the cut.
            assert_eq!(cold.events[j - 2..=j], reference.events[i - 2..=i]);
            let range = (a as usize).saturating_sub(i * 1536)..(z as usize - i * 1536).min(1536);
            let x = &reference.audio[i];
            let y = &cold.audio[j];
            assert_eq!(
                x.reconstruction_basis.rows.len(),
                y.reconstruction_basis.rows.len()
            );
            for (k, (left, right)) in x
                .reconstruction_basis
                .rows
                .iter()
                .zip(&y.reconstruction_basis.rows)
                .enumerate()
            {
                assert!(
                    left[range.clone()] == right[range.clone()],
                    "object {k}, source AU {i}"
                );
            }
            assert_eq!(
                x.lfe_pcm.as_ref().unwrap()[range.clone()],
                y.lfe_pcm.as_ref().unwrap()[range.clone()]
            );
            compared += range.len();
        }
        assert_eq!(compared, (z - a) as usize);
    }
}
