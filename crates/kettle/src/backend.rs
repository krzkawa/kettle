//! Runs everything slow or networked away from the interface.
//!
//! The interface sends a [`Command`] and later receives [`Update`]s.

use anyhow::{Context as _, Result};
use eframe::egui;
use futures_util::StreamExt;
use kettle_core::auth::{self, Credentials, Guard, PendingSignIn};
use kettle_core::content::install::{self, Progress};
use kettle_core::library::{self, Installed, SteamInstall};
use kettle_core::session::{self, ChatMessage, Event, OwnedGame};
use kettle_core::store::{self, Section, StoreItem};
use kettle_core::{
    AppInfo, CancellationToken, Library, Os, Session, Settings, http_client, launch, storage,
};
use std::collections::HashMap;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

pub enum Command {
    SignInWithQr,
    SignInWithPassword { account: String, password: String },
    SubmitCode { guard: Guard, code: String },
    CancelSignIn,
    SignOut,
    SaveSettings(Settings),
    RefreshInstalled,
    Install { app: u32, os: Os },
    Pause(u32),
    Uninstall(u32),
    Play { app: u32, option: usize },
    AppDetails(u32),
    StoreItems(Vec<u32>),
    StoreFront,
    Search(String),
    AddFreeGame(u32),
    History(u64),
    Send { friend: u64, text: String },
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
            Command::SaveSettings(settings) => {
                let (old, session) = {
                    let mut state = self.state();
                    let old = std::mem::replace(&mut state.settings, settings.clone());
                    (old, state.session.clone())
                };
                settings.save()?;
                if old.library != settings.library {
                    self.refresh_installed().await?;
                }
                if let Some(session) = session
                    && old.appear_online != settings.appear_online
                {
                    session.set_online(settings.appear_online).await?;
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
                let session = self.session()?;
                let (info, achievements) =
                    tokio::join!(session.app_info(app), session.achievements(app));
                if let Ok(Some((unlocked, total))) = achievements {
                    self.update(Update::Achievements {
                        app,
                        unlocked,
                        total,
                    });
                }
                self.update(Update::Details {
                    app,
                    info: Box::new(info?),
                });
            }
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
            let (online, running) = {
                let state = worker.state();
                (state.settings.appear_online, state.running.clone())
            };
            let result = async {
                started.set_online(online).await?;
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
                Event::Friends { ref ids, .. } => {
                    let _ = session.request_personas(ids).await;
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
            if info.build_id != game.build_id {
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
        let library = self.library();
        let Some(game) = library.get(app).filter(|g| g.complete) else {
            open::that_detached(launch::official_link(app))?;
            return Ok(());
        };
        let settings = self.settings();
        let launch_option = game
            .launch
            .get(option)
            .or(game.launch.first())
            .context("Steam lists nothing to run for this app.")?;
        let mut child = launch::start(
            app,
            &library.game_dir(&game.folder)?,
            game.os,
            launch_option,
            &settings.runner,
            settings.arguments.get(&app).map_or("", String::as_str),
        )?;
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
                "{} closed right after starting. Games that use Steam features need the official Steam client running.",
                game.name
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
            let _ = session.set_playing(&running).await;
        }
    }
}
