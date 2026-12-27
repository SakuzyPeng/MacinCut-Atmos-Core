//! Access-point evidence comes from the packets themselves, not just MP4 flags.
use crate::{Codec, Error, Result, invalid};
use macindecode_ac4_bitstream::{
    BitReader, ReadError, SequenceTransition,
    topology::{Ac4Topology, RandomAccess, ScenePath, TopologyStateMachine},
};
use macindecode_ac4_mp4::{Ac4Dsi, BaseSamplingFrequency, dsi};
use openjoc_container::cmaf::parse_ec3_specific_box;
use openjoc_eac3::{self as ec, StreamType};
use openjoc_emdf::JocValidationProfile;
use openjoc_joc::{FLAT7_QMF_LATENCY_SAMPLES, ParsedJocProof, QMF_ROUNDTRIP_LATENCY_SAMPLES};
use openjoc_oamd::{
    OAMD_PAYLOAD_ID, OamdDecoderConfig, OamdElement, OamdParseProfile, ParsedOamdProof,
};
use openjoc_scene::{
    BindingCodecProfile, DecodedJocBindingFacts, ProgrammeLayout, admit_decoded_joc_binding,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Syntax {
    Ac4 {
        rate: u32,
        index: u8,
        version: u8,
        presentations: u16,
        scene: ScenePath,
    },
    Ec3 {
        rate: u32,
        complexity: Option<u8>,
        acmod: u8,
        lfe: bool,
        deps: u8,
        bsid: u8,
        bsmod: u8,
    },
}
impl Syntax {
    pub fn codec(&self) -> Codec {
        match self {
            Self::Ac4 { .. } => Codec::Ac4,
            Self::Ec3 { .. } => Codec::Eac3,
        }
    }
    pub fn rate(&self) -> u32 {
        match self {
            Self::Ac4 { rate, .. } | Self::Ec3 { rate, .. } => *rate,
        }
    }
    pub fn joc(&self) -> bool {
        matches!(
            self,
            Self::Ec3 {
                complexity: Some(_),
                ..
            }
        )
    }
    pub fn label(&self) -> String {
        match self {
            Self::Ac4 {
                scene: ScenePath::Ajoc,
                ..
            } => "AC-4 A-JOC".into(),
            Self::Ac4 { scene, .. } => format!("AC-4 {scene}"),
            Self::Ec3 {
                complexity: Some(_),
                ..
            } => "E-AC-3 JOC".into(),
            Self::Ec3 { .. } => "E-AC-3".into(),
        }
    }
    // Raw AC-4 uses the precise rational clock. For 29.97 fps this gives
    // 8008 ticks at 240 kHz, without ever accumulating rounded samples.
    pub fn period(&self) -> Result<(u32, u32)> {
        match self {
            Self::Ec3 { rate, .. } => Ok((*rate, 1536)),
            Self::Ac4 { rate, index, .. } => {
                let base = if *rate == 48000 {
                    BaseSamplingFrequency::Hz48000
                } else {
                    BaseSamplingFrequency::Hz44100
                };
                let fps = dsi::frame_rate(base, *index)
                    .ok_or_else(|| invalid("reserved AC-4 frame rate"))?;
                let num = u64::from(*rate) * u64::from(fps.denominator);
                let den = u64::from(fps.numerator);
                let scale = if num.is_multiple_of(den) { 1 } else { 5 };
                if !(num * scale).is_multiple_of(den) {
                    return Err(invalid("invalid AC-4 clock"));
                }
                Ok((*rate * scale as u32, (num * scale / den) as u32))
            }
        }
    }
    pub fn check_dsi(&self, data: &[u8], peak_kbps: Option<u16>) -> Result<bool> {
        let mut missing = false;
        let ok = match self {
            Self::Ac4 {
                rate,
                index,
                version,
                presentations,
                ..
            } => {
                let d = Ac4Dsi::parse(data).map_err(invalid)?;
                d.base_sampling_frequency.hz() == *rate
                    && d.frame_rate_index == *index
                    && d.bitstream_version == *version
                    && d.n_presentations == *presentations
            }
            Self::Ec3 {
                rate,
                complexity,
                acmod,
                lfe,
                deps,
                bsid,
                bsmod,
            } => {
                let mut full = Vec::from(((data.len() + 8) as u32).to_be_bytes());
                full.extend(b"dec3");
                full.extend(data);
                let d = parse_ec3_specific_box(&full).map_err(invalid)?;
                let [i] = d.independent_substreams.as_slice() else {
                    return Err(Error::Unsupported("multiple E-AC-3 programmes".into()));
                };
                missing = complexity.is_some() && !d.flag_ec3_extension_type_a;
                let hz = [48000, 44100, 32000, 0][i.fscod as usize];
                (hz == *rate || (hz == 0 && *rate < 32000))
                    && peak_kbps.is_none_or(|peak| d.data_rate_kbps == peak)
                    && i.acmod == *acmod
                    && i.lfe_on == *lfe
                    && i.bsid == *bsid
                    && i.bsmod == *bsmod
                    && i.dependent_substreams == *deps
                    && (missing
                        || d.flag_ec3_extension_type_a
                            .then_some(d.complexity_index_type_a)
                            == *complexity)
            }
        };
        if !ok {
            return Err(Error::Config(
                "MP4 configuration disagrees with audio or Atmos signalling".into(),
            ));
        }
        Ok(missing)
    }
}

pub(crate) struct Evidence {
    pub syntax: Syntax,
    pub independent: bool,
    pub peak_kbps: u16,
    pub joc: Option<Joc>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    profile: BindingCodecProfile,
    // The player treats a switch between exact and relaxed admission as
    // a binding change, even when the row count and base profile match.
    pub relaxed: bool,
    rows: u8,
    downmix: u8,
}
pub(crate) struct Joc {
    pub seq: u16,
    pub binding: Binding,
    pub refresh: bool,
    pub latency: u16,
}

pub(crate) fn ac4(data: &[u8], state: &mut TopologyStateMachine) -> Result<Evidence> {
    let t = Ac4Topology::parse(data).map_err(invalid)?;
    // The final declared substream must actually fit. Parsing the TOC alone
    // cannot detect a truncated payload in a sample with a valid size field.
    let last = t
        .index_table
        .n_substreams
        .checked_sub(1)
        .ok_or_else(|| invalid("missing AC-4 substream"))?;
    t.substream_payload(data, last).map_err(invalid)?;
    // A single sample description cannot represent a change of object layout
    // or substream routing. The normalized fingerprint excludes per-AU fields.
    let transition = state.observe(&t);
    if transition.config_changed && transition.generation > 1 {
        return Err(Error::Unsupported("AC-4 topology changed".into()));
    }
    if t.toc.sequence_counter > 1020 || transition.sequence == SequenceTransition::SourceChange {
        return Err(invalid(format!(
            "AC-4 sequence discontinuity at counter {}",
            t.toc.sequence_counter
        )));
    }
    let syntax = Syntax::Ac4 {
        rate: t
            .toc
            .base_sampling_frequency_hz()
            .ok_or_else(|| invalid("AC-4 sample rate"))?,
        index: t.toc.frame_rate_index,
        version: u8::try_from(t.toc.bitstream_version).map_err(invalid)?,
        presentations: t.presentations().len() as u16,
        scene: t.scene_path(),
    };
    Ok(Evidence {
        syntax,
        independent: t.random_access() == RandomAccess::Full,
        peak_kbps: 0,
        joc: None,
    })
}

// CRC-16 (x^16 + x^15 + x^2 + 1), zero initial state, MSB first.
const CRC_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut j = 0;
        while j < 8 {
            c = if c & 0x8000 == 0 {
                c << 1
            } else {
                (c << 1) ^ 0x8005
            };
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};
fn crc(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |c, b| {
        (c << 8) ^ CRC_TABLE[usize::from((c >> 8) as u8 ^ b)]
    })
}

