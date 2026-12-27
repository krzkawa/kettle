# Kettle

An unofficial Steam client written in Rust, for macOS, Windows and Linux. It's a native app with no web views, and it talks to Steam directly.

![The library](docs/library.png)

| | |
|---|---|
| ![A game](docs/game.png) | ![Friends and chat](docs/friends.png) |

The games and people in these pictures are made up. Run `kettle --demo` to explore the same sample data yourself.

## What it does

**Library**
- Game list with search, sorting, favourites, your own collections, and hidden games
- Game pages with playtime, news, achievements, friends who play, DLC, player counts and cloud saves
- Install, update, repair, pause and resume, with every downloaded piece checked against Steam's hashes
- Beta branches, a download speed limit, and a live speed graph
- Launch arguments and compatibility commands for each game
- Programs from outside Steam, and games the official client installed

**Store**
- Featured games, search, screenshots, prices, reviews and your wishlist
- Free games can be added in the app; buying opens Steam's website

**Community**
- Friends with presence, nicknames, requests and one-to-one chat
- Group chats
- Workshop browsing, search and subscriptions
- Online, away, invisible and offline status

Sign in with a QR code or your password, with Steam Guard by app, code or email. There's also `kettle-cli` for the terminal.

## What it doesn't do

- **Replace Steam for games that need it.** Many games use Steam's own features or copy protection and expect the official client to be running. Kettle doesn't work around that. Games that don't depend on Steam start on their own.
- **Sync cloud saves.** Kettle lists them and can save you a copy, but never changes them. Uploading stays out until it can be tested without risking anyone's saves.
- **Download Workshop items.** Subscriptions are saved to your account, and the official client fetches the items.
- The in-game overlay, voice chat, Remote Play, streaming, controller settings, recording, family sharing and password-protected branches.
- Inventory, trading, the market, badges and screenshots open in your browser instead.
- Install Windows redistributables such as DirectX, or bundle Wine or Proton.

## Status

This is an early version. These have been tested against live Steam without an account: the store, search, news, player counts, app details, QR code creation, downloads, resume, repair and uninstall.

Everything that needs a signed-in account is written to Steam's protocol but **has not been tested with a real account yet**. That covers finishing sign-in, your library, achievements, chat, friends, the wishlist, the Workshop, cloud saves and downloading games you own. Please open an issue if something breaks.

File lists are checked for the right game and version, but not yet against Valve's signature.

Steam's subscriber agreement may not cover third-party clients, so use it at your own discretion.

## Build

You need [Rust](https://rustup.rs) 1.95 or newer and a C compiler.

```bash
cargo run --release
```

On Debian or Ubuntu, install a compiler first with `sudo apt install build-essential cmake`. Staying signed in on Linux needs a password store such as GNOME Keyring or KWallet.

Each push is also built for all three systems; look for the artifacts on the latest run under Actions. Those builds aren't code-signed, so macOS and Windows will warn about them.

## Command line

```bash
cargo run --release -p kettle-cli -- --help
```

`login`, `games`, `install`, `play`, `search` and more. Some free tools can be downloaded without an account, for example the Steamworks redistributables:

```bash
cargo run --release -p kettle-cli -- --anonymous install 1007 --os linux --library ./games
```

## Where things are kept

| | |
|---|---|
| Sign-in token | Your system's password store. Never in a plain file |
| Password | Not kept. It's encrypted with Steam's key before being sent |
| Games | A `Kettle` folder in your user data folder, changeable in Settings |
| Settings and artwork | Your user config and cache folders |

Uninstalling deletes only the files Kettle downloaded, so saves and mods in a game's folder survive.

Set `KETTLE_LOG=debug` to see what's going on.

## Code

- `crates/kettle-core`: sign-in, session, app metadata, downloads, library and launching
- `crates/kettle`: the desktop app, built with [egui](https://github.com/emilk/egui)
- `crates/kettle-cli`: the terminal client

The connection to Steam is built on [steam-vent](https://codeberg.org/steam-vent/steam-vent).

## Licence

MIT. Kettle is an independent project, not affiliated with or endorsed by Valve. Steam is a trademark of Valve Corporation.
