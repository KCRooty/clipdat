//! Ajustes, como los de OBS: categorías a la izquierda, grupos a la derecha y Aceptar, Cancelar y Aplicar abajo.
use super::theme::*;
use super::App;
use crate::win::{prepare, shell, t};
use clipdat_core::config::{Config, Hotkey};
use clipdat_core::palette::{Palette, PRESETS};
use eframe::egui::{self, Event, FontId, Key, RichText, Sense, Ui};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    General,
    Look,
    Output,
    Audio,
    Video,
    Hotkeys,
}

const PAGES: [Page; 6] = [Page::General, Page::Look, Page::Output, Page::Audio, Page::Video, Page::Hotkeys];

impl Page {
    pub fn number(i: usize) -> Page {
        PAGES[i.min(5)]
    }

    fn name(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Look => t("Apariencia", "Appearance"),
            Page::Output => t("Salida", "Output"),
            Page::Audio => "Audio",
            Page::Video => t("Vídeo", "Video"),
            Page::Hotkeys => t("Atajos", "Hotkeys"),
        }
    }
}

/// (campo, cómo se llama), en el orden en que se enseñan
fn color_names() -> [(&'static str, &'static str); 12] {
    [
        ("window", t("Ventana", "Window")),
        ("panel", t("Paneles", "Panels")),
        ("clips", t("Fondo de los clips", "Clips background")),
        ("title", t("Títulos de los paneles", "Panel titles")),
        ("button", t("Botones", "Buttons")),
        ("accent", t("Acento", "Accent")),
        ("text", t("Texto", "Text")),
        ("muted", t("Texto secundario", "Secondary text")),
        ("warning", t("REC y avisos", "REC and warnings")),
        ("meter_low", t("Medidor, normal", "Meter, normal")),
        ("meter_mid", t("Medidor, alto", "Meter, high")),
        ("meter_high", t("Medidor, saturado", "Meter, clipping")),
    ]
}

/// Esperando a que se pulse una combinación.
pub struct Choosing {
    record: bool,
    warn: Option<&'static str>,
}

fn group(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(col::panel()).corner_radius(4.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(name).font(bold(13.5)));
        ui.add_space(2.0);
        add(ui);
    });
    ui.add_space(4.0);
}

/// Una línea de formulario: el nombre a la derecha de su columna, el control al lado y debajo la explicación.
fn row(ui: &mut Ui, name: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    let w = (ui.available_width() * 0.33).clamp(168.0, 200.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(w, 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_width(w);
            ui.label(name);
        });
        ui.vertical(|ui| {
            ui.horizontal(control);
            hint(ui, detail);
        });
    });
}

fn hint(ui: &mut Ui, text: &str) {
    if !text.is_empty() {
        ui.add(egui::Label::new(RichText::new(text).color(col::muted()).small()).wrap());
    }
}

fn check(ui: &mut Ui, on: &mut bool, name: &str, detail: &str) {
    row(ui, "", detail, |ui| {
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, col::muted());
        ui.checkbox(on, name);
    });
}

fn options<T: PartialEq + Clone>(ui: &mut Ui, id: &str, value: &mut T, list: &[(T, String)]) {
    let now = list.iter().find(|x| &x.0 == value).map_or("?", |x| &x.1);
    egui::ComboBox::from_id_salt(id).width(260.0).selected_text(now).show_ui(ui, |ui| {
        for (v, name) in list {
            ui.selectable_value(value, v.clone(), name);
        }
    });
}

/// Las opciones de siempre, más la que haya puesta a mano en el archivo.
fn with_current(list: &[u32], now: u32, name: impl Fn(u32) -> String) -> Vec<(u32, String)> {
    let mut l = list.to_vec();
    if !l.contains(&now) {
        l.push(now);
        l.sort();
    }
    l.into_iter().map(|v| (v, name(v))).collect()
}

