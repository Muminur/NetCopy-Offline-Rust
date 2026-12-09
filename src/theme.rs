use eframe::egui;
use egui::{
    epaint::Shadow, Color32, FontData, FontDefinitions, FontFamily, FontId, Rect, Sense, Stroke,
    TextStyle, Ui, Vec2,
};

// ---------------------------------------------------------------- palette

pub const BG: Color32 = Color32::from_rgb(4, 7, 16);
pub const PANEL: Color32 = Color32::from_rgb(9, 13, 26);
pub const INPUT_BG: Color32 = Color32::from_rgb(3, 6, 14);
pub const PANEL_BORDER: Color32 = Color32::from_rgb(30, 42, 74);

pub const CYAN: Color32 = Color32::from_rgb(0, 229, 255);
pub const CYAN_DIM: Color32 = Color32::from_rgb(10, 157, 184);
pub const MAGENTA: Color32 = Color32::from_rgb(255, 43, 214);
pub const VIOLET: Color32 = Color32::from_rgb(154, 108, 255);
pub const LIME: Color32 = Color32::from_rgb(124, 255, 107);
pub const AMBER: Color32 = Color32::from_rgb(255, 179, 71);
pub const RED: Color32 = Color32::from_rgb(255, 82, 100);
pub const TEXT: Color32 = Color32::from_rgb(199, 213, 255);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(90, 107, 153);

const FONT_HEAD: &str = "Orbitron";
const FONT_MONO: &str = "TechMono";

// ---------------------------------------------------------------- setup

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        FONT_HEAD.into(),
        FontData::from_static(include_bytes!("fonts/Orbitron.ttf")).into(),
    );
    fonts.font_data.insert(
        FONT_MONO.into(),
        FontData::from_static(include_bytes!("fonts/ShareTechMono.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Name(FONT_HEAD.into()))
        .or_default()
        .push(FONT_HEAD.into());
    fonts
        .families
        .entry(FontFamily::Name(FONT_MONO.into()))
        .or_default()
        .push(FONT_MONO.into());
    // keep default proportional fonts as glyph fallback, then our mono
    if let Some(f) = fonts.families.get_mut(&FontFamily::Monospace) {
        f.insert(0, FONT_MONO.into());
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(22.0, FontFamily::Name(FONT_HEAD.into()))),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Name(FONT_MONO.into()))),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Name(FONT_MONO.into())),
        ),
        (TextStyle::Button, FontId::new(13.5, FontFamily::Name(FONT_HEAD.into()))),
        (TextStyle::Small, FontId::new(10.5, FontFamily::Name(FONT_MONO.into()))),
    ]
    .into();

    let v = &mut style.visuals;
    v.dark_mode = true;
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = INPUT_BG;
    v.faint_bg_color = Color32::from_rgb(12, 17, 32);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = CYAN;

    let rounding = egui::Rounding::same(3.0);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, PANEL_BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.rounding = rounding;

    v.widgets.inactive.bg_fill = Color32::from_rgb(11, 16, 31);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(11, 16, 31);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(38, 54, 92));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.rounding = rounding;

    v.widgets.hovered.bg_fill = Color32::from_rgb(13, 24, 46);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(13, 24, 46);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, CYAN_DIM);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.hovered.rounding = rounding;

    v.widgets.active.bg_fill = Color32::from_rgb(0, 62, 72);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0, 62, 72);
    v.widgets.active.bg_stroke = Stroke::new(1.2, CYAN);
    v.widgets.active.fg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.active.rounding = rounding;

    v.widgets.open.bg_fill = PANEL;
    v.widgets.open.weak_bg_fill = PANEL;
    v.widgets.open.bg_stroke = Stroke::new(1.0, CYAN_DIM);
    v.widgets.open.fg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.open.rounding = rounding;

    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0, 229, 255, 45);
    v.selection.stroke = Stroke::new(1.0, CYAN);

    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    style.spacing.button_padding = Vec2::new(14.0, 8.0);
    style.visuals.window_shadow = Shadow::NONE;
    style.visuals.popup_shadow = Shadow::NONE;

    ctx.set_style(style);
}

// ---------------------------------------------------------------- painting

/// Layered stroke "glow" around a rect.
pub fn neon_rect(p: &egui::Painter, rect: Rect, color: Color32, rounding: f32) {
    let passes: [(f32, u8); 3] = [(6.0, 38), (3.0, 76), (0.0, 190)];
    for (expand, alpha) in passes {
        let r = rect.expand(expand);
        let stroke = if expand <= 0.0 {
            Stroke::new(1.4, color)
        } else {
            Stroke::new(1.0, color.gamma_multiply(alpha as f32 / 255.0))
        };
        p.rect_stroke(r, rounding, stroke);
    }
}

/// Neon underline across a rect's horizontal middle.
pub fn neon_line(p: &egui::Painter, rect: Rect, color: Color32) {
    let y = rect.center().y;
    let pts = |w: f32, c: Color32| {
        p.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(w, c),
        );
    };
    pts(5.0, color.gamma_multiply(0.10));
    pts(2.5, color.gamma_multiply(0.28));
    pts(1.2, color);
}

