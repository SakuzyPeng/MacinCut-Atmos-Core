//! Single-chunk, fast-start ISO BMFF. Build only the header in RAM.
//! All time fields are either sample counts (movie) or original ticks (media).
use crate::*;
use std::io::Write;

const LIMIT: usize = macindecode_ac4_mp4::reader::MAX_METADATA_BYTES;
struct Boxes(Vec<u8>);
impl Boxes {
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b)
    }
    fn zeros(&mut self, n: usize) {
        self.0.resize(self.0.len() + n, 0)
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_be_bytes())
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_be_bytes())
    }
    fn begin(&mut self, typ: &[u8; 4]) -> usize {
        let at = self.0.len();
        self.u32(0);
        self.bytes(typ);
        at
    }
    fn full(&mut self, typ: &[u8; 4], version_flags: u32) -> usize {
        let at = self.begin(typ);
        self.u32(version_flags);
        at
    }
    fn end(&mut self, at: usize) {
        let len = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&len.to_be_bytes())
    }
    fn atom(&mut self, typ: &[u8; 4], data: &[u8]) {
        let at = self.begin(typ);
        self.bytes(data);
        self.end(at)
    }
    fn matrix(&mut self) {
        for n in [65536, 0, 0, 0, 65536, 0, 0, 0, 0x40000000] {
            self.u32(n)
        }
    }
    fn handler(&mut self, kind: &[u8; 4], name: &[u8]) {
        let at = self.full(b"hdlr", 0);
        self.u32(0);
        self.bytes(kind);
        self.zeros(12);
        self.bytes(name);
        self.zeros(1);
        self.end(at)
    }
}

impl ClipPlan {
    pub(crate) fn ec3_peak_kbps(&self) -> Option<u16> {
        (self.index.info.codec == Codec::Eac3)
            .then(|| self.packets().iter().map(|p| p.peak_kbps).max().unwrap())
    }

    /// Full stsd entry for caller-owned muxers. Only raw sources require the provider.
    pub fn mp4_sample_entry<R: std::io::Read + std::io::Seek>(
        &self,
        src: &mut R,
        provider: Option<&dyn ConfigProvider>,
    ) -> Result<Vec<u8>> {
        if let Some(v) = self.sample_entry() {
            return Ok(v.to_vec());
        }
        let provider = provider.ok_or_else(|| {
            Error::Config("raw to MP4 requires the GPAC configuration provider".into())
        })?;
        let mut data = Vec::new();
        self.packets()[0].read(src, true, &mut data)?;
        let info = &self.index.info;
        let mut dsi = provider.config(info.codec, &data)?;
        if dsi.is_empty() || dsi.len() > 1024 * 1024 {
            return Err(Error::Config("invalid decoder configuration size".into()));
        }
        // The provider only saw the first AU. Include all copied audio,
        // including preroll and lookahead, in the 13-bit rate declaration.
        let peak = self.ec3_peak_kbps();
        if let (Some(kbps), syntax::Syntax::Ec3 { bsmod, .. }) = (peak, &self.index.syntax) {
            if kbps > 0x1fff || dsi.len() < 5 {
                return Err(Error::Config("invalid dec3 data rate or size".into()));
            }
            let field = (kbps << 3) | u16::from(dsi[1] & 7);
            dsi[..2].copy_from_slice(&field.to_be_bytes());
            // GPAC can omit the I0 service mode. Keep asvc, acmod and lfeon.
            dsi[3] = (dsi[3] & 0x8f) | (*bsmod << 4);
        }
        if self.index.syntax.check_dsi(&dsi, peak)? {
            return Err(Error::Config("generated dec3 lost JOC signalling".into()));
        }
        let (typ, cfg) = match info.codec {
            Codec::Ac4 => (b"ac-4", b"dac4"),
            Codec::Eac3 => (b"ec-3", b"dec3"),
        };
        let mut b = Boxes(Vec::new());
        let start = b.begin(typ);
        b.zeros(6);
        b.bytes(&1u16.to_be_bytes());
        b.zeros(8);
        b.u32(2 << 16 | 16);
        b.u32(0);
        b.u32(info.sample_rate << 16);
        b.atom(cfg, &dsi);
        b.end(start);
        Ok(b.0)
    }
}

