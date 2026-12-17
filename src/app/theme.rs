//! Colours, fonts and the few custom widgets the wizard uses.

use std::sync::Arc;

use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Layout, Margin, Response, RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, WidgetInfo,
    WidgetType,
};

pub const GROUND: Color32 = Color32::from_rgb(18, 21, 28);
pub const CARD: Color32 = Color32::from_rgb(27, 32, 43);
const CARD_HOVER: Color32 = Color32::from_rgb(40, 47, 62);
const FIELD: Color32 = Color32::from_rgb(12, 15, 21);
pub const BORDER: Color32 = Color32::from_rgb(52, 60, 78);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(91, 102, 127);
pub const TEXT: Color32 = Color32::from_rgb(240, 244, 252);
pub const MUTED: Color32 = Color32::from_rgb(182, 191, 209);
pub const TEAL: Color32 = Color32::from_rgb(45, 212, 191);
pub const ON_TEAL: Color32 = Color32::from_rgb(6, 36, 31);
pub const YELLOW: Color32 = Color32::from_rgb(251, 191, 36);
pub const ON_YELLOW: Color32 = Color32::from_rgb(43, 29, 0);
pub const BLUE: Color32 = Color32::from_rgb(138, 180, 255);
pub const DONE: Color32 = Color32::from_rgb(95, 227, 207);
pub const FAILED: Color32 = Color32::from_rgb(252, 139, 139);

const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    for (text_style, font) in &mut style.text_styles {
        font.size = match text_style {
            egui::TextStyle::Small => 13.0,
            egui::TextStyle::Heading => 28.0,
            _ => 15.0,
        };
    }
    style.spacing.item_spacing = vec2(10.0, 8.0);
    style.spacing.button_padding = vec2(16.0, 8.0);
    // Always visible when there is more below, such as the confirm box in a small window.
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.interaction.selectable_labels = false;
    style.visuals = egui::Visuals::dark();
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.panel_fill = GROUND;
    style.visuals.window_fill = GROUND;
    style.visuals.extreme_bg_color = FIELD;
    style.visuals.widgets.inactive.bg_fill = BORDER;
    style.visuals.widgets.inactive.weak_bg_fill = CARD;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    style.visuals.widgets.hovered.weak_bg_fill = CARD_HOVER;
    style.visuals.widgets.active.bg_stroke = Stroke::new(2.0_f32, BLUE);
    for w in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        w.corner_radius = CornerRadius::same(4);
    }
    ctx.set_style(style);
}

/// Segoe UI from Windows when it's there, egui's built-in font otherwise.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), fallback);

    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (FontFamily::Name(SEMIBOLD.into()), "seguisb.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\{file}")) {
            fonts
                .font_data
                .insert(file.to_string(), Arc::new(FontData::from_owned(bytes)));
            if let Some(list) = fonts.families.get_mut(&family) {
                list.insert(0, file.to_string());
            }
        }
    }
    fonts
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(30.0)));
}

pub fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}

pub fn note(ui: &mut Ui, border: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub fn primary_button(ui: &mut Ui, enabled: bool, text: &str, accent: Color32) -> Response {
    let button = egui::Button::new(RichText::new(text).font(semibold(15.0)).color(GROUND))
        .fill(accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(120.0, 44.0));
    let r = ui.add_enabled(enabled, button);
    focus_ring(ui, &r);
    r
}

pub fn quiet_button(ui: &mut Ui, text: &str) -> Response {
    let button = egui::Button::new(text)
        .fill(Color32::TRANSPARENT)
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(80.0, 44.0));
    let r = ui.add(button);
    focus_ring(ui, &r);
    r
}

fn focus_ring(ui: &Ui, r: &Response) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect.expand(2.0),
            CornerRadius::same(12),
            Stroke::new(2.0_f32, BLUE),
            StrokeKind::Outside,
        );
    }
}

/// A full-width choice. Returns true when it is clicked or activated with the keyboard.
pub fn choice(
    ui: &mut Ui,
    selected: bool,
    enabled: bool,
    accent: Color32,
    name: &str,
    detail: &str,
) -> bool {
    let border = if selected { accent } else { BORDER };
    let inner = ui.scope(|ui| {
        if !enabled {
            ui.set_opacity(0.6);
        }
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(2.0_f32, border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(20, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(name).font(semibold(17.0)));
                if !detail.is_empty() {
                    muted(ui, detail);
                }
            });
    });
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(inner.response.rect, inner.response.id.with("choice"), sense);
    r.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, name));
    if enabled && r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    focus_ring(ui, &r);
    ui.add_space(4.0);
    r.clicked()
}

pub struct BigChoice {
    pub fill: Color32,
    pub ink: Color32,
    /// Draw a plus (add a system) or a minus (take one away).
    pub plus: bool,
    pub name: &'static str,
    pub detail: &'static str,
}

/// One of the two large starting points on the first screen.
pub fn big_choice(ui: &mut Ui, size: Vec2, c: &BigChoice) -> bool {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, c.name));
    let mut fill = c.fill;
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        fill = fill.lerp_to_gamma(Color32::WHITE, 0.15);
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(16), fill);

    // A drive with a small slice at its end.
    let origin = rect.min + vec2(28.0, 30.0);
    let at = |x: f32, y: f32| pos2(origin.x + x, origin.y + y);
    let pen = Stroke::new(4.0_f32, c.ink);
    let thin = Stroke::new(3.0_f32, c.ink);
    painter.rect_stroke(
        egui::Rect::from_min_max(at(0.0, 0.0), at(56.0, 26.0)),
        CornerRadius::ZERO,
        pen,
        StrokeKind::Middle,
    );
    painter.line_segment([at(32.0, 0.0), at(32.0, 26.0)], pen);
    painter.line_segment([at(39.0, 13.0), at(49.0, 13.0)], thin);
    if c.plus {
        painter.line_segment([at(44.0, 8.0), at(44.0, 18.0)], thin);
    }

    let text_rect = egui::Rect::from_min_max(at(0.0, 46.0), rect.max - vec2(28.0, 16.0));
    // A child that doesn't move the parent's cursor: the card already took its space.
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text.label(RichText::new(c.name).font(semibold(25.0)).color(c.ink));
    text.label(RichText::new(c.detail).size(16.0).color(c.ink));
    focus_ring(ui, &r);
    r.clicked()
}

/// The app icon, ready to draw in the header.
pub fn logo(ctx: &egui::Context) -> Option<TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).ok()?;
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    Some(ctx.load_texture("logo", image, options))
}
