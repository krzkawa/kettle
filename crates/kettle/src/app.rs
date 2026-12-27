use crate::Options;
use crate::backend::{Backend, Command, Connection, DownloadResult, SignInStep, Update};
use crate::demo;
use crate::images::Images;
use crate::pages::{downloads, friends, game, library, settings, sign_in, store};
use crate::theme::{self, PAGE_MARGIN, palette, strong};
use crate::widgets::{self, focus_ring};
use anyhow::Result;
use eframe::egui::{
    self, Align, Align2, CentralPanel, CornerRadius, Frame, Key, Layout, Margin, Modal, Panel,
    Rect, RichText, Role, ScrollArea, Sense, ThemePreference, Ui, WidgetInfo, pos2, vec2,
};
use kettle_core::content::install::{Progress, Snapshot};
use kettle_core::library::{Installed, SteamInstall};
use kettle_core::session::{ChatMessage, Event, Persona, Presence};
use kettle_core::storage::Theme;
use kettle_core::store::{Section, StoreItem};
use kettle_core::{AppInfo, Os, Settings};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library,
    Store,
    Friends,
    Downloads,
    Settings,
    Game(u32),
    SignIn,
}

#[derive(Default)]
pub struct Game {
    pub id: u32,
    pub name: String,
    pub owned: bool,
    pub minutes_played: u32,
    pub last_played: u32,
    pub ours: Option<Installed>,
    pub steam: Option<SteamInstall>,
    pub update_available: bool,
}

impl Game {
    pub fn installed(&self) -> bool {
        self.steam.is_some() || self.ours.as_ref().is_some_and(|o| o.complete)
    }
}

pub struct Download {
    pub app: u32,
    pub name: String,
    pub progress: Arc<Progress>,
    pub state: DownloadState,
    pub speed: Speed,
}

#[derive(PartialEq)]
pub enum DownloadState {
    Queued,
    Active,
    Paused,
    Finished,
    Failed(String),
}

/// Download speed, averaged so the number doesn't jump around.
#[derive(Default)]
pub struct Speed {
    pub last: Option<(Instant, u64)>,
    pub bytes_per_second: f64,
}

impl Speed {
    fn sample(&mut self, now: Instant, received: u64) {
        let Some((then, before)) = self.last else {
            self.last = Some((now, received));
            return;
        };
        let elapsed = now.duration_since(then).as_secs_f64();
        if elapsed < 0.5 {
            return;
        }
        let current = received.saturating_sub(before) as f64 / elapsed;
        self.bytes_per_second = if self.bytes_per_second == 0.0 {
            current
        } else {
            self.bytes_per_second * 0.7 + current * 0.3
        };
        self.last = Some((now, received));
    }
}

impl Download {
    pub fn snapshot(&self) -> Snapshot {
        self.progress.snapshot()
    }

    pub fn busy(&self) -> bool {
        matches!(self.state, DownloadState::Queued | DownloadState::Active)
    }
}

/// Everything the screens show.
pub struct Model {
    pub page: Page,
    pub connection: Connection,
    pub settings: Settings,
    pub games: BTreeMap<u32, Game>,
    pub games_loaded: bool,
    pub store: HashMap<u32, StoreItem>,
    pub details: HashMap<u32, AppInfo>,
    pub achievements: HashMap<u32, (u32, u32)>,
    pub sections: Option<Vec<Section>>,
    pub store_error: Option<String>,
    pub found: Option<(String, Vec<u32>)>,
    pub friends: HashMap<u64, Persona>,
    pub chats: HashMap<u64, Vec<ChatMessage>>,
    pub unread: HashMap<u64, u32>,
    pub downloads: Vec<Download>,
    pub running: Vec<u32>,
    pub notices: Vec<(String, Instant)>,
    pub confirm_uninstall: Option<u32>,
    /// What has already been asked for, so screens can ask every frame.
    requested: HashSet<Request>,
    pub commands: Vec<Command>,
    pub images: Images,
}

