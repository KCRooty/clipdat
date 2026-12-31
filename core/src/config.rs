//! Ajustes en un archivo de texto (clipdat.toml). Lo que falte se rellena con el valor de fábrica.
use crate::mp4::VideoCodec;
use crate::palette::Palette;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// "es", "en" o "auto"
    pub language: String,
    pub folder: PathBuf,
    /// una subcarpeta por juego o programa
    pub folder_per_app: bool,
    pub clip_seconds: u32,
    pub sound_on_save: bool,
    pub hotkeys: Hotkeys,
    pub video: Video,
    pub audio: Audio,
    /// los colores que se ven ahora
    pub theme: Palette,
    /// las paletas del usuario
    pub palettes: Vec<Palette>,
}

/// Vacíos hasta que el usuario elija: Clipdat no se queda con ninguna tecla por su cuenta.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hotkeys {
    pub clip: String,
    pub record: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Video {
    /// 0 = pantalla principal, 1 = la siguiente...
    pub monitor: u32,
    /// altura máxima; el ancho sale de la proporción de la pantalla
    pub height: u32,
    pub fps: u32,
    pub bitrate_mbps: f32,
    /// "h264" (se abre en todas partes) o "hevc" (mejor imagen con el mismo tamaño, pero a Windows le suele faltar)
    pub codec: String,
    pub cursor: bool,
    /// true: no se graban los fotogramas repetidos (gasta menos). false: ritmo fijo, para editores que lo pidan
    pub variable_fps: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Audio {
    pub pc: bool,
    pub pc_volume: f32,
    pub pc_mute: bool,
    pub mic: bool,
    pub mic_volume: f32,
    pub mic_mute: bool,
    /// para interfaces de audio que meten el micro solo por un lado
    pub mic_mono: bool,
    /// micro y PC en pistas distintas, para editar
    pub separate_tracks: bool,
    pub bitrate_kbps: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: "auto".into(),
            folder: PathBuf::new(),
            folder_per_app: true,
            clip_seconds: 60,
            sound_on_save: true,
            hotkeys: Hotkeys::default(),
            video: Video::default(),
            audio: Audio::default(),
            theme: Palette::default(),
            palettes: Vec::new(),
        }
    }
}

impl Default for Video {
    fn default() -> Self {
        Video { monitor: 0, height: 1080, fps: 60, bitrate_mbps: 12.0, codec: "h264".into(), cursor: true, variable_fps: true }
    }
}

impl Default for Audio {
    fn default() -> Self {
        Audio { pc: true, pc_volume: 1.0, pc_mute: false, mic: true, mic_volume: 0.8, mic_mute: false, mic_mono: false, separate_tracks: false, bitrate_kbps: 192 }
    }
}

impl Audio {
    /// Volumen real de (PC, micro)
    pub fn gains(&self) -> [f32; 2] {
        let g = |mute: bool, v: f32| if mute { 0.0 } else { v };
        [g(self.pc_mute, self.pc_volume), g(self.mic_mute, self.mic_volume)]
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Config::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.clip_seconds = c.clip_seconds.clamp(5, 1200);
        c.video.height = c.video.height.clamp(240, 4320);
        c.video.fps = c.video.fps.clamp(10, 240);
        c.video.bitrate_mbps = c.video.bitrate_mbps.clamp(1.0, 200.0);
        // el codificador AAC de Windows solo admite estos
        c.audio.bitrate_kbps = *[96u32, 128, 160, 192].iter().min_by_key(|x| x.abs_diff(c.audio.bitrate_kbps)).unwrap();
        if c.codec().is_none() {
            return Err(format!("codec: \"{}\" (hevc, h264)", c.video.codec));
        }
        for h in [&c.hotkeys.clip, &c.hotkeys.record] {
            if !h.is_empty() {
                Hotkey::parse(h).ok_or(format!("hotkey: \"{h}\""))?;
            }
        }
        Ok(c)
    }

    pub fn to_text(&self) -> String {
        toml::to_string_pretty(self).expect("los ajustes siempre se pueden escribir")
    }