// TS 102 366 F.6.2.2. A short-frame AU can contain several successive
// programme sets. Sum simultaneous substreams, then take the busiest set.
fn ec3_peak_kbps(frames: &[ec::SyncframeIndexEntry]) -> Result<u16> {
    let mut peak = 0;
    for set in frames.chunk_by(|_, f| {
        f.header.stream_type == StreamType::Dependent || f.header.substream_id != 0
    }) {
        let h = set[0].header;
        let bytes: u64 = set.iter().map(|f| f.header.frame_size as u64).sum();
        let kbps = (bytes * 8 * u64::from(h.sample_rate)).div_ceil(u64::from(h.samples) * 1000);
        peak = peak.max(kbps);
    }
    u16::try_from(peak).map_err(|_| Error::Overflow)
}

// OpenJOC validates the BSI but exposes bsmod only for legacy AC-3.
// Locate infomdate in independent substream zero (TS 102 366 E.1.2.2).
fn service_mode(
    frame: &[u8],
    bsi: &ec::BitstreamInformation,
) -> std::result::Result<u8, ReadError> {
    if let Some(mode) = bsi.bitstream_mode {
        return Ok(mode);
    }
    fn optional(bits: &mut BitReader<'_>, width: u64) -> std::result::Result<(), ReadError> {
        if bits.read_flag()? {
            bits.skip_bits(width)?;
        }
        Ok(())
    }
    let mut bits = BitReader::new(frame);
    let acmod = bsi.audio_coding_mode;
    bits.skip_bits(45)?; // syncword through bsid
    for _ in 0..if acmod == 0 { 2 } else { 1 } {
        bits.skip_bits(5)?; // dialnorm
        optional(&mut bits, 8)?; // compr
    }
    if bits.read_flag()? {
        // mixmdate
        if acmod > 2 {
            bits.skip_bits(2)?; // dmixmod
            if acmod & 1 != 0 {
                bits.skip_bits(6)?; // center mix levels
            }
            if acmod & 4 != 0 {
                bits.skip_bits(6)?; // surround mix levels
            }
        }
        if bsi.lfe_on {
            optional(&mut bits, 5)?;
        }
        if bsi.header.stream_type == StreamType::Independent {
            optional(&mut bits, 6)?; // pgmscl
            if acmod == 0 {
                optional(&mut bits, 6)?;
            }
            optional(&mut bits, 6)?; // extpgmscl
            match bits.read_bits(2)? {
                1 => bits.skip_bits(5)?,
                2 => bits.skip_bits(12)?,
                3 => {
                    // The byte count includes the five mixdeflen bits.
                    let len = bits.read_bits(5)? + 2;
                    bits.skip_bits(len * 8 - 5)?;
                }
                _ => (),
            }
            if acmod < 2 {
                optional(&mut bits, 14)?; // paninfo
                if acmod == 0 {
                    optional(&mut bits, 14)?;
                }
            }
            if bits.read_flag()? {
                // frmmixcfginfoe
                if bsi.header.audio_blocks == 1 {
                    bits.skip_bits(5)?;
                } else {
                    for _ in 0..bsi.header.audio_blocks {
                        optional(&mut bits, 5)?;
                    }
                }
            }
        }
    }
    Ok(if bits.read_flag()? {
        bits.read_bits(3)? as u8
    } else {
        0
    })
}

