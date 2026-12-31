//! Colores y piezas de DESIGN.md: el tema Yami de OBS.
use eframe::egui::{self, Align2, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui};
use clipdat_core::palette::Colors;
use std::cell::Cell;
use std::sync::Arc;

thread_local!(static COLORS: Cell<Colors> = Cell::new(Colors::default()));

/// Los colores de la paleta en uso y los que salen de ellos.
pub mod col {
    use super::*;
    use clipdat_core::palette::Rgb;

    pub fn of(c: Rgb) -> Color32 {
        Color32::from_rgb(c.0[0], c.0[1], c.0[2])
    }
    macro_rules! colors {
        ($($name:ident = |$c:ident| $e:expr;)*) => {
            $(pub fn $name() -> Color32 {
                let $c = COLORS.get();
                of($e)
            })*
        };
    }
    colors! {
        window = |c| c.window;
        panel = |c| c.panel;
        clips = |c| c.clips;
        title = |c| c.title;
        button = |c| c.button;
        accent = |c| c.accent;
        on_accent = |c| c.accent.ink();
        text = |c| c.text;
        muted = |c| c.muted;
        warning = |c| c.warning;
        hover = |c| c.button.mix(c.text, 0.1);
        line = |c| c.button.mix(c.text, 0.18);
        focus = |c| c.accent.mix(c.text, 0.45);
    }
    /// (umbral en dB, apagado, encendido)
    pub fn meters() -> [(f32, f32, Color32, Color32); 3] {
        let c = COLORS.get();
        [(-60.0, -20.0, c.meter_low), (-20.0, -9.0, c.meter_mid), (-9.0, 0.0, c.meter_high)].map(|(a, b, m)| (a, b, of(m.mix(c.clips, 0.6)), of(m)))
    }
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("negrita".into()))
}

pub fn fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    // si falta alguna se queda la que trae la ventana
    let dir = crate::win::shell::fonts();
    for (name, file) in [("texto", "segoeui.ttf"), ("negrita", "segoeuib.ttf")] {
        let mut list = base.clone();
        if let Ok(b) = std::fs::read(dir.join(file)) {
            f.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
            list.insert(0, name.into());
        }
        let family = if name == "texto" { FontFamily::Proportional } else { FontFamily::Name(name.into()) };
        f.families.insert(family, list);
    }
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
}

/// Cambia los colores de toda la ventana.
pub fn paint(ctx: &egui::Context, c: &Colors) {
    COLORS.set(*c);
    ctx.all_styles_mut(|s| {
        s.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.item_spacing = egui::vec2(6.0, 6.0);
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = col::window();
        v.window_fill = col::panel();
        v.window_stroke = Stroke::new(1.0, col::button());
        v.window_shadow = egui::Shadow::NONE;
        v.popup_shadow = egui::Shadow::NONE;
        v.extreme_bg_color = col::clips();
        v.selection.bg_fill = col::accent();
        v.selection.stroke = Stroke::new(1.0, col::text());
        v.slider_trailing_fill = true;
        v.menu_corner_radius = CornerRadius::same(4);
        let w = &mut v.widgets;
        for (x, fill, stroke) in [
            (&mut w.noninteractive, col::panel(), Stroke::new(1.0, col::button())),
            (&mut w.inactive, col::button(), Stroke::NONE),
            (&mut w.hovered, col::hover(), Stroke::new(1.0, col::line())),
            // también es el aspecto de lo que tiene el foco del teclado
            (&mut w.active, col::hover(), Stroke::new(1.5, col::focus())),
            (&mut w.open, col::hover(), Stroke::new(1.0, col::line())),
        ] {
            x.bg_fill = fill;
            x.weak_bg_fill = fill;
            x.bg_stroke = stroke;
            x.corner_radius = CornerRadius::same(4);
            x.fg_stroke = Stroke::new(1.0, col::text());
            x.expansion = 0.0;
        }
    });
}

pub fn main_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_owned()).color(col::on_accent())).fill(col::accent())
}

/// Panel con título, como los de OBS, en un hueco fijo.
pub fn dock(ui: &mut Ui, r: Rect, title: &str, fill: Color32, add: impl FnOnce(&mut Ui)) {
    let p = ui.painter();
    p.rect_filled(r, 4.0, fill);
    let head = Rect::from_min_size(r.min, egui::vec2(r.width(), 24.0));
    p.rect(head, CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, col::title(), Stroke::new(1.0, col::button()), StrokeKind::Inside);
    p.text(head.left_center() + egui::vec2(8.0, 0.0), Align2::LEFT_CENTER, title, bold(12.5), col::text());
    let body = Rect::from_min_max(Pos2::new(r.left(), head.bottom()), r.max).shrink(8.0);
    let b = egui::UiBuilder::new().id_salt(title).max_rect(body).layout(egui::Layout::top_down(egui::Align::Min));
    ui.scope_builder(b, |ui| {
        ui.set_clip_rect(body.expand(4.0));
        add(ui);
    });
}

pub fn focus(ui: &Ui, resp: &Response, r: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 4.0, Stroke::new(1.5, col::focus()), StrokeKind::Outside);
    }
}

