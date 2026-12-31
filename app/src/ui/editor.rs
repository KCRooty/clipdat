//! Editor: elegir el inicio y el final viendo el vídeo, y guardarlo aparte o en lugar del original.
use super::theme::*;
use super::App;
use crate::win::player::Player;
use crate::win::{shell, t};
use clipdat_core::trim::Clip;
use eframe::egui::{self, Color32, ColorImage, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Ui};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    From,
    To,
    Head,
}

pub struct Editor {
    path: PathBuf,
    clip: Clip,
    starts: Vec<f64>,
    total: f64,
    from: f64,
    to: f64,
    head: f64,
    /// salto que aún no se ha podido pedir
    want: Option<f64>,
    grab: Option<Grab>,
    player: Option<Player>,
    picture: Option<TextureHandle>,
    saving: Option<(bool, JoinHandle<Result<PathBuf, String>>)>,
}

/// m:ss,d — con décimas, que en un corte importan
fn exact(s: f64) -> String {
    let d = (s * 10.0).round() as u64;
    decimal(format!("{}:{:02}.{}", d / 600, d / 10 % 60, d % 10))
}

fn nearest(starts: &[f64], s: f64) -> f64 {
    starts.iter().copied().min_by(|a, b| (a - s).abs().total_cmp(&(b - s).abs())).unwrap_or(0.0)
}

/// Un nombre libre al lado del original: «clip (corte)», «clip (corte 2)»...
fn free_name(p: &Path) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let word = t("corte", "cut");
    (1..).map(|n| p.with_file_name(if n == 1 { format!("{stem} ({word}).mp4") } else { format!("{stem} ({word} {n}).mp4") })).find(|p| !p.exists()).unwrap()
}

/// Se escribe entero en un archivo aparte; el original solo se toca cuando el nuevo ya está completo.
fn save(clip: &Clip, path: &Path, from: f64, to: f64, replace: bool) -> Result<PathBuf, String> {
    let part = path.with_extension("corte.part");
    let write = || -> std::io::Result<()> {
        let out = clip.cut(&mut BufReader::new(File::open(path)?), BufWriter::new(File::create(&part)?), from, to)?;
        let f = out.into_inner().map_err(|e| e.into_error())?;
        if replace {
            f.set_modified(std::fs::metadata(path)?.modified()?)?; // sigue en su día
        }
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{} {e}", t("No se ha podido guardar el corte:", "The cut could not be saved:")));
    }
    let end = if replace {
        if let Err(e) = shell::trash(path) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        path.to_path_buf()
    } else {
        free_name(path)
    };
    std::fs::rename(&part, &end).map_err(|e| format!("{} {}: {e}", t("El corte se ha quedado en", "The cut was left at"), part.display()))?;
    Ok(end)
}

impl Editor {
    pub fn open(ctx: &egui::Context, path: &Path) -> Result<Editor, String> {
        let bad = || t("Este vídeo no se puede cortar: no es un MP4 compatible o está a medias", "This video cannot be cut: it is not a supported MP4 or it is incomplete").to_string();
        let mut f = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
        let clip = Clip::open(&mut f).map_err(|e| e.to_string())?.ok_or_else(bad)?;
        let mut e = Editor::new(path, clip);
        e.show_video(ctx);
        Ok(e)
    }

    fn new(path: &Path, clip: Clip) -> Editor {
        let total = clip.seconds();
        Editor { path: path.to_path_buf(), starts: clip.starts(), total, from: 0.0, to: total, head: 0.0, want: None, grab: None, player: None, picture: None, saving: None, clip }
    }

    fn show_video(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.player = Player::open(&self.path, move || ctx.request_repaint()).ok();
        self.want = Some(self.head);
    }

    pub fn close(self) {
        if let Some((_, j)) = self.saving {
            let _ = j.join(); // no dejar un corte a medias
        }
    }