pub(crate) fn ec3(data: &[u8]) -> Result<Evidence> {
    if data.len() > ec::GENERAL_MAX_ACCESS_UNIT_BYTES {
        return Err(invalid("E-AC-3 AU exceeds limit"));
    }
    let frames = ec::index_syncframes(data).map_err(invalid)?;
    let units = ec::group_access_units(&frames).map_err(invalid)?;
    let [au] = units.as_slice() else {
        return Err(invalid("expected one six-block E-AC-3 AU per sample"));
    };
    if au.samples != 1536 {
        return Err(invalid("incomplete E-AC-3 AU"));
    }
    ec::validate_short_access_unit_convsync(data, &frames, *au).map_err(invalid)?;
    let peak_kbps = ec3_peak_kbps(&frames)?;
    let first = &frames[0].header;
    let deps = frames
        .iter()
        .skip(1)
        .take_while(|f| f.header.stream_type == StreamType::Dependent)
        .count();
    if first.stream_type == StreamType::LegacyIndependent && deps == 0 {
        return Err(Error::Unsupported("standalone AC-3".into()));
    }
    for f in &frames {
        let b = &data[f.offset..f.offset + f.header.frame_size];
        let w = b.len() / 2;
        if crc(&b[2..]) != 0
            || (f.header.stream_type == StreamType::LegacyIndependent
                && crc(&b[2..2 * (w / 2 + w / 8)]) != 0)
        {
            return Err(invalid(format!("CRC mismatch at syncframe +{}", f.offset)));
        }
    }
    let bsi = ec::parse_bsi(&data[..first.frame_size]).map_err(invalid)?;
    let bsmod = service_mode(&data[..first.frame_size], &bsi).map_err(invalid)?;
    for f in frames
        .iter()
        .skip(1)
        .filter(|f| f.header.stream_type == StreamType::Independent && f.header.substream_id == 0)
    {
        let frame = &data[f.offset..f.offset + f.header.frame_size];
        let info = ec::parse_bsi(frame).map_err(invalid)?;
        if service_mode(frame, &info).map_err(invalid)? != bsmod {
            return Err(Error::Unsupported(
                "E-AC-3 service changed within AU".into(),
            ));
        }
    }
    let ext = ec::extract_joc_addbsi_access_unit(data, &frames, *au).map_err(invalid)?;
    let syntax = Syntax::Ec3 {
        rate: au.sample_rate,
        complexity: ext.map(|e| e.complexity_index),
        acmod: bsi.audio_coding_mode,
        lfe: bsi.lfe_on,
        bsid: first.bitstream_id,
        bsmod,
        deps: deps as u8,
    };
    if ext.is_none() {
        return Ok(Evidence {
            syntax,
            peak_kbps,
            independent: true,
            joc: None,
        });
    }
    // An unfamiliar extension is opaque, not permission to start mid-stream.
    let parsed = ec::parse_joc_access_unit(data, &frames, *au)
        .map_err(invalid)?
        .ok_or_else(|| invalid("JOC signalled without object payload"))?;
    let joc = joc_evidence(&parsed, bsi.lfe_on);
    Ok(Evidence {
        syntax,
        peak_kbps,
        independent: joc.as_ref().is_some_and(|j| j.refresh),
        joc,
    })
}

