use crate::app::{Download, DownloadState, Model, Page, Speed, scroll_page};
use crate::backend::Command;
use crate::theme::{RADIUS, palette, strong};
use crate::widgets;
use eframe::egui::{Align, Label, Layout, Rect, RichText, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use kettle_core::content::install::Stage;
use kettle_core::{Os, format_bytes};

/// One line on how a download is going.
pub fn describe(download: &Download) -> String {
    let now = download.snapshot();
    let sizes = format!("{} of {}", format_bytes(now.done), format_bytes(now.total));
    match &download.state {
        DownloadState::Queued => "Waiting for the current download".into(),
        DownloadState::Paused if now.total == 0 => "Paused".into(),
        DownloadState::Paused => format!("Paused at {sizes}"),
        DownloadState::Finished => format!("Finished, {}", format_bytes(now.total)),
        DownloadState::Failed(error) => error.clone(),
        DownloadState::Active => match now.stage {
            Stage::Preparing => "Getting the file list…".into(),
            Stage::Checking => format!("Checking files, {sizes}"),
            Stage::Finishing => "Finishing…".into(),
            Stage::Downloading => {
                let speed = download.speed.bytes_per_second;
                if speed < 1.0 {
                    return sizes;
                }
                let left = now.total.saturating_sub(now.done) as f64 / speed;
                format!(
                    "{sizes} at {}/s, {} left",
                    format_bytes(speed as u64),
                    duration(left)
                )
            }
        },
    }
}

fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil() as u64;
    match minutes {
        0..=1 => "about a minute".into(),
        2..60 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

pub fn show(ui: &mut Ui, model: &mut Model) {
    scroll_page(ui, "downloads", |ui| {
        widgets::title(ui, "Downloads");
        ui.add_space(8.0);
        if model.downloads.is_empty() {
            widgets::empty(
                ui,
                "No downloads",
                "Games you install show up here. They download one at a time, and you can pause whenever you like.",
            );
            return;
        }
        graph(ui, model);
        let mut commands = Vec::new();
        let mut open = None;
        let mut clear = None;
        for download in &model.downloads {
            let app = download.app;
            let p = palette(ui);
            ui.horizontal(|ui| {
                let header = model.store.get(&app).and_then(|s| s.header.clone());
                let (art, _) = ui.allocate_exact_size(vec2(150.0, 70.0), Sense::hover());
                widgets::art(
                    ui,
                    &mut model.images,
                    art,
                    RADIUS,
                    app,
                    "",
                    header.as_deref(),
                );
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = match download.state {
                        DownloadState::Queued | DownloadState::Active => "Pause",
                        DownloadState::Paused => "Resume",
                        DownloadState::Failed(_) => "Try again",
                        DownloadState::Finished => "Clear",
                    };
                    if widgets::secondary(ui, button).clicked() {
                        match download.state {
                            DownloadState::Queued | DownloadState::Active => {
                                commands.push(Command::Pause(app));
                            }
                            DownloadState::Finished => clear = Some(app),
                            _ => {
                                let os = model
                                    .games
                                    .get(&app)
                                    .and_then(|g| g.ours.as_ref())
                                    .map_or(Os::current(), |o| o.os);
                                commands.push(Command::Install { app, os });
                            }
                        }
                    }
                    ui.add_space(8.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.add_space(4.0);
                        let name = RichText::new(&download.name).font(strong(15.5));
                        if ui
                            .add(Label::new(name).truncate().sense(Sense::click()))
                            .on_hover_cursor(eframe::egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            open = Some(app);
                        }
                        if download.busy() || download.state == DownloadState::Paused {
                            let now = download.snapshot();
                            let fraction = now.done as f32 / now.total.max(1) as f32;
                            widgets::progress_bar(ui, fraction, &download.name);
                        }
                        let failed = matches!(download.state, DownloadState::Failed(_));
                        let color = if failed { p.bad } else { p.muted };
                        ui.add(Label::new(RichText::new(describe(download)).color(color)).wrap());
                    });
                });
            });
            ui.add_space(14.0);
        }
        for command in commands {
            model.send(command);
        }
        if let Some(app) = clear {
            model.downloads.retain(|d| d.app != app);
        }
        if let Some(app) = open {
            model.go(Page::Game(app));
        }
    });
}

/// Speed over the last minute or so of the current download.
fn graph(ui: &mut Ui, model: &Model) {
    let current = model
        .downloads
        .iter()
        .find(|d| d.state == DownloadState::Active);
    let Some(speed) = current.map(|d| &d.speed) else {
        return;
    };
    let p = palette(ui);
    let peak = speed.history.iter().copied().fold(0.0, f64::max);
    ui.horizontal(|ui| {
        let now = format!("{}/s", format_bytes(speed.bytes_per_second as u64));
        widgets::fact(ui, "Speed", &now);
        widgets::fact(ui, "Fastest", &format!("{}/s", format_bytes(peak as u64)));
        let limit = match model.settings.speed_limit {
            0 => "None".to_owned(),
            limit => format!("{}/s", format_bytes(limit)),
        };
        widgets::fact(ui, "Limit", &limit);
    });
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Image, true, "Download speed over the last minute")
    });
    ui.painter().rect_filled(rect, RADIUS, p.sunken);
    if speed.history.len() > 1 && peak > 0.0 {
        let step = rect.width() / (Speed::READINGS - 1) as f32;
        // The newest reading sits at the right edge.
        let first = rect.right() - step * (speed.history.len() - 1) as f32;
        let bar = p.good.gamma_multiply(0.55);
        for (i, value) in speed.history.iter().enumerate() {
            let height = (value / peak) as f32 * (rect.height() - 12.0);
            let x = first + step * i as f32;
            let column = Rect::from_min_max(
                pos2((x - step + 1.0).max(rect.left()), rect.bottom() - height),
                pos2(x, rect.bottom()),
            );
            ui.painter().rect_filled(column, 0, bar);
        }
    }
    ui.add_space(20.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left() {
        assert_eq!(duration(5.0), "about a minute");
        assert_eq!(duration(61.0), "2 min");
        assert_eq!(duration(3600.0 * 2.5), "2 h 30 min");
    }
}