/// Combinación a partir de lo que ha llegado del teclado.
fn combo(m: egui::Modifiers, win: bool, k: Key) -> Option<Hotkey> {
    let mut s = String::new();
    for (on, name) in [(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+"), (win, "Win+")] {
        if on {
            s += name;
        }
    }
    Hotkey::parse(&(s + k.name()))
}

impl App {
    pub fn write(&mut self, c: Config) -> bool {
        // por el mismo sitio que al leerlo: lo que se guarda ya está dentro de los límites
        let done = Config::parse(&c.to_text()).and_then(|c| {
            if let Some(d) = self.path.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&self.path, c.to_text()).map_err(|e| e.to_string())?;
            Ok(c)
        });
        match done {
            Ok(c) => {
                if c.folder != self.library_folder {
                    self.library_folder = c.folder.clone();
                    self.library.set_folder(c.folder.clone());
                }
                self.saved = prepare(c);
                self.broken = None;
                shell::tell(shell::WM_RELOAD, 0);
                true
            }
            Err(e) => {
                self.say(format!("{} {e}", t("No se han guardado los ajustes:", "Settings were not saved:")), true);
                false
            }
        }
    }

    fn set_key(&mut self, record: bool, key: Option<Hotkey>) {
        let text = key.map(|k| k.to_string()).unwrap_or_default();
        let h = &mut self.edit.hotkeys;
        let (this, other) = if record { (&mut h.record, &mut h.clip) } else { (&mut h.clip, &mut h.record) };
        if *other == text {
            other.clear(); // la misma tecla no puede hacer las dos cosas
        }
        *this = text;
        self.stop_choosing();
    }

    fn stop_choosing(&mut self) {
        self.choosing = None;
        shell::tell(shell::WM_HOLD_KEYS, 0);
    }

    fn listen(&mut self, ui: &mut Ui) {
        let Some(c) = &mut self.choosing else { return };
        let (events, m) = ui.input(|i| (i.events.clone(), i.modifiers));
        for e in events {
            match e {
                Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
                    if key == Key::Escape {
                        return self.stop_choosing();
                    }
                    let record = c.record;
                    if key == Key::Delete {
                        return self.set_key(record, None);
                    }
                    match combo(modifiers | m, shell::win_key(), key) {
                        Some(k) if k.steals_typing() => {
                            c.warn = Some(t("Añade Ctrl, Alt o Win: si no, no podrías escribir esa letra", "Add Ctrl, Alt or Win, or you could not type that letter"));
                        }
                        Some(k) => return self.set_key(record, Some(k)),
                        None => c.warn = Some(t("Solo valen letras, números y F1 a F24", "Only letters, numbers and F1 to F24 will work")),
                    }
                }
                Event::Copy | Event::Cut | Event::Paste(_) => {
                    c.warn = Some(t("Esa la usa Windows para copiar y pegar", "Windows uses that one to copy and paste"));
                }
                _ => {}
            }
        }
    }

    fn key_row(&mut self, ui: &mut Ui, record: bool) {
        let (name, key, old, taken) = if record {
            (t("Iniciar y detener grabación", "Start and stop recording"), &self.edit.hotkeys.record, &self.saved.hotkeys.record, self.motor.record_taken)
        } else {
            (t("Guardar clip", "Save clip"), &self.edit.hotkeys.clip, &self.saved.hotkeys.clip, self.motor.clip_taken)
        };
        let listening = self.choosing.as_ref().filter(|c| c.record == record);
        let detail = match listening {
            Some(c) => c.warn.unwrap_or(t("Supr: sin atajo. Esc: dejarlo como está", "Del: no hotkey. Esc: leave it as it is")),
            None if taken && !key.is_empty() && key == old => t("No funciona: lo está usando otro programa", "Not working: another program is using it"),
            None => "",
        };
        let text = if listening.is_some() {
            RichText::new(t("Pulsa las teclas…", "Press the keys…"))
        } else if key.is_empty() {
            RichText::new(t("Sin atajo. Pulsa aquí para elegirlo", "No hotkey. Click here to choose one")).color(col::muted())
        } else {
            RichText::new(key)
        };
        let on = listening.is_some();
        let mut clicked = false;
        row(ui, name, detail, |ui| {
            let mut b = egui::Button::new(text).min_size(egui::vec2(260.0, 26.0)).fill(col::clips());
            if on {
                b = b.stroke(egui::Stroke::new(1.5, col::focus()));
            }
            let b = ui.add(b);
            clicked = b.clicked();
            if on {
                b.surrender_focus(); // Espacio o Intro no deben volver a pulsar el botón
            }
        });
        if clicked && !on {
            self.choosing = Some(Choosing { record, warn: None });
            shell::tell(shell::WM_HOLD_KEYS, 1);
        }
    }

    fn close_settings(&mut self) {
        self.stop_choosing();
        self.edit = self.saved.clone();
        self.page = None;
    }

    pub fn settings(&mut self, ui: &mut Ui, page: Page) {
        if self.broken.is_some() {
            return self.repair(ui);
        }
        let listening = self.choosing.is_some();
        self.listen(ui);
        if !listening && ui.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ui.ctx()) {
            return self.close_settings();
        }
        let changed = self.edit != self.saved;
        let foot = egui::Frame::new().fill(col::window()).inner_margin(egui::Margin::symmetric(12, 10));
        egui::Panel::bottom("botones").frame(foot).show_separator_line(false).show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let size = egui::vec2(92.0, 26.0);
                let apply = ui.add_enabled(changed, egui::Button::new(t("Aplicar", "Apply")).min_size(size)).clicked();
                if ui.add(egui::Button::new(t("Cancelar", "Cancel")).min_size(size)).clicked() {
                    self.close_settings();
                    return;
                }
                let ok = ui.add(main_button(t("Aceptar", "OK")).min_size(size)).clicked();
                if (apply || ok) && (!changed || self.write(self.edit.clone())) {
                    self.edit = self.saved.clone();
                    if ok {
                        self.close_settings();
                    }
                }
                let text = match &self.notice {
                    Some((text, _, true)) => RichText::new(text).color(col::warning()),
                    _ if changed && self.motor.running && !self.edit.same_capture(&self.saved) => RichText::new(if self.motor.recording {
                        t("Se aplicará al detener la grabación", "It will apply when the recording stops")
                    } else {
                        t("Al aplicarlo se vacía lo que hay ahora en memoria", "Applying it empties what is in memory right now")
                    })
                    .color(col::muted()),
                    _ => return,
                };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(text).truncate()));
            });
        });
        let side = egui::Frame::new().fill(col::panel()).inner_margin(6.0);
        egui::Panel::left("categorias").exact_size(170.0).resizable(false).frame(side).show_separator_line(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for p in PAGES {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, p == page, p.name()));
                if p == page || resp.hovered() {
                    ui.painter().rect_filled(r, 4.0, if p == page { col::accent() } else { col::button() });
                }
                ui.painter().text(r.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, p.name(), FontId::proportional(14.0), if p == page { col::on_accent() } else { col::text() });
                focus(ui, &resp, r.shrink(2.0));
                if resp.clicked() {
                    self.stop_choosing();
                    self.page = Some(p);
                }
            }
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(col::window()).inner_margin(egui::Margin { left: 10, right: 4, top: 10, bottom: 0 })).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(page as usize).auto_shrink(false).show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                match page {
                    Page::General => self.general(ui),
                    Page::Look => self.look(ui),
                    Page::Output => self.output(ui),
                    Page::Audio => self.audio(ui),
                    Page::Video => self.video(ui),
                    Page::Hotkeys => group(ui, t("Atajos", "Hotkeys"), |ui| {
                        self.key_row(ui, false);
                        self.key_row(ui, true);
                    }),
                }
            });
        });
    }

    fn general(&mut self, ui: &mut Ui) {
        let e = &mut self.edit;
        group(ui, "General", |ui| {
            row(ui, t("Idioma", "Language"), "", |ui| {
                let list = [("auto".to_string(), t("El de Windows", "Same as Windows").to_string()), ("es".into(), "Español".into()), ("en".into(), "English".into())];
                options(ui, "idioma", &mut e.language, &list);
            });
            check(ui, &mut e.sound_on_save, t("Hacer un sonido al guardar", "Play a sound when saving"), "");
        });
        group(ui, t("Acerca de", "About"), |ui| {
            row(ui, "Clipdat", "Static Forge, GPL-3.0", |ui| {
                ui.label(env!("CARGO_PKG_VERSION"));
            });
            row(ui, t("Archivo de ajustes", "Settings file"), &self.path.display().to_string(), |ui| {
                if ui.button(t("Abrir", "Open")).clicked() {
                    shell::open(&self.path);
                }
            });
        });
    }

    fn look(&mut self, ui: &mut Ui) {
        // Pegar también funciona con Ctrl+V
        let pasted = ui.input(|i| i.events.iter().find_map(|e| if let Event::Paste(s) = e { Some(s.clone()) } else { None }));
        if let Some(s) = pasted.filter(|_| !ui.ctx().egui_wants_keyboard_input()) {
            match Palette::parse(&s) {
                Ok(p) => self.add_palette(p),
                Err(_) => self.say(t("Lo que has copiado no es una paleta de Clipdat", "What you copied is not a Clipdat palette"), true),
            }
        }
        let mut remove = false;
        let mut keep = false;
        let e = &mut self.edit;
        let name = &mut self.palette_name;
        group(ui, t("Paleta", "Palette"), |ui| {
            row(ui, t("Paleta", "Palette"), "", |ui| {
                let own = t("Personalizada", "Custom");
                let now = if e.theme.name.is_empty() { own } else { &e.theme.name }.to_string();
                egui::ComboBox::from_id_salt("paleta").width(260.0).selected_text(now).show_ui(ui, |ui| {
                    let all = PRESETS.iter().map(|p| Palette { name: p.0.into(), colors: p.1 }).chain(e.palettes.iter().cloned());
                    for p in all.collect::<Vec<_>>() {
                        if ui.selectable_label(p.name == e.theme.name, &p.name).clicked() {
                            e.theme = p;
                        }
                    }
                });
                let mine = e.palettes.iter().any(|p| p.name == e.theme.name);
                remove = mine && ui.button(t("Borrar", "Delete")).clicked();
            });
            row(ui, t("Compartir", "Share"), t("Se copia como texto: pégaselo a quien quieras", "It is copied as text: paste it to anyone"), |ui| {
                if ui.button(t("Copiar paleta", "Copy palette")).clicked() {
                    ui.ctx().copy_text(e.theme.to_text());
                }
                if ui.button(t("Pegar paleta", "Paste palette")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
            });
            row(ui, t("Guardar como", "Save as"), "", |ui| {
                ui.add(egui::TextEdit::singleline(name).hint_text(t("Nombre de tu paleta", "Name of your palette")).desired_width((ui.available_width() - 150.0).clamp(100.0, 240.0)));
                keep = ui.add_enabled(!name.trim().is_empty(), egui::Button::new(t("Guardar paleta", "Save palette"))).clicked();
            });
        });
        if remove {
            e.palettes.retain(|p| p.name != e.theme.name);
            e.theme.name.clear(); // los colores se quedan puestos hasta que elija otra
        }
        if keep {
            let p = Palette { name: self.palette_name.trim().to_string(), colors: self.edit.theme.colors };
            if Palette::is_preset(&p.name) {
                self.say(t("Ese nombre es de una paleta de serie", "That name belongs to a built-in palette"), true);
            } else {
                self.edit.palettes.retain(|x| x.name != p.name);
                self.edit.palettes.push(p.clone());
                self.edit.theme = p;
                self.palette_name.clear();
            }
        }
        let theme = &mut self.edit.theme;
        let before = theme.colors;
        group(ui, t("Colores", "Colors"), |ui| {
            let n = if ui.available_width() > 560.0 { 2 } else { 1 };
            ui.columns(n, |cols| {
                let c = &mut theme.colors;
                let list = [&mut c.window, &mut c.panel, &mut c.clips, &mut c.title, &mut c.button, &mut c.accent, &mut c.text, &mut c.muted, &mut c.warning, &mut c.meter_low, &mut c.meter_mid, &mut c.meter_high];
                for (i, (name, c)) in color_names().into_iter().zip(list).enumerate() {
                    cols[i * n / 12].horizontal(|ui| {
                        ui.color_edit_button_srgb(&mut c.0);
                        ui.label(name.1);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(16.0);
                            ui.label(RichText::new(String::from(*c)).color(col::muted()).monospace());
                        });
                    });
                }
            });
            let bad = theme.colors.hard_to_read();
            if !bad.is_empty() {
                let names = color_names();
                let name = |k: &str| names.iter().find(|n| n.0 == k).map_or("", |n| n.1).to_lowercase();
                let list: Vec<String> = bad.iter().map(|(a, b)| format!("{} / {}", name(a), name(b))).collect();
                hint(ui, &format!("{} {}", t("Cuesta leerlos juntos:", "Hard to read together:"), list.join(", ")));
            }
        });
        if theme.colors != before {
            theme.name.clear();
        }
    }

    /// Una paleta de fuera: con nombre propio y sin pisar ninguna.
    fn add_palette(&mut self, mut p: Palette) {
        let base = match p.name.trim() {
            "" => t("Pegada", "Pasted").to_string(),
            n => n.chars().take(40).collect(),
        };
        let mut n = 1;
        p.name = base.clone();
        while Palette::is_preset(&p.name) || self.edit.palettes.iter().any(|x| x.name == p.name) {
            n += 1;
            p.name = format!("{base} ({n})");
        }
        self.edit.palettes.push(p.clone());
        self.edit.theme = p;
    }

    fn output(&mut self, ui: &mut Ui) {
        let e = &mut self.edit;
        group(ui, "Clips", |ui| {
            let ram = format!("{} {:.0} MB {}", t("Ocupa unos", "Takes about"), e.buffer_mb(), t("de RAM", "of RAM"));
            row(ui, t("Duración del clip", "Clip length"), &ram, |ui| {
                let list = with_current(&[15, 30, 60, 120, 300, 600], e.clip_seconds, |s| match s {
                    s if s % 60 != 0 => format!("{s} {}", t("segundos", "seconds")),
                    60 => t("1 minuto", "1 minute").into(),
                    s => format!("{} {}", s / 60, t("minutos", "minutes")),
                });
                options(ui, "dur", &mut e.clip_seconds, &list);
            });
            row(ui, t("Carpeta", "Folder"), &e.folder.display().to_string(), |ui| {
                if ui.button(t("Examinar", "Browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new().set_directory(&e.folder).pick_folder() {
                        e.folder = f;
                    }
                }
            });
            check(ui, &mut e.folder_per_app, t("Una subcarpeta por juego", "One subfolder per game"), "");
        });
        let v = &mut e.video;
        group(ui, t("Codificador", "Encoder"), |ui| {
            row(ui, t("Formato", "Format"), t("H.264 se abre en todas partes. H.265 se ve mejor con el mismo tamaño, pero muchos Windows no lo reproducen sin una extensión", "H.264 opens everywhere. H.265 looks better at the same size, but many Windows PCs cannot play it without an extension"), |ui| {
                let mut c = if matches!(v.codec.to_lowercase().as_str(), "h264" | "avc") { "h264" } else { "hevc" }.to_string();
                let before = c.clone();
                options(ui, "formato", &mut c, &[("h264".into(), "H.264".into()), ("hevc".into(), "H.265 (HEVC)".into())]);
                if c != before {
                    v.codec = c;
                }
            });
            let hour = format!("{} {}", size((v.bitrate_mbps as f64 * 1e6 / 8.0 * 3600.0) as u64), t("por hora de grabación", "per hour of recording"));
            row(ui, t("Tasa de bits", "Bitrate"), &hour, |ui| {
                ui.spacing_mut().slider_width = 180.0;
                ui.add(egui::Slider::new(&mut v.bitrate_mbps, 2.0..=80.0).step_by(1.0).suffix(" Mbps").clamping(egui::SliderClamping::Never));
            });
        });
    }

    fn audio(&mut self, ui: &mut Ui) {
        let a = &mut self.edit.audio;
        group(ui, t("Qué se graba", "What is recorded"), |ui| {
            check(ui, &mut a.pc, t("Audio del escritorio", "Desktop audio"), t("El dispositivo predeterminado de Windows", "The Windows default device"));
            check(ui, &mut a.mic, t("Micrófono", "Microphone"), t("El dispositivo predeterminado de Windows", "The Windows default device"));
            check(ui, &mut a.mic_mono, t("Micrófono en mono", "Mono microphone"), t("Si tu interfaz de audio lo mete solo por la izquierda", "If your audio interface only puts it on the left"));
        });
        group(ui, t("Pistas", "Tracks"), |ui| {
            check(
                ui,
                &mut a.separate_tracks,
                t("Escritorio y micrófono en pistas separadas", "Desktop and microphone on separate tracks"),
                t("Para editar. La mayoría de reproductores solo suenan con la primera", "For editing. Most players only play the first one"),
            );
            let kbps = &with_current(&[96, 128, 160, 192], a.bitrate_kbps, |k| format!("{k} kbps"));
            row(ui, t("Tasa de bits", "Bitrate"), "", |ui| options(ui, "kbps", &mut a.bitrate_kbps, &kbps));
        });
        ui.label(RichText::new(t("El volumen se cambia en el mezclador, sin parar la captura.", "Change the volume in the mixer, without stopping capture.")).color(col::muted()));
    }

    fn video(&mut self, ui: &mut Ui) {
        let v = &mut self.edit.video;
        group(ui, t("Vídeo", "Video"), |ui| {
            row(ui, t("Pantalla", "Display"), "", |ui| {
                let mut list: Vec<(u32, String)> = self.screens.iter().enumerate().map(|(i, s)| (i as u32, s.clone())).collect();
                if v.monitor as usize >= list.len() {
                    list.push((v.monitor, format!("{} ({})", v.monitor + 1, t("desconectada", "disconnected"))));
                }
                options(ui, "pantalla", &mut v.monitor, &list);
            });
            row(ui, t("Resolución máxima", "Maximum resolution"), t("Si la pantalla tiene menos, se queda como está", "A smaller display is left as it is"), |ui| {
                let list = with_current(&[480, 720, 1080, 1440, 2160], v.height, |h| format!("{h}p"));
                options(ui, "res", &mut v.height, &list);
            });
            let fps = with_current(&[30, 60, 120, 144], v.fps, |f| f.to_string());
            row(ui, t("Valor de FPS", "FPS value"), "", |ui| options(ui, "fps", &mut v.fps, &fps));
            check(ui, &mut v.cursor, t("Capturar el cursor", "Capture cursor"), "");
            check(
                ui,
                &mut v.variable_fps,
                t("No grabar los fotogramas repetidos", "Skip repeated frames"),
                t("Gasta menos. Apágalo si tu editor de vídeo se desincroniza", "Uses less. Turn it off if your video editor goes out of sync"),
            );
        });
    }

    /// El archivo está mal escrito: no se toca sin permiso, ahí hay cosas del usuario.
    fn repair(&mut self, ui: &mut Ui) {
        let e = self.broken.clone().unwrap_or_default();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(col::window()).inner_margin(24.0)).show(ui, |ui| {
            group(ui, t("El archivo de ajustes tiene un error", "The settings file has an error"), |ui| {
                ui.label(RichText::new(self.path.display().to_string()).color(col::muted()));
                ui.add(egui::Label::new(RichText::new(e).monospace()).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(main_button(t("Abrir el archivo", "Open the file"))).clicked() {
                        shell::open(&self.path);
                    }
                    if ui.button(t("Volver a leerlo", "Read it again")).clicked() {
                        match Config::load(&self.path) {
                            Ok(c) => {
                                self.saved = prepare(c);
                                self.edit = self.saved.clone();
                                self.library_folder = self.saved.folder.clone();
                                self.library.set_folder(self.saved.folder.clone());
                                self.broken = None;
                                shell::tell(shell::WM_RELOAD, 0);
                            }
                            Err(e) => self.broken = Some(e),
                        }
                    }
                    if ui.button(t("Empezar de cero", "Start over")).on_hover_text(t("Guarda una copia del actual al lado", "Keeps a copy of the current one next to it")).clicked() {
                        match std::fs::copy(&self.path, self.path.with_extension("toml.bak")) {
                            Ok(_) => {
                                self.write(prepare(Config::default()));
                                self.edit = self.saved.clone();
                            }
                            Err(e) => self.broken = Some(e.to_string()),
                        }
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        let m = |ctrl, alt, shift| egui::Modifiers { ctrl, alt, shift, mac_cmd: false, command: ctrl };
        assert_eq!(combo(m(false, true, false), false, Key::C).unwrap().to_string(), "Alt+C");
        assert_eq!(combo(m(true, false, true), true, Key::F9).unwrap().to_string(), "Ctrl+Shift+Win+F9");
        assert_eq!(combo(m(false, true, false), false, Key::Num5).unwrap().to_string(), "Alt+5");
        assert!(combo(m(true, false, false), false, Key::Space).is_none());
    }

    #[test]
    fn odd_values_stay_visible() {
        let l = with_current(&[30, 60], 45, |f| f.to_string());
        assert_eq!(l.iter().map(|x| x.0).collect::<Vec<_>>(), [30, 45, 60]);
    }
}
