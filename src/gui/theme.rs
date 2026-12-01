//! Crew's look: quiet near-black (or paper-white) surfaces, generous spacing, and colour that
//! comes from the bots themselves (their avatars and accents), close in spirit to Grok Bot's
//! minimal chat app without copying it.

use egui::{Color32, CornerRadius, Stroke, Theme, Visuals};

pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub user_bubble: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub ok: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x0f, 0x10, 0x12),
    sidebar: Color32::from_rgb(0x15, 0x16, 0x19),
    surface: Color32::from_rgb(0x1a, 0x1b, 0x1f),
    raised: Color32::from_rgb(0x24, 0x26, 0x2b),
    border: Color32::from_rgb(0x2c, 0x2e, 0x34),
    text: Color32::from_rgb(0xec, 0xed, 0xef),
    muted: Color32::from_rgb(0x8d, 0x91, 0x99),
    accent: Color32::from_rgb(0x9a, 0xb8, 0xff),
    accent_soft: Color32::from_rgb(0x22, 0x2b, 0x40),
    user_bubble: Color32::from_rgb(0x26, 0x28, 0x2e),
    danger: Color32::from_rgb(0xf0, 0x71, 0x6b),
    warn: Color32::from_rgb(0xf2, 0xb5, 0x5a),
    ok: Color32::from_rgb(0x79, 0xd2, 0x8c),
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xfb, 0xfb, 0xfa),
    sidebar: Color32::from_rgb(0xf2, 0xf2, 0xf0),
    surface: Color32::from_rgb(0xff, 0xff, 0xff),
    raised: Color32::from_rgb(0xec, 0xec, 0xea),
    border: Color32::from_rgb(0xdd, 0xdd, 0xda),
    text: Color32::from_rgb(0x17, 0x18, 0x1a),
    muted: Color32::from_rgb(0x66, 0x69, 0x70),
    accent: Color32::from_rgb(0x2f, 0x5b, 0xd6),
    accent_soft: Color32::from_rgb(0xe3, 0xea, 0xfb),
    user_bubble: Color32::from_rgb(0xec, 0xec, 0xea),
    danger: Color32::from_rgb(0xc4, 0x36, 0x30),
    warn: Color32::from_rgb(0xa8, 0x63, 0x00),
    ok: Color32::from_rgb(0x2a, 0x86, 0x45),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

fn visuals(p: &Palette, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let r = CornerRadius::same(10);
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.faint_bg_color = p.surface;
    v.extreme_bg_color = p.surface;
    v.code_bg_color = p.raised;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.override_text_color = Some(p.text);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_fill = p.surface;
    v.widgets.noninteractive.weak_bg_fill = p.surface;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.bg_fill = p.raised;
    v.widgets.inactive.weak_bg_fill = p.raised;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_fill = p.accent_soft;
    v.widgets.hovered.weak_bg_fill = p.accent_soft;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.bg_fill = p.accent_soft;
    v.widgets.active.weak_bg_fill = p.accent_soft;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v
}

pub fn install(ctx: &egui::Context, dark: bool, scale: f32) {
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, true));
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, false));
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(12.5, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(15.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.5, FontFamily::Monospace)),
            (TextStyle::Heading, FontId::new(22.0, FontFamily::Proportional)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 26.0;
    });
    ctx.set_zoom_factor(scale.clamp(0.6, 2.5));
}

/// System fonts as fallbacks so other scripts and symbols render (nothing is bundled).
const FALLBACK_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    // macOS
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/System/Library/Fonts/Apple Symbols.ttf",
];

pub fn install_fallback_fonts(ctx: &egui::Context) -> usize {
    let mut defs = egui::FontDefinitions::default();
    let mut added = 0;
    for path in FALLBACK_FONTS {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let name = format!("system:{path}");
        defs.font_data.insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            defs.families.entry(fam).or_default().push(name.clone());
        }
        added += 1;
    }
    if added > 0 {
        ctx.set_fonts(defs);
    }
    added
}

pub fn rgb(c: u32) -> Color32 {
    Color32::from_rgb(((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8)
}
