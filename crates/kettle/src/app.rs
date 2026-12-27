use crate::Options;
use crate::backend::{Backend, Command, Connection, DownloadResult, SignInStep, Update};
use crate::demo;
use crate::images::Images;
use crate::pages::{
    downloads, friends, game, library, profile, properties, settings, sign_in, store,
};
use crate::theme::{self, PAGE_MARGIN, palette, strong};
use crate::widgets::{self, focus_ring};
use anyhow::Result;
use eframe::egui::{
    self, Align, Align2, CentralPanel, CornerRadius, Frame, Key, Layout, Margin, Modal, Panel,
    RichText, Role, ScrollArea, Sense, Stroke, ThemePreference, Ui, WidgetInfo, pos2, vec2,
};
use kettle_core::community::{
    self, Achievement, CloudFile, FriendsWhoPlay, Group, GroupMessage, WorkshopItem,
};
use kettle_core::content::install::{Progress, Snapshot};
use kettle_core::library::{Installed, SteamInstall};
use kettle_core::session::{ChatMessage, Event, Persona, Presence};
use kettle_core::storage::{Status, Theme};
use kettle_core::store::{News, Section, StoreItem};
use kettle_core::{AppInfo, Os, Settings};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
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
    /// Added by the player from outside Steam.
    pub shortcut: bool,
}

