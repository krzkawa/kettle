//! Kettle's look, after an old iron kettle: rust-brown bars, warm iron or
//! paper surfaces, bright rust for the main action, and verdigris for anything
//! that's installed, online or going well.

use eframe::egui::epaint::text::{FontData, FontPriority, InsertFontFamily, VariationCoords};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, Ui,
    Vec2, epaint::text::FontInsert,
};
use std::path::Path;

pub const RADIUS: u8 = 6;
pub const PAGE_MARGIN: i8 = 22;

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
    rail: Color32::from_rgb(0x5A, 0x2A, 0x18),
    rail_selected: Color32::from_rgb(0x8A, 0x45, 0x27),
    rail_text: Color32::from_rgb(0xFB, 0xF1, 0xEA),
    rail_muted: Color32::from_rgb(0xE0, 0xBF, 0xAE),
    surface: Color32::from_rgb(0xF7, 0xF2, 0xEE),
    raised: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    sunken: Color32::from_rgb(0xEC, 0xE3, 0xDC),
    line: Color32::from_rgb(0xDC, 0xCF, 0xC6),
    text: Color32::from_rgb(0x24, 0x18, 0x13),
    muted: Color32::from_rgb(0x6B, 0x57, 0x4D),
    flame: Color32::from_rgb(0xB7, 0x41, 0x0E),
    flame_hover: Color32::from_rgb(0x96, 0x35, 0x0B),
    good: Color32::from_rgb(0x1F, 0x6F, 0x5C),
    bad: Color32::from_rgb(0xA3, 0x12, 0x2A),
    on_flame: Color32::WHITE,
};

const DARK: Palette = Palette {
    rail: Color32::from_rgb(0x2C, 0x17, 0x10),
    rail_selected: Color32::from_rgb(0x6B, 0x33, 0x1C),
    rail_text: Color32::from_rgb(0xFB, 0xF1, 0xEA),
    rail_muted: Color32::from_rgb(0xCF, 0xAE, 0x9E),
    surface: Color32::from_rgb(0x17, 0x11, 0x0F),
    raised: Color32::from_rgb(0x24, 0x1B, 0x17),
    sunken: Color32::from_rgb(0x10, 0x0B, 0x09),
    line: Color32::from_rgb(0x42, 0x30, 0x2A),
    text: Color32::from_rgb(0xF0, 0xE6, 0xE0),
    muted: Color32::from_rgb(0xB3, 0x9E, 0x94),
    flame: Color32::from_rgb(0xB7, 0x41, 0x0E),
    flame_hover: Color32::from_rgb(0xCB, 0x4C, 0x15),
    good: Color32::from_rgb(0x74, 0xC2, 0xAB),
    bad: Color32::from_rgb(0xFF, 0x8F, 0x8A),
    on_flame: Color32::WHITE,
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
                (TextStyle::Body, regular(14.0)),
                (TextStyle::Button, regular(14.0)),
                (TextStyle::Small, regular(12.5)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ]
            .into();
            style.spacing.item_spacing = Vec2::new(9.0, 6.0);
            style.spacing.button_padding = Vec2::new(12.0, 5.0);
            style.spacing.interact_size.y = 29.0;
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
