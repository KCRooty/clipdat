//! Los últimos segundos, en RAM y ya comprimidos: un minuto a 7 Mbps son unos 52 MB.
use crate::Packet;
use std::collections::VecDeque;

pub struct Ring {
    video: VecDeque<Packet>,
    audio: Vec<VecDeque<Packet>>,
    max: i64,
    bytes: usize,
}

pub struct Clip {
    pub video: Vec<Packet>,
    pub audio: Vec<Vec<Packet>>,
}

impl Ring {
    pub fn new(max: i64, audio_tracks: usize) -> Self {
        Ring { video: VecDeque::new(), audio: vec![VecDeque::new(); audio_tracks], max, bytes: 0 }
    }

    pub fn push_video(&mut self, p: Packet) {
        self.bytes += p.data.len();
        let limit = p.pts - self.max;
        self.video.push_back(p);
        self.trim(limit);
    }

    pub fn push_audio(&mut self, track: usize, p: Packet) {
        self.bytes += p.data.len();
        // con la pantalla quieta no llega vídeo: el sonido también tiene que hacer avanzar el recorte
        let limit = p.pts - self.max;
        self.audio[track].push_back(p);
        self.trim(limit);
    }

    /// Solo se puede empezar en un fotograma clave: se tira el grupo entero cuando el siguiente ya cubre el límite.
    fn trim(&mut self, limit: i64) {
        while let Some(next) = self.video.iter().skip(1).position(|p| p.key).map(|i| i + 1) {
            if self.video[next].pts > limit {
                break;
            }
            for p in self.video.drain(..next) {
                self.bytes -= p.data.len();
            }
        }
        let start = self.video.front().map_or(limit, |p| p.pts.min(limit));
        for t in &mut self.audio {
            while t.len() > 1 && t[1].pts <= start {
                self.bytes -= t.pop_front().unwrap().data.len();
            }
        }
    }

    /// Los últimos `len` hasta `now`, empezando en el fotograma clave anterior.
    pub fn clip(&self, now: i64, len: i64) -> Option<Clip> {
        let from = now - len;
        let start = self
            .video
            .iter()
            .rposition(|p| p.key && p.pts <= from)
            .or_else(|| self.video.iter().position(|p| p.key))?;
        let t0 = self.video[start].pts;
        let audio = self
            .audio
            .iter()
            .map(|t| {
                let i = t.iter().rposition(|p| p.pts <= t0).unwrap_or(0);
                t.iter().skip(i).cloned().collect()
            })
            .collect();
        Some(Clip { video: self.video.iter().skip(start).cloned().collect(), audio })
    }

    pub fn span(&self) -> i64 {
        let last = |t: &VecDeque<Packet>| t.back().map(|p| p.pts);
        let end = self.audio.iter().filter_map(last).chain(last(&self.video)).max();
        self.video.front().zip(end).map_or(0, |(a, b)| b - a.pts)
    }

    pub fn clear(&mut self) {
        self.video.clear();
        self.audio.iter_mut().for_each(VecDeque::clear);
        self.bytes = 0;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SECOND;

    fn p(pts: i64, key: bool) -> Packet {
        Packet { data: vec![0u8; 100].into(), pts, key }
    }

    fn filled(secs: i64) -> Ring {
        let mut r = Ring::new(10 * SECOND, 1);
        for i in 0..secs * 10 {
            r.push_video(p(i * SECOND / 10, i % 20 == 0));
            r.push_audio(0, p(i * SECOND / 10, true));
        }
        r
    }

    #[test]
    fn keeps_only_what_is_needed() {
        let r = filled(100);
        assert!(r.video.front().unwrap().key);
        let len = r.video.back().unwrap().pts - r.video.front().unwrap().pts;
        assert!(len >= 9 * SECOND && len <= 13 * SECOND, "{len}");
        let total = (r.video.len() + r.audio[0].len()) * 100;
        assert_eq!(r.bytes(), total);
    }

    #[test]
    fn clip_starts_on_key_and_covers_request() {
        let r = filled(60);
        let now = 60 * SECOND;
        let c = r.clip(now, 5 * SECOND).unwrap();
        assert!(c.video[0].key);
        assert!(c.video[0].pts <= now - 5 * SECOND);
        assert!(c.video[0].pts > now - 8 * SECOND);
        assert!(c.audio[0][0].pts <= c.video[0].pts);
    }

    #[test]
    fn short_history_gives_all() {
        let c = filled(3).clip(3 * SECOND, 60 * SECOND).unwrap();
        assert_eq!(c.video.len(), 30);
    }

    #[test]
    fn frozen_screen_does_not_grow() {
        let mut r = Ring::new(10 * SECOND, 1);
        r.push_video(p(0, true));
        for i in 0..100_000 {
            r.push_audio(0, p(i * SECOND / 47, true));
        }
        assert!(r.clip(2000 * SECOND, SECOND).is_some());
        // el fotograma se conserva, y con él todo su sonido: por eso la app fuerza un fotograma clave cada 2 s
        r.push_video(p(2100 * SECOND, true));
        r.push_video(p(2112 * SECOND, true));
        assert!(r.bytes() < 200_000, "{}", r.bytes());
    }

    #[test]
    fn empty_gives_none() {
        assert!(Ring::new(SECOND, 1).clip(0, SECOND).is_none());
    }
}
