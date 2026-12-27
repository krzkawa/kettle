use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use kettle_core::appinfo::PUBLIC;
use kettle_core::auth::{self, Credentials};
use kettle_core::content::install::{self, Progress, Stage};
use kettle_core::{
    CancellationToken, HttpClient, Library, Os, Session, Settings, format_bytes, http_client,
    launch, library, storage, store,
};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// An unofficial Steam client for the terminal.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Connect without an account. Works for free tools and servers.
    #[arg(long, global = true)]
    anonymous: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in by scanning a QR code with the Steam mobile app.
    Login,
    /// Forget the saved sign-in.
    Logout,
    /// List the games on your account.
    Games,
    /// List installed games.
    Installed,
    /// Show what Steam knows about an app.
    Info { app: u32 },
    /// Search the store.
    Search { term: Vec<String> },
    /// Install, update or repair a game.
    Install {
        app: u32,
        /// Which version to download: windows, macos or linux.
        #[arg(long)]
        os: Option<String>,
        /// A beta branch to install instead of the public version.
        #[arg(long)]
        branch: Option<String>,
        #[command(flatten)]
        place: Place,
    },
    /// Remove a game Kettle installed.
    Uninstall {
        app: u32,
        #[command(flatten)]
        place: Place,
    },
    /// Start an installed game.
    Play {
        app: u32,
        #[command(flatten)]
        place: Place,
    },
}

#[derive(Args)]
struct Place {
    /// Use this library folder instead of the one in your settings.
    #[arg(long)]
    library: Option<PathBuf>,
}

impl Place {
    fn open(self, settings: &Settings) -> Library {
        Library::new(self.library.unwrap_or_else(|| settings.library.clone()))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("KETTLE_LOG"))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let settings = Settings::load();
    let http = http_client();
    let connect = async || -> Result<Session> {
        if cli.anonymous {
            return Session::anonymous(&http).await;
        }
        let saved = blocking(storage::load_credentials)
            .await?
            .context("You're not signed in. Run `kettle-cli login`, or pass --anonymous.")?;
        Session::sign_in(&http, &saved).await
    };

