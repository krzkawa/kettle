#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
mod browser;
mod demo;
mod images;
mod pages;
mod theme;
mod widgets;

use eframe::egui;
use std::path::PathBuf;
use std::time::Duration;

const HELP: &str = "Kettle, an unofficial Steam client

Usage: kettle [options]

  --demo               Use sample data instead of connecting to Steam
  --page NAME          Open this page first. With --demo: library, game, store,
                       product, profile, friends, downloads, settings or
                       sign-in. Otherwise: store,
                       app:ID for a store page, or web:LINK for a page on
                       Steam's site
  --theme light|dark   Override the theme
  --size WxH           Set the window size
  --screenshot FILE    Save a PNG of the window and quit
  --delay SECONDS      Wait this long before the screenshot";

#[derive(Default)]
pub struct Options {
    pub demo: bool,
    pub page: Option<String>,
    pub theme: Option<egui::ThemePreference>,
    pub size: Option<[f32; 2]>,
    pub screenshot: Option<PathBuf>,
    pub delay: Duration,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--demo" => options.demo = true,
            "--page" => options.page = Some(value()?),
            "--theme" => {
                options.theme = Some(match value()?.as_str() {
                    "light" => egui::ThemePreference::Light,
                    "dark" => egui::ThemePreference::Dark,
                    other => return Err(format!("unknown theme {other}")),
                });
            }
            "--size" => {
                let size = value()?;
                let (w, h) = size.split_once('x').ok_or("--size looks like 1200x800")?;
                let number = |s: &str| s.parse().map_err(|_| "--size looks like 1200x800");
                options.size = Some([number(w)?, number(h)?]);
            }
            "--screenshot" => options.screenshot = Some(value()?.into()),
            "--delay" => {
                let seconds = value()?
                    .parse()
                    .map_err(|_| "--delay takes whole seconds")?;
                options.delay = Duration::from_secs(seconds);
            }
            _ => return Err(HELP.into()),
        }
    }
    Ok(options)
}

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("KETTLE_LOG"))
        .init();
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            println!("{message}");
            return Ok(());
        }
    };
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the icon is a valid PNG");
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kettle")
            .with_app_id("kettle")
            .with_icon(icon)
            .with_inner_size(options.size.unwrap_or([1180.0, 780.0]))
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Kettle",
        native,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx, options)?))),
    )
}
