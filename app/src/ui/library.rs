//! Biblioteca: los clips de la carpeta, por días, con sus miniaturas.
use super::theme::*;
use super::App;
use crate::win::{shell, t};
use eframe::egui::{self, Color32, ColorImage, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[derive(Clone, PartialEq)]
pub struct Item {
    path: PathBuf,
    /// subcarpeta: el juego o programa
    app: String,
    when: SystemTime,
    size: u64,
    /// None: no se ha podido leer
    seconds: Option<f32>,
}

enum Thumb {
    Waiting,
    Ready(TextureHandle),
    None,
}

type Scan = Result<Vec<Item>, String>;

pub struct Library {
    folder: Sender<PathBuf>,
    found: Receiver<Scan>,
    awake: Arc<AtomicBool>,
    /// None: aún leyendo la carpeta
    items: Option<Scan>,
    ask_thumb: Sender<(PathBuf, SystemTime)>,
    got_thumb: Receiver<(PathBuf, SystemTime, Option<ColorImage>)>,
    thumbs: HashMap<(PathBuf, SystemTime), Thumb>,
    filter: Option<String>,
    selected: Option<PathBuf>,
    rename: Option<String>,
    root: PathBuf,
    /// corte guardado que aún no ha salido en la lista
    pending: Option<PathBuf>,
}

/// Clips de la carpeta y de sus subcarpetas directas. `known` evita releer lo que no ha cambiado.
fn scan(root: &Path, known: &mut HashMap<PathBuf, Item>) -> Scan {
    if !root.exists() {
        return Ok(Vec::new()); // se crea al guardar el primer clip
    }
    let mut out = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    let mut first = true;
    while let Some((dir, app)) = dirs.pop() {
        let list = match std::fs::read_dir(&dir) {
            Ok(l) => l,
            Err(e) if first => return Err(e.to_string()),
            Err(_) => continue,
        };
        for e in list.flatten() {
            let path = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if first {
                    dirs.push((path, e.file_name().to_string_lossy().into_owned()));
                }
                continue;
            }
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                continue;
            }
            let when = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let item = match known.get(&path) {
                Some(i) if i.when == when && i.size == m.len() => i.clone(),
                _ => {
                    let seconds = std::fs::File::open(&path).ok().and_then(|mut f| clipdat_core::mp4::duration(&mut f));
                    Item { path, app: app.clone(), when, size: m.len(), seconds }
                }
            };
            out.push(item);
        }
        first = false;
    }
    out.sort_by(|a, b| b.when.cmp(&a.when).then(a.path.cmp(&b.path)));
    *known = out.iter().map(|i| (i.path.clone(), i.clone())).collect();
    Ok(out)
}

