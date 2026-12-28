use crate::Options;
use crate::backend::{Backend, Command, Connection, DownloadResult, EngineState, Progress, Update};
#[cfg(any(target_os = "macos", windows))]
use crate::browser::{self, Browser};
use crate::demo;
use crate::images::Images;
use crate::pages::{
    downloads, friends, game, library, profile, properties, settings, sign_in, store,
};
use crate::theme::{self, PAGE_MARGIN, palette, strong};
use crate::widgets::{self, focus_ring};
use anyhow::Result;
use eframe::egui::{
    self, Align, Align2, CentralPanel, CornerRadius, Frame, Key, Layout, Margin, Panel, RichText,
    Role, ScrollArea, Sense, Stroke, ThemePreference, Ui, WidgetInfo, pos2, vec2,
};
use kettle_core::appinfo::PUBLIC;
use kettle_core::steam::{Achievement, ChatMessage, CloudFile, Persona, Presence, WorkshopItem};
use kettle_core::storage::{Status, SteamUse, Theme};
use kettle_core::store::{News, Section, StoreItem};
use kettle_core::{AppInfo, Os, Settings};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Store,
    /// A store page.
    Product(u32),
    Library,
    /// A game in the library.
    Game(u32),
    Profile,
    Friends,
    Downloads,
    Settings,
    SignIn,
    /// A page on Steam's site. Linux uses the player's own browser instead.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    Web,
}

#[derive(Default)]
pub struct Game {
    pub id: u32,
    pub name: String,
    pub owned: bool,
    pub minutes_played: u32,
    pub last_played: u32,
    pub installed: Option<Install>,
    pub update_available: bool,
    /// Added by the player from outside Steam.
    pub shortcut: bool,
}

/// Where a game is and which version.
pub struct Install {
    pub folder: PathBuf,
    pub branch: String,
}

impl Game {
    pub fn installed(&self) -> bool {
        self.shortcut || self.installed.is_some()
    }
}

pub struct Download {
    pub app: u32,
    pub name: String,
    pub progress: Progress,
    pub state: DownloadState,
    pub speed: Speed,
}

#[derive(PartialEq)]
pub enum DownloadState {
    Active,
    Paused,
    Finished,
    Failed(String),
}

/// Download speed now and lately.
#[derive(Default)]
pub struct Speed {
    pub last: Option<Instant>,
    pub bytes_per_second: f64,
    /// Recent readings for the graph, oldest first.
    pub history: VecDeque<f64>,
}

impl Speed {
    pub const READINGS: usize = 120;

    /// Aurelia works out the speed; this keeps a reading every half second.
    fn sample(&mut self, now: Instant, bytes_per_second: f64) {
        self.bytes_per_second = bytes_per_second;
        if self
            .last
            .is_some_and(|l| now.duration_since(l) < Duration::from_millis(500))
        {
            return;
        }
        self.last = Some(now);
        self.history.push_back(bytes_per_second);
        if self.history.len() > Self::READINGS {
            self.history.pop_front();
        }
    }
}

impl Download {
    pub fn busy(&self) -> bool {
        self.state == DownloadState::Active
    }

    pub fn fraction(&self) -> f32 {
        self.progress.done as f32 / self.progress.total.max(1) as f32
    }
}

