//! Runs everything slow or networked away from the interface.
//!
//! The interface sends a [`Command`] and later receives [`Update`]s. Aurelia
//! does the Steam work; this turns its answers into something to show.

use anyhow::{Context as _, Result, bail};
use eframe::egui;
use kettle_core::engine::failure_kind;
use kettle_core::steam::{Achievement, ChatMessage, CloudFile, Game, Persona, WorkshopItem};
use kettle_core::storage::{Status, SteamUse};
use kettle_core::store::{self, News, Section, StoreItem};
use kettle_core::{AppInfo, Engine, OfficialSteam, Os, Session, Settings, http_client, launch};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::AbortHandle;

pub enum Command {
    SetUpEngine,
    SignInWithQr,
    SignInWithPassword {
        account: String,
        password: String,
    },
    SubmitCode(String),
    CancelSignIn,
    SignOut,
    SaveSettings(Box<Settings>),
    /// Sent by the backend itself, with the settings from before.
    SettingsChanged(Box<Settings>),
    ReloadGames,
    Install {
        app: u32,
        os: Os,
    },
    Update(u32),
    Verify(u32),
    Pause(u32),
    Uninstall(u32),
    Play(u32),
    Stop(u32),
    SetBranch {
        app: u32,
        branch: String,
    },
    AppDetails(u32),
    /// Everything the pages about one app show beyond its store entry.
    AppExtras {
        app: u32,
        owned: bool,
    },
    StoreItems(Vec<u32>),
    StoreFront,
    Search(String),
    Wishlist,
    SyncCloud(u32),
    Workshop {
        app: u32,
        search: String,
    },
    WorkshopInstall {
        app: u32,
        item: u64,
    },
    WorkshopUninstall {
        app: u32,
        item: u64,
    },
    WorkshopSubscribe {
        app: u32,
        item: u64,
        subscribe: bool,
    },
    History(u64),
    Send {
        friend: u64,
        text: String,
    },
    AddFriend(String),
    RemoveFriend(u64),
    Open(String),
    /// Always in the player's own browser, for pages with something to download.
    OpenOutside(String),
}