/// Dark panel with neon border + subtle grid backdrop for the whole view.
pub fn paint_backdrop(ui: &Ui) {
    let rect = ui.max_rect();
    let p = ui.painter();
    p.rect_filled(rect, 0.0, BG);
    let grid = Color32::from_rgba_unmultiplied(0, 229, 255, 6);
    let step = 40.0;
    let mut x = rect.left();
    while x < rect.right() {
        p.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(1.0, grid),
        );
        x += step;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        p.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.0, grid),
        );
        y += step;
    }
}

/// Framed section panel with a neon edge.
pub fn neon_panel<F: FnOnce(&mut Ui)>(ui: &mut Ui, accent: Color32, add: F) {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 0.0),
        Sense::hover(),
    );
    let _ = resp;
    let _ = rect;
    // egui has no measure-first API; simplest robust approach:
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(10, 15, 30, 160))
        .stroke(Stroke::new(1.0, PANEL_BORDER))
        .rounding(4.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            let p = ui.painter();
            let r = ui.max_rect();
            neon_rect(p, r, accent, 4.0);
            add(ui);
        });
}

/// Custom neon button (Orbitron text). Returns the click response.
pub fn neon_button(ui: &mut Ui, label: &str, accent: Color32, enabled: bool) -> egui::Response {
    let font = FontId::new(13.5, FontFamily::Name(FONT_HEAD.into()));
    let text_color = if enabled { TEXT } else { TEXT_WEAK };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_color);
    let pad = Vec2::new(18.0, 9.0);
    let size = galley.size() + 2.0 * pad;
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();

    let edge = if !enabled {
        TEXT_WEAK.gamma_multiply(0.6)
    } else if resp.is_pointer_button_down_on() {
        accent
    } else if hovered {
        Color32::WHITE
    } else {
        accent
    };

    let p = ui.painter();
    if enabled {
        let fill = Color32::from_rgba_unmultiplied(
            accent.r() / 8,
            accent.g() / 8,
            accent.b() / 8,
            140,
        );
        p.rect_filled(rect, 3.0, fill);
    }
    neon_rect(p, rect, edge, 3.0);
    p.galley(
        rect.center() - galley.size() * 0.5,
        galley,
        text_color,
    );
    resp
}

/// Tab selector: filled glow when active, quiet outline otherwise.
pub fn neon_tab(ui: &mut Ui, label: &str, active: bool) -> egui::Response {
    let font = FontId::new(12.5, FontFamily::Name(FONT_HEAD.into()));
    let text_color = if active { CYAN } else { TEXT_WEAK };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_color);
    let size = galley.size() + Vec2::new(22.0, 11.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(0, 229, 255, 30));
        neon_rect(p, rect, CYAN, 3.0);
    } else if resp.hovered() {
        p.rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(0, 229, 255, 10));
        neon_rect(p, rect, CYAN_DIM, 3.0);
    } else {
        p.rect_stroke(rect, 3.0, Stroke::new(1.0, PANEL_BORDER));
    }
    p.galley(rect.center() - galley.size() * 0.5, galley, text_color);
    resp
}

/// Neon progress bar: determinate when a percent is known, sweeping otherwise.
pub fn neon_progress(ui: &mut Ui, accent: Color32, percent: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, Color32::from_rgb(10, 14, 28));
    if let Some(pct) = percent {
        let frac = (pct / 100.0).clamp(0.0, 1.0);
        let fill = Rect::from_min_max(
            rect.left_top(),
            egui::pos2(rect.left() + rect.width() * frac, rect.bottom()),
        );
        if fill.width() > 1.0 {
            p.rect_filled(fill, 3.0, accent);
        }
    } else {
        let t = ((ui.input(|i| i.time) % 1.8) / 1.8) as f32;
        let bar_w = rect.width() * 0.30;
        let x = t * (rect.width() + bar_w) - bar_w;
        let left = (rect.left() + x.max(0.0)).min(rect.right());
        let right = (rect.left() + x + bar_w).max(rect.left()).min(rect.right());
        if right > left {
            let sweep = Rect::from_min_max(
                egui::pos2(left, rect.top()),
                egui::pos2(right, rect.bottom()),
            );
            p.rect_filled(sweep, 3.0, accent);
        }
    }
    neon_rect(p, rect, accent.gamma_multiply(0.55), 3.0);
}

/// Colorize a log line by its prefix.
pub fn log_color(line: &str) -> Color32 {
    if line.starts_with("PAGE") {
        CYAN_DIM
    } else if line.starts_with("ASSET") {
        VIOLET.gamma_multiply(0.85)
    } else if line.starts_with("FAIL") || line.starts_with("ERROR") {
        RED
    } else if line.starts_with("VIDEO") || line.starts_with("[download]") {
        AMBER
    } else if line.starts_with("[Merger]") || line.starts_with("[ExtractAudio]") {
        VIOLET
    } else if line.starts_with("saved:") {
        LIME
    } else if line.starts_with("CANCELLED") {
        MAGENTA
    } else if line.starts_with("---") {
        MAGENTA.gamma_multiply(0.8)
    } else if line.starts_with("====") || line.starts_with("NOTE") {
        LIME
    } else if line.starts_with("WARNING") {
        AMBER
    } else {
        TEXT_WEAK
    }
}
