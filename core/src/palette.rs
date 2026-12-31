//! Colores de la ventana. Cada uno se puede cambiar; las paletas se guardan, se copian y se pegan como texto.
use serde::{Deserialize, Serialize};

/// Se escribe "#1D1F26"
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb(pub [u8; 3]);

impl TryFrom<String> for Rgb {
    type Error = String;
    fn try_from(s: String) -> Result<Rgb, String> {
        let h = s.trim().trim_start_matches('#');
        match u32::from_str_radix(h, 16) {
            Ok(v) if h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(hex(v)),
            _ => Err(format!("color: \"{s}\" (#RRGGBB)")),
        }
    }
}

impl From<Rgb> for String {
    fn from(c: Rgb) -> String {
        format!("#{:02X}{:02X}{:02X}", c.0[0], c.0[1], c.0[2])
    }
}

const fn hex(c: u32) -> Rgb {
    Rgb([(c >> 16) as u8, (c >> 8) as u8, c as u8])
}

impl Rgb {
    /// `k` = 0 deja este color; 1 da el otro.
    pub fn mix(self, o: Rgb, k: f32) -> Rgb {
        let f = |i: usize| (self.0[i] as f32 + (o.0[i] as f32 - self.0[i] as f32) * k).round() as u8;
        Rgb([f(0), f(1), f(2)])
    }