impl Game {
    pub fn installed(&self) -> bool {
        self.shortcut || self.steam.is_some() || self.ours.as_ref().is_some_and(|o| o.complete)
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
    /// Recent readings for the graph, oldest first.
    pub history: VecDeque<f64>,
}

impl Speed {
    pub const READINGS: usize = 120;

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
        self.history.push_back(current);
        if self.history.len() > Self::READINGS {
            self.history.pop_front();
        }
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
    history: Vec<Page>,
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
    pub achievement_lists: HashMap<u32, Vec<Achievement>>,
    pub who_plays: HashMap<u32, FriendsWhoPlay>,
    pub news: HashMap<u32, Vec<News>>,
    pub players: HashMap<u32, u32>,
    pub cloud: HashMap<u32, Vec<CloudFile>>,
    pub workshop: HashMap<u32, Workshop>,
    pub wishlist: Option<Vec<u32>>,
    pub friends: HashMap<u64, Persona>,
    /// People who aren't friends: us, group members and those asking.
    pub others: HashMap<u64, Persona>,
    pub requests: Vec<u64>,
    pub nicknames: HashMap<u64, String>,
    pub groups: Vec<Group>,
    pub group_chats: HashMap<(u64, u64), Vec<GroupMessage>>,
    pub chats: HashMap<u64, Vec<ChatMessage>>,
    pub unread: HashMap<u64, u32>,
    pub downloads: Vec<Download>,
    pub running: Vec<u32>,
    pub notices: Vec<(String, Instant)>,
    pub confirm_uninstall: Option<u32>,
    /// The game whose properties window is open.
    pub properties: Option<u32>,
    pub new_collection: String,
    /// What has already been asked for, so screens can ask every frame.
    requested: HashSet<Request>,
    pub commands: Vec<Command>,
    pub images: Images,
}

#[derive(Default)]
pub struct Workshop {
    pub popular: Vec<WorkshopItem>,
    pub subscribed: Vec<WorkshopItem>,
}

#[derive(PartialEq, Eq, Hash)]
enum Request {
    Extras(u32),
    Workshop(u32),
    Wishlist,
    Groups,
    GroupHistory(u64, u64),
    Person(u64),
    Details(u32),
    StoreItem(u32),
    StoreFront,
    History(u64),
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
        if self.online() && self.requested.insert(Request::Details(app)) {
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

    pub fn need_groups(&mut self) {
        if self.online() && self.requested.insert(Request::Groups) {
            self.send(Command::Groups);
        }
    }

    pub fn need_group_history(&mut self, group: u64, channel: u64) {
        if self.online() && self.requested.insert(Request::GroupHistory(group, channel)) {
            self.send(Command::GroupHistory { group, channel });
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

    /// Whether what's installed isn't what the player should have.
    pub fn needs_update(&self, app: u32) -> bool {
        self.games.get(&app).is_some_and(|g| {
            let ours = g.ours.as_ref().filter(|o| o.complete);
            ours.is_some_and(|o| g.update_available || o.branch != self.settings.branch(app))
        })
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
            .retain(|_, g| g.ours.is_some() || g.steam.is_some() || g.shortcut);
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
        self.achievement_lists.clear();
        self.who_plays.clear();
        self.cloud.clear();
        self.workshop.clear();
        self.wishlist = None;
        self.others.clear();
        self.requests.clear();
        self.nicknames.clear();
        self.groups.clear();
        self.group_chats.clear();
        self.requested.clear();
        self.history.clear();
        self.properties = None;
        // Browsing the store works without an account, so don't interrupt it.
        if !matches!(self.page, Page::Store | Page::Product(_)) {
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
                    .retain(|_, g| g.owned || g.ours.is_some() || g.steam.is_some() || g.shortcut);
            }
            Update::Outdated(app) => {
                if let Some(game) = self.games.get_mut(&app) {
                    game.update_available = true;
                }
            }
            Update::Details { app, info } => {
                self.details.insert(app, *info);
            }
            Update::AchievementList { app, list } => {
                self.achievement_lists.insert(app, list);
            }
            Update::WhoPlays { app, friends } => {
                self.who_plays.insert(app, friends);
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
            Update::Workshop {
                app,
                popular,
                subscribed,
            } => {
                let workshop = Workshop {
                    popular,
                    subscribed,
                };
                self.workshop.insert(app, workshop);
            }
            Update::WorkshopChanged {
                app,
                item,
                subscribed,
            } => {
                let Some(workshop) = self.workshop.get_mut(&app) else {
                    return;
                };
                if !subscribed {
                    workshop.subscribed.retain(|i| i.id != item);
                } else if let Some(found) = workshop.popular.iter().find(|i| i.id == item) {
                    workshop.subscribed.push(found.clone());
                }
            }
            Update::Groups(groups) => self.groups = groups,
            Update::GroupHistory {
                group,
                channel,
                messages,
            } => {
                for message in &messages {
                    self.need_person(message.sender);
                }
                let chat = self.group_chats.entry((group, channel)).or_default();
                let newer = std::mem::replace(chat, messages);
                for message in newer {
                    if !chat.contains(&message) {
                        chat.push(message);
                    }
                }
            }
            Update::Nicknames(names) => self.nicknames = names,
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
            Event::Friends {
                ids,
                removed,
                requests,
                full,
            } => {
                if full {
                    self.requests.clear();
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
                    self.requests.retain(|r| *r != id);
                }
                self.requests.retain(|r| !self.friends.contains_key(r));
                for id in requests {
                    if !self.requests.contains(&id) {
                        self.requests.push(id);
                    }
                }
            }
            Event::Personas(personas) => {
                for new in personas {
                    let known = match self.friends.get_mut(&new.steam_id) {
                        Some(friend) => friend,
                        None => self.others.entry(new.steam_id).or_default(),
                    };
                    // Partial updates leave out what hasn't changed.
                    *known = Persona {
                        name: new.name.or(known.name.take()),
                        avatar: new.avatar.or(known.avatar.take()),
                        ..new
                    };
                }
            }
            Event::GroupMessage(message) => {
                self.need_person(message.sender);
                let key = (message.group, message.channel);
                let chat = self.group_chats.entry(key).or_default();
                if !chat.contains(&message) {
                    chat.push(message);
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

    pub fn person(&self, id: u64) -> Option<&Persona> {
        self.friends.get(&id).or_else(|| self.others.get(&id))
    }

    pub fn need_person(&mut self, id: u64) {
        if self.person(id).is_none() && self.requested.insert(Request::Person(id)) {
            self.send(Command::People(vec![id]));
        }
    }

    pub fn friend_name(&self, id: u64) -> String {
        self.nicknames
            .get(&id)
            .cloned()
            .or_else(|| self.person(id)?.name.clone())
            .unwrap_or_else(|| "Someone".into())
    }
}

/// The same message can arrive from history, live, and as an echo.
fn add_message(chat: &mut Vec<ChatMessage>, message: ChatMessage) {
    let known = chat
        .iter()
        .rev()
        .take(80)
        .any(|m| community::same_message(m, &message));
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
    profile: profile::View,
    properties: properties::View,
    shortcut: Option<mpsc::Receiver<PathBuf>>,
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
            properties: None,
            new_collection: String::new(),
            history: Vec::new(),
            achievement_lists: HashMap::new(),
            who_plays: HashMap::new(),
            news: HashMap::new(),
            players: HashMap::new(),
            cloud: HashMap::new(),
            workshop: HashMap::new(),
            wishlist: None,
            others: HashMap::new(),
            requests: Vec::new(),
            nicknames: HashMap::new(),
            groups: Vec::new(),
            group_chats: HashMap::new(),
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
                    model.send(Command::RefreshInstalled);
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
                (Page::Store, "Store", matches!(model.page, Page::Product(_))),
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
                let unread: u32 = model.unread.values().sum();
                let waiting = unread as usize + model.requests.len();
                if quiet_button(ui, "Friends & chat", waiting).clicked() {
                    model.go(Page::Friends);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let active = model
                        .downloads
                        .iter()
                        .find(|d| d.state == DownloadState::Active)
                        .map(|d| (d.name.clone(), d.snapshot()));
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
            Connection::Connecting { account } => (account.clone(), "Connecting…".to_owned()),
            Connection::Online { account, steam_id } => {
                let name = model.person(*steam_id).and_then(|m| m.name.clone());
                (name.unwrap_or_else(|| account.clone()), String::new())
            }
            Connection::Offline { account, .. } => (account.clone(), "Offline".to_owned()),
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
            for (status, label) in [
                (Status::Online, "Online"),
                (Status::Away, "Away"),
                (Status::Invisible, "Invisible"),
                (Status::Offline, "Offline"),
            ] {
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
                Page::SignIn => sign_in::show(ui, model, &mut self.sign_in),
            }
        });
        self.properties.show(ui, &mut self.model);
        self.confirm(ui);
        self.notices(ui);

        if self.model.confirm_uninstall.is_none()
            && self.model.properties.is_none()
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && ctx.memory(|m| m.focused().is_none())
        {
            self.model.back();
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
