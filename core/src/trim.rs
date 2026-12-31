//! Recorta un MP4 copiando los fotogramas tal cual: no se recomprime, así que no pierde calidad.
//! El inicio cae siempre en un fotograma clave, el único por el que un vídeo puede empezar.
use crate::mp4::{Track, Writer};
use crate::{Packet, SECOND};
use std::io::{self, Read, Seek, SeekFrom, Write};

#[derive(Clone)]
struct Sample {
    offset: u64,
    size: u32,
    /// en la línea de tiempo del vídeo, 100 ns
    pts: i64,
    key: bool,
}

#[derive(Clone)]
struct Source {
    track: Track,
    samples: Vec<Sample>,
    /// lo que dura una muestra (la última, en vídeo)
    last: i64,
}

#[derive(Clone)]
pub struct Clip {
    /// la primera es la de vídeo
    tracks: Vec<Source>,
}

type Boxed<'a> = (&'a [u8], &'a [u8]);

/// Cajas de primer nivel de `d`: (nombre, contenido). Se para en la primera que no cuadre.
fn boxes(d: &[u8]) -> Vec<Boxed<'_>> {
    let (mut at, mut out) = (0usize, Vec::new());
    while let Some(h) = d.get(at..at + 8) {
        let mut n = u32::from_be_bytes(h[..4].try_into().unwrap()) as usize;
        if n == 0 {
            n = d.len() - at;
        }
        let Some(b) = at.checked_add(n).and_then(|e| d.get(at + 8..e)) else { break };
        out.push((&h[4..8], b));
        at += n;
    }
    out
}

fn child<'a>(d: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(d, |d, n| boxes(d).into_iter().find(|b| b.0 == *n).map(|b| b.1))
}