impl Library {
    pub fn new(ctx: &egui::Context, root: PathBuf) -> Library {
        let awake = Arc::new(AtomicBool::new(true));
        let (folder, folder_rx) = channel::<PathBuf>();
        let (found_tx, found) = channel();
        let (a, c, home) = (awake.clone(), ctx.clone(), root.clone());
        std::thread::spawn(move || {
            let (mut root, mut known, mut last) = (root, HashMap::new(), None);
            loop {
                if a.load(Relaxed) || last.is_none() {
                    let now = scan(&root, &mut known);
                    if last.as_ref() != Some(&now) {
                        last = Some(now.clone());
                        if found_tx.send(now).is_err() {
                            return;
                        }
                        c.request_repaint();
                    }
                }
                match folder_rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(f) => (root, last) = (f, None),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(_) => return,
                }
            }
        });
        let (ask_thumb, ask) = channel::<(PathBuf, SystemTime)>();
        let (tx, got_thumb) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            for (p, when) in ask {
                let i = shell::thumbnail(&p, 480, 270).map(|(w, h, px)| ColorImage::from_rgba_unmultiplied([w, h], &px));
                if tx.send((p, when, i)).is_err() {
                    return;
                }
                c.request_repaint();
            }
        });
        Library { folder, found, awake, items: None, ask_thumb, got_thumb, thumbs: HashMap::new(), filter: None, selected: None, rename: None, root: home, pending: None }
    }

    pub fn watch(&mut self, on: bool) {
        self.awake.store(on, Relaxed);
    }

    pub fn set_folder(&mut self, p: PathBuf) {
        self.items = None;
        self.selected = None;
        self.filter = None;
        self.root = p.clone();
        let _ = self.folder.send(p);
    }

    /// Un corte recién guardado: se elige y se vuelve a leer la carpeta.
    pub fn saved(&mut self, p: PathBuf) {
        self.thumbs.retain(|k, _| k.0 != p); // al sustituir conserva la fecha, así que la miniatura vieja parecería buena
        self.pending = Some(p);
        self.rename = None;
        let _ = self.folder.send(self.root.clone());
    }

    fn update(&mut self, ctx: &egui::Context) {
        while let Ok(r) = self.found.try_recv() {
            self.items = Some(r);
            let list = self.list();
            if self.pending.as_ref().is_some_and(|p| list.iter().any(|i| &i.path == p)) {
                self.selected = self.pending.take();
            }
            let gone = |p: &PathBuf| !list.iter().any(|i| &i.path == p);
            if self.selected.as_ref().is_some_and(gone) {
                self.selected = None;
                self.rename = None;
            }
            if self.filter.as_ref().is_some_and(|f| !list.iter().any(|i| &i.app == f)) {
                self.filter = None;
            }
            self.thumbs.retain(|k, _| list.iter().any(|i| i.path == k.0 && i.when == k.1));
        }
        while let Ok((p, when, i)) = self.got_thumb.try_recv() {
            let v = i.map_or(Thumb::None, |i| Thumb::Ready(ctx.load_texture("miniatura", i, TextureOptions::LINEAR)));
            self.thumbs.insert((p, when), v);
        }
    }

    fn list(&self) -> Vec<Item> {
        match &self.items {
            Some(Ok(l)) => l.clone(),
            _ => Vec::new(),
        }
    }
}

fn day(when: SystemTime) -> (u16, u16, u16) {
    let l = shell::local(when);
    (l.0, l.1, l.2)
}

fn day_name(d: (u16, u16, u16)) -> String {
    let now = SystemTime::now();
    if d == day(now) {
        return t("Hoy", "Today").into();
    }
    if d == day(now - Duration::from_secs(86400)) {
        return t("Ayer", "Yesterday").into();
    }
    const ES: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
    const EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let m = (d.1.clamp(1, 12) - 1) as usize;
    if t("es", "en") == "es" {
        format!("{} de {} de {}", d.2, ES[m], d.0)
    } else {
        format!("{} {}, {}", EN[m], d.2, d.0)
    }
}

/// Nombre nuevo para un clip, o por qué no vale.
fn new_name(p: &Path, name: &str) -> Result<PathBuf, &'static str> {
    let name = name.trim().trim_end_matches('.');
    if name.is_empty() || name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return Err(t("Ese nombre no vale: no puede estar vacío ni llevar < > : \" / \\ | ? *", "That name will not work: it cannot be empty or contain < > : \" / \\ | ? *"));
    }
    let to = p.with_file_name(format!("{name}.mp4"));
    if to != p && to.exists() && !to.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy()) {
        return Err(t("Ya hay un clip con ese nombre", "There is already a clip with that name"));
    }
    Ok(to)
}

impl App {
    pub fn refresh(&mut self, ctx: &egui::Context) -> Vec<Item> {
        self.library.update(ctx);
        self.library.list()
    }

