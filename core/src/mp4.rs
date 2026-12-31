//! MP4 propio: escribe los paquetes tal como salen de la gráfica, sin recomprimir. H.264 o HEVC, y las pistas AAC que haga falta.
use crate::{Packet, SECOND};
use std::io::{self, Read, Seek, SeekFrom, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

#[derive(Clone, Debug)]
pub enum Track {
    /// `headers`: los NAL SPS/PPS(/VPS) en Annex B
    Video { codec: VideoCodec, width: u32, height: u32, headers: Vec<u8> },
    Aac { rate: u32, channels: u16, bitrate: u32, asc: Vec<u8>, name: String },
    /// Pista de otro MP4, copiada sin tocar: `stsd` es el contenido de esa caja; `tick`, lo que dura un bloque de sonido
    Copy { stsd: Vec<u8>, scale: u32, width: u32, height: u32, tick: u32, name: String },
}

struct Sample {
    offset: u64,
    size: u32,
    pts: i64,
    key: bool,
}

pub struct Writer<W: Write + Seek> {
    w: W,
    pos: u64,
    tracks: Vec<(Track, Vec<Sample>)>,
}

/// Separa un flujo Annex B en sus NAL (sin el código de inicio).
pub fn nals(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).copied().unwrap_or(d.len());
        while end > s + 3 && d[end - 1] == 0 {
            end -= 1;
        }
        if end > s + 3 {
            out.push(&d[s + 3..end]);
        }
    }
    out
}

fn nal_type(c: VideoCodec, n: &[u8]) -> u8 {
    match c {
        VideoCodec::H264 => n[0] & 0x1f,
        VideoCodec::Hevc => (n[0] >> 1) & 0x3f,
    }
}

fn is_header(c: VideoCodec, n: &[u8]) -> bool {
    match c {
        VideoCodec::H264 => matches!(nal_type(c, n), 7 | 8),
        VideoCodec::Hevc => matches!(nal_type(c, n), 32..=34),
    }
}

/// SPS/PPS/VPS de un fotograma clave, para `Track::Video::headers`. Vacío si faltan.
pub fn headers(c: VideoCodec, d: &[u8]) -> Vec<u8> {
    let l: Vec<_> = nals(d).into_iter().filter(|n| is_header(c, n)).collect();
    let need = if c == VideoCodec::H264 { 2 } else { 3 };
    if l.len() < need {
        return Vec::new();
    }
    l.iter().flat_map(|n| [&[0, 0, 0, 1][..], n].concat()).collect()
}

fn bx(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let n: usize = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut v = Vec::with_capacity(n);
    v.extend((n as u32).to_be_bytes());
    v.extend(name);
    for p in parts {
        v.extend(*p);
    }
    v
}

fn be(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn avcc(h: &[u8]) -> Vec<u8> {
    let l = nals(h);
    let of = |t: u8| l.iter().filter(move |n| n[0] & 0x1f == t).collect::<Vec<_>>();
    let (sps, pps) = (of(7), of(8));
    let mut v = vec![1, sps[0][1], sps[0][2], sps[0][3], 0xff, 0xe0 | sps.len() as u8];
    for s in &sps {
        v.extend((s.len() as u16).to_be_bytes());
        v.extend(**s);
    }
    v.push(pps.len() as u8);
    for s in &pps {
        v.extend((s.len() as u16).to_be_bytes());
        v.extend(**s);
    }
    if matches!(sps[0][1], 100 | 110 | 122 | 144) {
        v.extend([0xfc | 1, 0xf8, 0xf8, 0]); // 4:2:0, 8 bits
    }
    v
}

fn hvcc(h: &[u8]) -> Vec<u8> {
    let l = nals(h);
    let sps = l.iter().find(|n| (n[0] >> 1) & 0x3f == 33).expect("hay SPS");
    // perfil y nivel: 12 bytes tras la cabecera del SPS, sin los bytes de emulación
    let (mut rb, mut zeros) = (Vec::new(), 0);
    for &b in &sps[2..] {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rb.push(b);
    }
    let mut v = vec![1];
    v.extend(&rb[1..13]);
    v.extend([0xf0, 0, 0xfc, 0xfc | 1, 0xf8, 0xf8, 0, 0]);
    let sublayers = ((rb[0] >> 1) & 7) + 1;
    v.push((sublayers << 3) | ((rb[0] & 1) << 2) | 3);
    v.push(3);
    for t in 32..=34u8 {
        let g: Vec<_> = l.iter().filter(|n| (n[0] >> 1) & 0x3f == t).collect();
        v.push(0x80 | t);
        v.extend((g.len() as u16).to_be_bytes());
        for n in g {
            v.extend((n.len() as u16).to_be_bytes());
            v.extend(*n);
        }
    }
    v
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag, 0x80, 0x80, 0x80, body.len() as u8];
    v.extend(body);
    v
}