#[derive(PartialEq, Eq, Hash)]
enum Request {
    Details(u32),
    StoreItem(u32),
    StoreFront,
    History(u64),
}

impl Model {
    pub fn send(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn online(&self) -> bool {
        matches!(self.connection, Connection::Online { .. })
    }

    pub fn need_details(&mut self, app: u32) {
        if self.online() && self.requested.insert(Request::Details(app)) {
            self.send(Command::AppDetails(app));
        }
        if !self.store.contains_key(&app) && self.requested.insert(Request::StoreItem(app)) {
            self.send(Command::StoreItems(vec![app]));
        }
    }

    pub fn need_store_front(&mut self) {
        if self.sections.is_none() && self.requested.insert(Request::StoreFront) {
            self.send(Command::StoreFront);
        }
    }

    pub fn retry_store(&mut self) {
        self.store_error = None;
        self.requested.remove(&Request::StoreFront);
    }

    pub fn need_history(&mut self, friend: u64) {
        if self.online() && self.requested.insert(Request::History(friend)) {
            self.send(Command::History(friend));
        }
    }

    pub fn name_of(&self, app: u32) -> String {
        self.games
            .get(&app)
            .map(|g| g.name.clone())
            .or_else(|| self.store.get(&app).map(|s| s.name.clone()))
            .unwrap_or_else(|| format!("App {app}"))
    }

    pub fn download(&self, app: u32) -> Option<&Download> {
        self.downloads.iter().find(|d| d.app == app)
    }

    /// The version to install: this system's if there is one, else Windows.
    pub fn default_os(&self, app: u32) -> Option<Os> {
        let info = self.details.get(&app)?;
        let platforms = info.platforms(&self.settings.language);
        platforms
            .iter()
            .find(|os| **os == Os::current())
            .or(platforms.first())
            .copied()
    }

    pub fn notify(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.notices.retain(|(t, _)| *t != text);
        self.notices.push((text, Instant::now()));
    }

    fn game(&mut self, id: u32, name: &str) -> &mut Game {
        let game = self.games.entry(id).or_insert_with(|| Game {
            id,
            ..Game::default()
        });
        if game.name.is_empty() {
            game.name = name.to_owned();
        }
        game
    }

    fn sign_out(&mut self) {
        self.games
            .retain(|_, g| g.ours.is_some() || g.steam.is_some());
        for game in self.games.values_mut() {
            game.owned = false;
            game.minutes_played = 0;
            game.last_played = 0;
        }
        self.games_loaded = false;
        self.friends.clear();
        self.chats.clear();
        self.unread.clear();
        self.achievements.clear();
        self.requested.clear();
        // Browsing the store works without an account, so don't interrupt it.
        if self.page != Page::Store {
            self.page = Page::SignIn;
        }
    }

    pub fn apply(&mut self, update: Update, sign_in: &mut sign_in::Form, open_chat: Option<u64>) {
        match update {
            Update::Connection(connection) => {
                match &connection {
                    Connection::SignedOut => self.sign_out(),
                    Connection::Online { .. } => {
                        // Requests made while offline were lost, so allow them again.
                        self.requested.clear();
                        if self.page == Page::SignIn {
                            self.page = Page::Library;
                        }
                        *sign_in = sign_in::Form::default();
                    }
                    _ => {}
                }
                self.connection = connection;
            }
            Update::SignIn(step) => match step {
                SignInStep::Qr(link) => sign_in.show_qr(&link),
                SignInStep::Guards(guards) => {
                    sign_in.waiting = false;
                    sign_in.error = None;
                    sign_in.guards = guards;
                }
                SignInStep::Failed(error) => {
                    sign_in.waiting = false;
                    sign_in.error = Some(error);
                }
            },
            Update::Games(games) => {
                self.games_loaded = true;
                for owned in games {
                    let game = self.game(owned.id, &owned.name);
                    game.owned = true;
                    game.minutes_played = owned.minutes_played;
                    game.last_played = owned.last_played;
                }
            }
            Update::Installed { ours, steam } => {
                for game in self.games.values_mut() {
                    game.ours = None;
                    game.steam = None;
                }
                for installed in ours {
                    let current = self
                        .details
                        .get(&installed.id)
                        .is_some_and(|d| d.build_id == installed.build_id);
                    let game = self.game(installed.id, &installed.name);
                    if installed.complete && current {
                        game.update_available = false;
                    }
                    game.ours = Some(installed);
                }
                for installed in steam {
                    let game = self.game(installed.id, &installed.name);
                    game.steam = Some(installed);
                }
                self.games
                    .retain(|_, g| g.owned || g.ours.is_some() || g.steam.is_some());
            }
            Update::Outdated(app) => {
                if let Some(game) = self.games.get_mut(&app) {
                    game.update_available = true;
                }
            }
            Update::Details { app, info } => {
                self.details.insert(app, *info);
            }
            Update::Achievements {
                app,
                unlocked,
                total,
            } => {
                self.achievements.insert(app, (unlocked, total));
            }
            Update::StoreItems(items) => self.store.extend(items.into_iter().map(|i| (i.id, i))),
            Update::StoreFront(sections) => self.sections = Some(sections),
            Update::StoreFailed(error) => self.store_error = Some(error),
            Update::SearchResults { term, apps } => self.found = Some((term, apps)),
            Update::DownloadQueued {
                app,
                name,
                progress,
            } => {
                self.downloads.retain(|d| d.app != app);
                self.downloads.push(Download {
                    app,
                    name,
                    progress,
                    state: DownloadState::Queued,
                    speed: Speed::default(),
                });
            }
            Update::DownloadStarted(app) => self.set_download(app, DownloadState::Active),
            Update::DownloadEnded { app, result } => match result {
                DownloadResult::Finished => {
                    if let Some(game) = self.games.get_mut(&app) {
                        game.update_available = false;
                    }
                    self.set_download(app, DownloadState::Finished);
                    self.notify(format!("{} is ready to play.", self.name_of(app)));
                }
                DownloadResult::Paused => self.set_download(app, DownloadState::Paused),
                DownloadResult::Failed(error) => {
                    self.set_download(app, DownloadState::Failed(error));
                }
            },
            Update::Running(running) => self.running = running,
            Update::Social(event) => self.social(event, open_chat),
            Update::History { friend, messages } => {
                let chat = self.chats.entry(friend).or_default();
                let newer = std::mem::replace(chat, messages);
                for message in newer {
                    add_message(chat, message);
                }
            }
            Update::Notice(text) => self.notify(text),
        }
    }

    fn set_download(&mut self, app: u32, state: DownloadState) {
        if let Some(download) = self.downloads.iter_mut().find(|d| d.app == app) {
            download.state = state;
        }
    }

    fn social(&mut self, event: Event, open_chat: Option<u64>) {
        match event {
            Event::Friends { ids, removed, full } => {
                if full {
                    self.friends.retain(|id, _| ids.contains(id));
                }
                for id in ids {
                    self.friends.entry(id).or_insert_with(|| Persona {
                        steam_id: id,
                        ..Persona::default()
                    });
                }
                for id in removed {
                    self.friends.remove(&id);
                }
            }
            Event::Personas(personas) => {
                for new in personas {
                    // Steam also describes people who aren't friends, such as us.
                    if let Some(known) = self.friends.get_mut(&new.steam_id) {
                        // Partial updates leave out what hasn't changed.
                        *known = Persona {
                            name: new.name.or(known.name.take()),
                            avatar: new.avatar.or(known.avatar.take()),
                            ..new
                        };
                    }
                }
            }
            Event::Message(message) => {
                let friend = message.friend;
                if !message.mine && open_chat != Some(friend) {
                    *self.unread.entry(friend).or_default() += 1;
                    let name = self.friend_name(friend);
                    self.notify(format!("{name}: {}", message.text));
                }
                add_message(self.chats.entry(friend).or_default(), message);
            }
            Event::Disconnected(_) => {}
        }
    }

    pub fn friend_name(&self, friend: u64) -> String {
        self.friends
            .get(&friend)
            .and_then(|f| f.name.clone())
            .unwrap_or_else(|| "Someone".into())
    }
}

/// The same message can arrive from history, live, and as an echo.
fn add_message(chat: &mut Vec<ChatMessage>, message: ChatMessage) {
    let known = chat.iter().rev().take(80).any(|m| {
        (m.time, m.ordinal, m.mine) == (message.time, message.ordinal, message.mine)
            && m.text == message.text
    });
    if !known {
        chat.push(message);
    }
}

pub struct App {
    backend: Option<Backend>,
    updates: mpsc::Receiver<Update>,
    model: Model,
    sign_in: sign_in::Form,
    library: library::View,
    store: store::View,
    friends: friends::View,
    game: game::View,
    settings: settings::View,
    icon: egui::TextureHandle,
    options: Options,
    started: Instant,
}

impl App {
    pub fn new(ctx: &egui::Context, options: Options) -> Result<Self> {
        theme::install(ctx);
        let settings = if options.demo {
            Settings::default()
        } else {
            Settings::load()
        };
        let (backend, updates) = if options.demo {
            (None, mpsc::channel().1)
        } else {
            let (backend, updates) = Backend::start(ctx.clone(), settings.clone())?;
            backend.restore();
            (Some(backend), updates)
        };
        let images = Images::new(ctx, backend.as_ref().map(|b| b.runtime().handle().clone()));
        let mut model = Model {
            page: Page::Library,
            connection: Connection::Connecting {
                account: String::new(),
            },
            settings,
            games: BTreeMap::new(),
            games_loaded: false,
            store: HashMap::new(),
            details: HashMap::new(),
            achievements: HashMap::new(),
            sections: None,
            store_error: None,
            found: None,
            friends: HashMap::new(),
            chats: HashMap::new(),
            unread: HashMap::new(),
            downloads: Vec::new(),
            running: Vec::new(),
            notices: Vec::new(),
            confirm_uninstall: None,
            requested: HashSet::new(),
            commands: Vec::new(),
            images,
        };
        let mut sign_in = sign_in::Form::default();
        let mut friends = friends::View::default();
        if options.demo {
            demo::fill(
                &mut model,
                &mut sign_in,
                &mut friends,
                options.page.as_deref(),
            );
        }
        if !options.demo && options.page.as_deref() == Some("store") {
            model.page = Page::Store;
        }
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))?;
        let icon = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        Ok(App {
            settings: settings::View::new(&model.settings),
            backend,
            updates,
            model,
            sign_in,
            library: library::View::default(),
            store: store::View::default(),
            friends,
            game: game::View::default(),
            icon: ctx.load_texture("icon", icon, egui::TextureOptions::LINEAR),
            options,
            started: Instant::now(),
        })
    }

    fn rail(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.add(egui::Image::from_texture(&self.icon).fit_to_exact_size(vec2(30.0, 30.0)));
            ui.label(
                RichText::new("Kettle")
                    .font(strong(19.0))
                    .color(p.rail_text),
            );
        });
        ui.add_space(22.0);

        let active = self.model.downloads.iter().filter(|d| d.busy()).count();
        let unread: u32 = self.model.unread.values().sum();
        for (page, label, badge) in [
            (Page::Library, "Library", 0),
            (Page::Store, "Store", 0),
            (Page::Friends, "Friends", unread as usize),
            (Page::Downloads, "Downloads", active),
            (Page::Settings, "Settings", 0),
        ] {
            let selected = self.model.page == page
                || (page == Page::Library && matches!(self.model.page, Page::Game(_)));
            if rail_item(ui, label, badge, selected) {
                self.model.page = page;
            }
        }

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let small =
                |text: &str, color| RichText::new(text).font(theme::regular(12.5)).color(color);
            match self.model.connection.clone() {
                Connection::SignedOut => {
                    if self.model.page != Page::SignIn && rail_item(ui, "Sign in", 0, false) {
                        self.model.page = Page::SignIn;
                    }
                }
                Connection::Connecting { .. } => {
                    ui.label(small("Connecting to Steam…", p.rail_muted));
                }
                Connection::Online { account, .. } => {
                    let text = if self.model.settings.appear_online {
                        "Online"
                    } else {
                        "Appearing offline"
                    };
                    ui.label(small(text, p.rail_muted));
                    ui.add(egui::Label::new(RichText::new(account).color(p.rail_text)).truncate());
                }
                Connection::Offline { account, reason } => {
                    ui.label(small("Offline, retrying…", p.rail_muted))
                        .on_hover_text(reason);
                    ui.add(egui::Label::new(RichText::new(account).color(p.rail_text)).truncate());
                }
            }
        });
    }

    fn notices(&mut self, ui: &mut Ui) {
        const SHOWN_FOR: Duration = Duration::from_secs(8);
        self.model
            .notices
            .retain(|(_, since)| since.elapsed() < SHOWN_FOR);
        if self.model.notices.is_empty() {
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let mut dismissed = None;
        egui::Area::new(egui::Id::unique("notices"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0))
            .show(ui.ctx(), |ui| {
                ui.set_width(340.0);
                for (index, (text, _)) in self.model.notices.iter().enumerate().rev().take(4) {
                    Frame::popup(ui.style())
                        .inner_margin(Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_width(308.0);
                            ui.label(text);
                            if ui.link("Dismiss").clicked() {
                                dismissed = Some(index);
                            }
                        });
                }
            });
        if let Some(index) = dismissed {
            self.model.notices.remove(index);
        }
    }

    fn confirm(&mut self, ui: &mut Ui) {
        let Some(app) = self.model.confirm_uninstall else {
            return;
        };
        let name = self.model.name_of(app);
        let response = Modal::new(egui::Id::unique("uninstall")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            widgets::subtitle(ui, &format!("Uninstall {name}?"));
            ui.label("This deletes the files Kettle downloaded. Saves and mods in the game's folder are kept, and you can install it again at any time.");
            ui.add_space(8.0);
            let mut close = false;
            ui.horizontal(|ui| {
                if widgets::primary(ui, "Uninstall").clicked() {
                    self.model.send(Command::Uninstall(app));
                    close = true;
                }
                close |= widgets::secondary(ui, "Keep it").clicked();
            });
            close
        });
        if response.inner || response.should_close() {
            self.model.confirm_uninstall = None;
        }
    }

    fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.options.screenshot.clone() else {
            return;
        };
        ctx.request_repaint();
        if ctx.cumulative_frame_nr() < 20 || self.started.elapsed() < self.options.delay {
            return;
        }
        self.options.screenshot = None;
        let closer = ctx.clone();
        ctx.request_screenshot(move |shot| {
            let [width, height] = shot.resolution();
            let pixels = shot.pixels().iter().flat_map(|c| c.to_array()).collect();
            let saved =
                image::RgbaImage::from_raw(width as u32, height as u32, pixels).context_save(&path);
            if let Err(error) = saved {
                eprintln!("couldn't save the screenshot: {error}");
            }
            closer.send_viewport_cmd(egui::ViewportCommand::Close);
        });
    }
}