/// Everything the screens show.
pub struct Model {
    pub page: Page,
    history: Vec<Page>,
    pub connection: Connection,
    pub settings: Settings,
    pub games: BTreeMap<u32, Game>,
    pub games_loaded: bool,
    pub store: HashMap<u32, StoreItem>,
    pub details: HashMap<u32, AppInfo>,
    pub sections: Option<Vec<Section>>,
    pub store_error: Option<String>,
    pub found: Option<(String, Vec<u32>)>,
    pub achievement_lists: HashMap<u32, Vec<Achievement>>,
    pub news: HashMap<u32, Vec<News>>,
    pub players: HashMap<u32, u32>,
    pub cloud: HashMap<u32, Vec<CloudFile>>,
    pub workshop: HashMap<u32, Vec<WorkshopItem>>,
    /// The item being changed right now.
    pub workshop_busy: Option<u64>,
    pub engine: EngineState,
    pub wishlist: Option<Vec<u32>>,
    pub friends: HashMap<u64, Persona>,
    /// People asking to be friends.
    pub requests: HashMap<u64, Persona>,
    pub chats: HashMap<u64, Vec<ChatMessage>>,
    chat_checked: Option<Instant>,
    pub downloads: Vec<Download>,
    pub running: Vec<u32>,
    pub notices: Vec<(String, Instant)>,
    pub confirm_uninstall: Option<u32>,
    /// A game that may need the official Steam app, and whether it's installed.
    pub offer_steam: Option<(u32, bool)>,
    /// The game whose properties window is open.
    pub properties: Option<u32>,
    pub new_collection: String,
    /// What has already been asked for, so screens can ask every frame.
    requested: HashSet<Request>,
    pub commands: Vec<Command>,
    pub images: Images,
}

#[derive(PartialEq, Eq, Hash)]
enum Request {
    Extras(u32),
    Workshop(u32),
    Wishlist,
    Details(u32),
    StoreItem(u32),
    StoreFront,
}

impl Model {
    pub fn send(&mut self, command: Command) {
        self.commands.push(command);
    }

    /// Go to a page, remembering this one for Back.
    pub fn go(&mut self, page: Page) {
        if page != self.page {
            self.history.push(self.page);
            self.page = page;
        }
    }

