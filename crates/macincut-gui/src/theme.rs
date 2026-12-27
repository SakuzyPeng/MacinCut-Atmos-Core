//! Warm Paper colors and square controls shared with MacinDecode Spatial Player.
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontId, Frame, Layout, Response, RichText, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(251, 247, 240);
pub const SURFACE: Color32 = Color32::from_rgb(255, 254, 250);
pub const STAGE: Color32 = Color32::from_rgb(248, 243, 234);
pub const HOVER: Color32 = Color32::from_rgb(241, 233, 220);
pub const BORDER: Color32 = Color32::from_rgb(236, 227, 212);
pub const RULE: Color32 = Color32::from_rgb(217, 204, 186);
pub const INK: Color32 = Color32::from_rgb(55, 44, 32);
pub const MUTED: Color32 = Color32::from_rgb(132, 116, 96);
pub const LABEL: Color32 = Color32::from_rgb(109, 93, 73);
pub const ACCENT: Color32 = Color32::from_rgb(206, 122, 59);
pub const SOFT: Color32 = Color32::from_rgb(244, 226, 209);
pub const RUST: Color32 = Color32::from_rgb(156, 82, 29);
pub const GREEN: Color32 = Color32::from_rgb(62, 90, 64);
pub const SAGE: Color32 = Color32::from_rgb(233, 240, 233);
pub const WARNING: Color32 = Color32::from_rgb(176, 72, 58);

#[derive(Clone, Copy)]
pub struct Lang(pub bool);
impl Lang {
    pub fn system() -> Self {
        Self(sys_locale::get_locale().is_none_or(|s| s.starts_with("zh")))
    }
    pub fn t(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.0 { zh } else { en }
    }
}

pub fn install(ctx: &egui::Context) {
    // Use installed CJK fonts. No network access, font archives or font cache.
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    if let Some(bytes) = candidates.iter().find_map(|path| std::fs::read(path).ok()) {
        let mut cjk = egui::FontData::from_owned(bytes);
        if cfg!(target_os = "macos") {
            // Match Hiragino Sans GB's baseline to egui's Latin text.
            cjk.tweak.y_offset_factor = 0.18;
        }
        fonts.font_data.insert("cjk".into(), cjk.into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push("cjk".into());
        }
        ctx.set_fonts(fonts);
    }
    let mut v = egui::Visuals::light();
    v.override_text_color = Some(INK);
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = SURFACE;
    v.faint_bg_color = STAGE;
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.5 };
    v.selection.bg_fill = SOFT;
    v.selection.stroke = Stroke::new(1., RUST);
    v.hyperlink_color = RUST;
    for (w, fill, border) in [
        (&mut v.widgets.noninteractive, SURFACE, BORDER),
        (&mut v.widgets.inactive, SURFACE, RULE),
        (&mut v.widgets.hovered, HOVER, ACCENT),
        (&mut v.widgets.active, SOFT, ACCENT),
        (&mut v.widgets.open, STAGE, ACCENT),
    ] {
        w.corner_radius = CornerRadius::ZERO;
        w.expansion = 0.;
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1., border);
        w.fg_stroke = Stroke::new(1., INK);
    }
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.interact_size.y = 28.;
        s.spacing.button_padding = vec2(10., 4.);
        s.spacing.item_spacing = vec2(8., 8.);
        s.text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(13.));
        s.text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(13.));
    });
}

pub fn label(s: impl Into<String>) -> RichText {
    RichText::new(s).size(12.5).color(LABEL)
}
pub fn mono(s: impl Into<String>) -> RichText {
    RichText::new(s).monospace().size(13.)
}
pub fn card() -> Frame {
    Frame::NONE
        .fill(SURFACE)
        .stroke(Stroke::new(1., BORDER))
        .inner_margin(14)
}
pub fn tag(ui: &mut Ui, s: impl Into<String>) {
    Frame::NONE
        .fill(SOFT)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(mono(s).size(12.).color(RUST));
        });
}
pub fn right(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::right_to_left(Align::Center), add);
}

pub fn primary(ui: &mut Ui, text: impl Into<String>, enabled: bool) -> Response {
    let (bg, fg) = if enabled {
        (ACCENT, SURFACE)
    } else {
        (BORDER, MUTED)
    };
    let b = Button::new(RichText::new(text).strong().color(fg))
        .fill(bg)
        .stroke(Stroke::new(1., if enabled { RUST } else { RULE }))
        .min_size(vec2(118., 34.));
    ui.add_enabled(enabled, b)
}

pub fn choices<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, bool)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for &(option, text, enabled) in options {
            let selected = *value == option;
            let mut b = Button::new(RichText::new(text).color(if selected { RUST } else { INK }))
                .min_size(vec2(56., 29.));
            if selected {
                b = b.fill(SOFT).stroke(Stroke::new(1., ACCENT));
            }
            if ui.add_enabled(enabled, b).clicked() {
                *value = option;
            }
        }
    });
}

pub fn mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    p.rect(rect, 0., SOFT, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    for (x, height) in [(0.28, 0.32), (0.5, 0.60), (0.72, 0.32)] {
        let x = rect.left() + size * x;
        let dy = size * height / 2.;
        p.line_segment(
            [pos2(x, rect.center().y - dy), pos2(x, rect.center().y + dy)],
            Stroke::new(size * 0.085, INK),
        );
    }
}
