use crate::images::Images;
use crate::theme::{RADIUS, palette, regular, strong};
use eframe::egui::{
    self, Align2, Atom, Button, Color32, CornerRadius, Pos2, Rect, Response, RichText, Role, Sense,
    Stroke, StrokeKind, TextureHandle, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::path::PathBuf;
use std::sync::mpsc;

/// The main action on a screen.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let p = palette(ui);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (state, fill) in [
            (&mut widgets.inactive, p.flame),
            (&mut widgets.hovered, p.flame_hover),
            (&mut widgets.active, p.flame_hover),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke.color = p.on_flame;
        }
        let text = RichText::new(text).font(strong(15.0));
        // Growing space on both sides keeps the label centred in any layout.
        let label = (Atom::grow(), text, Atom::grow());
        ui.add(Button::new(label).min_size(vec2(108.0, 34.0)))
    })
    .inner
}

pub fn secondary(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(text).min_size(vec2(0.0, 34.0)))
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(strong(26.0)));
}

pub fn subtitle(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(strong(16.0)));
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let color = palette(ui).muted;
    ui.label(RichText::new(text).color(color))
}

/// A row of choices where one is picked.
pub fn choices<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (value, label) in options {
            if ui
                .add(Button::selectable(current == value, *label))
                .clicked()
            {
                *current = *value;
            }
        }
    });
}

/// A window over everything else, with room around its contents.
pub fn dialog(ui: &Ui, name: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(name)).frame(egui::Frame::popup(ui.style()).inner_margin(20))
}

/// Centred words for a screen with nothing on it.
pub fn empty(ui: &mut Ui, heading: &str, body: &str) {
    ui.add_space((ui.available_height() * 0.28).max(24.0));
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(heading).font(strong(19.0)));
        ui.add_space(2.0);
        ui.set_max_width(440.0);
        muted(ui, body);
    });
}

/// Ask for a program with the system's file window. The receiver disconnects if
/// it's closed without choosing.
pub fn pick_file(ctx: egui::Context) -> mpsc::Receiver<PathBuf> {
    let dialog = rfd::AsyncFileDialog::new().set_title("Choose a program");
    pick(ctx, dialog.pick_file())
}

pub fn pick_folder(ctx: egui::Context) -> mpsc::Receiver<PathBuf> {
    let dialog = rfd::AsyncFileDialog::new().set_title("Choose a library folder");
    pick(ctx, dialog.pick_folder())
}

/// The window blocks, so it's waited for on its own thread. macOS insists on
/// creating it from the main thread, which has already happened by now.
fn pick(
    ctx: egui::Context,
    dialog: impl Future<Output = Option<rfd::FileHandle>> + Send + 'static,
) -> mpsc::Receiver<PathBuf> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        if let Some(chosen) = futures_executor::block_on(dialog) {
            let _ = sender.send(chosen.path().to_owned());
        }
        drop(sender);
        ctx.request_repaint();
    });
    receiver
}

pub fn focus_ring(ui: &Ui, response: &Response, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            CornerRadius::same(radius + 2),
            Stroke::new(2.0, palette(ui).flame),
            StrokeKind::Outside,
        );
    }
}

/// Artwork that acts as a button. Shows drawn cover art until, or unless, the
/// real thing loads.
pub fn art_button(
    ui: &mut Ui,
    images: &mut Images,
    size: Vec2,
    id: u32,
    name: &str,
    url: Option<&str>,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if ui.is_rect_visible(rect) {
        let lift = ui.animate_bool(response.id, response.hovered());
        let rect = rect.translate(vec2(0.0, -3.0 * lift));
        art(ui, images, rect, RADIUS, id, name, url);
        if lift > 0.0 {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(RADIUS),
                Stroke::new(1.5, palette(ui).text.gamma_multiply(lift * 0.7)),
                StrokeKind::Inside,
            );
        }
        focus_ring(ui, &response, RADIUS);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn art(
    ui: &Ui,
    images: &mut Images,
    rect: Rect,
    radius: u8,
    id: u32,
    name: &str,
    url: Option<&str>,
) {
    let frame = ui.ctx().cumulative_frame_nr();
    match url.and_then(|url| images.get(url, frame)) {
        Some(texture) => cover_fit(ui, &texture, rect, radius),
        None => drawn_cover(ui, rect, radius, id, name),
    }
}

/// Fill the rectangle, cropping whatever doesn't fit.
fn cover_fit(ui: &Ui, texture: &TextureHandle, rect: Rect, radius: u8) {
    let image = texture.resolution_vec2();
    let scale = (rect.width() / image.x).max(rect.height() / image.y);
    let shown = rect.size() / (image * scale);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), shown);
    egui::Image::from_texture(texture)
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
}