    match cli.command {
        Command::Login => {
            let credentials = login(&http).await?;
            Session::sign_in(&http, &credentials).await?;
            let account = credentials.account.clone();
            blocking(move || storage::save_credentials(&credentials)).await??;
            println!("Signed in as {account}.");
        }
        Command::Logout => {
            blocking(storage::forget_credentials).await??;
            println!("Signed out.");
        }
        Command::Games => {
            let mut games = connect().await?.owned_games().await?;
            games.sort_by_key(|g| g.name.to_lowercase());
            for game in games {
                println!(
                    "{:>8}  {:>6.1} h  {}",
                    game.id,
                    f64::from(game.minutes_played) / 60.0,
                    game.name
                );
            }
        }
        Command::Installed => {
            for game in Library::new(&settings.library).list() {
                let state = if game.complete { "" } else { "  (unfinished)" };
                println!(
                    "{:>8}  {:>8}  {}{state}",
                    game.id,
                    format_bytes(game.size),
                    game.name
                );
            }
            for game in library::official_installs() {
                println!(
                    "{:>8}  {:>8}  {}  (Steam)",
                    game.id,
                    format_bytes(game.size),
                    game.name
                );
            }
        }
        Command::Info { app } => {
            let info = connect().await?.app_info(app).await?;
            println!("{} ({}), build {}", info.name, info.kind, info.build_id);
            for os in info.platforms(&settings.language) {
                let depots = info.depots_for(os, &settings.language);
                let size = info.size_on(os, &settings.language, PUBLIC);
                println!("  {os}: {} depots, {}", depots.len(), format_bytes(size));
                for option in info.launch_for(os) {
                    println!("    runs {} {}", option.executable, option.arguments);
                }
            }
            for branch in info.branches.iter().filter(|b| b.name != PUBLIC) {
                let lock = if branch.needs_password {
                    " (password)"
                } else {
                    ""
                };
                println!("  branch {}{lock} {}", branch.name, branch.description);
            }
            if !info.dlc.is_empty() {
                println!("  {} DLC", info.dlc.len());
            }
            if let Ok(players) = store::players_now(&http, app).await {
                println!("  {players} playing now");
            }
            for item in store::news(&http, app).await?.iter().take(3) {
                println!("  news: {}", item.title);
            }
        }
        Command::Search { term } => {
            let ids = store::search(&http, &term.join(" "), &settings.country).await?;
            for item in store::items(&http, &ids, &settings.country).await? {
                let price = match item.price {
                    Some(price) => price,
                    None if item.free => "Free".into(),
                    None => String::new(),
                };
                println!("{:>8}  {price:>10}  {}", item.id, item.name);
            }
        }
        Command::Install {
            app,
            os,
            branch,
            place,
        } => {
            let os = match os {
                Some(name) => Os::parse(&name).context("--os is windows, macos or linux")?,
                None => Os::current(),
            };
            let session = connect().await?;
            let info = session.app_info(app).await?;
            let progress = Arc::new(Progress::default());
            let cancel = CancellationToken::new();
            let printer = tokio::spawn(print_progress(progress.clone()));
            let stop = cancel.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    stop.cancel();
                }
            });
            let library = place.open(&settings);
            let result = install::install(install::Request {
                session: &session,
                library: &library,
                app: &info,
                os,
                language: &settings.language,
                branch: branch.as_deref().unwrap_or(settings.branch(app)),
                speed_limit: settings.speed_limit,
                progress,
                cancel,
            })
            .await;
            printer.abort();
            eprintln!();
            match result? {
                Some(game) => println!(
                    "{} is ready in {}",
                    game.name,
                    library.game_dir(&game.folder)?.display()
                ),
                None => println!("Paused. Run the same command to continue."),
            }
        }
        Command::Uninstall { app, place } => match place.open(&settings).uninstall(app)? {
            None => println!("Removed."),
            Some(dir) => println!(
                "Removed. Files Kettle didn't install are still in {}",
                dir.display()
            ),
        },
        Command::Play { app, place } => {
            let library = place.open(&settings);
            let game = library.get(app).context("that game isn't installed")?;
            if !game.complete {
                bail!("{} hasn't finished installing", game.name);
            }
            let option = game.launch.first().context("this app has nothing to run")?;
            let extra = settings.arguments.get(&app).map_or("", String::as_str);
            let mut child = launch::start(
                app,
                &library.game_dir(&game.folder)?,
                game.os,
                option,
                settings.runner_for(app),
                extra,
            )?;
            println!("{} exited: {}", game.name, child.wait().await?);
        }
    }
    Ok(())
}

/// The password store may block, and on Linux it can't be used from async code.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    Ok(tokio::task::spawn_blocking(work).await?)
}

async fn login(http: &HttpClient) -> Result<Credentials> {
    let pending = auth::begin_qr(http).await?;
    println!("In the Steam mobile app, open Steam Guard and scan this code:");
    if let Some(link) = &pending.qr_link {
        print_qr(link)?;
    }
    pending
        .wait(|link| {
            println!("That code expired. Scan this one:");
            let _ = print_qr(&link);
        })
        .await
}

fn print_qr(link: &str) -> Result<()> {
    let code = qrcode::QrCode::new(link)?;
    let image = code
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .build();
    println!("{image}");
    Ok(())
}

async fn print_progress(progress: Arc<Progress>) {
    loop {
        let now = progress.snapshot();
        let stage = match now.stage {
            Stage::Preparing => "Preparing",
            Stage::Checking => "Checking files",
            Stage::Downloading => "Downloading",
            Stage::Finishing => "Finishing",
        };
        eprint!(
            "\r\x1b[K{stage}: {} of {}",
            format_bytes(now.done),
            format_bytes(now.total)
        );
        let _ = std::io::stderr().flush();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
