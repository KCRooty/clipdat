//! La ventana, con la distribución de OBS. Vive en su propio proceso y solo mientras está abierta.
mod editor;
mod library;
mod settings;
mod theme;

use crate::win::shell::{self, Motor};
use crate::win::{prepare, t};
use clipdat_core::config::Config;
use clipdat_core::palette::Colors;
use eframe::egui::{self, Pos2, Rect, RichText, Sense, Ui, ViewportBuilder};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use theme::*;

struct App {
    /// los ajustes, si están abiertos: qué categoría
    page: Option<settings::Page>,
    path: PathBuf,
    /// lo que hay en el archivo
    saved: Config,
    /// lo que se está cambiando
    edit: Config,
    /// el archivo de ajustes está mal escrito
    broken: Option<String>,
    motor: Motor,
    asked: Instant,
    /// % de un núcleo y fotogramas por segundo del motor
    load: (f32, f32),
    /// niveles de [PC, micro] en dB, con caída suave
    levels: [f32; 2],
    drawn: Instant,
    /// aviso en la barra de estado: texto, desde cuándo, si es un fallo
    notice: Option<(String, Instant, bool)>,
    library: library::Library,
    library_folder: PathBuf,
    editor: Option<editor::Editor>,
    choosing: Option<settings::Choosing>,
    screens: Vec<String>,
    /// lo que está pintado y el nombre que se está escribiendo para guardarlo
    painted: Colors,
    palette_name: String,
    shot: Option<(PathBuf, Instant)>, // cuándo hacerla
}