    /// El hueco de la vista previa: los clips.
    pub fn clips(&mut self, ui: &mut Ui, all: &[Item]) {
        match &self.library.items {
            None => center(ui, ui.max_rect(), t("Leyendo la carpeta…", "Reading the folder…")),
            Some(Err(e)) => {
                let text = format!("{}\n{}\n{e}", t("No se puede leer la carpeta de clips:", "Cannot read the clips folder:"), self.saved.folder.display());
                self.message(ui, &text, true);
            }
            Some(Ok(l)) if l.is_empty() => {
                let key = &self.saved.hotkeys.clip;
                let choose = key.is_empty();
                let text = if choose {
                    t("Aún no hay clips.\nElige el atajo con el que quieres guardarlos.", "No clips yet.\nChoose the hotkey you want to save them with.").to_string()
                } else {
                    format!("{}\n{key} {}", t("Aún no hay clips.", "No clips yet."), t("guarda lo último que haya pasado en la pantalla.", "saves whatever just happened on screen."))
                };
                self.message(ui, &text, choose);
            }
            _ => {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.grid(ui, all));
            }
        }
        // con el foco en un cuadro de texto, las teclas son para escribir
        if let Some(i) = self.selected(all).filter(|_| !ui.ctx().egui_wants_keyboard_input()) {
            if ui.input(|x| x.key_pressed(Key::Delete)) {
                self.delete(&i);
            } else if ui.input(|x| x.key_pressed(Key::F2)) {
                self.start_rename(&i);
            }
        }
    }

    fn selected(&self, all: &[Item]) -> Option<Item> {
        let p = self.library.selected.as_ref()?;
        all.iter().find(|i| &i.path == p).cloned()
    }

    /// Panel «Clip»: el elegido y qué hacer con él.
    pub fn clip_dock(&mut self, ui: &mut Ui, all: &[Item]) {
        let Some(i) = self.selected(all) else {
            if all.is_empty() {
                ui.label(RichText::new(t("Aquí saldrá el clip que elijas.", "The clip you pick will show here.")).color(col::muted()));
                return;
            }
            let total: u64 = all.iter().map(|i| i.size).sum();
            ui.label(RichText::new(t("Elige un clip de arriba. Con doble clic se reproduce.", "Pick a clip above. Double click plays it.")).color(col::muted()));
            ui.label(RichText::new(format!("{} clips, {}", all.len(), size(total))).color(col::muted()));
            return;
        };
        let name = i.path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
        ui.add(egui::Label::new(RichText::new(name).font(bold(15.0))).truncate());
        let l = shell::local(i.when);
        let long = i.seconds.map_or(t("no se puede leer", "cannot be read").to_string(), time);
        ui.label(RichText::new(format!("{}, {:02}:{:02}   {long}   {}", day_name(day(i.when)), l.3, l.4, size(i.size))).color(col::muted()));
        ui.add_space(6.0);
        self.actions(ui, &i);
    }

    fn message(&mut self, ui: &mut Ui, text: &str, settings: bool) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.36);
            ui.label(RichText::new(text).size(16.0));
            if settings {
                ui.add_space(8.0);
                if ui.add(main_button(t("Ir a los ajustes", "Go to settings"))).clicked() {
                    self.open_settings();
                }
            }
        });
    }

    pub fn games(&mut self, ui: &mut Ui, all: &[Item]) {
        let mut apps: Vec<(String, usize)> = Vec::new();
        for i in all {
            match apps.iter_mut().find(|a| a.0 == i.app) {
                Some(a) => a.1 += 1,
                None => apps.push((i.app.clone(), 1)),
            }
        }
        apps.sort_by_key(|a| a.0.to_lowercase());
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let mut row = |ui: &mut Ui, name: &str, n: usize, value: Option<String>| {
                let on = self.library.filter == value;
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, name));
                if on || resp.hovered() {
                    ui.painter().rect_filled(r, 4.0, if on { col::accent() } else { col::button() });
                }
                let (name_color, c) = if on { (col::on_accent(), col::on_accent()) } else { (col::text(), col::muted()) };
                fit(ui, r.left_top() + egui::vec2(8.0, 4.0), r.width() - 52.0, name, FontId::proportional(13.5), name_color);
                ui.painter().text(r.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, n, FontId::proportional(13.0), c);
                focus(ui, &resp, r.shrink(2.0));
                if resp.clicked() {
                    self.library.filter = value;
                    self.library.selected = None;
                    self.library.rename = None;
                }
            };
            row(ui, t("Todos", "All"), all.len(), None);
            for (a, n) in &apps {
                row(ui, if a.is_empty() { t("Sin carpeta", "No folder") } else { a }, *n, Some(a.clone()));
            }
        });
    }

    fn grid(&mut self, ui: &mut Ui, all: &[Item]) {
        let gap = 12.0;
        let wide = ui.available_width() - 16.0;
        let cols = ((wide + gap) / (200.0 + gap)).floor().max(1.0);
        let w = (wide - gap * (cols - 1.0)) / cols;
        let cell = egui::vec2(w, (w * 9.0 / 16.0).round() + 46.0);
        let shown: Vec<&Item> = all.iter().filter(|i| self.library.filter.as_ref().is_none_or(|f| f == &i.app)).collect();
        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
        for group in shown.chunk_by(|a, b| day(a.when) == day(b.when)) {
            ui.add_space(6.0);
            ui.label(RichText::new(day_name(day(group[0].when))).font(bold(14.0)));
            for line in group.chunks(cols as usize) {
                ui.horizontal(|ui| {
                    for i in line {
                        self.card(ui, i, cell);
                    }
                });
            }
        }
        ui.add_space(12.0);
    }

    fn card(&mut self, ui: &mut Ui, i: &Item, cell: egui::Vec2) {
        let (r, resp) = ui.allocate_exact_size(cell, Sense::click());
        let name = i.path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let on = self.library.selected.as_ref() == Some(&i.path);
        if resp.clicked() || resp.gained_focus() {
            if !on {
                self.library.rename = None;
            }
            self.library.selected = Some(i.path.clone());
        }
        if resp.double_clicked() || (on && resp.has_focus() && ui.input(|x| x.key_pressed(Key::Enter))) {
            shell::open(&i.path);
        }
        if resp.gained_focus() {
            resp.scroll_to_me(None);
        }
        if !ui.is_rect_visible(r) {
            return;
        }
        let pic = Rect::from_min_size(r.min, egui::vec2(r.width(), r.height() - 46.0));
        let p = ui.painter();
        p.rect_filled(pic, 4.0, col::panel());
        let lib = &mut self.library;
        let thumb = lib.thumbs.entry((i.path.clone(), i.when)).or_insert_with(|| {
            let _ = lib.ask_thumb.send((i.path.clone(), i.when));
            Thumb::Waiting
        });
        match thumb {
            Thumb::Ready(x) => {
                // entera y centrada: un vídeo vertical no se recorta
                let s = x.size_vec2();
                let k = (pic.width() / s.x).min(pic.height() / s.y);
                let at = Rect::from_center_size(pic.center(), s * k);
                p.image(x.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            Thumb::None => center(ui, pic, t("Sin miniatura", "No thumbnail")),
            Thumb::Waiting => {}
        }
        let l = shell::local(i.when);
        // duración, sobre un recuadro que la hace legible en cualquier imagen
        let g = p.layout_no_wrap(i.seconds.map_or(t("No se puede leer", "Cannot be read").into(), time), FontId::proportional(13.0), col::text());
        let tag = Rect::from_min_max(pic.max - g.size() - egui::vec2(16.0, 10.0), pic.max - egui::vec2(6.0, 6.0));
        p.rect_filled(tag, 2.0, col::clips().gamma_multiply(0.88));
        p.galley(tag.min + egui::vec2(5.0, 2.0), g, col::text());
        let y = pic.bottom() + 5.0;
        fit(ui, Pos2::new(r.left(), y), r.width(), &name, FontId::proportional(13.5), col::text());
        p.text(Pos2::new(r.left(), y + 20.0), egui::Align2::LEFT_TOP, format!("{:02}:{:02}   {}", l.3, l.4, size(i.size)), FontId::proportional(12.5), col::muted());
        if on {
            p.rect_stroke(pic, 4.0, Stroke::new(2.0, col::focus()), StrokeKind::Outside);
        } else if resp.hovered() {
            p.rect_stroke(pic, 4.0, Stroke::new(1.0, col::line()), StrokeKind::Outside);
        }
    }

    fn start_rename(&mut self, i: &Item) {
        self.library.rename = Some(i.path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()));
    }

    fn delete(&mut self, i: &Item) {
        match shell::trash(&i.path) {
            Ok(()) => {
                if let Some(Ok(l)) = &mut self.library.items {
                    l.retain(|x| x.path != i.path);
                }
                self.library.selected = None;
                self.say(t("El clip está en la papelera", "The clip is in the recycle bin"), false);
            }
            Err(e) => self.say(e, true),
        }
    }

    fn actions(&mut self, ui: &mut Ui, i: &Item) {
        ui.horizontal_wrapped(|ui| {
            if let Some(mut text) = self.library.rename.take() {
                let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width((ui.available_width() - 170.0).clamp(120.0, 360.0)));
                let enter = edit.lost_focus() && ui.input(|x| x.key_pressed(Key::Enter));
                let ok = ui.add(main_button(t("Cambiar", "Rename"))).clicked();
                let cancel = ui.button(t("Dejarlo", "Leave it")).clicked() || ui.input(|x| x.key_pressed(Key::Escape));
                if enter || ok {
                    match new_name(&i.path, &text).map(|to| (std::fs::rename(&i.path, &to), to)) {
                        Ok((Ok(()), to)) => {
                            if let Some(Ok(l)) = &mut self.library.items {
                                l.iter_mut().filter(|x| x.path == i.path).for_each(|x| x.path = to.clone());
                            }
                            self.library.selected = Some(to);
                            return;
                        }
                        Ok((Err(e), _)) => self.say(e.to_string(), true),
                        Err(e) => self.say(e, true),
                    }
                } else if !edit.has_focus() && !cancel && !edit.lost_focus() {
                    edit.request_focus();
                }
                if !cancel {
                    self.library.rename = Some(text);
                }
                return;
            }
            if ui.add(main_button(t("Reproducir", "Play"))).clicked() {
                shell::open(&i.path);
            }
            if ui.add_enabled(i.seconds.is_some(), egui::Button::new(t("Editar", "Edit"))).on_hover_text(t("Cortar el inicio y el final", "Trim the start and the end")).clicked() {
                self.edit_clip(ui.ctx(), &i.path);
            }
            if ui.button(t("Mostrar en la carpeta", "Show in folder")).clicked() {
                shell::reveal(&i.path);
            }
            if ui.button(t("Cambiar nombre", "Rename")).on_hover_text("F2").clicked() {
                self.start_rename(i);
            }
            if ui.button(t("Borrar", "Delete")).on_hover_text(t("Supr. Va a la papelera", "Del. Goes to the recycle bin")).clicked() {
                self.delete(i);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let p = Path::new("C:/no existe/a.mp4");
        assert_eq!(new_name(p, " Clutch 1v4. ").unwrap(), Path::new("C:/no existe/Clutch 1v4.mp4"));
        for bad in ["", "  ", "a/b", "que?", "...", "..\\x"] {
            assert!(new_name(p, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn scans_one_level() {
        let d = std::env::temp_dir().join(format!("clipdat-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Juego/mas")).unwrap();
        for f in ["a.mp4", "Juego/b.MP4", "Juego/c.part", "Juego/mas/d.mp4"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let l = scan(&d, &mut HashMap::new()).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let mut apps: Vec<_> = l.iter().map(|i| i.app.as_str()).collect();
        apps.sort();
        assert_eq!(apps, ["", "Juego"]);
        assert!(l.iter().all(|i| i.seconds.is_none()));
        assert!(scan(&d, &mut HashMap::new()).unwrap().is_empty());
    }
}
