//! Kettle's look, after enamel kitchenware: a deep green rail, pale or
//! near-black enamel surfaces, and one flame colour kept for the main action.

use eframe::egui::epaint::text::{FontData, FontPriority, InsertFontFamily, VariationCoords};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, Ui,
    Vec2, epaint::text::FontInsert,
};
use std::path::Path;

pub const RADIUS: u8 = 6;
pub const PAGE_MARGIN: i8 = 28;

#[derive(Clone, Copy)]
pub struct Palette {
    pub rail: Color32,
    pub rail_selected: Color32,
    pub rail_text: Color32,
    pub rail_muted: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub sunken: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub flame: Color32,
    pub flame_hover: Color32,
    pub on_flame: Color32,
    pub good: Color32,
    pub bad: Color32,
}

const LIGHT: Palette = Palette {
    rail: Color32::from_rgb(0x10, 0x42, 0x3B),
    rail_selected: Color32::from_rgb(0x1D, 0x5C, 0x52),
    rail_text: Color32::from_rgb(0xF0, 0xF5, 0xF2),
    rail_muted: Color32::from_rgb(0xA3, 0xC4, 0xBA),
    surface: Color32::from_rgb(0xF4, 0xF5, 0xF1),
    raised: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    sunken: Color32::from_rgb(0xE6, 0xE9, 0xE3),
    line: Color32::from_rgb(0xD3, 0xD8, 0xD0),
    text: Color32::from_rgb(0x18, 0x21, 0x1E),
    muted: Color32::from_rgb(0x55, 0x64, 0x5E),
    flame: Color32::from_rgb(0xC6, 0x3F, 0x0A),
    flame_hover: Color32::from_rgb(0xA9, 0x34, 0x05),
    on_flame: Color32::WHITE,
    good: Color32::from_rgb(0x1B, 0x71, 0x54),
    bad: Color32::from_rgb(0xAE, 0x1E, 0x2E),
};

const DARK: Palette = Palette {
    rail: Color32::from_rgb(0x0C, 0x30, 0x2B),
    rail_selected: Color32::from_rgb(0x19, 0x4B, 0x43),
    surface: Color32::from_rgb(0x13, 0x18, 0x16),
    raised: Color32::from_rgb(0x1D, 0x24, 0x21),
    sunken: Color32::from_rgb(0x0C, 0x10, 0x0E),
    line: Color32::from_rgb(0x30, 0x3A, 0x36),
    text: Color32::from_rgb(0xE8, 0xED, 0xEA),
    muted: Color32::from_rgb(0x9A, 0xA8, 0xA2),
    flame_hover: Color32::from_rgb(0xDB, 0x4E, 0x15),
    good: Color32::from_rgb(0x62, 0xC4, 0xA3),
    bad: Color32::from_rgb(0xF2, 0x8B, 0x92),
    ..LIGHT
};

pub fn palette(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            let p = if theme == Theme::Dark { DARK } else { LIGHT };
            style.text_styles = [
                (TextStyle::Heading, strong(24.0)),
                (TextStyle::Body, regular(14.5)),
                (TextStyle::Button, regular(14.5)),
                (TextStyle::Small, regular(12.5)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ]
            .into();
            style.spacing.item_spacing = Vec2::new(10.0, 8.0);
            style.spacing.button_padding = Vec2::new(14.0, 7.0);
            style.spacing.interact_size.y = 34.0;
            style.spacing.window_margin = Margin::same(22);
            style.spacing.menu_margin = Margin::same(6);
            style.interaction.selectable_labels = false;

            let v = &mut style.visuals;
            v.panel_fill = p.surface;
            v.window_fill = p.raised;
            v.window_stroke = Stroke::new(1.0, p.line);
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(8);
            v.window_shadow = Shadow {
                offset: [0, 12],
                blur: 40,
                spread: 0,
                color: Color32::from_black_alpha(70),
            };
            v.popup_shadow = Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(50),
            };
            v.extreme_bg_color = p.sunken;
            v.text_edit_bg_color = Some(p.raised);
            v.faint_bg_color = p.sunken;
            v.hyperlink_color = p.good;
            v.warn_fg_color = p.flame;
            v.error_fg_color = p.bad;
            v.weak_text_color = Some(p.muted);
            v.selection.bg_fill = p.rail_selected;
            v.selection.stroke = Stroke::new(2.0, p.rail_text);
            let radius = CornerRadius::same(RADIUS);
            for (w, fill, line, text) in [
                (&mut v.widgets.noninteractive, p.raised, p.line, p.text),
                (&mut v.widgets.inactive, p.raised, p.line, p.text),
                (&mut v.widgets.hovered, p.sunken, p.muted, p.text),
                (&mut v.widgets.active, p.sunken, p.text, p.text),
                (&mut v.widgets.open, p.sunken, p.muted, p.text),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, line);
                w.fg_stroke = Stroke::new(1.0, text);
                w.corner_radius = radius;
                w.expansion = 0.0;
            }
        });
    }
}

/// Use the system's own interface font where we know where to find it. The
/// built-in font remains as a fallback everywhere.
fn install_fonts(ctx: &egui::Context) {
    // (regular, strong, whether the file has adjustable weight)
    const KNOWN: [(&str, &str, bool); 7] = [
        (
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNS.ttf",
            true,
        ),
        (
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\seguisb.ttf",
            false,
        ),
        (
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
            false,
        ),
        (
            "/usr/share/fonts/cantarell/Cantarell-VF.otf",
            "/usr/share/fonts/cantarell/Cantarell-VF.otf",
            true,
        ),
        (
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            false,
        ),
        (
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            false,
        ),
        (
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            false,
        ),
    ];
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .insert(FontFamily::Name("strong".into()), fallback);
    ctx.set_fonts(fonts);

    let read = |path: &str| std::fs::read(Path::new(path)).ok();
    let Some((regular, strong, variable)) = KNOWN
        .iter()
        .find_map(|(r, s, v)| Some((read(r)?, read(s)?, *v)))
    else {
        return;
    };
    for (name, data, family, weight) in [
        ("ui", regular, FontFamily::Proportional, 420.0),
        (
            "ui-strong",
            strong,
            FontFamily::Name("strong".into()),
            680.0,
        ),
    ] {
        let mut data = FontData::from_owned(data);
        if variable {
            data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        }
        ctx.add_font(FontInsert::new(
            name,
            data,
            vec![InsertFontFamily {
                family,
                priority: FontPriority::Highest,
            }],
        ));
    }
}