pub fn run(path: PathBuf, config: Result<Config, String>, settings: bool, page: Option<usize>, shot: Option<(PathBuf, Duration)>, zoom: Option<f32>) -> Result<(), String> {
    let (saved, broken) = match config {
        Ok(c) => (prepare(c), None),
        Err(e) => (prepare(Config::default()), Some(e)),
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_inner_size([1120.0, 740.0]).with_min_inner_size([940.0, 560.0]).with_icon(theme::icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Clipdat",
        options,
        Box::new(move |cc| {
            theme::fonts(&cc.egui_ctx);
            if let Some(z) = zoom {
                cc.egui_ctx.set_zoom_factor(z);
            }
            theme::paint(&cc.egui_ctx, &saved.theme.colors);
            let colors = saved.theme.colors;
            // sin atajo elegido, los ajustes se abren por donde se elige
            let start = if saved.hotkeys.clip.is_empty() { settings::Page::Hotkeys } else { settings::Page::General };
            let start = page.map_or(start, settings::Page::number);
            Ok(Box::new(App {
                page: (settings || broken.is_some()).then_some(start),
                library: library::Library::new(&cc.egui_ctx, saved.folder.clone()),
                library_folder: saved.folder.clone(),
                edit: saved.clone(),
                saved,
                broken,
                path,
                motor: shell::status(),
                asked: Instant::now(),
                load: (0.0, 0.0),
                levels: [-60.0; 2],
                drawn: Instant::now(),
                notice: None,
                editor: None,
                choosing: None,
                screens: shell::screens(),
                painted: colors,
                palette_name: String::new(),
                shot: shot.map(|(p, d)| (p, Instant::now() + d)),
            }))
        }),
    )
    .map_err(|e| e.to_string())
}

impl App {
    fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.notice = Some((text.into(), Instant::now(), bad));
    }

    fn open_settings(&mut self) {
        self.edit = self.saved.clone();
        self.screens = shell::screens();
        self.page = Some(if self.saved.hotkeys.clip.is_empty() { settings::Page::Hotkeys } else { settings::Page::General });
    }

    fn ask(&mut self) {
        let dt = self.asked.elapsed();
        if dt < Duration::from_millis(900) {
            return;
        }
        let new = shell::status();
        let per = |a: u64, b: u64| a.saturating_sub(b) as f32 / dt.as_secs_f32();
        self.load = if new.running && self.motor.running { (per(new.cpu_ms, self.motor.cpu_ms) / 10.0, per(new.frames, self.motor.frames)) } else { (0.0, 0.0) };
        self.motor = new;
        self.asked = Instant::now();
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        if self.notice.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(if n.2 { 12 } else { 5 })) {
            self.notice = None;
        }
        let m = &self.motor;
        ui.horizontal_centered(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let lost = m.dropped as f32 * 100.0 / (m.dropped + m.frames).max(1) as f32;
                ui.label(decimal(format!("{:.0} fps", self.load.1)));
                ui.label(decimal(format!("CPU: {:.1} %", self.load.0))).on_hover_text(t("De un núcleo", "Of one core"));
                let rec = m.recorded as u32;
                let rec = format!("REC: {:02}:{:02}:{:02}", rec / 3600, rec / 60 % 60, rec % 60);
                ui.label(if m.recording { RichText::new(rec).color(col::warning()) } else { RichText::new(rec) });
                ui.label(decimal(format!("{} {} ({lost:.1} %)", t("Fotogramas perdidos:", "Dropped frames:"), m.dropped)));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let (text, bad) = match &self.notice {
                        Some((text, _, bad)) => (text.as_str(), *bad),
                        None if !m.running => (t("Clipdat está parado: no está guardando nada", "Clipdat is stopped: nothing is being kept"), true),
                        None => (m.text.as_str(), m.error),
                    };
                    ui.add(egui::Label::new(RichText::new(text).color(if bad { col::warning() } else { col::muted() })).truncate()).on_hover_text(text);
                });
            });
        });
    }

    fn controls(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        if !self.motor.running {
            ui.label(RichText::new(t("Está parado", "Stopped")).color(col::warning()));
            if ui.add_sized([w, 26.0], main_button(t("Poner en marcha", "Start"))).clicked() {
                if let Err(e) = shell::start_motor(&self.path) {
                    self.say(e.to_string(), true);
                }
            }
        } else {
            // la regla: cuántos segundos hay guardados ahora mismo
            let total = self.saved.clip_seconds as f32;
            let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), Sense::hover());
            let p = ui.painter();
            let font = egui::FontId::proportional(12.5);
            p.text(r.left_top(), egui::Align2::LEFT_TOP, t("En memoria", "In memory"), font.clone(), col::muted());
            p.text(r.right_top(), egui::Align2::RIGHT_TOP, format!("{} / {}", time(self.motor.seconds), time(total)), font, col::text());
            ruler(p, Rect::from_min_max(Pos2::new(r.left(), r.top() + 20.0), r.max), total, self.motor.seconds, col::text());
            resp.on_hover_text(format!("{:.0} MB {}", self.motor.mb, t("de RAM", "of RAM")));
        }
        let full = |ui: &mut Ui, on: bool, b: egui::Button<'static>| ui.add_enabled_ui(on, |ui| ui.add_sized([w, 26.0], b)).inner;
        let on = self.motor.running;
        if full(ui, on, egui::Button::new(t("Guardar clip", "Save clip"))).on_hover_text(&self.saved.hotkeys.clip).clicked() {
            shell::tell(shell::WM_DO, shell::CLIP);
        }
        let rec = if self.motor.recording { main_button(t("Detener grabación", "Stop recording")) } else { egui::Button::new(t("Iniciar grabación", "Start recording")) };
        if full(ui, on, rec).on_hover_text(&self.saved.hotkeys.record).clicked() {
            shell::tell(shell::WM_DO, shell::RECORD);
            self.asked = Instant::now() - Duration::from_millis(700);
        }
        if full(ui, true, egui::Button::new(t("Abrir carpeta", "Open folder"))).clicked() {
            let _ = std::fs::create_dir_all(&self.saved.folder);
            shell::open(&self.saved.folder);
        }
        if full(ui, true, egui::Button::new(t("Ajustes", "Settings"))).clicked() {
            self.open_settings();
        }
    }

    fn mixer(&mut self, ui: &mut Ui) {
        let a = &self.saved.audio;
        let list: Vec<(usize, &str)> = [(a.pc, 0, t("Audio del escritorio", "Desktop audio")), (a.mic, 1, "Mic/Aux")].into_iter().filter(|x| x.0).map(|x| (x.1, x.2)).collect();
        if list.is_empty() {
            ui.label(RichText::new(t("El sonido está apagado en los ajustes", "Sound is turned off in settings")).color(col::muted()));
            return;
        }
        let mut save = false;
        for (k, name) in list {
            let a = &mut self.saved.audio;
            let (gain, muted) = if k == 0 { (&mut a.pc_volume, &mut a.pc_mute) } else { (&mut a.mic_volume, &mut a.mic_mute) };
            let mut v = db(*gain).clamp(-60.0, 6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).font(bold(13.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(if v <= -60.0 { "-inf dB".into() } else { decimal(format!("{v:.1} dB")) });
                });
            });
            meter(ui, if *muted { -60.0 } else { self.levels[k] });
            ui.horizontal(|ui| {
                save |= mute(ui, muted, name).changed();
                ui.spacing_mut().slider_width = ui.available_width() - 4.0;
                let s = ui.add(egui::Slider::new(&mut v, -60.0..=6.0).show_value(false));
                s.widget_info(|| egui::WidgetInfo::slider(true, v as f64, name));
                if s.changed() {
                    *gain = if v <= -60.0 { 0.0 } else { 10f32.powf(v / 20.0) };
                    if !*muted {
                        shell::set_gain(k, *gain);
                    }
                    save |= !s.dragged(); // con el teclado o de un clic
                }
                if s.double_clicked() {
                    *gain = 1.0;
                }
                save |= s.drag_stopped() || s.double_clicked();
            });
            ui.add_space(4.0);
        }
        if save {
            self.write(self.saved.clone());
        }
    }

    fn main(&mut self, ui: &mut Ui) {
        let all = self.refresh(ui.ctx());
        egui::Panel::bottom("estado").exact_size(26.0).frame(egui::Frame::new().fill(col::panel()).inner_margin(egui::Margin::symmetric(8, 0))).show_separator_line(false).show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(col::window()).inner_margin(4.0)).show(ui, |ui| {
            let r = ui.max_rect();
            let low = Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 218.0), r.max);
            // en una pantalla estrecha el panel «Clip» pasa a su propia fila
            let narrow = r.width() < 930.0;
            let own = Rect::from_min_max(Pos2::new(r.left(), low.top() - 122.0), Pos2::new(r.right(), low.top() - 4.0));
            let top = Rect::from_min_max(r.min, Pos2::new(r.right(), if narrow { own.top() } else { low.top() } - 4.0));
            dock(ui, top, "Clips", col::clips(), |ui| self.clips(ui, &all));
            let (games, mixer, controls) = (190.0, 310.0, 200.0);
            let mut x = low.left();
            let mut next = |w: f32| {
                let r = Rect::from_min_size(Pos2::new(x, low.top()), egui::vec2(w, low.height()));
                x += w + 4.0;
                r
            };
            let (a, b, c, d) = if narrow {
                (next(games), own, next(low.width() - games - controls - 8.0), next(controls))
            } else {
                (next(games), next(low.width() - games - mixer - controls - 12.0), next(mixer), next(controls))
            };
            dock(ui, a, t("Juegos", "Games"), col::panel(), |ui| self.games(ui, &all));
            dock(ui, b, "Clip", col::panel(), |ui| self.clip_dock(ui, &all));
            dock(ui, c, t("Mezclador de audio", "Audio mixer"), col::panel(), |ui| self.mixer(ui));
            dock(ui, d, t("Controles", "Controls"), col::panel(), |ui| self.controls(ui));
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let awake = ctx.input(|i| i.focused) || self.shot.is_some();
        self.library.watch(awake);
        self.ask();
        let dt = self.drawn.elapsed().as_secs_f32();
        self.drawn = Instant::now();
        let meters = awake && self.page.is_none() && self.editor.is_none() && self.motor.running;
        if meters {
            for (l, p) in self.levels.iter_mut().zip(shell::peaks()) {
                *l = db(p).max(*l - 24.0 * dt).max(-60.0);
            }
        }
        // detrás de un juego casi no trabaja
        ctx.request_repaint_after(Duration::from_millis(if meters { 40 } else if awake { 1000 } else { 10_000 }));
        if let Some((path, when)) = &self.shot {
            if Instant::now() > *when {
                let path = path.clone();
                self.shot = None;
                let ctx2 = ctx.clone();
                ctx.request_screenshot(move |image| {
                    let _ = theme::write_ppm(&path, &image);
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        // en los ajustes se ve al momento lo que se elige; al cancelar vuelve lo guardado
        let c = if self.page.is_some() { self.edit.theme.colors } else { self.saved.theme.colors };
        if c != self.painted {
            theme::paint(ui.ctx(), &c);
            self.painted = c;
            ui.ctx().request_repaint();
        }
        match self.page {
            Some(p) => self.settings(ui, p),
            None => match self.editor.take() {
                Some(mut e) => {
                    if self.editor(ui, &mut e) {
                        self.editor = Some(e);
                    } else {
                        ui.ctx().request_repaint();
                    }
                }
                None => self.main(ui),
            },
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        col::window().to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(e) = self.editor.take() {
            e.close();
        }
        // por si se cierra a mitad de elegir un atajo
        shell::tell(shell::WM_HOLD_KEYS, 0);
    }
}