trait SaveImage {
    fn context_save(self, path: &std::path::Path) -> Result<()>;
}

impl SaveImage for Option<image::RgbaImage> {
    fn context_save(self, path: &std::path::Path) -> Result<()> {
        let image = self.ok_or_else(|| anyhow::anyhow!("unexpected image size"))?;
        Ok(image.save(path)?)
    }
}

fn rail_item(ui: &mut Ui, label: &str, badge: usize, selected: bool) -> bool {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
    let radius = CornerRadius::same(theme::RADIUS);
    if selected {
        ui.painter().rect_filled(rect, radius, p.rail_selected);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, p.rail_selected.gamma_multiply(0.45));
    }
    let (font, color) = if selected {
        (strong(15.0), p.rail_text)
    } else {
        (theme::regular(15.0), p.rail_muted)
    };
    ui.painter().text(
        rect.left_center() + vec2(12.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
    if badge > 0 {
        let center = rect.right_center() - vec2(18.0, 0.0);
        let text = badge.min(99).to_string();
        let width = 14.0 + 7.0 * text.len() as f32;
        ui.painter().rect_filled(
            Rect::from_center_size(center, vec2(width, 19.0)),
            CornerRadius::same(9),
            p.flame,
        );
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            text,
            strong(12.0),
            p.on_flame,
        );
    }
    focus_ring(ui, &response, theme::RADIUS);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.set_theme(
            self.options
                .theme
                .unwrap_or(match self.model.settings.theme {
                    Theme::System => ThemePreference::System,
                    Theme::Light => ThemePreference::Light,
                    Theme::Dark => ThemePreference::Dark,
                }),
        );

        let open_chat = (self.model.page == Page::Friends)
            .then_some(self.friends.open)
            .flatten();
        while let Ok(update) = self.updates.try_recv() {
            self.model.apply(update, &mut self.sign_in, open_chat);
        }
        self.model.images.collect(ctx.cumulative_frame_nr());
        let now = Instant::now();
        for download in &mut self.model.downloads {
            if download.state == DownloadState::Active {
                let received = download.progress.snapshot().received;
                download.speed.sample(now, received);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        let p = palette(ui);
        Panel::left("rail")
            .exact_size(196.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin {
                left: 14,
                right: 14,
                top: 20,
                bottom: 16,
            }))
            .show(ui, |ui| self.rail(ui));

        let page = Frame::new().fill(p.surface);
        CentralPanel::default().frame(page).show(ui, |ui| {
            let model = &mut self.model;
            match model.page {
                Page::Library => self.library.show(ui, model),
                Page::Store => self.store.show(ui, model),
                Page::Friends => self.friends.show(ui, model),
                Page::Downloads => downloads::show(ui, model),
                Page::Settings => self.settings.show(ui, model),
                Page::Game(app) => self.game.show(ui, model, app),
                Page::SignIn => sign_in::show(ui, model, &mut self.sign_in),
            }
        });
        self.confirm(ui);
        self.notices(ui);

        if matches!(self.model.page, Page::Game(_))
            && self.model.confirm_uninstall.is_none()
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && ctx.memory(|m| m.focused().is_none())
        {
            self.model.page = Page::Library;
        }
        for command in self.model.commands.drain(..) {
            if let Some(backend) = &self.backend {
                backend.send(command);
            }
        }
        self.take_screenshot(&ctx);
    }
}