fn u32_at(d: &[u8], i: usize) -> Option<u32> {
    d.get(i..i.checked_add(4)?).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

fn u64_at(d: &[u8], i: usize) -> Option<u64> {
    d.get(i..i.checked_add(8)?).map(|b| u64::from_be_bytes(b.try_into().unwrap()))
}

/// Filas de `n` números de una tabla con el recuento en `at`.
fn table(d: &[u8], at: usize, n: usize) -> Option<Vec<Vec<u32>>> {
    let count = u32_at(d, at)? as usize;
    let body = d.get(at + 4..(at + 4).checked_add(count.checked_mul(n * 4)?)?)?;
    Some(body.chunks_exact(n * 4).map(|r| r.chunks_exact(4).map(|b| u32::from_be_bytes(b.try_into().unwrap())).collect()).collect())
}

fn ticks(t: i64, scale: u32) -> i64 {
    ((t as i128 * SECOND as i128 + scale as i128 / 2) / scale as i128) as i64
}

fn source(trak: &[u8], movie_scale: u32, file: u64) -> Option<Source> {
    let mdia = child(trak, &[b"mdia"])?;
    let video = match child(mdia, &[b"hdlr"])?.get(8..12)? {
        b"vide" => true,
        b"soun" => false,
        _ => return None,
    };
    let mdhd = child(mdia, &[b"mdhd"])?;
    let scale = u32_at(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 })?;
    let stbl = child(mdia, &[b"minf", b"stbl"])?;
    // con fotogramas desordenados (B) no basta con copiar en orden
    if let Some(c) = child(stbl, &[b"ctts"]) {
        if table(c, 4, 2)?.iter().any(|r| r[1] != 0) {
            return None;
        }
    }
    let stsz = child(stbl, &[b"stsz"])?;
    let (fixed, count) = (u32_at(stsz, 4)?, u32_at(stsz, 8)? as usize);
    if count == 0 || scale == 0 {
        return None;
    }
    let sizes: Vec<u32> = if fixed > 0 {
        if fixed as u64 * count as u64 > file {
            return None;
        }
        vec![fixed; count]
    } else {
        table(stsz, 8, 1)?.into_iter().map(|r| r[0]).collect()
    };
    let chunks: Vec<u64> = match child(stbl, &[b"co64"]) {
        Some(c) => table(c, 4, 2)?.iter().map(|r| (r[0] as u64) << 32 | r[1] as u64).collect(),
        None => table(child(stbl, &[b"stco"])?, 4, 1)?.iter().map(|r| r[0] as u64).collect(),
    };
    let mut offsets = Vec::with_capacity(count);
    let runs = table(child(stbl, &[b"stsc"])?, 4, 3)?;
    let mut run = 0;
    for (c, &start) in chunks.iter().enumerate() {
        while runs.get(run + 1).is_some_and(|r| r[0] as usize <= c + 1) {
            run += 1;
        }
        let mut at = start;
        for _ in 0..runs.get(run)?[1] {
            let Some(&n) = sizes.get(offsets.len()) else { break };
            offsets.push(at);
            at = at.checked_add(n as u64)?;
            if at > file {
                return None;
            }
        }
    }
    if offsets.len() != count {
        return None;
    }
    // la lista de edición: hueco al principio y desde dónde se empieza a leer
    let (mut gap, mut skip) = (0i64, 0i64);
    if let Some(e) = child(trak, &[b"edts", b"elst"]) {
        let long = *e.first()? == 1;
        for i in 0..(u32_at(e, 4)? as usize).min(16) {
            let at = 8 + i * if long { 20 } else { 12 };
            let (d, m) = if long { (u64_at(e, at)? as i64, u64_at(e, at + 8)? as i64) } else { (u32_at(e, at)? as i64, u32_at(e, at + 4)? as i32 as i64) };
            if m >= 0 {
                skip = m;
                break;
            }
            gap = gap.checked_add(d)?;
        }
    }
    let zero = ticks(gap, movie_scale) - ticks(skip, scale);
    let keys: Option<Vec<u32>> = match child(stbl, &[b"stss"]) {
        Some(k) => Some(table(k, 4, 1)?.into_iter().map(|r| r[0]).collect()),
        None => None,
    };
    let (mut samples, mut t, mut last) = (Vec::with_capacity(count), 0i64, 0);
    for r in table(child(stbl, &[b"stts"])?, 4, 2)? {
        for _ in 0..r[0] {
            let i = samples.len();
            if i == count {
                break;
            }
            samples.push(Sample { offset: offsets[i], size: sizes[i], pts: zero + ticks(t, scale), key: keys.is_none() });
            t += r[1] as i64;
            last = r[1];
        }
    }
    if samples.len() != count {
        return None;
    }
    for k in keys.into_iter().flatten() {
        samples.get_mut((k as usize).checked_sub(1)?)?.key = true;
    }
    let tkhd = child(trak, &[b"tkhd"])?;
    let side = |back: usize| Some(u32_at(tkhd, tkhd.len().checked_sub(back)?)? >> 16);
    let (width, height) = if video { (side(8)?, side(4)?) } else { (0, 0) };
    if video && (width == 0 || !samples[0].key) {
        return None;
    }
    let name = String::from_utf8_lossy(child(mdia, &[b"hdlr"])?.get(20..)?).trim_end_matches('\0').to_string();
    let track = Track::Copy { stsd: child(stbl, &[b"stsd"])?.to_vec(), scale, width, height, tick: last, name };
    Some(Source { track, samples, last: ticks(last as i64, scale) })
}

impl Clip {
    /// None si no es un MP4 de los que se pueden cortar copiando.
    pub fn open<R: Read + Seek>(r: &mut R) -> io::Result<Option<Clip>> {
        let file = r.seek(SeekFrom::End(0))?;
        let mut at = 0u64;
        while at + 16 <= file {
            r.seek(SeekFrom::Start(at))?;
            let mut h = [0u8; 16];
            r.read_exact(&mut h)?;
            let (mut n, mut head) = (u32_at(&h, 0).unwrap() as u64, 8);
            if n == 1 {
                (n, head) = (u64_at(&h, 8).unwrap(), 16);
            }
            if n < head || at.saturating_add(n) > file {
                return Ok(None);
            }
            if &h[4..8] == b"moov" {
                if n > 1 << 28 {
                    return Ok(None);
                }
                r.seek(SeekFrom::Start(at + head))?;
                let mut d = vec![0u8; (n - head) as usize];
                r.read_exact(&mut d)?;
                return Ok(Clip::parse(&d, file));
            }
            at += n;
        }
        Ok(None)
    }