/// A simple cover in one of a few colours of worn metal, chosen by app id.
fn drawn_cover(ui: &Ui, rect: Rect, radius: u8, id: u32, name: &str) {
    const COLORS: [(u32, u32); 7] = [
        (0x8C3B1B, 0xAE5129),
        (0x2F5F57, 0x43796F),
        (0x5B4037, 0x775649),
        (0x9A6218, 0xBC7E2C),
        (0x6E2A2A, 0x8F3F3C),
        (0x44484D, 0x5C6268),
        (0x6A5A2C, 0x867340),
    ];
    let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let mixed = id.wrapping_mul(2_654_435_761);
    let (base, accent) = COLORS[(mixed >> 16) as usize % COLORS.len()];
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, radius, rgb(base));

    // Concentric rings, like a hob seen from above.
    let corner = [
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.center_bottom(),
    ][(mixed >> 8) as usize % 4];
    let reach = rect.width().min(rect.height());
    for ring in 1..=4 {
        painter.circle_stroke(
            corner,
            reach * 0.21 * ring as f32,
            Stroke::new(reach * 0.055, rgb(accent)),
        );
    }

    if rect.width() > 60.0 && !name.is_empty() {
        let size = (rect.width() * 0.105).clamp(12.0, 26.0);
        let inset = size * 0.9;
        let galley = painter.layout(
            name.to_owned(),
            strong(size),
            Color32::WHITE,
            rect.width() - inset * 2.0,
        );
        painter
            .with_clip_rect(rect.intersect(ui.clip_rect()))
            .galley(rect.min + Vec2::splat(inset), galley, Color32::WHITE);
    }
}

pub fn avatar(
    ui: &Ui,
    images: &mut Images,
    center: Pos2,
    size: f32,
    id: u64,
    name: &str,
    url: Option<&str>,
) {
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    let frame = ui.ctx().cumulative_frame_nr();
    if let Some(texture) = url.and_then(|url| images.get(url, frame)) {
        cover_fit(ui, &texture, rect, 5);
        return;
    }
    drawn_cover(ui, rect, 5, id as u32, "");
    let initial: String = name
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        initial,
        strong(size * 0.42),
        Color32::WHITE,
    );
}

pub fn progress_bar(ui: &mut Ui, fraction: f32, label: &str) {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ProgressIndicator, true, label);
        info.value = Some(f64::from(fraction));
        info
    });
    ui.painter().rect_filled(rect, 4, p.sunken);
    let mut filled = rect;
    filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, 4, p.flame);
}

/// A label and value stacked, for the facts under a game's name.
pub fn fact(ui: &mut Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let color = palette(ui).muted;
        ui.label(RichText::new(label).font(regular(12.5)).color(color));
        ui.label(RichText::new(value).font(strong(14.5)));
    });
    ui.add_space(14.0);
}

/// 12345 as "12,345".
pub fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn playtime(minutes: u32) -> String {
    match minutes {
        0 => "Not played yet".into(),
        1..60 => format!("{minutes} min"),
        60..6000 => format!("{:.1} hours", f64::from(minutes) / 60.0),
        _ => format!("{} hours", minutes / 60),
    }
}

pub fn ago(time: u32) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    since(now.saturating_sub(time.into()))
}

fn since(seconds: u64) -> String {
    let minutes = seconds / 60;
    let days = minutes / 1440;
    let (count, unit) = match () {
        () if minutes < 1 => return "Just now".into(),
        () if minutes < 60 => (minutes, "minute"),
        () if days < 1 => (minutes / 60, "hour"),
        () if days == 1 => return "Yesterday".into(),
        () if days < 31 => (days, "day"),
        () if days < 365 => (days / 30, "month"),
        () => (days / 365, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_time() {
        assert_eq!(since(20), "Just now");
        assert_eq!(since(60), "1 minute ago");
        assert_eq!(since(3 * 3600), "3 hours ago");
        assert_eq!(since(30 * 3600), "Yesterday");
        assert_eq!(since(45 * 86400), "1 month ago");
        assert_eq!(since(800 * 86400), "2 years ago");
        assert_eq!(
            (grouped(999), grouped(1_234_567)),
            ("999".into(), "1,234,567".into())
        );
        assert_eq!(playtime(0), "Not played yet");
        assert_eq!(playtime(90), "1.5 hours");
        assert_eq!(playtime(9000), "150 hours");
    }
}
