//! A small browser inside the window, for Steam's own pages: buying, the
//! account, the market. It uses the web engine the system already has, so
//! nothing is bundled, and it only exists while it's needed.
//!
//! Kettle never reads or fills in these pages. Signing in and paying happen
//! between the player and the site, whose address is always shown.

use std::time::Duration;

/// How long a page is kept after leaving it, so a checkout isn't lost to a
/// stray click.
pub const KEEP: Duration = Duration::from_secs(180);

/// Whether a link belongs in Kettle's browser. Everything else goes to the
/// player's own.
pub fn is_steam(url: &str) -> bool {
    host(url).is_some_and(|host| {
        ["steampowered.com", "steamcommunity.com"]
            .iter()
            .any(|site| host == *site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.')))
    })
}

/// The host of a secure address. Anything unusual gives `None`.
pub fn host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let host = &rest[..end];
    // Names before an @ are a classic way to disguise an address.
    (!host.is_empty() && !host.contains('@')).then_some(host)
}

#[cfg(any(target_os = "macos", windows))]
pub use embedded::{Action, Browser};

#[cfg(any(target_os = "macos", windows))]
mod embedded {
    use super::host;
    use crate::theme::{palette, regular, strong};
    use anyhow::{Context as _, Result};
    use eframe::egui::{self, Align, Frame, Label, Layout, Margin, Panel, RichText, Ui};
    use std::sync::{Arc, Mutex, MutexGuard};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

    #[derive(Default)]
    struct Status {
        url: String,
        loading: bool,
        /// A link that wanted a window of its own.
        opened: Option<String>,
    }

    type Shared = Arc<Mutex<Status>>;

    fn lock(status: &Shared) -> MutexGuard<'_, Status> {
        status.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub struct Browser {
        view: WebView,
        status: Shared,
        visible: bool,
        bounds: Option<egui::Rect>,
        // Dropped after the view that uses it.
        _context: WebContext,
    }

    /// What the toolbar asks for.
    pub enum Action {
        Close,
        OpenOutside(String),
    }

    #[cfg(target_os = "macos")]
    impl Drop for Browser {
        fn drop(&mut self) {
            super::edit_menu::show(false);
        }
    }

    impl Browser {
        pub fn open(ctx: &egui::Context, frame: &eframe::Frame, url: &str) -> Result<Self> {
            host(url).context("only secure pages can be opened here")?;
            Self::build(ctx, frame, url)
        }

        /// An empty one, for clearing what earlier ones stored.
        pub fn blank(ctx: &egui::Context, frame: &eframe::Frame) -> Result<Self> {
            Self::build(ctx, frame, "about:blank")
        }

        fn build(ctx: &egui::Context, frame: &eframe::Frame, url: &str) -> Result<Self> {
            let status = Shared::default();
            lock(&status).url = url.to_owned();
            let mut context =
                WebContext::new(dirs::cache_dir().map(|d| d.join("Kettle").join("web")));
            let (loads, windows) = (status.clone(), status.clone());
            let (repaint_load, repaint_window) = (ctx.clone(), ctx.clone());
            let view = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(url)
                // Pages use data and blob addresses for their own frames.
                .with_navigation_handler(|url| {
                    ["https://", "about:", "data:", "blob:"]
                        .iter()
                        .any(|start| url.starts_with(start))
                })
                .with_new_window_req_handler(move |url, _| {
                    lock(&windows).opened = Some(url);
                    repaint_window.request_repaint();
                    NewWindowResponse::Deny
                })
                .with_download_started_handler(|_, _| false)
                .with_on_page_load_handler(move |event, url| {
                    let mut status = lock(&loads);
                    status.loading = matches!(event, PageLoadEvent::Started);
                    tracing::debug!(host = host(&url), loading = status.loading, "page");
                    status.url = url;
                    repaint_load.request_repaint();
                })
                .with_visible(false)
                .build_as_child(frame)
                .context("this system's web engine didn't start")?;
            Ok(Browser {
                view,
                status,
                visible: false,
                bounds: None,
                _context: context,
            })
        }

        /// Sign out of every site and forget what was stored. The page itself is
        /// emptied too, so nothing of it can be seen again.
        pub fn forget(&self) -> Result<()> {
            // Emptied first, or the page could store something again.
            self.view.load_html("")?;
            Ok(self.view.clear_all_browsing_data()?)
        }

        pub fn go(&self, url: &str) -> Result<()> {
            host(url).context("only secure pages can be opened here")?;
            Ok(self.view.load_url(url)?)
        }