    pub fn back(&mut self) {
        if let Some(page) = self.history.pop() {
            self.page = page;
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn save_settings(&mut self) {
        let settings = Box::new(self.settings.clone());
        self.send(Command::SaveSettings(settings));
    }

    pub fn my_id(&self) -> Option<u64> {
        match self.connection {
            Connection::Online { steam_id, .. } => Some(steam_id),
            _ => None,
        }
    }

    pub fn online(&self) -> bool {
        matches!(self.connection, Connection::Online { .. })
    }

    pub fn need_details(&mut self, app: u32) {
        if self.requested.insert(Request::Details(app)) {
            self.send(Command::AppDetails(app));
        }
        if !self.store.contains_key(&app) && self.requested.insert(Request::StoreItem(app)) {
            self.send(Command::StoreItems(vec![app]));
        }
    }

    pub fn need_extras(&mut self, app: u32) {
        if self.requested.insert(Request::Extras(app)) {
            let owned = self.games.get(&app).is_some_and(|g| g.owned);
            self.send(Command::AppExtras { app, owned });
        }
    }

    pub fn need_items(&mut self, apps: &[u32]) {
        let missing: Vec<u32> = apps
            .iter()
            .copied()
            .filter(|a| !self.store.contains_key(a))
            .filter(|a| self.requested.insert(Request::StoreItem(*a)))
            .collect();
        if !missing.is_empty() {
            self.send(Command::StoreItems(missing));
        }
    }

    pub fn need_workshop(&mut self, app: u32) {
        if self.online() && self.requested.insert(Request::Workshop(app)) {
            let search = String::new();
            self.send(Command::Workshop { app, search });
        }
    }

    pub fn need_wishlist(&mut self) {
        if self.online() && self.requested.insert(Request::Wishlist) {
            self.send(Command::Wishlist);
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

    /// Fetch a conversation, and look for new messages every few seconds while
    /// it's open.
    pub fn need_history(&mut self, friend: u64) {
        const EVERY: Duration = Duration::from_secs(5);
        let due = self.chat_checked.is_none_or(|c| c.elapsed() > EVERY);
        if self.online() && (due || !self.chats.contains_key(&friend)) {
            self.chats.entry(friend).or_default();
            self.chat_checked = Some(Instant::now());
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

    /// Whether what's installed isn't what the player should have.
    pub fn needs_update(&self, app: u32) -> bool {
        self.games
            .get(&app)
            .is_some_and(|g| g.installed.is_some() && g.update_available)
    }

    /// Keep the library in step with the programs in the settings.
    pub fn sync_shortcuts(&mut self) {
        let shortcuts = self.settings.shortcuts.clone();
        self.games
            .retain(|id, g| !g.shortcut || shortcuts.contains_key(id));
        for (id, shortcut) in shortcuts {
            let game = self.game(id, &shortcut.name);
            game.name = shortcut.name;
            game.shortcut = true;
        }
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
            .retain(|_, g| g.installed.is_some() || g.shortcut);
        for game in self.games.values_mut() {
            game.owned = false;
            game.minutes_played = 0;
            game.last_played = 0;
        }
        self.games_loaded = false;
        self.friends.clear();
        self.chats.clear();
        self.achievement_lists.clear();
        self.cloud.clear();
        self.workshop.clear();
        self.wishlist = None;
        self.requested.clear();
        self.history.clear();
        self.properties = None;
        // Browsing the store works without an account, so don't interrupt it.
        if !matches!(self.page, Page::Store | Page::Product(_)) {
            self.page = Page::SignIn;
        }
    }

    pub fn apply(&mut self, update: Update, sign_in: &mut sign_in::Form) {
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
            Update::Engine(state) => self.engine = state,
            Update::SignIn(step) => sign_in.advance(step),
            Update::Games(games) => {
                self.games_loaded = true;
                self.games.retain(|_, g| g.shortcut);
                for found in games {
                    let game = self.game(found.id, &found.name);
                    game.owned = found.is_owned;
                    game.minutes_played = found.playtime_forever_minutes.unwrap_or(0);
                    game.last_played = found.last_played.unwrap_or(0);
                    game.update_available = found.update_available;
                    game.installed = found.is_installed.then(|| Install {
                        folder: found.install_path.unwrap_or_default(),
                        branch: match found.active_branch.as_str() {
                            "" => PUBLIC.to_owned(),
                            branch => branch.to_owned(),
                        },
                    });
                }
            }
            Update::Friends(people) => {
                let (asking, friends) = people.into_iter().partition(|p| p.asking);
                let by_id = |list: Vec<Persona>| list.into_iter().map(|p| (p.steam_id, p));
                self.requests = by_id(asking).collect();
                self.friends = by_id(friends).collect();
            }
            Update::Details { app, info } => {
                self.details.insert(app, *info);
            }
            Update::Achievements { app, list } => {
                self.achievement_lists.insert(app, list);
            }
            Update::News { app, items } => {
                self.news.insert(app, items);
            }
            Update::PlayersNow { app, count } => {
                self.players.insert(app, count);
            }
            Update::CloudFiles { app, files } => {
                self.cloud.insert(app, files);
            }
            Update::Wishlist(apps) => self.wishlist = Some(apps),
            Update::Workshop { app, items } => {
                self.workshop.insert(app, items);
            }
            Update::WorkshopBusy(item) => self.workshop_busy = item,
            Update::StoreItems(items) => self.store.extend(items.into_iter().map(|i| (i.id, i))),
            Update::StoreFront(sections) => self.sections = Some(sections),
            Update::StoreFailed(error) => self.store_error = Some(error),
            Update::SearchResults { term, apps } => self.found = Some((term, apps)),
            Update::DownloadStarted(app) => {
                let name = self.name_of(app);
                self.downloads.retain(|d| d.app != app);
                self.downloads.push(Download {
                    app,
                    name,
                    progress: Progress::default(),
                    state: DownloadState::Active,
                    speed: Speed::default(),
                });
            }
            Update::Progress { app, progress } => {
                if let Some(download) = self.downloads.iter_mut().find(|d| d.app == app) {
                    download.speed.sample(Instant::now(), progress.speed);
                    download.progress = progress;
                }
            }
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
            Update::OfferSteam { app, installed } => self.offer_steam = Some((app, installed)),
            Update::History { friend, messages } => {
                self.chats.insert(friend, messages);
            }
            Update::Notice(text) => self.notify(text),
        }
    }

    fn set_download(&mut self, app: u32, state: DownloadState) {
        if let Some(download) = self.downloads.iter_mut().find(|d| d.app == app) {
            download.state = state;
        }
    }

    pub fn friend_name(&self, id: u64) -> String {
        self.friends
            .get(&id)
            .or_else(|| self.requests.get(&id))
            .and_then(|p| p.name.clone())
            .unwrap_or_else(|| "Someone".into())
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
    profile: profile::View,
    properties: properties::View,
    shortcut: Option<mpsc::Receiver<PathBuf>>,
    settings: settings::View,
    web: Web,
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
            connection: Connection::Connecting,
            settings,
            games: BTreeMap::new(),
            games_loaded: false,
            store: HashMap::new(),
            details: HashMap::new(),
            sections: None,
            store_error: None,
            found: None,
            friends: HashMap::new(),
            chats: HashMap::new(),
            downloads: Vec::new(),
            running: Vec::new(),
            notices: Vec::new(),
            confirm_uninstall: None,
            offer_steam: None,
            properties: None,
            new_collection: String::new(),
            history: Vec::new(),
            achievement_lists: HashMap::new(),
            news: HashMap::new(),
            players: HashMap::new(),
            cloud: HashMap::new(),
            workshop: HashMap::new(),
            workshop_busy: None,
            engine: EngineState::Ready,
            wishlist: None,
            requests: HashMap::new(),
            chat_checked: None,
            requested: HashSet::new(),
            commands: Vec::new(),
            images,
        };
        model.sync_shortcuts();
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
        if let Some(page) = options.page.as_deref().filter(|_| !options.demo) {
            let app = page.strip_prefix("app:").and_then(|id| id.parse().ok());
            model.page = app.map_or(Page::Store, Page::Product);
            if let Some(link) = page.strip_prefix("web:") {
                model.send(Command::Open(link.to_owned()));
            }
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
            profile: profile::View::default(),
            properties: properties::View::default(),
            shortcut: None,
            web: Web::default(),
            icon: ctx.load_texture("icon", icon, egui::TextureOptions::LINEAR),
            options,
            started: Instant::now(),
        })
    }

    fn menus(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let model = &mut self.model;
        let text = |label: &str| {
            RichText::new(label)
                .font(theme::regular(13.0))
                .color(p.rail_muted)
        };
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.visuals_mut().button_frame = false;
            ui.menu_button(text("Kettle"), |ui| {
                if ui.button("Settings").clicked() {
                    model.go(Page::Settings);
                }
                match model.connection {
                    Connection::SignedOut => {
                        if ui.button("Sign in").clicked() {
                            model.go(Page::SignIn);
                        }
                    }
                    _ => {
                        if ui.button("Sign out").clicked() {
                            model.send(Command::SignOut);
                        }
                    }
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button(text("View"), |ui| {
                for (page, label) in [
                    (Page::Store, "Store"),
                    (Page::Library, "Library"),
                    (Page::Profile, "Community"),
                    (Page::Friends, "Friends & chat"),
                    (Page::Downloads, "Downloads"),
                ] {
                    if ui.button(label).clicked() {
                        model.go(page);
                    }
                }
                ui.separator();
                for (theme, label) in [
                    (Theme::System, "Match system"),
                    (Theme::Light, "Light"),
                    (Theme::Dark, "Dark"),
                ] {
                    if ui.radio(model.settings.theme == theme, label).clicked() {
                        model.settings.theme = theme;
                        model.save_settings();
                    }
                }
            });
            ui.menu_button(text("Games"), |ui| {
                ui.add_enabled_ui(self.shortcut.is_none(), |ui| {
                    if ui.button("Add a program…").clicked() {
                        self.shortcut = Some(widgets::pick_file(ui.ctx().clone()));
                    }
                });
                if ui.button("Look for installed games").clicked() {
                    model.send(Command::ReloadGames);
                }
                if ui.button("Open library folder").clicked() {
                    let folder = model.settings.library.to_string_lossy().into_owned();
                    model.send(Command::Open(folder));
                }
            });
            ui.menu_button(text("Help"), |ui| {
                for (label, link) in [
                    ("Kettle on GitHub", "https://github.com/krzkawa/kettle"),
                    ("Steam Support", "https://help.steampowered.com/"),
                ] {
                    if ui.button(label).clicked() {
                        model.send(Command::Open(link.into()));
                    }
                }
            });
        });
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let model = &mut self.model;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(egui::Image::from_texture(&self.icon).fit_to_exact_size(vec2(28.0, 28.0)));
            ui.add_space(4.0);
            if back_button(ui, model.can_go_back()) {
                model.back();
            }
            ui.add_space(6.0);
            for (page, label, inside) in [
                (
                    Page::Store,
                    "Store",
                    matches!(model.page, Page::Product(_) | Page::Web),
                ),
                (
                    Page::Library,
                    "Library",
                    matches!(model.page, Page::Game(_)),
                ),
                (Page::Profile, "Community", false),
            ] {
                if tab(ui, label, inside || model.page == page) {
                    model.go(page);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                account(ui, model)
            });
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        match self.shortcut.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(program)) => {
                self.shortcut = None;
                let name = program
                    .file_stem()
                    .map_or("Program".into(), |n| n.to_string_lossy().into_owned());
                let id = self.model.settings.add_shortcut(&name, program);
                self.model.sync_shortcuts();
                self.model.save_settings();
                self.model.go(Page::Game(id));
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.shortcut = None,
            _ => {}
        }
        let model = &mut self.model;
        ui.horizontal_centered(|ui| {
            ui.add_enabled_ui(self.shortcut.is_none(), |ui| {
                if quiet_button(ui, "+ Add a program", 0).clicked() {
                    self.shortcut = Some(widgets::pick_file(ui.ctx().clone()));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let waiting = model.requests.len();
                if quiet_button(ui, "Friends & chat", waiting).clicked() {
                    model.go(Page::Friends);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let active = model
                        .downloads
                        .iter()
                        .find(|d| d.state == DownloadState::Active)
                        .map(|d| (d.name.clone(), d.progress.clone()));
                    let text = match &active {
                        Some((name, now)) => {
                            let percent = now.done * 100 / now.total.max(1);
                            format!("Downloading {name} ({percent}%)")
                        }
                        None => "Downloads".into(),
                    };
                    let width = ui.available_width();
                    ui.add_space(((width - 260.0) / 2.0).max(0.0));
                    if quiet_button(ui, &text, 0).clicked() {
                        model.go(Page::Downloads);
                    }
                    if let Some((_, now)) = active {
                        let (rect, _) = ui.allocate_exact_size(vec2(90.0, 5.0), Sense::hover());
                        ui.painter().rect_filled(rect, 2, p.line);
                        let mut filled = rect;
                        filled.set_width(90.0 * now.done as f32 / now.total.max(1) as f32);
                        ui.painter().rect_filled(filled, 2, p.flame);
                    }
                });
            });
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
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -50.0))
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

    /// Shown when a game closes almost as soon as it starts.
    fn offer_steam(&mut self, ui: &mut Ui) {
        let Some((app, installed)) = self.model.offer_steam else {
            return;
        };
        let name = self.model.name_of(app);
        let response = widgets::dialog(ui, "offer steam").show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            widgets::subtitle(ui, &format!("Did {name} start?"));
            ui.label("It closed after a few seconds. Some games only run with the official Steam app open.");
            if installed {
                ui.label("Kettle can open Steam quietly for this game and close it again afterwards. The first time, Steam may ask you to sign in.");
            } else {
                ui.label("It isn't installed on this computer. Install it, sign in there once, then restart Kettle and try again.");
            }
            ui.add_space(8.0);
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                if installed {
                    if widgets::primary(ui, "Use Steam and play").clicked() {
                        self.model.settings.set_steam_use(app, SteamUse::Always);
                        self.model.save_settings();
                        self.model.send(Command::Play(app));
                        close = true;
                    }
                } else if widgets::primary(ui, "Get Steam").clicked() {
                    let page = "https://store.steampowered.com/about/";
                    self.model.send(Command::OpenOutside(page.into()));
                    close = true;
                }
                close |= widgets::secondary(ui, "Not now").clicked();
                if widgets::secondary(ui, "Don't ask for this game").clicked() {
                    self.model.settings.set_steam_use(app, SteamUse::Never);
                    self.model.save_settings();
                    close = true;
                }
            });
            close
        });
        if response.inner || response.should_close() {
            self.model.offer_steam = None;
        }
    }