pub enum Update {
    Connection(Connection),
    Engine(EngineState),
    SignIn(SignInStep),
    Games(Vec<Game>),
    Friends(Vec<Persona>),
    Details {
        app: u32,
        info: Box<AppInfo>,
    },
    Achievements {
        app: u32,
        list: Vec<Achievement>,
    },
    News {
        app: u32,
        items: Vec<News>,
    },
    PlayersNow {
        app: u32,
        count: u32,
    },
    CloudFiles {
        app: u32,
        files: Vec<CloudFile>,
    },
    Wishlist(Vec<u32>),
    Workshop {
        app: u32,
        items: Vec<WorkshopItem>,
    },
    WorkshopBusy(Option<u64>),
    StoreItems(Vec<StoreItem>),
    StoreFront(Vec<Section>),
    StoreFailed(String),
    SearchResults {
        term: String,
        apps: Vec<u32>,
    },
    DownloadStarted(u32),
    Progress {
        app: u32,
        progress: Progress,
    },
    DownloadEnded {
        app: u32,
        result: DownloadResult,
    },
    Running(Vec<u32>),
    /// A game closed almost at once, and may need the official Steam app.
    OfferSteam {
        app: u32,
        installed: bool,
    },
    History {
        friend: u64,
        messages: Vec<ChatMessage>,
    },
    /// Something the user should know about.
    Notice(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EngineState {
    Missing,
    Downloading,
    Ready,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    SignedOut,
    Connecting,
    Online {
        name: String,
        steam_id: u64,
    },
    /// Trying again on its own.
    Offline(String),
}

pub enum SignInStep {
    Qr(String),
    Scanned,
    /// Waiting for approval in the Steam app.
    Approve,
    /// A code is needed: `email` or `device`.
    Code(String),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub speed: f64,
    pub seconds_left: Option<u64>,
}

pub enum DownloadResult {
    Finished,
    Paused,
    Failed(String),
}

/// The interface's handle on the worker.
pub struct Backend {
    worker: Arc<Worker>,
    runtime: Runtime,
}

impl Backend {
    pub fn start(ctx: egui::Context, settings: Settings) -> Result<(Self, mpsc::Receiver<Update>)> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .context("couldn't start the background worker")?;
        let (sender, receiver) = mpsc::channel();
        let worker = Arc::new(Worker {
            ctx,
            sender,
            http: http_client(),
            engine: Engine::standard(),
            steam: OfficialSteam::find(),
            details: tokio::sync::Mutex::default(),
            settings_file: Mutex::new(()),
            state: Mutex::new(State {
                settings,
                ..State::default()
            }),
        });
        Ok((Backend { worker, runtime }, receiver))
    }

    /// Pick up where the last run left off.
    pub fn restore(&self) {
        let worker = self.worker.clone();
        self.runtime.spawn(async move { worker.begin().await });
    }

    pub fn send(&self, command: Command) {
        let worker = self.worker.clone();
        // Commands run side by side, so apply new settings before anything sent
        // after them can start.
        let command = match command {
            Command::SaveSettings(new) => {
                let old = std::mem::replace(&mut worker.state().settings, *new);
                Command::SettingsChanged(Box::new(old))
            }
            command => command,
        };
        self.runtime.spawn(async move {
            if let Err(error) = worker.clone().run(command).await {
                worker.update(Update::Notice(format!("{error:#}")));
            }
        });
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// Let go of Steam when the window closes, unless a game or download still
    /// needs it.
    pub fn finish(&self) {
        let (playing, downloading) = {
            let state = self.worker.state();
            (!state.running.is_empty(), !state.downloads.is_empty())
        };
        if playing {
            return;
        }
        self.runtime.block_on(async {
            self.worker.steam.close().await;
            if !downloading && self.worker.engine.is_set_up() {
                self.worker.engine.stop().await;
            }
        });
    }
}

#[derive(Default)]
struct State {
    settings: Settings,
    online: bool,
    /// Keeps the session and friends list fresh.
    watcher: Option<AbortHandle>,
    sign_in: Option<(AbortHandle, UnboundedSender<String>)>,
    downloads: HashSet<u32>,
    running: Vec<u32>,
}

struct Worker {
    ctx: egui::Context,
    sender: mpsc::Sender<Update>,
    http: kettle_core::HttpClient,
    engine: Engine,
    steam: OfficialSteam,
    /// An anonymous connection for public app details, opened when needed.
    details: tokio::sync::Mutex<Option<Session>>,
    settings_file: Mutex<()>,
    state: Mutex<State>,
}

impl Worker {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, update: Update) {
        // Fails only while the app is closing.
        let _ = self.sender.send(update);
        self.ctx.request_repaint();
    }

    fn settings(&self) -> Settings {
        self.state().settings.clone()
    }

    async fn begin(self: Arc<Self>) {
        if !self.engine.is_set_up() {
            self.update(Update::Engine(EngineState::Missing));
            self.update(Update::Connection(Connection::SignedOut));
            return;
        }
        self.update(Update::Engine(EngineState::Ready));
        self.connect();
    }

    async fn run(self: Arc<Self>, command: Command) -> Result<()> {
        match command {
            Command::SetUpEngine => {
                self.update(Update::Engine(EngineState::Downloading));
                if let Err(error) = self.engine.set_up(&self.http).await {
                    self.update(Update::Engine(EngineState::Missing));
                    return Err(error.context("Couldn't get Aurelia"));
                }
                self.begin().await;
            }
            Command::SignInWithQr => {
                let name = device_name();
                let arguments = ["login", "--qr", "--device-name", &name];
                self.sign_in(&arguments, None).await;
            }
            Command::SignInWithPassword { account, password } => {
                let (name, account) = (device_name(), format!("--username={account}"));
                let arguments = ["login", &account, "--device-name", &name];
                self.sign_in(&arguments, Some(password)).await;
            }
            Command::SubmitCode(code) => {
                if let Some((_, input)) = &self.state().sign_in {
                    let _ = input.send(code.trim().to_owned());
                }
            }
            Command::CancelSignIn => self.cancel_sign_in(),
            Command::SignOut => {
                {
                    let mut state = self.state();
                    state.online = false;
                    if let Some(watcher) = state.watcher.take() {
                        watcher.abort();
                    }
                }
                self.update(Update::Connection(Connection::SignedOut));
                self.engine.ask::<Value>(&["logout"]).await?;
            }
            // `Backend::send` turns this into `SettingsChanged`.
            Command::SaveSettings(_) => {}
            Command::SettingsChanged(old) => {
                let new = {
                    let _one_at_a_time = self.settings_file.lock();
                    // Whatever is newest, in case several changes arrive together.
                    let new = self.settings();
                    new.save()?;
                    new
                };
                self.apply_settings(&new, Some(&old)).await?;
            }
            Command::ReloadGames => self.load_games().await?,
            Command::Install { app, os } => {
                let library = self.settings().library;
                std::fs::create_dir_all(&library).context("Couldn't create the library folder")?;
                let (id, folder) = (app.to_string(), library.to_string_lossy().into_owned());
                let mut arguments = vec!["install", &id, "--library", &folder];
                if os != Os::current() {
                    if os == Os::Macos {
                        bail!("The macOS version only installs on a Mac.");
                    }
                    arguments.extend(["--platform", os.steam_name()]);
                }
                self.download(app, &arguments).await?;
            }
            Command::Update(app) => self.download(app, &["update", &app.to_string()]).await?,
            Command::Verify(app) => self.download(app, &["verify", &app.to_string()]).await?,
            Command::Pause(app) => {
                self.engine
                    .ask::<Value>(&["install", "pause", &app.to_string()])
                    .await?;
            }
            Command::Uninstall(app) => {
                self.engine
                    .ask::<Value>(&["uninstall", &app.to_string()])
                    .await?;
                self.load_games().await?;
            }
            Command::Play(app) => self.play(app).await?,
            Command::Stop(app) => {
                self.engine
                    .ask::<Value>(&["stop", &app.to_string()])
                    .await?;
            }
            Command::SetBranch { app, branch } => {
                self.engine
                    .ask::<Value>(&["set-branch", &app.to_string(), "--", &branch])
                    .await?;
                self.load_games().await?;
            }
            Command::AppDetails(app) => {
                let mut slot = self.details.lock().await;
                let session = match slot.take() {
                    Some(session) => session,
                    None => Session::anonymous(&self.http).await?,
                };
                // Only keep a connection that still works.
                let info = Box::new(session.app_info(app).await?);
                *slot = Some(session);
                self.update(Update::Details { app, info });
            }
            Command::AppExtras { app, owned } => self.app_extras(app, owned).await,
            Command::StoreItems(apps) => self.store_items(&apps).await?,
            Command::StoreFront => {
                let result = async {
                    let sections = store::front_page(&self.http, &self.settings().country).await?;
                    let mut apps: Vec<_> = sections.iter().flat_map(|s| s.1.clone()).collect();
                    apps.sort_unstable();
                    apps.dedup();
                    self.store_items(&apps).await?;
                    anyhow::Ok(sections)
                };
                self.update(match result.await {
                    Ok(sections) => Update::StoreFront(sections),
                    Err(error) => Update::StoreFailed(format!("{error:#}")),
                });
            }
            Command::Search(term) => {
                let result = async {
                    let apps = store::search(&self.http, &term, &self.settings().country).await?;
                    self.store_items(&apps).await?;
                    anyhow::Ok(apps)
                };
                self.update(match result.await {
                    Ok(apps) => Update::SearchResults { term, apps },
                    Err(error) => Update::StoreFailed(format!("{error:#}")),
                });
            }
            Command::Wishlist => {
                let me = self.engine.account().await?.steam_id;
                let apps = store::wishlist(&self.http, me)
                    .await
                    .context("Couldn't load your wishlist")?;
                self.store_items(&apps).await?;
                self.update(Update::Wishlist(apps));
            }
            Command::SyncCloud(app) => {
                let answer: Value = self
                    .engine
                    .ask(&["cloud", "sync", &app.to_string()])
                    .await
                    .context("Couldn't sync cloud saves")?;
                self.update(Update::Notice(describe_sync(&answer)));
                self.load_cloud(app).await;
            }
            Command::Workshop { app, search } => {
                let items = self
                    .engine
                    .workshop(app, &search)
                    .await
                    .context("Couldn't load the Workshop")?;
                self.update(Update::Workshop { app, items });
            }
            Command::WorkshopInstall { app, item } => {
                self.workshop(app, item, "install").await?;
            }
            Command::WorkshopUninstall { app, item } => {
                self.workshop(app, item, "uninstall").await?;
            }
            Command::WorkshopSubscribe {
                app,
                item,
                subscribe,
            } => {
                let action = if subscribe {
                    "subscribe"
                } else {
                    "unsubscribe"
                };
                self.workshop(app, item, action).await?;
            }
            Command::History(friend) => {
                let messages = self.engine.history(friend).await?;
                self.update(Update::History { friend, messages });
            }
            Command::Send { friend, text } => {
                self.engine
                    .send_message(friend, &text)
                    .await
                    .context("Your message wasn't sent")?;
                let messages = self.engine.history(friend).await?;
                self.update(Update::History { friend, messages });
            }
            Command::AddFriend(who) => {
                self.engine
                    .ask::<Value>(&["friends", "add", "--", &who])
                    .await?;
                self.update(Update::Notice("Friend request sent.".into()));
                self.update(Update::Friends(self.engine.friends().await?));
            }
            Command::RemoveFriend(id) => {
                self.engine
                    .ask::<Value>(&["friends", "remove", &id.to_string()])
                    .await?;
                self.update(Update::Friends(self.engine.friends().await?));
            }
            Command::Open(link) | Command::OpenOutside(link) => open::that_detached(link)?,
        }
        Ok(())
    }

    fn cancel_sign_in(&self) {
        if let Some((task, _)) = self.state().sign_in.take() {
            task.abort();
        }
    }

    async fn sign_in(self: &Arc<Self>, arguments: &[&str], password: Option<String>) {
        self.cancel_sign_in();
        let (sender, input) = unbounded_channel();
        let arguments: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        let worker = self.clone();
        let task = tokio::spawn(async move {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            // Handed over in the environment, where other programs can't list it
            // the way they can list arguments.
            let secret: Vec<_> = password
                .iter()
                .map(|p| ("AURELIA_PASSWORD", p.as_str()))
                .collect();
            let events = |event: Value| {
                if let Some(step) = sign_in_step(&event) {
                    worker.update(Update::SignIn(step));
                }
            };
            match worker
                .engine
                .follow(&arguments, &secret, input, events)
                .await
            {
                Ok(_) => worker.connect(),
                Err(error) => {
                    let text = match failure_kind(&error) {
                        Some("timeout" | "login_expired") => {
                            "This sign-in expired. Start again.".to_owned()
                        }
                        _ => format!("{error:#}"),
                    };
                    worker.update(Update::SignIn(SignInStep::Failed(text)));
                }
            }
        });
        self.state().sign_in = Some((task.abort_handle(), sender));
    }

    /// Start keeping an eye on the session.
    fn connect(self: &Arc<Self>) {
        let worker = self.clone();
        let task = tokio::spawn(async move { worker.watch().await });
        if let Some(old) = self.state().watcher.replace(task.abort_handle()) {
            old.abort();
        }
    }

    async fn watch(self: Arc<Self>) {
        self.update(Update::Connection(Connection::Connecting));
        let mut wait = Duration::from_secs(5);
        let mut greeted = false;
        loop {
            match self.engine.account().await {
                Ok(account) => {
                    wait = Duration::from_secs(5);
                    self.state().online = true;
                    self.update(Update::Connection(Connection::Online {
                        name: account.persona_name.unwrap_or(account.account_name),
                        steam_id: account.steam_id,
                    }));
                    if !std::mem::replace(&mut greeted, true) {
                        let settings = self.settings();
                        if let Err(error) = self.apply_settings(&settings, None).await {
                            tracing::warn!(%error, "couldn't pass on settings");
                        }
                        if let Err(error) = self.load_games().await {
                            self.update(Update::Notice(format!("{error:#}")));
                        }
                    }
                    self.follow_friends().await;
                }
                Err(error) if signed_out(&error) => {
                    self.state().online = false;
                    self.update(Update::Connection(Connection::SignedOut));
                    return;
                }
                Err(error) => {
                    self.state().online = false;
                    self.update(Update::Connection(Connection::Offline(format!(
                        "{error:#}"
                    ))));
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(Duration::from_secs(120));
                }
            }
        }
    }

    /// Refresh the friends list until something goes wrong.
    async fn follow_friends(&self) {
        while let Ok(friends) = self.engine.friends().await {
            self.update(Update::Friends(friends));
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    }

    async fn apply_settings(&self, new: &Settings, old: Option<&Settings>) -> Result<()> {
        if !self.engine.is_set_up() {
            return Ok(());
        }
        let changed = |same: fn(&Settings, &Settings) -> bool| old.is_none_or(|o| !same(o, new));
        if changed(|a, b| a.speed_limit == b.speed_limit) {
            // Aurelia counts in thousands of bits.
            let limit = (new.speed_limit * 8 / 1000).to_string();
            let arguments = ["config", "download-limit", &limit];
            self.engine.ask::<Value>(&arguments).await?;
        }
        if changed(|a, b| a.status == b.status) {
            let mode = match new.status {
                Status::Online => "online",
                Status::Offline => "offline",
            };
            self.engine
                .ask::<Value>(&["config", "presence", mode])
                .await?;
        }
        if changed(|a, b| a.sync_saves == b.sync_saves) {
            let mode = if new.sync_saves { "on" } else { "off" };
            let arguments = ["config", "cloud-sync", mode];
            self.engine.ask::<Value>(&arguments).await?;
        }
        if changed(|a, b| a.language == b.language) {
            let arguments = ["config", "language", &new.language];
            self.engine.ask::<Value>(&arguments).await?;
        }
        Ok(())
    }

    async fn load_games(&self) -> Result<()> {
        let games = self
            .engine
            .games()
            .await
            .context("Couldn't load your games")?;
        let apps: Vec<u32> = games.iter().map(|g| g.id).collect();
        self.update(Update::Games(games));
        // Artwork arrives in batches so a big library fills in progressively.
        for batch in apps.chunks(50) {
            if let Err(error) = self.store_items(batch).await {
                tracing::warn!(%error, "couldn't load artwork");
            }
        }
        Ok(())
    }

    async fn store_items(&self, apps: &[u32]) -> Result<()> {
        let items = store::items(&self.http, apps, &self.settings().country).await?;
        self.update(Update::StoreItems(items));
        Ok(())
    }

    /// Each part is optional: a missing one just leaves a gap on the page.
    async fn app_extras(&self, app: u32, owned: bool) {
        let mine = owned && self.state().online;
        tokio::join!(
            async {
                if let Ok(items) = store::news(&self.http, app).await {
                    self.update(Update::News { app, items });
                }
            },
            async {
                if let Ok(count) = store::players_now(&self.http, app).await {
                    self.update(Update::PlayersNow { app, count });
                }
            },
            async {
                if mine && let Ok(list) = self.engine.achievements(app).await {
                    self.update(Update::Achievements { app, list });
                }
            },
            async {
                if mine {
                    self.load_cloud(app).await;
                }
            }
        );
    }

    async fn load_cloud(&self, app: u32) {
        if let Ok(files) = self.engine.cloud_files(app).await {
            self.update(Update::CloudFiles { app, files });
        }
    }

    async fn workshop(&self, app: u32, item: u64, action: &str) -> Result<()> {
        self.update(Update::WorkshopBusy(Some(item)));
        let id = item.to_string();
        let result = self.engine.ask::<Value>(&["workshop", action, &id]).await;
        self.update(Update::WorkshopBusy(None));
        result?;
        let items = self.engine.workshop(app, "").await?;
        self.update(Update::Workshop { app, items });
        Ok(())
    }

    /// Install, update or check a game, reporting as it goes.
    async fn download(&self, app: u32, arguments: &[&str]) -> Result<()> {
        if !self.state().downloads.insert(app) {
            return Ok(());
        }
        self.update(Update::DownloadStarted(app));
        // Held open: Aurelia stops when its input closes.
        let (_open, input) = unbounded_channel();
        let events = |event: Value| {
            if event["event"] == "progress" {
                let progress = read_progress(&event);
                self.update(Update::Progress { app, progress });
            }
        };
        let result = self.engine.follow(arguments, &[], input, events).await;
        self.state().downloads.remove(&app);
        let result = match result {
            Ok(answer) if answer["status"] == "paused" => DownloadResult::Paused,
            Ok(_) => DownloadResult::Finished,
            Err(error) if failure_kind(&error) == Some("cancelled") => DownloadResult::Paused,
            Err(error) => DownloadResult::Failed(format!("{error:#}")),
        };
        self.update(Update::DownloadEnded { app, result });
        self.load_games().await
    }

    async fn play(&self, app: u32) -> Result<()> {
        let settings = self.settings();
        if let Some(shortcut) = settings.shortcuts.get(&app) {
            let extra = settings.arguments.get(&app).map_or("", String::as_str);
            let child = launch::start_shortcut(&shortcut.program, extra)?;
            return self.follow_program(app, &shortcut.name, child).await;
        }
        let choice = settings.steam_use(app);
        let with_steam = choice == SteamUse::Always;
        self.set_running(app, true);
        if with_steam && let Err(error) = self.steam.need().await {
            self.set_running(app, false);
            return Err(error);
        }
        let started = Instant::now();
        let result = self.play_with_aurelia(app, with_steam).await;
        self.set_running(app, false);
        if with_steam {
            // Closes a while later, so don't hold up the rest.
            let steam = self.steam.clone();
            tokio::spawn(async move { steam.done().await });
        }
        // A game that needs Steam usually gives up within seconds.
        let quick = started.elapsed() < Duration::from_secs(20);
        let refused = result.as_ref().err().and_then(failure_kind);
        let account = matches!(
            refused,
            Some("access_denied" | "auth_required" | "login_expired" | "offline")
        );
        if choice == SteamUse::Automatic && quick && !account {
            self.update(Update::OfferSteam {
                app,
                installed: self.steam.is_installed(),
            });
        }
        result.context("Couldn't play that game")?;
        // Playtime has changed.
        self.load_games().await
    }

    /// Aurelia's command lasts as long as the game does.
    async fn play_with_aurelia(&self, app: u32, with_steam: bool) -> Result<Value> {
        let id = app.to_string();
        let mut arguments = vec!["play", &id];
        if with_steam {
            arguments.push("--steam");
        }
        let (_open, input) = unbounded_channel();
        let events = |event: Value| {
            if event["event"] == "message"
                && let Some(text) = event["message"].as_str()
            {
                self.update(Update::Notice(text.to_owned()));
            }
        };
        self.engine.follow(&arguments, &[], input, events).await
    }

    async fn follow_program(&self, app: u32, name: &str, mut child: Child) -> Result<()> {
        let started = Instant::now();
        self.set_running(app, true);
        let status = child.wait().await;
        self.set_running(app, false);
        if started.elapsed() < Duration::from_secs(8) && !status?.success() {
            self.update(Update::Notice(format!(
                "{name} closed right after starting."
            )));
        }
        Ok(())
    }

    fn set_running(&self, app: u32, running: bool) {
        let list = {
            let mut state = self.state();
            state.running.retain(|a| *a != app);
            if running {
                state.running.push(app);
            }
            state.running.clone()
        };
        self.update(Update::Running(list));
    }
}

/// Shown in the user's list of signed-in devices. Leaves out the computer's name.
fn device_name() -> String {
    format!("Kettle on {}", Os::current())
}

fn signed_out(error: &anyhow::Error) -> bool {
    matches!(
        failure_kind(error),
        Some("auth_required" | "login_expired" | "login_denied")
    )
}

fn sign_in_step(event: &Value) -> Option<SignInStep> {
    Some(match event["event"].as_str()? {
        "qr_challenge" => SignInStep::Qr(event["url"].as_str()?.to_owned()),
        "qr_scanned" => SignInStep::Scanned,
        "awaiting_confirmation" => SignInStep::Approve,
        "guard_required" => match event["type"].as_str()? {
            "device_confirmation" => SignInStep::Approve,
            kind => SignInStep::Code(kind.to_owned()),
        },
        _ => return None,
    })
}

fn read_progress(event: &Value) -> Progress {
    Progress {
        state: event["state"].as_str().unwrap_or_default().to_owned(),
        done: event["bytes_downloaded"].as_u64().unwrap_or(0),
        total: event["total_bytes"].as_u64().unwrap_or(0),
        speed: event["speed_bps"].as_f64().unwrap_or(0.0),
        seconds_left: event["eta_seconds"].as_u64(),
    }
}

fn describe_sync(answer: &Value) -> String {
    // Counts or lists, depending on the field.
    let count = |name: &str| match &answer[name] {
        Value::Array(list) => list.len() as u64,
        value => value.as_u64().unwrap_or(0),
    };
    if count("conflicts") > 0 {
        return "Some saves differ here and in the cloud, so they were left alone. Start the game with the official client to choose between them.".into();
    }
    match (count("downloaded"), count("uploaded")) {
        (0, 0) => "Cloud saves are up to date.".into(),
        (down, up) => format!("Cloud saves synced: {down} downloaded, {up} uploaded."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn follows_a_sign_in() {
        let step = |value| sign_in_step(&value);
        assert!(matches!(
            step(json!({"event": "qr_challenge", "url": "https://s.team/q/1"})),
            Some(SignInStep::Qr(_))
        ));
        assert!(matches!(
            step(json!({"event": "guard_required", "type": "email"})),
            Some(SignInStep::Code(kind)) if kind == "email"
        ));
        assert!(matches!(
            step(json!({"event": "guard_required", "type": "device_confirmation"})),
            Some(SignInStep::Approve)
        ));
        assert!(step(json!({"event": "something_new"})).is_none());
    }

    #[test]
    fn explains_a_cloud_sync() {
        assert_eq!(
            describe_sync(&json!({"downloaded": 0, "uploaded": 0, "conflicts": []})),
            "Cloud saves are up to date."
        );
        assert!(describe_sync(&json!({"conflicts": [{}]})).contains("left alone"));
        assert!(describe_sync(&json!({"downloaded": 2, "uploaded": 1})).contains("2 downloaded"));
    }
}