        /// The web page is drawn by the system on top of everything of ours, so
        /// it has to step aside for menus and other pages.
        pub fn set_visible(&mut self, visible: bool) {
            if visible != self.visible && self.view.set_visible(visible).is_ok() {
                self.visible = visible;
                #[cfg(target_os = "macos")]
                super::edit_menu::show(visible);
                if !visible {
                    let _ = self.view.focus_parent();
                }
            }
        }

        pub fn show(&mut self, ui: &mut Ui) -> Option<Action> {
            let (url, loading, opened) = {
                let mut status = lock(&self.status);
                (status.url.clone(), status.loading, status.opened.take())
            };
            if let Some(link) = opened {
                let _ = self.go(&link);
            }
            let p = palette(ui);
            let mut action = None;
            Panel::top("browser toolbar")
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.raised)
                        .inner_margin(Margin::symmetric(12, 7)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let back = self.view.can_go_back().unwrap_or(false);
                        let forward = self.view.can_go_forward().unwrap_or(false);
                        if ui.add_enabled(back, egui::Button::new("Back")).clicked() {
                            let _ = self.view.go_back();
                        }
                        let button = egui::Button::new("Forward");
                        if ui.add_enabled(forward, button).clicked() {
                            let _ = self.view.go_forward();
                        }
                        if ui.button("Reload").clicked() {
                            let _ = self.view.reload();
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                action = Some(Action::Close);
                            }
                            if ui.button("Open in my browser").clicked() {
                                action = Some(Action::OpenOutside(url.clone()));
                            }
                            if loading {
                                ui.spinner();
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                // The host is what tells a real page from a fake.
                                let site = host(&url).unwrap_or("Loading…");
                                ui.label(RichText::new(site).font(strong(14.0)));
                                let rest = url.split_once(site).map_or("", |u| u.1);
                                let rest = RichText::new(rest).font(regular(12.5)).color(p.muted);
                                ui.add(Label::new(rest).truncate());
                            });
                        });
                    });
                });
            let area = ui.available_rect_before_wrap();
            if self.bounds != Some(area) {
                let zoom = f64::from(ui.ctx().zoom_factor());
                let scaled = |v: f32| f64::from(v) * zoom;
                let bounds = Rect {
                    position: LogicalPosition::new(scaled(area.left()), scaled(area.top())).into(),
                    size: LogicalSize::new(scaled(area.width()), scaled(area.height())).into(),
                };
                if self.view.set_bounds(bounds).is_ok() {
                    self.bounds = Some(area);
                }
            }
            action
        }
    }
}

/// On a Mac, copy and paste reach a web page only through an Edit menu. It's
/// there just while the page is, because Kettle's own fields don't use it.
#[cfg(target_os = "macos")]
mod edit_menu {
    use objc2::runtime::Sel;
    use objc2::{MainThreadMarker, MainThreadOnly, sel};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    pub fn show(wanted: bool) {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(bar) = NSApplication::sharedApplication(main).mainMenu() else {
            return;
        };
        let title = NSString::from_str("Edit");
        match (wanted, bar.itemWithTitle(&title)) {
            (true, None) => {
                let menu = NSMenu::initWithTitle(NSMenu::alloc(main), &title);
                let entries: [(&str, Sel, &str); 5] = [
                    ("Undo", sel!(undo:), "z"),
                    ("Cut", sel!(cut:), "x"),
                    ("Copy", sel!(copy:), "c"),
                    ("Paste", sel!(paste:), "v"),
                    ("Select All", sel!(selectAll:), "a"),
                ];
                for (name, action, key) in entries {
                    let (name, key) = (NSString::from_str(name), NSString::from_str(key));
                    // SAFETY: these are the system's standard editing actions,
                    // sent to whichever view has the keyboard.
                    unsafe {
                        menu.addItemWithTitle_action_keyEquivalent(&name, Some(action), &key)
                    };
                }
                let item = NSMenuItem::new(main);
                item.setTitle(&title);
                item.setSubmenu(Some(&menu));
                bar.addItem(&item);
            }
            (false, Some(item)) => bar.removeItem(&item),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_steam_pages_open_inside() {
        for good in [
            "https://store.steampowered.com/app/620/",
            "https://steamcommunity.com/market?x=1",
            "https://help.steampowered.com",
        ] {
            assert!(is_steam(good), "{good}");
        }
        for bad in [
            "http://store.steampowered.com/",
            "https://steampowered.com.example.org/",
            "https://notsteampowered.com/",
            "https://store.steampowered.com@example.org/",
            "https://example.org\\.steampowered.com/",
            "https://example.org/?steamcommunity.com",
            "steam://run/620",
            "https://",
        ] {
            assert!(!is_steam(bad), "{bad}");
        }
    }
}
