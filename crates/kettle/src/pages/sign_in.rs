use crate::app::{Model, Page, scroll_page};
use crate::backend::{Command, EngineState, SignInStep};
use crate::theme::{RADIUS, palette, strong};
use crate::widgets::{self, muted, primary};
use eframe::egui::{
    Color32, CornerRadius, Key, Label, Rect, RichText, Role, Sense, TextEdit, Ui, WidgetInfo, vec2,
};

#[derive(Default)]
pub struct Form {
    account: String,
    password: String,
    code: String,
    /// The kind of code Steam wants: `email` or `device`.
    wanted: Option<String>,
    /// Waiting for approval on the phone.
    approve: bool,
    scanned: bool,
    waiting: bool,
    error: Option<String>,
    /// Rows of dark and light squares.
    qr: Option<(usize, Vec<bool>)>,
    qr_requested: bool,
}

impl Form {
    pub fn advance(&mut self, step: SignInStep) {
        self.error = None;
        match step {
            SignInStep::Qr(link) => self.show_qr(&link),
            SignInStep::Scanned => self.scanned = true,
            SignInStep::Approve => self.approve = true,
            SignInStep::Code(kind) => self.wanted = Some(kind),
            SignInStep::Failed(error) => {
                *self = Form {
                    account: std::mem::take(&mut self.account),
                    qr_requested: true,
                    error: Some(error),
                    ..Form::default()
                };
            }
        }
    }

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
        if form.wanted.is_none() && !form.approve {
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
            model.go(Page::Store);
        }
    });
}

/// Shown until Aurelia is here.
pub fn set_up(ui: &mut Ui, model: &mut Model) {
    scroll_page(ui, "set up", |ui| {
        ui.set_max_width(560.0);
        ui.add_space(30.0);
        ui.label(RichText::new("One thing to set up").font(strong(30.0)));
        ui.add_space(8.0);
        ui.label("Kettle is the window. The Steam work, such as signing in, installing and starting games, is done by Aurelia, a free program made by other people.");
        ui.label("Kettle gets it from its page on GitHub, about 15 MB, and checks that it's exactly the version Kettle was made for.");
        ui.add_space(10.0);
        if model.engine == EngineState::Downloading {
            ui.horizontal(|ui| {
                ui.spinner();
                muted(ui, "Downloading Aurelia…");
            });
        } else if primary(ui, "Get Aurelia").clicked() {
            model.send(Command::SetUpEngine);
        }
        ui.add_space(8.0);
        if ui.link("About Aurelia").clicked() {
            model.send(Command::Open("https://github.com/Drackrath/Aurelia".into()));
        }
        if ui.link("Look around the store first").clicked() {
            model.go(Page::Store);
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
    let hint = if form.scanned {
        "Scanned. Now approve it on your phone."
    } else {
        "Open the Steam app, go to Steam Guard, and scan this."
    };
    muted(ui, hint);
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
        "Your password goes to Aurelia, which signs in to Steam. Kettle doesn't keep it.",
    );
}

fn guard(ui: &mut Ui, model: &mut Model, form: &mut Form) {
    ui.set_max_width(420.0);
    if form.approve && form.wanted.is_none() {
        ui.label("Approve this sign-in in the Steam app on your phone.");
        ui.spinner();
    }
    if let Some(kind) = form.wanted.clone() {
        let source = match kind.as_str() {
            "email" => "the email Steam just sent you",
            _ => "the Steam app",
        };
        ui.label(format!("Enter the code from {source}:"));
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
                model.send(Command::SubmitCode(std::mem::take(&mut form.code)));
                form.waiting = true;
            }
        });
    }
    ui.add_space(8.0);
    if ui.link("Start again").clicked() {
        model.send(Command::CancelSignIn);
        *form = Form::default();
    }
}