    fn go(&mut self, s: f64) {
        self.head = s.clamp(0.0, self.total);
        self.want = Some(self.head);
    }

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.playing())
    }

    fn toggle(&mut self) {
        let on = !self.playing();
        // fuera de lo elegido, o ya en el final: desde el principio
        if on && (self.head < self.from - 0.02 || self.head > self.to - 0.05) {
            self.go(self.from);
        }
        if let Some(p) = &self.player {
            p.play(on);
        }
    }

    fn pause(&self) {
        if let Some(p) = &self.player {
            p.play(false);
        }
    }

    fn set_from(&mut self, s: f64) {
        let room: Vec<f64> = self.starts.iter().copied().filter(|x| *x < self.to - 0.1).collect();
        self.from = nearest(&room, s);
    }

    fn set_to(&mut self, s: f64) {
        self.to = s.clamp((self.from + 0.2).min(self.total), self.total);
    }

    fn update(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.player else { return };
        if let Some(s) = self.want {
            if p.seek(s) {
                self.want = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(15));
            }
        }
        if let Some((w, h, px)) = p.frame() {
            let i = ColorImage::from_rgba_unmultiplied([w, h], &px);
            match &mut self.picture {
                Some(t) => t.set(i, TextureOptions::LINEAR),
                None => self.picture = Some(ctx.load_texture("vista previa", i, TextureOptions::LINEAR)),
            }
        }
        if p.playing() {
            if self.want.is_none() {
                self.head = p.time().clamp(0.0, self.total);
                if self.head >= self.to {
                    p.play(false);
                    self.go(self.to);
                }
            }
            ctx.request_repaint();
        } else if p.ended() && self.want.is_none() {
            self.head = self.total;
        } else {
            // en pausa, el fotograma del salto llega un poco después
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn keys(&mut self, ui: &Ui) {
        let frame = self.clip.frame();
        let (space, left, right, home, end, i, o, big) = ui.input(|x| {
            let k = |k| x.key_pressed(k);
            (k(Key::Space), k(Key::ArrowLeft), k(Key::ArrowRight), k(Key::Home), k(Key::End), k(Key::I), k(Key::O), x.modifiers.shift)
        });
        // con el foco en un botón, espacio es de ese botón
        if space && ui.ctx().memory(|m| m.focused()).is_none() {
            self.toggle();
        }
        let step = if big { 1.0 } else { frame };
        for (on, s) in [(left, self.head - step), (right, self.head + step), (home, self.from), (end, self.to)] {
            if on {
                self.pause();
                self.go(s);
            }
        }
        if i {
            self.set_from(self.head);
        }
        if o {
            self.set_to(self.head);
        }
    }

    fn video(&self, ui: &mut Ui, r: Rect) {
        ui.painter().rect_filled(r, 0.0, col::clips());
        match &self.picture {
            Some(x) => {
                let s = x.size_vec2();
                let k = (r.width() / s.x).min(r.height() / s.y);
                ui.painter().image(x.id(), Rect::from_center_size(r.center(), s * k), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            None if self.player.as_ref().is_none_or(|p| p.failed()) => center(
                ui,
                r,
                t(
                    "Windows no puede mostrar este vídeo. Si está en H.265, le falta su extensión de vídeo HEVC.\nSe puede cortar igual, mirando los tiempos.",
                    "Windows cannot show this video. If it is H.265, its HEVC video extension is missing.\nYou can still cut it by its times.",
                ),
            ),
            None => center(ui, r, t("Abriendo el vídeo…", "Opening the video…")),
        }
    }

    fn timeline(&mut self, ui: &mut Ui) {
        let (all, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, t("Línea de tiempo", "Timeline")));
        let bar = Rect::from_min_max(all.min + egui::vec2(10.0, 18.0), all.max - egui::vec2(10.0, 4.0));
        let total = self.total;
        let x = |s: f64| bar.left() + (s / total) as f32 * bar.width();
        let (a, b) = (x(self.from), x(self.to));
        let down = resp.is_pointer_button_down_on() || resp.dragged();
        if down || resp.clicked() {
            if let Some(m) = resp.interact_pointer_pos() {
                let s = ((m.x - bar.left()) / bar.width()) as f64 * self.total;
                let grab = *self.grab.get_or_insert_with(|| {
                    // los tiradores cuelgan hacia fuera de lo elegido
                    if m.y >= bar.top() && (a - 14.0..=a + 4.0).contains(&m.x) {
                        Grab::From
                    } else if m.y >= bar.top() && (b - 4.0..=b + 14.0).contains(&m.x) {
                        Grab::To
                    } else {
                        Grab::Head
                    }
                });
                let was = self.head;
                self.pause();
                match grab {
                    Grab::From => {
                        self.set_from(s);
                        self.head = self.from;
                    }
                    Grab::To => {
                        self.set_to(s);
                        self.head = self.to;
                    }
                    Grab::Head => self.head = s.clamp(0.0, self.total),
                }
                if self.head != was {
                    self.go(self.head);
                }
            }
        }
        if !down {
            self.grab = None;
        }
        if resp.hover_pos().is_some_and(|m| m.y >= bar.top() && ((a - 14.0..=a + 4.0).contains(&m.x) || (b - 4.0..=b + 14.0).contains(&m.x))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let (a, b, h) = (x(self.from), x(self.to), x(self.head));
        let p = ui.painter();
        p.rect_filled(bar, 3.0, col::clips());
        p.rect_filled(Rect::from_min_max(Pos2::new(a, bar.top()), Pos2::new(b, bar.bottom())), 0.0, col::accent().gamma_multiply(0.45));
        // dónde puede empezar un corte, mientras quepan las rayas
        if bar.width() / self.starts.len() as f32 > 5.0 {
            for s in &self.starts {
                p.vline(x(*s), bar.bottom() - 6.0..=bar.bottom(), Stroke::new(1.0, col::muted()));
            }
        }
        for (at, side) in [(a, -1.0), (b, 1.0)] {
            let r = Rect::from_x_y_ranges(if side < 0.0 { at - 10.0..=at } else { at..=at + 10.0 }, bar.y_range());
            p.rect_filled(r, 3.0, col::accent());
            p.vline(r.center().x, r.center().y - 6.0..=r.center().y + 6.0, Stroke::new(2.0, col::on_accent()));
        }
        p.vline(h, all.top() + 14.0..=bar.bottom() + 2.0, Stroke::new(2.0, col::text()));
        let g = p.layout_no_wrap(exact(self.head), FontId::proportional(12.5), col::text());
        let left = (h - g.size().x / 2.0).clamp(all.left(), all.right() - g.size().x);
        p.galley(Pos2::new(left, all.top() - 2.0), g, col::text());
        focus(ui, &resp, all);
    }

    fn start_save(&mut self, ctx: &egui::Context, replace: bool) {
        self.pause();
        if replace {
            self.player = None; // suelta el archivo
        }
        let (path, from, to, ctx) = (self.path.clone(), self.from, self.to, ctx.clone());
        let clip = self.clip.clone();
        let job = std::thread::spawn(move || {
            let r = save(&clip, &path, from, to, replace);
            ctx.request_repaint();
            r
        });
        self.saving = Some((replace, job));
    }
}

impl App {
    pub fn edit_clip(&mut self, ctx: &egui::Context, path: &Path) {
        match Editor::open(ctx, path) {
            Ok(e) => self.editor = Some(e),
            Err(e) => self.say(e, true),
        }
    }

    /// Devuelve false cuando se cierra.
    pub fn editor(&mut self, ui: &mut Ui, e: &mut Editor) -> bool {
        let ctx = ui.ctx().clone();
        if e.saving.as_ref().is_some_and(|s| s.1.is_finished()) {
            let (replace, job) = e.saving.take().unwrap();
            match job.join().unwrap_or_else(|_| Err(t("El corte ha fallado", "The cut failed").into())) {
                Ok(p) => {
                    self.library.saved(p);
                    self.say(
                        if replace {
                            t("Clip sustituido. El original está en la papelera", "Clip replaced. The original is in the recycle bin")
                        } else {
                            t("Corte guardado como clip nuevo", "Cut saved as a new clip")
                        },
                        false,
                    );
                    return false;
                }
                Err(x) => {
                    self.say(x, true);
                    if e.player.is_none() && e.path.exists() {
                        e.show_video(&ctx);
                    }
                }
            }
        }
        e.update(&ctx);
        let busy = e.saving.is_some();
        if !busy {
            e.keys(ui);
        }
        let mut open = busy || !ui.input(|i| i.key_pressed(Key::Escape));
        egui::Panel::bottom("estado").exact_size(26.0).frame(egui::Frame::new().fill(col::panel()).inner_margin(egui::Margin::symmetric(8, 0))).show_separator_line(false).show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(col::window()).inner_margin(4.0)).show(ui, |ui| {
            let r = ui.max_rect();
            let low = Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 172.0), r.max);
            let name = e.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            dock(ui, Rect::from_min_max(r.min, Pos2::new(r.right(), low.top() - 4.0)), &name, col::clips(), |ui| {
                let r = ui.max_rect();
                e.video(ui, r);
                if ui.interact(r, ui.scope_id().with("video"), Sense::click()).clicked() && !busy {
                    e.toggle();
                }
            });
            dock(ui, low, t("Cortar", "Trim"), col::panel(), |ui| {
                if busy {
                    ui.disable();
                }
                e.timeline(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_sized([96.0, 26.0], egui::Button::new(if e.playing() { t("Pausa", "Pause") } else { t("Reproducir", "Play") })).on_hover_text(t("Espacio", "Space")).clicked() {
                        e.toggle();
                    }
                    if ui.button(t("Empezar aquí", "Start here")).on_hover_text(t("I. Va al punto de corte más cercano: las rayas de la línea", "I. Goes to the nearest cut point: the marks on the line")).clicked() {
                        e.set_from(e.head);
                    }
                    if ui.button(t("Acabar aquí", "End here")).on_hover_text("O").clicked() {
                        e.set_to(e.head);
                    }
                    ui.label(format!("{} {}   {} {}", t("De", "From"), exact(e.from), t("a", "to"), exact(e.to)));
                    ui.label(RichText::new(format!("{} {}", t("Dura", "Length"), exact(e.to - e.from))).font(bold(13.5)));
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let whole = e.from < 0.001 && e.to > e.total - 0.001;
                    ui.add_enabled_ui(!whole, |ui| {
                        if ui.add(main_button(t("Guardar como clip nuevo", "Save as new clip"))).clicked() {
                            e.start_save(&ctx, false);
                        }
                        if ui.button(t("Sustituir el original", "Replace the original")).on_hover_text(t("El original va a la papelera", "The original goes to the recycle bin")).clicked() {
                            e.start_save(&ctx, true);
                        }
                    });
                    if ui.button(t("Volver sin guardar", "Back without saving")).on_hover_text("Esc").clicked() {
                        open = false;
                    }
                    if busy {
                        ui.label(t("Guardando…", "Saving…"));
                    } else if whole {
                        ui.label(RichText::new(t("Arrastra los extremos para cortar", "Drag the ends to trim")).color(col::muted()));
                    }
                });
            });
        });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_goes_to_the_nearest_cut_point() {
        assert_eq!(nearest(&[0.0, 1.0, 2.0], 1.4), 1.0);
        assert_eq!(nearest(&[0.0, 1.0, 2.0], 1.6), 2.0);
        assert_eq!(nearest(&[], 5.0), 0.0);
    }

    /// 10 s a 30 fps, con un fotograma clave por segundo
    fn sample() -> Clip {
        use clipdat_core::mp4::{Track, VideoCodec, Writer};
        use clipdat_core::{Packet, SECOND};
        use std::io::Cursor;
        let headers = vec![0, 0, 1, 0x67, 66, 0, 30, 1, 0, 0, 1, 0x68, 1, 2];
        let mut w = Writer::new(Cursor::new(Vec::new()), vec![Track::Video { codec: VideoCodec::H264, width: 64, height: 32, headers }]).unwrap();
        for i in 0..300i64 {
            w.write(0, &Packet { data: vec![0, 0, 1, 0x65, 1].into(), pts: i * SECOND / 30, key: i % 30 == 0 }).unwrap();
        }
        let d = w.finish(10 * SECOND).unwrap().into_inner();
        Clip::open(&mut Cursor::new(d)).unwrap().unwrap()
    }

    #[test]
    fn dragging_the_ends_trims() {
        let ctx = egui::Context::default();
        let mut e = Editor::new(Path::new("x.mp4"), sample());
        let mut bar = Rect::NOTHING;
        // el ratón, un suceso por fotograma
        let mut run = |e: &mut Editor, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1040.0, 200.0))), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                bar = Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 52.0));
                e.timeline(ui);
            });
            bar
        };
        run(&mut e, vec![]);
        let bar = run(&mut e, vec![]);
        let x = |s: f32| bar.left() + 10.0 + s / 10.0 * (bar.width() - 20.0);
        let y = bar.top() + 30.0;
        let mut drag = |e: &mut Editor, a: f32, b: f32| {
            let (a, b) = (Pos2::new(a, y), Pos2::new(b, y));
            let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            run(e, vec![egui::Event::PointerMoved(a)]);
            run(e, vec![press(a, true)]);
            for k in 1..=10 {
                run(e, vec![egui::Event::PointerMoved(a + (b - a) * k as f32 / 10.0)]);
            }
            run(e, vec![press(b, false)]);
            run(e, vec![]);
        };
        drag(&mut e, x(0.0) - 5.0, x(3.2));
        assert!((e.from - 3.0).abs() < 1e-3, "{}", e.from);
        drag(&mut e, x(10.0) + 5.0, x(7.25));
        assert!((e.to - 7.25).abs() < 0.01, "{}", e.to);
        // los extremos no se cruzan
        drag(&mut e, x(3.0) - 5.0, x(9.0));
        assert!((e.from - 7.0).abs() < 1e-3, "{}", e.from);
        drag(&mut e, x(7.25) + 5.0, x(1.0));
        assert!((e.to - 7.2).abs() < 1e-3, "{}", e.to);
        // en medio solo se mueve el cabezal
        drag(&mut e, x(1.0), x(5.0));
        assert!((e.head - 5.0).abs() < 0.01 && (e.from - 7.0).abs() < 1e-3, "{}", e.head);
    }

    #[test]
    fn times() {
        assert_eq!(exact(59.96).replace(',', "."), "1:00.0");
        assert_eq!(exact(7.25).replace(',', "."), "0:07.3");
    }
}
