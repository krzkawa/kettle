use crate::app::{Model, Page, scroll_page};
use crate::backend::Command;
use crate::theme::{RADIUS, palette, strong};
use crate::widgets::{self, muted, primary};
use eframe::egui::{
    Color32, CornerRadius, Key, Label, Rect, RichText, Role, Sense, TextEdit, Ui, WidgetInfo, vec2,
};
use kettle_core::auth::Guard;

#[derive(Default)]
pub struct Form {
    account: String,
    password: String,
    code: String,
    pub guards: Vec<Guard>,
    pub waiting: bool,
    pub error: Option<String>,
    /// Rows of dark and light squares.
    qr: Option<(usize, Vec<bool>)>,
    qr_requested: bool,
}

impl Form {
    pub fn show_qr(&mut self, link: &str) {
        self.qr = qrcode::QrCode::new(link).ok().map(|code| {
            let width = code.width();
            let dark = code
                .into_colors()
                .into_iter()
                .map(|c| c == qrcode::Color::Dark);
            (width, dark.collect())
        });
    }
}

pub fn show(ui: &mut Ui, model: &mut Model, form: &mut Form) {
    if !form.qr_requested && form.error.is_none() {
        form.qr_requested = true;
        model.send(Command::SignInWithQr);
    }
    scroll_page(ui, "sign in", |ui| {
        ui.add_space((ui.available_height() * 0.08).min(60.0));
        ui.label(RichText::new("Sign in to Steam").font(strong(30.0)));
        ui.add_space(18.0);
        if let Some(error) = &form.error {
            let color = palette(ui).bad;
            ui.add(Label::new(RichText::new(error).color(color)).wrap());
            ui.add_space(8.0);
        }
        if form.guards.is_empty() {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(270.0);
                    qr(ui, model, form);
                });
                ui.add_space(36.0);
                ui.vertical(|ui| {
                    ui.set_width(300.0_f32.min(ui.available_width()));
                    password(ui, model, form);
                });
            });
        } else {
            guard(ui, model, form);
        }
        ui.add_space(26.0);
        if ui.link("Look around without signing in").clicked() {
            model.send(Command::CancelSignIn);
            form.qr_requested = false;
            form.qr = None;
            model.page = Page::Store;
        }
    });
}

fn qr(ui: &mut Ui, model: &mut Model, form: &mut Form) {
    widgets::subtitle(ui, "With your phone");
    let (rect, response) = ui.allocate_exact_size(vec2(230.0, 230.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Sign-in QR code"));
    // Always dark on white: many scanners can't read inverted codes.
    ui.painter()
        .rect_filled(rect, CornerRadius::same(RADIUS), Color32::WHITE);
    match &form.qr {
        Some((width, squares)) => {
            let area = rect.shrink(18.0);
            let cell = area.width() / *width as f32;
            for (i, _) in squares.iter().enumerate().filter(|(_, dark)| **dark) {
                let corner = area.min + vec2((i % width) as f32, (i / width) as f32) * cell;
                // Slight overlap hides seams between squares.
                let square = Rect::from_min_size(corner, vec2(cell + 0.3, cell + 0.3));
                ui.painter().rect_filled(square, 0, Color32::BLACK);
            }
        }
        None => {
            let text = if form.error.is_some() {
                "No code"
            } else {
                "Getting a code…"
            };
            ui.painter().text(
                rect.center(),
                eframe::egui::Align2::CENTER_CENTER,
                text,
                crate::theme::regular(14.0),
                Color32::DARK_GRAY,
            );
        }
    }
    muted(ui, "Open the Steam app, go to Steam Guard, and scan this.");
    if form.error.is_some() && ui.button("Get a new code").clicked() {
        form.error = None;
        form.qr = None;
        form.qr_requested = true;
        model.send(Command::SignInWithQr);
    }
}

fn password(ui: &mut Ui, model: &mut Model, form: &mut Form) {
    widgets::subtitle(ui, "With your password");
    let width = ui.available_width();
    let label = ui.label("Account name");
    ui.add(TextEdit::singleline(&mut form.account).desired_width(width))
        .labelled_by(label.id);
    let label = ui.label("Password");
    let edit = ui
        .add(
            TextEdit::singleline(&mut form.password)
                .password(true)
                .desired_width(width),
        )
        .labelled_by(label.id);
    let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    ui.add_space(6.0);
    let ready = !form.account.trim().is_empty() && !form.password.is_empty() && !form.waiting;
    let text = if form.waiting {
        "Signing in…"
    } else {
        "Sign in"
    };
    let clicked = ui
        .add_enabled_ui(ready, |ui| primary(ui, text))
        .inner
        .clicked();
    if ready && (clicked || entered) {
        form.waiting = true;
        form.error = None;
        model.send(Command::SignInWithPassword {
            account: form.account.trim().to_owned(),
            password: std::mem::take(&mut form.password),
        });
    }
    muted(
        ui,
        "Your password is encrypted before it's sent to Steam, and Kettle doesn't keep it.",
    );
}

fn guard(ui: &mut Ui, model: &mut Model, form: &mut Form) {
    ui.set_max_width(420.0);
    let approval = form.guards.iter().find(|g| !g.needs_code()).copied();
    let code = form.guards.iter().find(|g| g.needs_code()).copied();
    match approval {
        Some(Guard::EmailApproval) => {
            ui.label("Follow the link in the email Steam just sent you.");
        }
        Some(_) => {
            ui.label("Approve this sign-in in the Steam app on your phone.");
        }
        None => {}
    }
    if let Some(kind) = code {
        let source = match kind {
            Guard::EmailCode => "the email Steam just sent you",
            _ => "the Steam app",
        };
        let text = if approval.is_some() {
            format!("Or enter the code from {source}:")
        } else {
            format!("Enter the code from {source}:")
        };
        ui.label(text);
        ui.horizontal(|ui| {
            let edit = ui.add(
                TextEdit::singleline(&mut form.code)
                    .char_limit(8)
                    .desired_width(120.0)
                    .font(strong(18.0)),
            );
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ready = form.code.trim().len() >= 5;
            let clicked = ui
                .add_enabled_ui(ready, |ui| primary(ui, "Continue"))
                .inner
                .clicked();
            if ready && (clicked || entered) {
                form.error = None;
                model.send(Command::SubmitCode {
                    guard: kind,
                    code: std::mem::take(&mut form.code),
                });
            }
        });
    }
    ui.add_space(8.0);
    if ui.link("Start again").clicked() {
        model.send(Command::CancelSignIn);
        *form = Form::default();
    }
}
