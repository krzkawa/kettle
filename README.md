# Kettle

A small desktop app for your Steam library, for macOS, Windows and Linux. Kettle is the window; [Aurelia](https://github.com/Drackrath/Aurelia) does the Steam work behind it.

![The library](docs/library.png)

| | |
|---|---|
| ![A game](docs/game.png) | ![Friends and chat](docs/friends.png) |

The games and people in these pictures are made up. Run `kettle --demo` to explore the same sample data yourself.

## How it fits together

[Aurelia](https://github.com/Drackrath/Aurelia), by Drackrath and contributors, is a command-line Steam client. Kettle runs it as a separate program and shows its answers in a window. It handles signing in, your library, installing, starting games, cloud saves, the Workshop, friends and chat.

The first time you open Kettle, it offers to download Aurelia 0.7.1 from Aurelia's own releases, about 15 MB. The file is only used if its SHA-256 matches the one written into Kettle. It gets its own settings folder, apart from any other copy you have.

Kettle itself does the store pages, news, artwork, collections, and programs from outside Steam.

## What you can do

- Sign in with a QR code or password, and Steam Guard
- Search, sort and group your games, with favourites, collections and hidden games
- Install, update, repair, pause and uninstall, with a speed limit and graph
- Play and stop games, switch to beta branches, and add programs from outside Steam
- Sync cloud saves, by hand or around playing
- See achievements, news, DLC and which friends are playing
- Browse the Workshop, install items and subscribe
- Chat with friends and answer friend requests
- Browse the store, your wishlist and search

**Buying** happens on Steam's own pages. On macOS and Windows they open in a small browser inside Kettle that uses the web engine your system already has. The site's address is always shown, and Kettle never reads or fills in the page. On Linux they open in your normal browser.

## What to know first

- **This is an early version.** The store, news, app details, the sign-in QR code and the store browser have been tried against live Steam. Everything after signing in **has not been tested with a real account yet**. Please open an issue if something breaks.
- **Some games need the official client.** Kettle and Aurelia don't work around copy protection or anti-cheat.
- **Aurelia changes Steam's files** if you have the official client installed. Read [its warning](https://github.com/Drackrath/Aurelia#readme) first, and back up saves you care about.
- **Uninstalling a game** removes its whole folder.
- Group chats, voice, the overlay and Remote Play aren't here. New chat messages appear only in the conversation you have open.
- Steam's subscriber agreement may not cover third-party clients, so use it at your own discretion.

## Build

You need [Rust](https://rustup.rs) 1.95 or newer and a C compiler.

```bash
cargo run --release
```

On Debian or Ubuntu, first run `sudo apt install build-essential cmake`.

Each push is also built for all three systems; look for the artifacts on the latest run under Actions. Those builds aren't code-signed, so macOS and Windows will warn about them.

To use your own build of Aurelia, set `KETTLE_AURELIA` to its path. Set `KETTLE_LOG=debug` to see what's going on.

## Code

- `crates/kettle`: the app, built with [egui](https://github.com/emilk/egui)
- `crates/kettle-core`: talking to Aurelia, and reading Steam's public store

## Licence

Kettle is MIT licensed. Aurelia is a separate program under GPL-3.0-or-later; none of its code is in this repository. Kettle is an independent project, not affiliated with or endorsed by Valve or Aurelia. Steam is a trademark of Valve Corporation.