fn joc_evidence(p: &ec::ParsedJocAccessUnit, lfe: bool) -> Option<Joc> {
    if !lfe || p.sample_rate != 48000 {
        return None;
    }
    let cfg = OamdDecoderConfig::default();
    let (m, oamd, s) = ec::validate_joc_access_unit(p, JocValidationProfile::EtsiStrict)
        .ok()
        .and_then(|m| Some((ParsedOamdProof::parse_with_config(&m.oamd, cfg).ok()?, m)))
        .map(|(o, m)| (m, o, OamdParseProfile::EtsiStrict))
        .or_else(|| {
            let m =
                ec::validate_joc_access_unit(p, JocValidationProfile::ObservedVendorCompat).ok()?;
            let s = OamdParseProfile::ObservedVendorCompat;
            let o = ParsedOamdProof::parse_with_profile(&m.oamd, cfg, s, OAMD_PAYLOAD_ID).ok()?;
            Some((m, o, s))
        })?;
    let o = oamd.parsed();
    let strict =
        crate::binding::classify_binding_codec_profile_for_frame(&m, o, m.validation_profile, s);
    let relaxed = strict == BindingCodecProfile::Unsupported;
    let profile = if relaxed {
        if m.oamd_sample_offset().unwrap_or(0) != 0
            || !crate::binding::admits_relaxed_compat_subset_for_frame(
                &m,
                o,
                m.validation_profile,
                s,
            )
        {
            return None;
        }
        BindingCodecProfile::EAc3JocObservedOrdinaryCompatWarp3
    } else {
        strict
    };
    let proof = ParsedJocProof::parse(&m.joc).ok()?;
    let j = proof.parsed();
    let downmix = j.header.downmix_index;
    let n = j.header.object_count;
    let layout = ProgrammeLayout::from_prefix(&o.prefix).ok()?;
    layout.validate_reconstruction_basis(n as usize).ok()?;
    ec::validate_complexity_index(m.complexity_index, o.prefix.object_count).ok()?;
    let facts = DecodedJocBindingFacts::from_programme_layout_with_profile(
        profile, n as usize, n as usize, &layout,
    );
    admit_decoded_joc_binding(&facts).ok()?;
    let mut objects = o.elements.iter().filter_map(|e| match &e.element {
        OamdElement::Objects(obj) => Some(obj),
        _ => None,
    });
    let obj = objects.next()?;
    let refresh = objects.next().is_none()
        && j.objects.iter().all(|row| row.present)
        && m.oamd_sample_offset().unwrap_or(0) == 0
        && obj.timing.sample_offset == 0
        && matches!(obj.timing.blocks.as_slice(),[b] if b.start_sample==0 && b.ramp_duration<=1536)
        && obj.objects.len() == usize::from(n) + 1
        && obj.objects.iter().all(|updates| updates.len() == 1);
    let latency = if downmix == 1 {
        FLAT7_QMF_LATENCY_SAMPLES
    } else {
        QMF_ROUNDTRIP_LATENCY_SAMPLES
    };
    Some(Joc {
        seq: j.sequence_count,
        binding: Binding {
            profile,
            relaxed,
            rows: n,
            downmix,
        },
        refresh,
        latency: latency as u16,
    })
}