fn stsd(t: &Track) -> Vec<u8> {
    let entry = match t {
        Track::Copy { stsd, .. } => return bx(b"stsd", &[stsd]),
        Track::Video { codec, width, height, headers } => {
            let mut e = vec![0u8; 78];
            e[7] = 1;
            e[24..26].copy_from_slice(&(*width as u16).to_be_bytes());
            e[26..28].copy_from_slice(&(*height as u16).to_be_bytes());
            e[28..36].copy_from_slice(&be(&[0x0048_0000, 0x0048_0000]));
            e[41] = 1;
            e[75] = 24;
            e[76] = 0xff;
            e[77] = 0xff;
            let colr = bx(b"colr", &[b"nclx", &[0, 1, 0, 1, 0, 1, 0]]); // BT.709, rango limitado
            match codec {
                VideoCodec::H264 => bx(b"avc1", &[&e, &bx(b"avcC", &[&avcc(headers)]), &colr]),
                VideoCodec::Hevc => bx(b"hvc1", &[&e, &bx(b"hvcC", &[&hvcc(headers)]), &colr]),
            }
        }
        Track::Aac { rate, channels, bitrate, asc, .. } => {
            let mut e = vec![0u8; 28];
            e[7] = 1;
            e[16..18].copy_from_slice(&channels.to_be_bytes());
            e[19] = 16;
            e[24..28].copy_from_slice(&(rate << 16).to_be_bytes());
            let mut dc = vec![0x40, 0x15, 0, 0, 0];
            dc.extend(be(&[*bitrate, *bitrate]));
            dc.extend(descriptor(5, asc));
            let mut es = vec![0, 0, 0];
            es.extend(descriptor(4, &dc));
            es.extend(descriptor(6, &[2]));
            bx(b"mp4a", &[&e, &bx(b"esds", &[&[0; 4], &descriptor(3, &es)])])
        }
    };
    bx(b"stsd", &[&be(&[0, 1]), &entry])
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
const VIDEO_SCALE: u32 = 90_000;
/// Lo que ocupa la caja ftyp: detrás va mdat
const FTYP: u64 = 28;

impl<W: Write + Seek> Writer<W> {
    pub fn new(mut w: W, tracks: Vec<Track>) -> io::Result<Self> {
        let f = bx(b"ftyp", &[b"isom", &be(&[0x200]), b"isomiso2mp41"]);
        debug_assert_eq!(f.len() as u64, FTYP);
        w.write_all(&f)?;
        w.write_all(&be(&[1]))?;
        w.write_all(b"mdat")?;
        w.write_all(&[0; 8])?;
        Ok(Writer { w, pos: f.len() as u64 + 16, tracks: tracks.into_iter().map(|t| (t, Vec::new())).collect() })
    }

    pub fn write(&mut self, track: usize, p: &Packet) -> io::Result<()> {
        let (t, samples) = &mut self.tracks[track];
        let mut size = 0u32;
        if let Track::Video { codec, .. } = t {
            for n in nals(&p.data) {
                let aud = nal_type(*codec, n) == if *codec == VideoCodec::H264 { 9 } else { 35 };
                if aud || is_header(*codec, n) {
                    continue; // van en la cabecera del archivo
                }
                self.w.write_all(&(n.len() as u32).to_be_bytes())?;
                self.w.write_all(n)?;
                size += 4 + n.len() as u32;
            }
        } else {
            self.w.write_all(&p.data)?;
            size = p.data.len() as u32;
        }
        samples.push(Sample { offset: self.pos, size, pts: p.pts, key: p.key });
        self.pos += size as u64;
        Ok(())
    }

    /// Cierra el archivo. `end`: hasta cuándo se ve el último fotograma.
    pub fn finish(mut self, end: i64) -> io::Result<W> {
        let t0 = self.tracks[0].1.first().map_or(0, |s| s.pts);
        let total_ms = ((end - t0).max(0) / (SECOND / 1000)) as u32;
        let mut traks = Vec::new();
        for (i, (t, s)) in self.tracks.iter().enumerate() {
            if !s.is_empty() {
                traks.extend(trak(i as u32 + 1, t, s, t0, end, total_ms));
            }
        }
        let mvhd = bx(
            b"mvhd",
            &[&be(&[0, 0, 0, 1000, total_ms, 0x10000, 0x0100_0000, 0, 0]), &be(&MATRIX), &[0; 24], &be(&[self.tracks.len() as u32 + 1])],
        );
        self.w.write_all(&bx(b"moov", &[&mvhd, &traks]))?;
        self.w.seek(SeekFrom::Start(FTYP + 8))?;
        self.w.write_all(&(self.pos - FTYP).to_be_bytes())?;
        self.w.seek(SeekFrom::End(0))?;
        self.w.flush()?;
        Ok(self.w)
    }
}

fn trak(id: u32, t: &Track, s: &[Sample], t0: i64, end: i64, total_ms: u32) -> Vec<u8> {
    let (scale, w, h) = match t {
        Track::Video { width, height, .. } => (VIDEO_SCALE, *width, *height),
        Track::Aac { rate, .. } => (*rate, 0, 0),
        Track::Copy { scale, width, height, .. } => (*scale, *width, *height),
    };
    let tick = if let Track::Copy { tick, .. } = t { *tick } else { 1024 };
    let video = w > 0;
    let at = |pts: i64| (((pts - s[0].pts) as i128 * scale as i128 + SECOND as i128 / 2) / SECOND as i128) as i64;
    // duraciones: la diferencia de tiempos absolutos, para que el redondeo no se acumule
    let mut stts: Vec<(u32, u32)> = Vec::new();
    for i in 0..s.len() {
        let d = if !video {
            tick
        } else if i + 1 < s.len() {
            (at(s[i + 1].pts) - at(s[i].pts)).max(1) as u32
        } else {
            (at(end) - at(s[i].pts)).max(1) as u32
        };
        match stts.last_mut() {
            Some(l) if l.1 == d => l.0 += 1,
            _ => stts.push((1, d)),
        }
    }
    let dur: u64 = stts.iter().map(|x| x.0 as u64 * x.1 as u64).sum();
    let mut tab = be(&[0, stts.len() as u32]);
    tab.extend(stts.iter().flat_map(|x| be(&[x.0, x.1])));
    let mut stbl = vec![stsd(t), bx(b"stts", &[&tab])];
    if video {
        let k: Vec<u32> = s.iter().enumerate().filter(|x| x.1.key).map(|x| x.0 as u32 + 1).collect();
        stbl.push(bx(b"stss", &[&be(&[0, k.len() as u32]), &be(&k)]));
    }
    stbl.push(bx(b"stsc", &[&be(&[0, 1, 1, 1, 1])]));
    let sizes: Vec<u32> = s.iter().map(|x| x.size).collect();
    stbl.push(bx(b"stsz", &[&be(&[0, 0, s.len() as u32]), &be(&sizes)]));
    let off: Vec<u8> = s.iter().flat_map(|x| x.offset.to_be_bytes()).collect();
    stbl.push(bx(b"co64", &[&be(&[0, s.len() as u32]), &off]));

    // el sonido nunca empieza justo con el primer fotograma: se corrige aquí para que no se desincronice
    let gap = s[0].pts - t0;
    let edits = if gap > 0 {
        let ms = (gap / (SECOND / 1000)) as u32;
        be(&[0, 2, ms, u32::MAX, 0x10000, total_ms.saturating_sub(ms), 0, 0x10000])
    } else {
        be(&[0, 1, total_ms, (-gap as i128 * scale as i128 / SECOND as i128) as u32, 0x10000])
    };
    let tkhd = bx(
        b"tkhd",
        &[&be(&[if video || id == 2 { 3 } else { 2 }, 0, 0, id, 0, total_ms, 0, 0, if video { 0 } else { 1 }, if video { 0 } else { 0x0100_0000 }]), &be(&MATRIX), &be(&[w << 16, h << 16])],
    );
    let mdhd = bx(b"mdhd", &[&be(&[0x0100_0000, 0, 0, 0, 0, scale]), &dur.to_be_bytes(), &be(&[0x55c4_0000])]);
    let name = match t {
        Track::Video { .. } => "Video",
        Track::Aac { name, .. } | Track::Copy { name, .. } => name,
    };
    let (kind, mhd) = if video { (b"vide", bx(b"vmhd", &[&be(&[1, 0, 0])])) } else { (b"soun", bx(b"smhd", &[&be(&[0, 0])])) };
    let hdlr = bx(b"hdlr", &[&be(&[0, 0]), kind, &[0; 12], name.as_bytes(), &[0]]);
    let dinf = bx(b"dinf", &[&bx(b"dref", &[&be(&[0, 1]), &bx(b"url ", &[&be(&[1])])])]);
    let minf = bx(b"minf", &[&mhd, &dinf, &bx(b"stbl", &[&stbl.concat()])]);
    bx(b"trak", &[&tkhd, &bx(b"edts", &[&bx(b"elst", &[&edits])]), &bx(b"mdia", &[&mdhd, &hdlr, &minf])])
}

/// Duración en segundos, leyendo solo las cabeceras. None si el archivo está a medias o no es un MP4.
pub fn duration<R: Read + Seek>(r: &mut R) -> Option<f32> {
    let size = r.seek(SeekFrom::End(0)).ok()?;
    // (posición, final) de la caja que se está recorriendo: primero el archivo, luego moov
    let (mut at, mut end) = (0u64, size);
    while at + 8 <= end {
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 16];
        r.read_exact(&mut h[..8]).ok()?;
        let (mut n, mut head) = (u32::from_be_bytes(h[..4].try_into().unwrap()) as u64, 8);
        if n == 1 {
            r.read_exact(&mut h[8..]).ok()?;
            (n, head) = (u64::from_be_bytes(h[8..].try_into().unwrap()), 16);
        } else if n == 0 {
            n = end - at;
        }
        if n < head || at.saturating_add(n) > size {
            return None; // cortado a medias
        }
        match &h[4..8] {
            b"moov" => {
                end = end.min(at.saturating_add(n));
                at += head;
                continue;
            }
            b"mvhd" => {
                let mut b = [0u8; 32];
                r.read_exact(&mut b).ok()?;
                let u = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64;
                let (scale, d) = if b[0] == 1 { (u(20), u(24) << 32 | u(28)) } else { (u(12), u(16)) };
                return (scale > 0).then(|| (d as f64 / scale as f64) as f32);
            }
            _ => at = at.checked_add(n)?,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn splits_nals_with_both_start_codes() {
        let d = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9];
        let n = nals(&d);
        assert_eq!(n, vec![&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 9]]);
    }

    #[test]
    fn headers_need_all_parts() {
        assert!(headers(VideoCodec::H264, &[0, 0, 1, 0x67, 1, 2, 3]).is_empty());
        assert!(!headers(VideoCodec::H264, &[0, 0, 1, 0x67, 1, 2, 3, 0, 0, 1, 0x68, 1]).is_empty());
    }

    fn find(d: &[u8], n: &[u8]) -> usize {
        d.windows(n.len()).position(|w| w == n).unwrap()
    }

    #[test]
    fn boxes_add_up() {
        let h = [0, 0, 1, 0x67, 66, 0, 30, 1, 0, 0, 1, 0x68, 1, 2];
        let mut w = Writer::new(
            Cursor::new(Vec::new()),
            vec![
                Track::Video { codec: VideoCodec::H264, width: 64, height: 32, headers: h.to_vec() },
                Track::Aac { rate: 48000, channels: 2, bitrate: 192_000, asc: vec![0x11, 0x90], name: "PC".into() },
            ],
        )
        .unwrap();
        for i in 0..5i64 {
            w.write(0, &Packet { data: vec![0, 0, 1, 0x65, 1, 2, 3].into(), pts: 77 + i * SECOND / 30, key: i == 0 }).unwrap();
            w.write(1, &Packet { data: vec![9; 10].into(), pts: i * 1024 * SECOND / 48000, key: true }).unwrap();
        }
        let d = w.finish(77 + SECOND / 6).unwrap().into_inner();
        assert_eq!(duration(&mut Cursor::new(&d)), Some(0.166));
        assert_eq!(duration(&mut Cursor::new(&d[..d.len() / 2])), None);
        assert_eq!(duration(&mut Cursor::new(b"esto no es un video, ni de lejos")), None);
        // las cajas de primer nivel cubren el archivo exacto
        let (mut p, mut names) = (0usize, vec![]);
        while p < d.len() {
            let mut n = u32::from_be_bytes(d[p..p + 4].try_into().unwrap()) as usize;
            names.push(String::from_utf8_lossy(&d[p + 4..p + 8]).to_string());
            if n == 1 {
                n = u64::from_be_bytes(d[p + 8..p + 16].try_into().unwrap()) as usize;
            }
            p += n;
        }
        assert_eq!(p, d.len());
        assert_eq!(names, ["ftyp", "mdat", "moov"]);
        // el primer desplazamiento apunta al primer NAL con su tamaño delante
        let c = find(&d, b"co64");
        let off = u64::from_be_bytes(d[c + 12..c + 20].try_into().unwrap()) as usize;
        assert_eq!(&d[off..off + 8], &[0, 0, 0, 4, 0x65, 1, 2, 3]);
    }
}