    /// Contraste WCAG, de 1 a 21. Para leer bien un texto hacen falta 4,5.
    pub fn contrast(self, o: Rgb) -> f32 {
        let l = |c: Rgb| {
            let f = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c.0[0]) + 0.7152 * f(c.0[1]) + 0.0722 * f(c.0[2])
        };
        let (a, b) = (l(self), l(o));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Negro o blanco, lo que mejor se lea encima.
    pub fn ink(self) -> Rgb {
        let (b, w) = (hex(0), hex(0xFFFFFF));
        if self.contrast(w) >= self.contrast(b) { w } else { b }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub window: Rgb,
    pub panel: Rgb,
    pub clips: Rgb,
    pub title: Rgb,
    pub button: Rgb,
    pub accent: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub warning: Rgb,
    pub meter_low: Rgb,
    pub meter_mid: Rgb,
    pub meter_high: Rgb,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Palette {
    /// vacío: colores sueltos sin guardar como paleta
    pub name: String,
    pub colors: Colors,
}

impl Default for Colors {
    fn default() -> Self {
        PRESETS[0].1
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette { name: PRESETS[0].0.into(), colors: PRESETS[0].1 }
    }
}

const fn colors(c: [u32; 9]) -> Colors {
    Colors {
        window: hex(c[0]),
        panel: hex(c[1]),
        clips: hex(c[2]),
        title: hex(c[3]),
        button: hex(c[4]),
        accent: hex(c[5]),
        text: hex(c[6]),
        muted: hex(c[7]),
        warning: hex(c[8]),
        meter_low: hex(0x37D247),
        meter_mid: hex(0xE5AF24),
        meter_high: hex(0xE33B57),
    }
}

/// De serie. Las seis primeras salen de los temas de OBS Studio y Soundpad de su tema oscuro, con los grises del texto
/// ajustados para que se lean. KC Downloader es la del programa de Static Forge.
pub const PRESETS: [(&str, Colors); 9] = [
    ("Yami", colors([0x1D1F26, 0x272A33, 0x13141A, 0x323540, 0x3C404D, 0x284CB8, 0xFFFFFF, 0xB4B4B4, 0xF0808F])),
    ("Acri", colors([0x101010, 0x181819, 0x090909, 0x28282A, 0x162458, 0x2A3A75, 0xFFFFFF, 0xB4B4B4, 0xF0808F])),
    ("Classic", colors([0x3A393A, 0x1F1E1F, 0x2E2D2E, 0x464546, 0x4C4C4C, 0x21476D, 0xFFFFFF, 0xC4C4C4, 0xF79AA6])),
    ("Grey", colors([0x212121, 0x2F2F2F, 0x151515, 0x393939, 0x434343, 0x284CB8, 0xFFFFFF, 0xB8B8B8, 0xF0808F])),
    ("Light", colors([0xD3D3D3, 0xE5E5E5, 0xC1C1C1, 0xECECEC, 0xF5F5F5, 0x8CB5FF, 0x0A0A0A, 0x424242, 0x8E1228])),
    ("Rachni", colors([0x31363B, 0x232629, 0x222528, 0x2A2E32, 0x3B4147, 0x914C67, 0xFFFFFF, 0xBFC3C6, 0xF58FB0])),
    ("Static Forge", colors([0x15131C, 0x1F1C2A, 0x0E0C14, 0x2A2638, 0x353046, 0x5E45D6, 0xF4F1FB, 0xB5AFC6, 0xFF8A94])),
    ("Soundpad", colors([0x202020, 0x323232, 0x282828, 0x373737, 0x4E4E4E, 0x41A6DA, 0xF0F0F0, 0xBEBEBE, 0xFF8F8F])),
    (
        "KC Downloader",
        Colors {
            meter_low: hex(0x3DD68C),
            meter_mid: hex(0xF5B544),
            meter_high: hex(0xF06A6A),
            ..colors([0x0E1014, 0x161920, 0x0B0D10, 0x1D212A, 0x2A2F3A, 0x7B61FF, 0xE7E9EE, 0x8D93A3, 0xF06A6A])
        },
    ),
];

impl Palette {
    pub fn is_preset(name: &str) -> bool {
        PRESETS.iter().any(|p| p.0.eq_ignore_ascii_case(name.trim()))
    }

    pub fn to_text(&self) -> String {
        toml::to_string(self).expect("una paleta siempre se puede escribir")
    }

    pub fn parse(s: &str) -> Result<Palette, String> {
        let p: Palette = toml::from_str(s).map_err(|e| e.message().to_string())?;
        if !s.contains("[colors]") {
            return Err("[colors]".into());
        }
        Ok(p)
    }
}

impl Colors {
    /// Lo que costaría leer con estos colores: (texto, fondo) por nombre de campo.
    pub fn hard_to_read(&self) -> Vec<(&'static str, &'static str)> {
        let mut v = Vec::new();
        for (tn, t, on) in [("text", self.text, &["window", "panel", "clips", "title", "button"][..]), ("muted", self.muted, &["window", "panel", "clips"]), ("warning", self.warning, &["window", "panel"])] {
            for &b in on {
                let c = match b {
                    "window" => self.window,
                    "panel" => self.panel,
                    "clips" => self.clips,
                    "title" => self.title,
                    _ => self.button,
                };
                if t.contrast(c) < 4.5 {
                    v.push((tn, b));
                }
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_can_be_read() {
        for (n, c) in PRESETS {
            assert!(c.hard_to_read().is_empty(), "{n}: {:?}", c.hard_to_read());
            assert!(c.accent.contrast(c.accent.ink()) >= 4.5, "{n}: acento");
        }
    }

    #[test]
    fn copy_and_paste() {
        let p = Palette { name: "La mía".into(), colors: PRESETS[5].1 };
        assert_eq!(Palette::parse(&p.to_text()).unwrap(), p);
        assert!(p.to_text().contains("window = \"#31363B\""));
        for bad in ["", "hola", "name = \"x\"", "[colors]\nwindow = \"rojo\"", "[colors]\nwindow = \"#12\"", "[colors]\nwindow = \"#+12345\""] {
            assert!(Palette::parse(bad).is_err(), "{bad}");
        }
        // las que no digan todos los colores, con los de Yami
        assert_eq!(Palette::parse("[colors]\naccent = \"#ff0000\"").unwrap().colors.panel, PRESETS[0].1.panel);
    }
}