fn sample_table(b: &mut Boxes, packets: &[Packet], entry: &[u8]) -> Result<usize> {
    let stbl = b.begin(b"stbl");
    let stsd = b.full(b"stsd", 0);
    b.u32(1);
    b.bytes(entry);
    b.end(stsd);
    let stts = b.full(b"stts", 0);
    let runs = packets.chunk_by(|a, z| a.duration == z.duration);
    b.u32(runs.clone().count() as u32);
    for run in runs {
        b.u32(run.len() as u32);
        b.u32(run[0].duration)
    }
    b.end(stts);
    let stsc = b.full(b"stsc", 0);
    b.u32(1);
    b.u32(1);
    b.u32(packets.len() as u32);
    b.u32(1);
    b.end(stsc);
    let stsz = b.full(b"stsz", 0);
    let fixed = packets.iter().all(|p| p.size == packets[0].size);
    b.u32(if fixed { packets[0].size } else { 0 });
    b.u32(packets.len() as u32);
    if !fixed {
        for p in packets {
            b.u32(p.size)
        }
    }
    b.end(stsz);
    let co64 = b.full(b"co64", 0);
    b.u32(1);
    let fixup = b.0.len();
    b.u64(0);
    b.end(co64);
    let n = packets.iter().filter(|p| p.independent).count();
    if n != packets.len() {
        let stss = b.full(b"stss", 0);
        b.u32(n as u32);
        for (i, p) in packets.iter().enumerate() {
            if p.independent {
                b.u32(i as u32 + 1)
            }
        }
        b.end(stss);
    }
    b.end(stbl);
    if b.0.len() > LIMIT {
        return Err(invalid("output sample tables exceed budget"));
    }
    Ok(fixup)
}

pub(crate) fn header(w: &mut impl Write, plan: &ClipPlan, entry: &[u8]) -> Result<()> {
    const V1: u32 = 1 << 24;
    let packets = plan.packets();
    let meta = &plan.index.meta;
    let rate = plan.index.info.sample_rate;
    let duration = plan.summary.duration_samples;
    let mut b = Boxes(Vec::new());
    b.atom(b"ftyp", b"isom\0\0\x02\0isomiso6mp42");
    let moov = b.begin(b"moov");
    let mvhd = b.full(b"mvhd", V1);
    b.zeros(16);
    b.u32(rate);
    b.u64(duration);
    b.u32(65536);
    b.u32(1 << 24);
    b.zeros(8);
    b.matrix();
    b.zeros(24);
    b.u32(2);
    b.end(mvhd);
    let trak = b.begin(b"trak");
    let tkhd = b.full(b"tkhd", V1 | 7);
    b.zeros(16);
    b.u32(1);
    b.u32(0);
    b.u64(duration);
    b.zeros(12);
    b.u32(1 << 24);
    b.matrix();
    b.zeros(8);
    b.end(tkhd);
    if plan.summary.mode == Mode::Exact {
        let edts = b.begin(b"edts");
        let elst = b.full(b"elst", V1);
        b.u32(1 + u32::from(plan.leading != 0));
        if plan.leading != 0 {
            b.u64(plan.leading);
            b.u64(u64::MAX);
            b.u32(65536)
        }
        b.u64(duration - plan.leading);
        b.u64(plan.trim);
        b.u32(65536);
        b.end(elst);
        b.end(edts);
    }
    let mdia = b.begin(b"mdia");
    let mdhd = b.full(b"mdhd", V1);
    b.zeros(16);
    b.u32(plan.index.info.timescale);
    b.u64(packets.iter().map(|p| u64::from(p.duration)).sum());
    let language = if meta.entry.is_empty() {
        0x55c4
    } else {
        meta.language
    };
    b.u32(u32::from(language) << 16);
    b.end(mdhd);
    if !meta.elng.is_empty() {
        b.atom(b"elng", &meta.elng)
    }
    if meta.handler.is_empty() {
        b.handler(b"soun", b"SoundHandler")
    } else {
        b.atom(b"hdlr", &meta.handler)
    }
    let minf = b.begin(b"minf");
    b.atom(b"smhd", &[0; 8]);
    let dinf = b.begin(b"dinf");
    let dref = b.full(b"dref", 0);
    b.u32(1);
    b.atom(b"url ", &1u32.to_be_bytes());
    b.end(dref);
    b.end(dinf);
    let fixup = sample_table(&mut b, packets, entry)?;
    b.end(minf);
    b.end(mdia);
    if !meta.track_names.is_empty() {
        b.atom(b"udta", &meta.track_names);
    }
    b.end(trak);
    if !meta.tags.is_empty() {
        let udta = b.begin(b"udta");
        let m = b.full(b"meta", 0);
        b.handler(b"mdir", b"");
        b.atom(b"ilst", &meta.tags);
        b.end(m);
        b.end(udta);
    }
    b.end(moov);
    if b.0.len() - moov > LIMIT {
        return Err(invalid("output moov exceeds 64 MiB"));
    }
    let length: u64 = packets.iter().map(|p| u64::from(p.size)).sum();
    b.u32(1);
    b.bytes(b"mdat");
    b.u64(16 + length);
    let start = b.0.len() as u64;
    b.0[fixup..fixup + 8].copy_from_slice(&start.to_be_bytes());
    w.write_all(&b.0)?;
    Ok(())
}