    pub fn codec(&self) -> Option<VideoCodec> {
        match self.video.codec.to_lowercase().as_str() {
            "hevc" | "h265" => Some(VideoCodec::Hevc),
            "h264" | "avc" => Some(VideoCodec::H264),
            _ => None,
        }
    }

    /// Si cambia algo de esto hay que rearrancar la captura. El volumen se cambia en marcha.
    pub fn same_capture(&self, o: &Config) -> bool {
        let still = |a: &Audio| Audio { pc_volume: 0.0, mic_volume: 0.0, pc_mute: false, mic_mute: false, ..a.clone() };
        self.video == o.video && self.clip_seconds == o.clip_seconds && still(&self.audio) == still(&o.audio)
    }

    /// RAM que ocupará el búfer, aproximada
    pub fn buffer_mb(&self) -> f32 {
        let kbps = self.video.bitrate_mbps * 1000.0 + self.audio.bitrate_kbps as f32;
        kbps * self.clip_seconds as f32 / 8000.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// letra o número
    Char(char),
    F(u8),
}

impl Default for Key {
    fn default() -> Self {
        Key::F(8)
    }
}

impl Hotkey {
    /// Una letra suelta (o con Mayús) dejaría de poder escribirse en todo el PC.
    pub fn steals_typing(&self) -> bool {
        matches!(self.key, Key::Char(_)) && !(self.ctrl || self.alt || self.win)
    }

    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut h = Hotkey::default();
        let mut key = None;
        for p in s.split('+') {
            let p = p.trim().to_uppercase();
            match p.as_str() {
                "CTRL" => h.ctrl = true,
                "ALT" => h.alt = true,
                "SHIFT" => h.shift = true,
                "WIN" | "SUPER" => h.win = true,
                _ if key.is_some() => return None,
                _ => {
                    let c = p.chars().next()?;
                    key = Some(if p.len() == 1 && c.is_ascii_alphanumeric() {
                        Key::Char(c)
                    } else {
                        Key::F(p.strip_prefix('F')?.parse().ok().filter(|n| (1..=24).contains(n))?)
                    });
                }
            }
        }
        h.key = key?;
        Some(h)
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (on, s) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+"), (self.win, "Win+")] {
            if on {
                f.write_str(s)?;
            }
        }
        match self.key {
            Key::Char(c) => write!(f, "{c}"),
            Key::F(n) => write!(f, "F{n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let c = Config::default();
        assert_eq!(Config::parse(&c.to_text()).unwrap(), c);
    }

    #[test]
    fn missing_values_use_defaults_and_bad_ones_are_refused() {
        let c = Config::parse("clip_seconds = 30\n[video]\nfps = 30").unwrap();
        assert_eq!((c.clip_seconds, c.video.fps, c.video.height), (30, 30, 1080));
        let mut d = c.clone();
        d.audio.mic_mute = true;
        d.audio.pc_volume = 0.1;
        d.palettes.push(Palette { name: "Mía".into(), ..Default::default() });
        assert_eq!(Config::parse(&d.to_text()).unwrap(), d);
        assert!(d.same_capture(&c));
        assert_eq!(d.audio.gains(), [0.1, 0.0]);
        d.audio.mic = false;
        assert!(!d.same_capture(&c));
        assert!(Config::parse("[video]\ncodec = \"vp3\"").is_err());
        assert!(Config::parse("clip_segundos = 3").is_err());
        assert!(Config::parse("[hotkeys]\nclip = \"Alt+\"").is_err());
    }

    #[test]
    fn hotkeys() {
        let h = Hotkey::parse("ctrl + Shift+f9").unwrap();
        assert!(h.ctrl && h.shift && !h.alt && h.key == Key::F(9));
        assert_eq!(Hotkey::parse("Alt+C").unwrap().key, Key::Char('C'));
        assert_eq!(h.to_string(), "Ctrl+Shift+F9");
        assert!(Hotkey::parse("Shift+C").unwrap().steals_typing());
        assert!(!h.steals_typing());
        assert_eq!(Config::default().hotkeys, Hotkeys { clip: String::new(), record: String::new() });
        assert!(Hotkey::parse("Alt").is_none());
        assert!(Hotkey::parse("A+B").is_none());
        assert!(Hotkey::parse("F25").is_none());
    }
}