/// A scrolling page with standard margins.
pub fn scroll_page(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .show(ui, |ui| {
            Frame::new().inner_margin(PAGE_MARGIN).show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui);
            });
        });
}

/// A small dot for presence or install state.
pub fn dot(ui: &Ui, x: f32, y: f32, presence: Presence) {
    let p = palette(ui);
    let color = match presence {
        Presence::Playing => p.flame,
        Presence::Online => p.good,
        Presence::Away => p.muted,
        Presence::Offline => p.line,
    };
    ui.painter().circle_filled(pos2(x, y), 4.0, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(time: u32, ordinal: u32, text: &str) -> ChatMessage {
        ChatMessage {
            friend: 1,
            mine: false,
            text: text.into(),
            time,
            ordinal,
        }
    }

    #[test]
    fn repeated_messages_show_once() {
        let mut chat = vec![message(1, 0, "a"), message(1, 1, "a")];
        add_message(&mut chat, message(1, 1, "a"));
        add_message(&mut chat, message(2, 0, "a"));
        assert_eq!(chat.len(), 3);
    }

    #[test]
    fn speed_is_averaged() {
        let mut speed = Speed::default();
        let start = Instant::now();
        speed.sample(start, 0);
        speed.sample(start + Duration::from_secs(1), 1000);
        assert_eq!(speed.bytes_per_second, 1000.0);
        speed.sample(start + Duration::from_secs(2), 1000);
        assert_eq!(speed.bytes_per_second, 700.0);
    }
}