/// Marcas de una cinta métrica: `total` segundos, los primeros `full` encendidos.
pub fn ruler(p: &Painter, r: Rect, total: f32, full: f32, on: Color32) {
    let step = [1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 300.0, 600.0].into_iter().find(|s| total / s * 3.0 <= r.width()).unwrap_or(1800.0);
    let n = (total / step).floor().max(1.0) as usize;
    for i in 0..=n {
        let x = r.left() + (r.width() - 1.5) * i as f32 / n as f32;
        let h = if i % 10 == 0 { 1.0 } else if i % 5 == 0 { 0.7 } else { 0.42 };
        let c = if full > 0.0 && i as f32 * step <= full + 0.5 { on } else { col::line() };
        p.rect_filled(Rect::from_min_max(Pos2::new(x, r.bottom() - r.height() * h), Pos2::new(x + 1.5, r.bottom())), 0.0, c);
    }
}

pub fn db(gain: f32) -> f32 {
    20.0 * gain.max(1e-6).log10()
}

/// Medidor de OBS: de -60 a 0 dB, verde, amarillo desde -20 y rojo desde -9.
pub fn meter(ui: &mut Ui, level: f32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    let x = |v: f32| egui::lerp(r.left()..=r.right(), ((v + 60.0) / 60.0).clamp(0.0, 1.0));
    let level = x(level);
    for (a, b, off, on) in col::meters() {
        let (a, b) = (x(a), x(b));
        let part = |a: f32, b: f32, c: Color32| p.rect_filled(Rect::from_min_max(Pos2::new(a, r.top()), Pos2::new(b, r.top() + 6.0)), 0.0, c);
        part(a, b, off);
        if level > a {
            part(a, b.min(level), on);
        }
    }
    for i in 0..=12 {
        let v = -60.0 + i as f32 * 5.0;
        let c = if i % 2 == 0 { col::muted() } else { col::line() };
        p.vline(x(v).min(r.right() - 0.5), r.top() + 7.0..=r.top() + 10.0, Stroke::new(1.0, c));
        if i % 2 == 0 {
            let a = if i == 0 { Align2::LEFT_TOP } else if i == 12 { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
            p.text(Pos2::new(x(v), r.top() + 9.0), a, v, FontId::proportional(9.5), col::muted());
        }
    }
}

/// Altavoz que silencia, dibujado para no cargar una letra de iconos.
pub fn mute(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
    let p = ui.painter();
    p.rect_filled(r, 4.0, if resp.hovered() { col::hover() } else { col::button() });
    let c = r.center() - egui::vec2(3.0, 0.0);
    let color = if *on { col::warning() } else { col::text() };
    p.rect_filled(Rect::from_center_size(c - egui::vec2(4.0, 0.0), egui::vec2(3.0, 5.0)), 0.0, color);
    let at = |x: f32, y: f32| c + egui::vec2(x, y);
    p.add(egui::Shape::convex_polygon(vec![at(-2.5, -2.5), at(2.0, -6.0), at(2.0, 6.0), at(-2.5, 2.5)], color, Stroke::NONE));
    let s = Stroke::new(1.5, color);
    if *on {
        p.line_segment([at(5.0, -3.0), at(11.0, 3.0)], s);
        p.line_segment([at(11.0, -3.0), at(5.0, 3.0)], s);
    } else {
        p.line_segment([at(5.0, -2.5), at(5.0, 2.5)], s);
        p.line_segment([at(8.5, -5.0), at(8.5, 5.0)], s);
    }
    focus(ui, &resp, r);
    resp.on_hover_text(if *on { crate::win::t("Activar", "Unmute") } else { crate::win::t("Silenciar", "Mute") })
}

/// 0:07, 1:23, 1:02:03
pub fn time(s: f32) -> String {
    let s = s.round().max(0.0) as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Coma o punto según el idioma.
pub fn decimal(s: String) -> String {
    if crate::win::t("es", "en") == "es" {
        s.replace('.', ",")
    } else {
        s
    }
}

pub fn size(b: u64) -> String {
    let mb = b as f64 / 1048576.0;
    decimal(if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else if mb >= 10.0 { format!("{mb:.0} MB") } else { format!("{mb:.1} MB") })
}

/// Corta con puntos suspensivos lo que no quepa.
pub fn fit(ui: &Ui, pos: Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos, g, color);
}

pub fn center(ui: &Ui, r: Rect, text: &str) {
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), col::muted());
}

/// Provisional hasta que Core decida el icono: cuadrado liso con la regla.
pub fn icon() -> egui::IconData {
    let n = 32usize;
    let mut rgba = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let mark = (5..27).contains(&x) && (x - 5) % 5 < 2 && y < 25 && y >= if (x - 5) / 5 % 2 == 0 { 8 } else { 16 };
            let c = if mark { col::on_accent() } else { col::accent() };
            rgba.extend([c.r(), c.g(), c.b(), 255]);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

/// Foto de la ventana para las pruebas (`--shot`).
pub fn write_ppm(path: &std::path::Path, i: &egui::ColorImage) -> std::io::Result<()> {
    let mut b = format!("P6 {} {} 255\n", i.size[0], i.size[1]).into_bytes();
    b.extend(i.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
    std::fs::write(path, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time(7.4), "0:07");
        assert_eq!(time(59.6), "1:00");
        assert_eq!(time(3723.0), "1:02:03");
    }
}
