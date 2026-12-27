//! Runs everything slow or networked away from the interface.
//!
//! The interface sends a [`Command`] and later receives [`Update`]s.

use anyhow::{Context as _, Result};
use eframe::egui;
use futures_util::StreamExt;
use kettle_core::auth::{self, Credentials, Guard, PendingSignIn};
use kettle_core::community::{
    Achievement, CloudFile, FriendsWhoPlay, Group, GroupMessage, WorkshopItem,
};
use kettle_core::content::install::{self, Progress};
use kettle_core::library::{self, Installed, SteamInstall};
use kettle_core::session::{self, ChatMessage, Event, OwnedGame};
use kettle_core::store::{self, News, Section, StoreItem};
use kettle_core::{
    AppInfo, CancellationToken, Library, Os, Session, Settings, http_client, launch, storage,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::runtime::Runtime;

pub enum Command {
    SignInWithQr,
    SignInWithPassword {
        account: String,
        password: String,
    },
    SubmitCode {
        guard: Guard,
        code: String,
    },
    CancelSignIn,
    SignOut,
    SaveSettings(Box<Settings>),
    /// Sent by the backend itself, with the settings from before.
    SettingsChanged(Box<Settings>),
    RefreshInstalled,
    Install {
        app: u32,
        os: Os,
    },
    Pause(u32),
    Uninstall(u32),
    Play {
        app: u32,
        option: usize,
    },
    AppDetails(u32),
    StoreItems(Vec<u32>),
    StoreFront,
    Search(String),
    AddFreeGame(u32),
    /// Everything the pages about one app show beyond its store entry.
    AppExtras {
        app: u32,
        owned: bool,
    },
    Wishlist,
    CopyCloudFiles(u32),
    Workshop {
        app: u32,
        search: String,
    },
    WorkshopSubscribe {
        app: u32,
        item: u64,
        subscribe: bool,
    },
    Groups,
    GroupHistory {
        group: u64,
        channel: u64,
    },
    SendToGroup {
        group: u64,
        channel: u64,
        text: String,
    },
    AddFriend(u64),
    RemoveFriend(u64),
    People(Vec<u64>),
    History(u64),
    Send {
        friend: u64,
        text: String,
    },
    Open(String),
}

pub enum Update {
    Connection(Connection),
    SignIn(SignInStep),
    Games(Vec<OwnedGame>),
    Installed {
        ours: Vec<Installed>,
        steam: Vec<SteamInstall>,
    },
    Outdated(u32),
    Details {
        app: u32,
        info: Box<AppInfo>,
    },
    AchievementList {
        app: u32,
        list: Vec<Achievement>,
    },
    WhoPlays {
        app: u32,
        friends: FriendsWhoPlay,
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
        popular: Vec<WorkshopItem>,
        subscribed: Vec<WorkshopItem>,
    },
    WorkshopChanged {
        app: u32,
        item: u64,
        subscribed: bool,
    },
    Groups(Vec<Group>),
    GroupHistory {
        group: u64,
        channel: u64,
        messages: Vec<GroupMessage>,
    },
    Nicknames(HashMap<u64, String>),
    Achievements {
        app: u32,
        unlocked: u32,
        total: u32,
    },
    StoreItems(Vec<StoreItem>),
    StoreFront(Vec<Section>),
    StoreFailed(String),
    SearchResults {
        term: String,
        apps: Vec<u32>,
    },
    DownloadQueued {
        app: u32,
        name: String,
        progress: Arc<Progress>,
    },
    DownloadStarted(u32),
    DownloadEnded {
        app: u32,
        result: DownloadResult,
    },
    Running(Vec<u32>),
    Social(Event),
    History {
        friend: u64,
        messages: Vec<ChatMessage>,
    },
    /// Something the user should know about.
    Notice(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    SignedOut,
    Connecting {
        account: String,
    },
    Online {
        account: String,
        steam_id: u64,
    },
    /// Trying again on its own.
    Offline {
        account: String,
        reason: String,
    },
}

pub enum SignInStep {
    Qr(String),
    Guards(Vec<Guard>),
    Failed(String),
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
            .worker_threads(4)
            .enable_all()
            .build()
            .context("couldn't start the background worker")?;
        let (sender, receiver) = mpsc::channel();
        let worker = Arc::new(Worker {
            ctx,
            sender,
            http: http_client(),
            download_slot: tokio::sync::Semaphore::new(1),
            settings_file: Mutex::new(()),
            state: Mutex::new(State {
                settings,
                ..State::default()
            }),
        });
        Ok((Backend { worker, runtime }, receiver))
    }

    /// Load what's on disk and sign in if there's a saved token.
    pub fn restore(&self) {
        let worker = self.worker.clone();
        self.send(Command::RefreshInstalled);
        self.runtime.spawn(async move {
            // The system may show a prompt here, so keep it off the interface.
            let saved = tokio::task::spawn_blocking(storage::load_credentials).await;
            match saved.ok().flatten() {
                Some(credentials) => worker.stay_connected(credentials),
                None => worker.update(Update::Connection(Connection::SignedOut)),
            }
        });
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
        self.runtime
            .spawn(async move { worker.handle(command).await });
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }
}

#[derive(Default)]
struct State {
    settings: Settings,
    session: Option<Session>,
    /// Stops the current connection loop.
    connection: CancellationToken,
    sign_in: Option<PendingSignIn>,
    sign_in_task: CancellationToken,
    downloads: HashMap<u32, CancellationToken>,
    running: Vec<u32>,
}

struct Worker {
    ctx: egui::Context,
    sender: mpsc::Sender<Update>,
    http: kettle_core::HttpClient,
    /// Games download one after another.
    download_slot: tokio::sync::Semaphore,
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

    fn library(&self) -> Library {
        Library::new(&self.state().settings.library)
    }

    fn session(&self) -> Result<Session> {
        self.state()
            .session
            .clone()
            .context("You're not connected to Steam right now.")
    }

    async fn handle(self: Arc<Self>, command: Command) {
        if let Err(error) = self.clone().run(command).await {
            self.update(Update::Notice(format!("{error:#}")));
        }
    }

    async fn run(self: Arc<Self>, command: Command) -> Result<()> {
        match command {
            Command::SignInWithQr => {
                let started = auth::begin_qr(&self.http).await;
                self.follow_sign_in(started).await;
            }
            Command::SignInWithPassword { account, password } => {
                let started = auth::begin_password(&self.http, &account, &password).await;
                self.follow_sign_in(started).await;
            }
            Command::SubmitCode { guard, code } => {
                let pending = self.state().sign_in.clone();
                if let Some(pending) = pending
                    && let Err(error) = pending.submit_code(guard, &code).await
                {
                    self.update(Update::SignIn(SignInStep::Failed(error.to_string())));
                }
            }
            Command::CancelSignIn => {
                let mut state = self.state();
                state.sign_in_task.cancel();
                state.sign_in = None;
            }
            Command::SignOut => {
                {
                    let mut state = self.state();
                    state.connection.cancel();
                    state.session = None;
                    for download in state.downloads.values() {
                        download.cancel();
                    }
                }
                self.update(Update::Connection(Connection::SignedOut));
                tokio::task::spawn_blocking(storage::forget_credentials).await??;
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
                if old.library != new.library {
                    self.refresh_installed().await?;
                }
                let session = self.state().session.clone();
                if let Some(session) = session
                    && old.status != new.status
                {
                    session.set_status(new.status).await?;
                }
            }
            Command::RefreshInstalled => self.refresh_installed().await?,
            Command::Install { app, os } => self.install(app, os).await?,
            Command::Pause(app) => {
                if let Some(download) = self.state().downloads.get(&app) {
                    download.cancel();
                }
            }
            Command::Uninstall(app) => {
                let library = self.library();
                let left = tokio::task::spawn_blocking(move || library.uninstall(app)).await??;
                if let Some(dir) = left {
                    self.update(Update::Notice(format!(
                        "Uninstalled. Files the game created, such as saves, are still in {}",
                        dir.display()
                    )));
                }
                self.refresh_installed().await?;
            }
            Command::Play { app, option } => self.play(app, option).await?,
            Command::AppDetails(app) => {
                let info = Box::new(self.session()?.app_info(app).await?);
                self.update(Update::Details { app, info });
            }
            Command::AppExtras { app, owned } => self.app_extras(app, owned).await,
            Command::Wishlist => {
                let session = self.session()?;
                let apps = store::wishlist(&self.http, session.steam_id())
                    .await
                    .context("Couldn't load your wishlist")?;
                let country = self.settings().country;
                let items = store::items(&self.http, &apps, &country).await?;
                self.update(Update::StoreItems(items));
                self.update(Update::Wishlist(apps));
            }
            Command::CopyCloudFiles(app) => {
                let session = self.session()?;
                let name = store::items(&self.http, &[app], &self.settings().country)
                    .await
                    .ok()
                    .and_then(|items| items.into_iter().next())
                    .map_or(format!("App {app}"), |item| item.name);
                let folder = cloud_folder(&name, app)?;
                let count = session.copy_cloud_files(app, &folder).await?;
                self.update(Update::Notice(format!(
                    "Copied {count} cloud saves to {}",
                    folder.display()
                )));
                open::that_detached(folder)?;
            }
            Command::Workshop { app, search } => {
                let session = self.session()?;
                let (popular, subscribed) = tokio::try_join!(
                    session.workshop_popular(app, &search),
                    session.workshop_subscribed(app)
                )
                .context("Couldn't load the Workshop")?;
                self.update(Update::Workshop {
                    app,
                    popular,
                    subscribed,
                });
            }
            Command::WorkshopSubscribe {
                app,
                item,
                subscribe,
            } => {
                self.session()?
                    .workshop_subscribe(app, item, subscribe)
                    .await?;
                self.update(Update::WorkshopChanged {
                    app,
                    item,
                    subscribed: subscribe,
                });
            }
            Command::Groups => {
                let groups = self.session()?.groups().await?;
                self.update(Update::Groups(groups));
            }
            Command::GroupHistory { group, channel } => {
                let messages = self.session()?.group_history(group, channel).await?;
                self.update(Update::GroupHistory {
                    group,
                    channel,
                    messages,
                });
            }
            Command::SendToGroup {
                group,
                channel,
                text,
            } => {
                let message = self
                    .session()?
                    .send_to_group(group, channel, &text)
                    .await
                    .context("Your message wasn't sent")?;
                self.update(Update::Social(Event::GroupMessage(message)));
            }
            Command::AddFriend(id) => {
                self.session()?.add_friend(id).await?;
                self.update(Update::Notice("Friend request sent.".into()));
            }
            Command::RemoveFriend(id) => self.session()?.remove_friend(id).await?,
            Command::People(ids) => self.session()?.request_personas(&ids).await?,
            Command::StoreItems(apps) => {
                let country = self.settings().country;
                let items = store::items(&self.http, &apps, &country).await?;
                self.update(Update::StoreItems(items));
            }
            Command::StoreFront => {
                let country = self.settings().country;
                let result = async {
                    let sections = store::front_page(&self.http, &country).await?;
                    let mut apps: Vec<_> = sections.iter().flat_map(|s| s.1.clone()).collect();
                    apps.sort_unstable();
                    apps.dedup();
                    let items = store::items(&self.http, &apps, &country).await?;
                    anyhow::Ok((sections, items))
                };
                match result.await {
                    Ok((sections, items)) => {
                        self.update(Update::StoreItems(items));
                        self.update(Update::StoreFront(sections));
                    }
                    Err(error) => self.update(Update::StoreFailed(format!("{error:#}"))),
                }
            }
            Command::Search(term) => {
                let country = self.settings().country;
                let result = async {
                    let apps = store::search(&self.http, &term, &country).await?;
                    let items = store::items(&self.http, &apps, &country).await?;
                    anyhow::Ok((apps, items))
                };
                match result.await {
                    Ok((apps, items)) => {
                        self.update(Update::StoreItems(items));
                        self.update(Update::SearchResults { term, apps });
                    }
                    Err(error) => self.update(Update::StoreFailed(format!("{error:#}"))),
                }
            }
            Command::AddFreeGame(app) => {
                let session = self.session()?;
                session.add_free_game(app).await?;
                self.update(Update::Notice("Added to your library.".into()));
                self.load_games(&session).await?;
            }
            Command::History(friend) => {
                let messages = self.session()?.history(friend).await?;
                self.update(Update::History { friend, messages });
            }
            Command::Send { friend, text } => {
                let message = self
                    .session()?
                    .send_message(friend, &text)
                    .await
                    .context("Your message wasn't sent")?;
                self.update(Update::Social(Event::Message(message)));
            }
            Command::Open(link) => open::that_detached(link)?,
        }
        Ok(())
    }

    /// Each part is optional: a missing one just leaves a gap on the page.
    async fn app_extras(&self, app: u32, owned: bool) {
        let public = async {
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
                }
            )
        };
        let session = self.state().session.clone();
        let personal = async {
            let Some(session) = session else { return };
            tokio::join!(
                async {
                    if let Ok(friends) = session.friends_who_play(app).await {
                        self.update(Update::WhoPlays { app, friends });
                    }
                },
                async {
                    if !owned {
                        return;
                    }
                    if let Ok(Some((unlocked, total))) = session.achievements(app).await {
                        self.update(Update::Achievements {
                            app,
                            unlocked,
                            total,
                        });
                        if let Ok(list) = session.achievement_list(app).await {
                            self.update(Update::AchievementList { app, list });
                        }
                    }
                },
                async {
                    if owned && let Ok(files) = session.cloud_files(app).await {
                        self.update(Update::CloudFiles { app, files });
                    }
                }
            );
        };
        tokio::join!(public, personal);
    }

    async fn follow_sign_in(self: Arc<Self>, started: Result<PendingSignIn>) {
        let pending = match started {
            Ok(pending) => pending,
            Err(error) => {
                self.update(Update::SignIn(SignInStep::Failed(format!("{error:#}"))));
                return;
            }
        };
        self.update(Update::SignIn(match &pending.qr_link {
            Some(link) => SignInStep::Qr(link.clone()),
            None => SignInStep::Guards(pending.guards.clone()),
        }));
        let cancel = CancellationToken::new();
        {
            let mut state = self.state();
            state.sign_in_task.cancel();
            state.sign_in_task = cancel.clone();
            state.sign_in = Some(pending.clone());
        }
        let on_link = |link| self.update(Update::SignIn(SignInStep::Qr(link)));
        tokio::select! {
            () = cancel.cancelled() => {}
            result = pending.wait(on_link) => match result {
                Ok(credentials) => {
                    let saved = credentials.clone();
                    let stored = tokio::task::spawn_blocking(move || {
                        storage::save_credentials(&saved)
                    }).await;
                    if !matches!(stored, Ok(Ok(()))) {
                        self.update(Update::Notice(
                            "Your system's password store isn't available, so you'll need to sign in again next time.".into(),
                        ));
                    }
                    self.stay_connected(credentials);
                }
                Err(error) => {
                    self.update(Update::SignIn(SignInStep::Failed(format!("{error:#}"))));
                }
            }
        }
    }

    /// Connect, and keep reconnecting until signed out.
    fn stay_connected(self: &Arc<Self>, credentials: Credentials) {
        let cancel = CancellationToken::new();
        {
            let mut state = self.state();
            state.connection.cancel();
            state.connection = cancel.clone();
            state.sign_in = None;
        }
        let worker = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = worker.connection_loop(credentials) => {}
            }
        });
    }

    async fn connection_loop(self: &Arc<Self>, credentials: Credentials) {
        let account = credentials.account.clone();
        let mut wait = Duration::from_secs(5);
        self.update(Update::Connection(Connection::Connecting {
            account: account.clone(),
        }));
        loop {
            let reason = match Session::sign_in(&self.http, &credentials).await {
                Ok(session) => {
                    wait = Duration::from_secs(5);
                    self.state().session = Some(session.clone());
                    self.update(Update::Connection(Connection::Online {
                        account: account.clone(),
                        steam_id: session.steam_id(),
                    }));
                    let reason = self.follow_session(&session).await;
                    self.state().session = None;
                    reason
                }
                Err(error) if session::is_rejected(&error) => {
                    let _ = tokio::task::spawn_blocking(storage::forget_credentials).await;
                    self.update(Update::Connection(Connection::SignedOut));
                    self.update(Update::SignIn(SignInStep::Failed(
                        "Your saved sign-in is no longer valid. Sign in again.".into(),
                    )));
                    return;
                }
                Err(error) => format!("{error:#}"),
            };
            self.update(Update::Connection(Connection::Offline {
                account: account.clone(),
                reason,
            }));
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(120));
        }
    }

    /// Pass on events until the connection ends, and return why it did.
    async fn follow_session(self: &Arc<Self>, session: &Session) -> String {
        let mut events = pin!(session.events());
        let worker = self.clone();
        let started = session.clone();
        tokio::spawn(async move {
            let (status, running) = {
                let state = worker.state();
                (state.settings.status, state.running.clone())
            };
            let result = async {
                started.set_status(status).await?;
                started.request_personas(&[started.steam_id()]).await?;
                if let Ok(names) = started.nicknames().await {
                    worker.update(Update::Nicknames(names));
                }
                if !running.is_empty() {
                    started.set_playing(&running).await?;
                }
                worker.load_games(&started).await?;
                worker.check_for_updates(&started).await
            };
            if let Err(error) = result.await {
                worker.update(Update::Notice(format!("{error:#}")));
            }
        });
        while let Some(event) = events.next().await {
            match event {
                Event::Disconnected(reason) => return reason,
                Event::Friends {
                    ref ids,
                    ref requests,
                    ..
                } => {
                    let _ = session.request_personas(ids).await;
                    let _ = session.request_personas(requests).await;
                    self.update(Update::Social(event));
                }
                event => self.update(Update::Social(event)),
            }
        }
        "Lost the connection to Steam.".into()
    }

    async fn load_games(&self, session: &Session) -> Result<()> {
        let games = session
            .owned_games()
            .await
            .context("Couldn't load your games")?;
        let apps: Vec<u32> = games.iter().map(|g| g.id).collect();
        self.update(Update::Games(games));
        // Artwork arrives in batches so a big library fills in progressively.
        let country = self.settings().country;
        for batch in apps.chunks(50) {
            match store::items(&self.http, batch, &country).await {
                Ok(items) => self.update(Update::StoreItems(items)),
                Err(error) => tracing::warn!(%error, "couldn't load artwork"),
            }
        }
        Ok(())
    }

    async fn check_for_updates(&self, session: &Session) -> Result<()> {
        let library = self.library();
        for game in tokio::task::spawn_blocking(move || library.list()).await? {
            if !game.complete {
                continue;
            }
            let info = session.app_info(game.id).await?;
            if info.build_on(&game.branch) != game.build_id {
                self.update(Update::Outdated(game.id));
            }
        }
        Ok(())
    }

    async fn refresh_installed(&self) -> Result<()> {
        let library = self.library();
        let (ours, steam) =
            tokio::task::spawn_blocking(move || (library.list(), library::official_installs()))
                .await?;
        self.update(Update::Installed { ours, steam });
        Ok(())
    }

    async fn install(self: Arc<Self>, app: u32, os: Os) -> Result<()> {
        let session = self.session()?;
        let info = session.app_info(app).await?;
        let progress = Arc::new(Progress::default());
        let cancel = CancellationToken::new();
        {
            let mut state = self.state();
            if state.downloads.contains_key(&app) {
                return Ok(());
            }
            state.downloads.insert(app, cancel.clone());
        }
        self.update(Update::DownloadQueued {
            app,
            name: info.name.clone(),
            progress: progress.clone(),
        });
        let settings = self.settings();
        let library = Library::new(&settings.library);
        let result = tokio::select! {
            () = cancel.cancelled() => Ok(None),
            result = async {
                let _slot = self.download_slot.acquire().await?;
                self.update(Update::DownloadStarted(app));
                install::install(install::Request {
                    session: &session,
                    library: &library,
                    app: &info,
                    os,
                    language: &settings.language,
                    branch: settings.branch(app),
                    speed_limit: settings.speed_limit,
                    progress,
                    cancel: cancel.clone(),
                })
                .await
            } => result,
        };
        self.state().downloads.remove(&app);
        self.update(Update::DownloadEnded {
            app,
            result: match result {
                Ok(Some(_)) => DownloadResult::Finished,
                Ok(None) => DownloadResult::Paused,
                Err(error) => DownloadResult::Failed(format!("{error:#}")),
            },
        });
        self.refresh_installed().await
    }

    async fn play(self: Arc<Self>, app: u32, option: usize) -> Result<()> {
        let settings = self.settings();
        let extra = settings.arguments.get(&app).map_or("", String::as_str);
        if let Some(shortcut) = settings.shortcuts.get(&app) {
            let child = launch::start_shortcut(&shortcut.program, extra)?;
            return self.follow_game(app, &shortcut.name, child).await;
        }
        let library = self.library();
        let Some(game) = library.get(app).filter(|g| g.complete) else {
            open::that_detached(launch::official_link(app))?;
            return Ok(());
        };
        let launch_option = game
            .launch
            .get(option)
            .or(game.launch.first())
            .context("Steam lists nothing to run for this app.")?;
        let child = launch::start(
            app,
            &library.game_dir(&game.folder)?,
            game.os,
            launch_option,
            settings.runner_for(app),
            extra,
        )?;
        self.follow_game(app, &game.name, child).await
    }

    /// Show a game as running until it exits.
    async fn follow_game(&self, app: u32, name: &str, mut child: Child) -> Result<()> {
        let started = Instant::now();
        self.state().running.push(app);
        self.report_running().await;

        let status = child.wait().await;
        {
            let mut state = self.state();
            if let Some(index) = state.running.iter().position(|a| *a == app) {
                state.running.remove(index);
            }
        }
        self.report_running().await;
        if started.elapsed() < Duration::from_secs(8) && !status?.success() {
            self.update(Update::Notice(format!(
                "{name} closed right after starting. Games that use Steam features need the official Steam client running."
            )));
        }
        Ok(())
    }

    async fn report_running(&self) {
        let (running, session) = {
            let state = self.state();
            (state.running.clone(), state.session.clone())
        };
        self.update(Update::Running(running.clone()));
        if let Some(session) = session {
            // Steam doesn't know about programs from outside it.
            let known: Vec<u32> = running.into_iter().filter(|id| id >> 31 == 0).collect();
            let _ = session.set_playing(&known).await;
        }
    }
}

/// A fresh folder in Documents for copies of cloud saves.
fn cloud_folder(name: &str, app: u32) -> Result<PathBuf> {
    let base = dirs::document_dir()
        .or_else(dirs::home_dir)
        .context("this system has no documents folder")?
        .join("Kettle cloud saves");
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = match clean.trim() {
        "" => format!("App {app}"),
        clean => clean.to_owned(),
    };
    (1..)
        .map(|n| match n {
            1 => base.join(&clean),
            n => base.join(format!("{clean} ({n})")),
        })
        .find(|folder| !folder.exists())
        .context("no free folder name")
}