    fn confirm(&mut self, ui: &mut Ui) {
        let Some(app) = self.model.confirm_uninstall else {
            return;
        };
        let name = self.model.name_of(app);
        let response = widgets::dialog(ui, "uninstall").show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            widgets::subtitle(ui, &format!("Uninstall {name}?"));
            ui.label("This deletes the game's folder. Saves kept in it go too, unless they're in Steam Cloud. You can install it again at any time.");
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

    /// Send Steam's pages to the browser in the window, and put it away when
    /// it isn't being looked at.
    #[cfg(any(target_os = "macos", windows))]
    fn manage_browser(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // Signing out of Kettle signs out of Steam's site here as well. It's
        // noted in the settings until it's done, in case Kettle closes first.
        let signing_out = self
            .model
            .commands
            .iter()
            .any(|c| matches!(c, Command::SignOut));
        if self.backend.is_some() {
            if signing_out {
                self.model.settings.clear_browser = true;
                self.model.save_settings();
                self.web.waiting = None;
            }
            self.clear_browser(ctx, frame);
        }
        let mut wanted = None;
        self.model.commands.retain(|command| match command {
            Command::Open(link) if browser::is_steam(link) => {
                wanted = Some(link.clone());
                false
            }
            _ => true,
        });
        if wanted.is_some() {
            self.web.waiting = wanted.filter(|_| self.backend.is_some());
        }
        // Pages wait until everything from the last account is gone.
        let ready = self.web.clearing.is_none();
        if let Some(link) = self.web.waiting.take_if(|_| ready) {
            let result = match &self.web.browser {
                _ if self.model.settings.clear_browser => Err(anyhow::anyhow!("not cleared")),
                Some(open) => open.go(&link),
                None => Browser::open(ctx, frame, &link).map(|b| self.web.browser = Some(b)),
            };
            match result {
                Ok(()) => self.model.go(Page::Web),
                // Fall back to the player's own browser.
                Err(error) => {
                    tracing::warn!(%error, "couldn't open the browser");
                    let _ = open::that_detached(link);
                }
            }
        }
        let shown = self.model.page == Page::Web;
        let Some(open) = &mut self.web.browser else {
            if shown {
                self.model.back();
            }
            return;
        };
        let covered = egui::Popup::is_any_open(ctx)
            || self.model.confirm_uninstall.is_some()
            || self.model.offer_steam.is_some();
        open.set_visible(shown && !covered);
        if shown {
            self.web.left = None;
            return;
        }
        let left = *self.web.left.get_or_insert_with(|| {
            // Something may have been bought or added.
            self.model.commands.push(Command::ReloadGames);
            Instant::now()
        });
        match browser::KEEP.checked_sub(left.elapsed()) {
            Some(rest) => ctx.request_repaint_after(rest),
            None => {
                self.web.browser = None;
                self.web.left = None;
            }
        }
    }

    /// Clear what the browser stored, in a few passes: requests that were
    /// already on their way can still set cookies after the first.
    #[cfg(any(target_os = "macos", windows))]
    fn clear_browser(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        const PASSES: u8 = 3;
        const APART: Duration = Duration::from_millis(1500);
        if !self.model.settings.clear_browser || self.web.clear_failed {
            return;
        }
        // A browser that was open is used up here and never shown again, since
        // it remembers where it has been.
        if let Some(mut old) = self.web.browser.take() {
            old.set_visible(false);
            self.web.clearing = Some(Clearing::with(old));
        }
        let clearing = match self.web.clearing.take() {
            Some(clearing) => Ok(clearing),
            None => Browser::blank(ctx, frame).map(Clearing::with),
        };
        let result = clearing.and_then(|mut clearing| {
            let now = Instant::now();
            if now >= clearing.next {
                if clearing.passes == PASSES {
                    return Ok(None);
                }
                clearing.browser.forget()?;
                clearing.passes += 1;
                clearing.next = now + APART;
            }
            ctx.request_repaint_after(clearing.next.saturating_duration_since(now));
            Ok(Some(clearing))
        });
        match result {
            Ok(Some(clearing)) => self.web.clearing = Some(clearing),
            Ok(None) => {
                self.model.settings.clear_browser = false;
                self.model.save_settings();
                ctx.request_repaint();
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't clear the browser");
                self.web.clear_failed = true;
                self.model.notify("Couldn't clear the store browser, so Steam's pages open in your own browser until Kettle has restarted.");
            }
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn manage_browser(&mut self, _: &egui::Context, _: &eframe::Frame) {}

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

fn back_button(ui: &mut Ui, enabled: bool) -> bool {
    let p = palette(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 34.0), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "Back"));
    let color = match (enabled, response.hovered()) {
        (false, _) => p.rail_muted.gamma_multiply(0.35),
        (true, true) => p.rail_text,
        (true, false) => p.rail_muted,
    };
    let c = rect.center();
    let tip = [c + vec2(3.0, -7.0), c + vec2(-4.0, 0.0), c + vec2(3.0, 7.0)];
    ui.painter().line(tip.into(), Stroke::new(2.0, color));
    focus_ring(ui, &response, theme::RADIUS);
    response.clicked()
}

fn tab(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let p = palette(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), strong(16.0), p.rail_text);
    let size = vec2(galley.size().x + 28.0, 38.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
    let radius = CornerRadius::same(theme::RADIUS);
    if selected {
        ui.painter().rect_filled(rect, radius, p.rail_selected);
    } else if response.hovered() {
        let fill = p.rail_selected.gamma_multiply(0.45);
        ui.painter().rect_filled(rect, radius, fill);
    }
    let color = if selected { p.rail_text } else { p.rail_muted };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        strong(16.0),
        color,
    );
    focus_ring(ui, &response, theme::RADIUS);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A text button for the bottom bar, with an optional count.
fn quiet_button(ui: &mut Ui, label: &str, badge: usize) -> egui::Response {
    let p = palette(ui);
    let text = RichText::new(label)
        .font(theme::regular(13.5))
        .color(p.muted);
    let response = ui.add(egui::Button::new(text).frame_when_inactive(false));
    if badge > 0 {
        let (rect, _) = ui.allocate_exact_size(vec2(22.0, 18.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(9), p.flame);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            badge.min(99),
            strong(12.0),
            p.on_flame,
        );
    }
    response
}

/// The browser, if one is open, and when the player last looked away from it.
#[derive(Default)]
struct Web {
    #[cfg(any(target_os = "macos", windows))]
    browser: Option<Browser>,
    #[cfg(any(target_os = "macos", windows))]
    left: Option<Instant>,
    #[cfg(any(target_os = "macos", windows))]
    clearing: Option<Clearing>,
    #[cfg(any(target_os = "macos", windows))]
    clear_failed: bool,
    /// A page to open once clearing is done.
    #[cfg(any(target_os = "macos", windows))]
    waiting: Option<String>,
}

/// A browser on its way out, wiping what it and earlier ones stored.
#[cfg(any(target_os = "macos", windows))]
struct Clearing {
    browser: Browser,
    passes: u8,
    next: Instant,
}

#[cfg(any(target_os = "macos", windows))]
impl Clearing {
    fn with(browser: Browser) -> Self {
        Clearing {
            browser,
            passes: 0,
            next: Instant::now(),
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn web(ui: &mut Ui, model: &mut Model, web: &mut Web) {
    match web.browser.as_mut().and_then(|b| b.show(ui)) {
        Some(browser::Action::Close) => {
            web.browser = None;
            model.send(Command::ReloadGames);
            model.back();
        }
        Some(browser::Action::OpenOutside(link)) => {
            let _ = open::that_detached(link);
        }
        None => {}
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn web(_: &mut Ui, model: &mut Model, _: &mut Web) {
    model.back();
}

/// Who's signed in, with a menu for everything about the account.
fn account(ui: &mut Ui, model: &mut Model) {
    let p = palette(ui);
    let text = |text: &str| RichText::new(text).color(p.rail_text);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            state.weak_bg_fill = p.rail_selected;
            state.bg_stroke = Stroke::NONE;
        }
        let (name, note) = match &model.connection {
            Connection::SignedOut => {
                if model.page != Page::SignIn && ui.button(text("Sign in")).clicked() {
                    model.go(Page::SignIn);
                }
                if ui.button(text("Settings")).clicked() {
                    model.go(Page::Settings);
                }
                return;
            }
            Connection::Connecting => (String::new(), "Connecting…"),
            Connection::Online { name, .. } => (name.clone(), ""),
            Connection::Offline(_) => (String::new(), "Offline"),
        };
        let label = if name.is_empty() { "Account" } else { &name };
        ui.menu_button(text(label), |ui| {
            ui.set_min_width(190.0);
            if ui.button("View my profile").clicked() {
                model.go(Page::Profile);
            }
            if ui.button("Settings").clicked() {
                model.go(Page::Settings);
            }
            ui.separator();
            for (status, label) in [(Status::Online, "Online"), (Status::Offline, "Offline")] {
                if ui.radio(model.settings.status == status, label).clicked() {
                    model.settings.status = status;
                    model.save_settings();
                }
            }
            ui.separator();
            if ui.button("Sign out").clicked() {
                model.send(Command::SignOut);
            }
        });
        if !note.is_empty() {
            ui.label(
                RichText::new(note)
                    .font(theme::regular(13.0))
                    .color(p.rail_muted),
            );
        }
    });
}

impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(backend) = &self.backend {
            backend.finish();
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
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

        while let Ok(update) = self.updates.try_recv() {
            self.model.apply(update, &mut self.sign_in);
        }
        self.model.images.collect(ctx.cumulative_frame_nr());

        let p = palette(ui);
        Panel::top("menus")
            .exact_size(26.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(ui, |ui| self.menus(ui));
        Panel::top("top bar")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ui, |ui| self.top_bar(ui));
        Panel::bottom("bottom bar")
            .exact_size(34.0)
            .frame(
                Frame::new()
                    .fill(p.raised)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| self.bottom_bar(ui));

        if matches!(self.model.page, Page::Library | Page::Game(_)) {
            Panel::left("game list")
                .default_size(264.0)
                .size_range(200.0..=420.0)
                .frame(Frame::new().fill(p.sunken))
                .show(ui, |ui| self.library.sidebar(ui, &mut self.model));
        }

        let page = Frame::new().fill(p.surface);
        CentralPanel::default().frame(page).show(ui, |ui| {
            let model = &mut self.model;
            match model.page {
                Page::Library => self.library.home(ui, model),
                Page::Store => self.store.show(ui, model),
                Page::Product(app) => self.store.product(ui, model, app),
                Page::Friends => self.friends.show(ui, model),
                Page::Downloads => downloads::show(ui, model),
                Page::Settings => self.settings.show(ui, model),
                Page::Game(app) => game::show(ui, model, app),
                Page::Profile => self.profile.show(ui, model),
                Page::SignIn if model.engine != EngineState::Ready => sign_in::set_up(ui, model),
                Page::SignIn => sign_in::show(ui, model, &mut self.sign_in),
                Page::Web => web(ui, model, &mut self.web),
            }
        });
        self.properties.show(ui, &mut self.model);
        self.confirm(ui);
        self.offer_steam(ui);
        self.notices(ui);

        if self.model.confirm_uninstall.is_none()
            && self.model.properties.is_none()
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && ctx.memory(|m| m.focused().is_none())
        {
            self.model.back();
        }
        self.manage_browser(&ctx, frame);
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

    #[test]
    fn the_graph_gets_steady_readings() {
        let mut speed = Speed::default();
        let start = Instant::now();
        for tenth in 0..=20 {
            speed.sample(start + Duration::from_millis(tenth * 100), 5.0);
        }
        assert_eq!(speed.history.len(), 5);
    }
}