    fn parse(moov: &[u8], file: u64) -> Option<Clip> {
        let mvhd = child(moov, &[b"mvhd"])?;
        let scale = u32_at(mvhd, if *mvhd.first()? == 1 { 20 } else { 12 })?;
        if scale == 0 {
            return None;
        }
        let traks: Vec<_> = boxes(moov).into_iter().filter(|b| b.0 == b"trak").collect();
        let known = |b: &Boxed| matches!(child(b.1, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)), Some(b"vide" | b"soun"));
        // si una pista no se entiende no se corta: perderla en silencio sería peor
        let mut tracks = traks.iter().filter(|b| known(b)).map(|b| source(b.1, scale, file)).collect::<Option<Vec<_>>>()?;
        let is_video = |s: &Source| matches!(s.track, Track::Copy { width, .. } if width > 0);
        if tracks.iter().filter(|s| is_video(s)).count() != 1 {
            return None;
        }
        tracks.sort_by_key(|s| !is_video(s));
        Some(Clip { tracks })
    }

    fn zero(&self) -> i64 {
        self.tracks[0].samples[0].pts
    }

    /// Segundos en los que puede empezar un corte.
    pub fn starts(&self) -> Vec<f64> {
        let z = self.zero();
        self.tracks[0].samples.iter().filter(|s| s.key).map(|s| (s.pts - z) as f64 / SECOND as f64).collect()
    }

    pub fn seconds(&self) -> f64 {
        let v = &self.tracks[0];
        (v.samples.last().unwrap().pts + v.last - self.zero()) as f64 / SECOND as f64
    }

    /// Lo que dura un fotograma, de media.
    pub fn frame(&self) -> f64 {
        self.seconds() / self.tracks[0].samples.len() as f64
    }

    /// Escribe de `from` a `to` (segundos). `from` baja al fotograma clave anterior.
    pub fn cut<R: Read + Seek, W: Write + Seek>(&self, r: &mut R, w: W, from: f64, to: f64) -> io::Result<W> {
        let at = |s: f64| self.zero() + (s * SECOND as f64).round() as i64;
        let near = SECOND / 1000;
        let video = &self.tracks[0].samples;
        let first = video.iter().rposition(|s| s.key && s.pts <= at(from) + near).unwrap_or(0);
        let start = video[first].pts;
        let end = at(to.min(self.seconds()));
        if end <= start + near {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "corte vacío"));
        }
        let mut all: Vec<(usize, &Sample)> = Vec::new();
        for (i, t) in self.tracks.iter().enumerate() {
            let inside = |s: &&Sample| s.pts < end - near && if i == 0 { s.pts >= start } else { s.pts + t.last > start };
            all.extend(t.samples.iter().filter(inside).map(|s| (i, s)));
        }
        all.sort_by_key(|x| x.1.pts); // imagen y sonido juntos, para que se lea de seguido
        let mut out = Writer::new(w, self.tracks.iter().map(|t| t.track.clone()).collect())?;
        let mut data = Vec::new();
        for (i, s) in all {
            data.resize(s.size as usize, 0);
            r.seek(SeekFrom::Start(s.offset))?;
            r.read_exact(&mut data)?;
            out.write(i, &Packet { data: data.as_slice().into(), pts: s.pts, key: s.key })?;
        }
        out.finish(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::{duration, VideoCodec};
    use std::io::Cursor;

    /// 3 s a 30 fps, con un fotograma clave por segundo y el sonido 5 ms tarde
    fn sample() -> Vec<u8> {
        let h = [0, 0, 1, 0x67, 66, 0, 30, 1, 0, 0, 1, 0x68, 1, 2];
        let aac = |name: &str| Track::Aac { rate: 48000, channels: 2, bitrate: 192_000, asc: vec![0x11, 0x90], name: name.into() };
        let v = Track::Video { codec: VideoCodec::H264, width: 64, height: 32, headers: h.to_vec() };
        let mut w = Writer::new(Cursor::new(Vec::new()), vec![v, aac("PC"), aac("Micro")]).unwrap();
        for i in 0..90i64 {
            let nal = if i % 30 == 0 { 0x65 } else { 0x41 };
            w.write(0, &Packet { data: vec![0, 0, 1, nal, i as u8 + 1, 7].into(), pts: i * SECOND / 30, key: i % 30 == 0 }).unwrap();
        }
        for t in 1..3 {
            for i in 0..141i64 {
                w.write(t, &Packet { data: vec![i as u8; 10 + t].into(), pts: 50_000 + i * 1024 * SECOND / 48000, key: true }).unwrap();
            }
        }
        w.finish(3 * SECOND).unwrap().into_inner()
    }

    fn open(d: &[u8]) -> Clip {
        Clip::open(&mut Cursor::new(d)).unwrap().unwrap()
    }

    #[test]
    fn reads_back_what_the_writer_wrote() {
        let c = open(&sample());
        assert_eq!(c.starts(), [0.0, 1.0, 2.0]);
        assert!((c.seconds() - 3.0).abs() < 1e-4);
        assert_eq!(c.tracks.len(), 3);
        assert!((c.tracks[1].samples[0].pts - 50_000).abs() < 10);
    }

    #[test]
    fn cuts_whole_frames_and_keeps_sync() {
        let d = sample();
        let c = open(&d);
        let out = c.cut(&mut Cursor::new(&d), Cursor::new(Vec::new()), 1.4, 2.5).unwrap().into_inner();
        assert_eq!(duration(&mut Cursor::new(&out)), Some(1.5));
        let n = open(&out);
        assert_eq!(n.tracks[0].samples.len(), 45);
        assert_eq!(n.starts(), [0.0, 1.0]);
        let byte = |s: &Sample, i: usize| out[s.offset as usize + i];
        assert_eq!(byte(&n.tracks[0].samples[0], 5), 31); // el fotograma 30, el del segundo 1
        // cada bloque de sonido sigue en su sitio respecto a la imagen
        for t in 1..3 {
            for s in &n.tracks[t].samples {
                let was = 50_000 + byte(s, 0) as i64 * 1024 * SECOND / 48000 - SECOND;
                assert!((s.pts - was).abs() < 300, "{} {was}", s.pts);
            }
            assert!(n.tracks[t].samples[0].pts <= 0);
        }
        // y se puede volver a cortar
        let again = n.cut(&mut Cursor::new(&out), Cursor::new(Vec::new()), 1.0, 9.0).unwrap().into_inner();
        assert_eq!(open(&again).tracks[0].samples.len(), 15);
    }

    #[test]
    fn whole_clip_is_the_same_clip() {
        let d = sample();
        let c = open(&d);
        let n = open(&c.cut(&mut Cursor::new(&d), Cursor::new(Vec::new()), 0.0, c.seconds()).unwrap().into_inner());
        for (a, b) in c.tracks.iter().zip(&n.tracks) {
            assert_eq!(a.samples.len(), b.samples.len());
        }
        assert!((c.seconds() - n.seconds()).abs() < 1e-3);
    }

    #[test]
    fn broken_files_do_not_panic() {
        let d = sample();
        let c = open(&d);
        assert!(c.cut(&mut Cursor::new(&d), Cursor::new(Vec::new()), 2.0, 2.0).is_err());
        let moov = d.windows(4).position(|w| w == b"moov").unwrap();
        for i in moov..d.len() {
            for v in [0, 1, 0x7f, 0xff] {
                let mut b = d.clone();
                b[i] = v;
                if let Ok(Some(c)) = Clip::open(&mut Cursor::new(&b)) {
                    let _ = c.cut(&mut Cursor::new(&b), Cursor::new(Vec::new()), 1.0, 2.0);
                }
            }
        }
        for n in (0..d.len()).step_by(7) {
            let _ = Clip::open(&mut Cursor::new(&d[..n]));
        }
    }
}
