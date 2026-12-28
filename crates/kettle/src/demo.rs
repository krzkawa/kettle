//! Sample data for trying the interface without an account. Every game and
//! person here is made up.

use crate::app::{Download, DownloadState, Model, Page, Speed};
use crate::backend::{Connection, Progress, Update};
use crate::pages::{friends, sign_in};
use kettle_core::AppInfo;
use kettle_core::steam::{Achievement, ChatMessage, Game, Persona, Presence};
use kettle_core::store::{News, StoreItem};
use std::time::{SystemTime, UNIX_EPOCH};

/// Our own id.
const ME: u64 = 99;

const GAMES: [(&str, u32, u32); 18] = [
    ("Lantern Post", 5220, 0),
    ("Moss & Mortar", 2110, 1),
    ("Harbour Nine", 1475, 3),
    ("Paper Glaciers", 940, 6),
    ("The Last Tram Home", 702, 12),
    ("Copperline", 655, 20),
    ("Bramble Court", 410, 33),
    ("Signal to Osier", 388, 41),
    ("Kitewright", 301, 70),
    ("Undertow Radio", 264, 95),
    ("Nine Small Rooms", 180, 130),
    ("Saltmarsh Express", 121, 200),
    ("Orchard Keepers", 96, 260),
    ("Tin Parade", 45, 400),
    ("Velvet Antenna", 22, 600),
    ("Cloudberry Lane", 0, 0),
    ("Half Past Winter", 0, 0),
    ("A Quiet Cartographer", 0, 0),
];

pub fn fill(
    model: &mut Model,
    form: &mut sign_in::Form,
    chat: &mut friends::View,
    page: Option<&str>,
) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32);
    let mut updates = Vec::new();

    if page != Some("sign-in") {
        updates.push(Update::Connection(Connection::Online {
            name: "demo".into(),
            steam_id: ME,
        }));
    } else {
        updates.push(Update::Connection(Connection::SignedOut));
    }
    let id = |index: usize| 101 + index as u32 * 7;
    let mut games: Vec<_> = GAMES
        .iter()
        .enumerate()
        .map(|(i, (name, minutes, days))| Game {
            id: id(i),
            name: (*name).into(),
            playtime_forever_minutes: Some(*minutes),
            last_played: (*minutes > 0).then(|| now - days * 86400 - 5000),
            is_owned: true,
            ..Game::default()
        })
        .collect();
    for i in [0, 1, 4, 8] {
        games[i].is_installed = true;
        games[i].install_path = Some(format!("/Games/Kettle/{}", GAMES[i].0).into());
        games[i].update_available = i == 4;
    }
    updates.push(Update::Games(games));
    let item = |id, name: &str, price: &str, discount| {
        StoreItem {
        id,
        name: name.into(),
        summary: "Keep the lamps lit along a coastal railway, trade rumours with passing drivers, and find out who has been posting letters to a station that closed forty years ago.".into(),
        developers: vec!["Sample Studio".into()],
        price: (!price.is_empty()).then(|| price.into()),
        original_price: (discount > 0).then(|| "$24.99".into()),
        discount,
        free: price.is_empty(),
        review: Some("Very Positive".into()),
        windows: true,
        mac: true,
        linux: true,
        ..StoreItem::default()
    }
    };
    let mut items: Vec<_> = GAMES
        .iter()
        .enumerate()
        .map(|(i, g)| item(id(i), g.0, "$14.99", 0))
        .collect();
    let shelf = [
        ("Marrow & Vine", "$12.49", 50),
        ("Pilot Light", "$19.99", 0),
        ("Gullwing Diner", "", 0),
        ("Eleven Bridges", "$29.99", 0),
        ("Snowplough", "$9.99", 60),
        ("Inkwell Heights", "$17.49", 30),
        ("Dust Choir", "$7.99", 0),
        ("Parcel Night", "", 0),
    ];
    items.extend(
        shelf
            .iter()
            .enumerate()
            .map(|(i, (name, price, off))| item(900 + i as u32 * 3, name, price, *off)),
    );
    updates.push(Update::StoreItems(items));
    let ids: Vec<u32> = (0..8).map(|i| 900 + i * 3).collect();
    let mut sale = ids.clone();
    sale.rotate_left(4);
    updates.push(Update::StoreFront(vec![
        ("Top sellers".into(), ids),
        ("On sale".into(), sale),
    ]));

    let people = [
        ("juniper", Presence::Playing, Some("Harbour Nine")),
        ("Old Tomasz", Presence::Playing, Some("Copperline")),
        ("mirela", Presence::Online, None),
        ("saltedbyte", Presence::Online, None),
        ("Wren", Presence::Away, None),
        ("deck_the_halls", Presence::Offline, None),
        ("Priya", Presence::Offline, None),
    ];
    let person = |steam_id, name: &str, presence, game: Option<&str>| Persona {
        steam_id,
        name: Some(name.into()),
        presence,
        game: game.map(Into::into),
        ..Persona::default()
    };
    let mut list: Vec<_> = people
        .iter()
        .zip(1..)
        .map(|((name, presence, game), id)| person(id, name, *presence, *game))
        .collect();
    list[1].game_id = id(0);
    list.push(Persona {
        asking: true,
        ..person(50, "Harriet", Presence::Offline, None)
    });
    updates.push(Update::Friends(list));
    let lines = [
        (false, 95, "did you get past the drawbridge yet"),
        (true, 94, "Finally! You have to ring the bell twice."),
        (false, 94, "twice?? I've been ringing it once for an hour"),
        (
            true,
            12,
            "The harbour level after that is lovely, no spoilers",
        ),
        (false, 3, "ok I'm there now"),
        (false, 2, "you were right"),
    ];
    updates.push(Update::History {
        friend: 1,
        messages: lines
            .iter()
            .map(|(mine, minutes, text)| ChatMessage {
                mine: *mine,
                text: (*text).into(),
                time: now - minutes * 60,
            })
            .collect(),
    });
    let news = |title: &str, days: u32| News {
        title: title.into(),
        url: "https://example.com/".into(),
        date: now - days * 86400,
        feedlabel: String::new(),
    };
    updates.push(Update::News {
        app: id(0),
        items: vec![
            news("Version 1.4: night trains and a new signal box", 2),
            news("What we're working on this winter", 16),
            news("Hotfix for the harbour junction", 33),
        ],
    });
    updates.push(Update::PlayersNow {
        app: id(0),
        count: 4182,
    });
    let achievement = |name: &str, description: &str, unlocked| Achievement {
        name: name.into(),
        description: description.into(),
        icon: None,
        unlocked,
        rarity: Some(18.4),
    };
    updates.push(Update::Achievements {
        app: id(0),
        list: vec![
            achievement("First light", "Light every lamp on the pier", true),
            achievement("Return to sender", "Deliver ten letters", true),
            achievement("Timetable", "Run a full day without a delay", true),
            achievement("Fog signal", "Stop a train with only a lantern", false),
            achievement("Last post", "Hidden until you unlock it", false),
        ],
    });
    model.settings.favourites = [id(0), id(2)].into();
    let evenings = [id(4), id(10), id(13)].into();
    let collections = &mut model.settings.collections;
    collections.insert("Short evenings".into(), evenings);

    for update in updates {
        model.apply(update, form);
    }

    for (i, state, done) in [
        (3, DownloadState::Active, 62),
        (6, DownloadState::Paused, 35),
        (1, DownloadState::Finished, 100),
    ] {
        let total = 6_400_000_000 / (i as u64 + 1);
        model.downloads.push(Download {
            app: id(i),
            name: GAMES[i].0.into(),
            progress: Progress {
                done: total * done / 100,
                total,
                speed: 38_000_000.0,
                seconds_left: Some(60),
                ..Progress::default()
            },
            state,
            speed: Speed {
                bytes_per_second: 38_000_000.0,
                history: (0..90)
                    .map(|i| f64::from(i) * 0.31)
                    .map(|t| 3.4e7 + 9e6 * t.sin() + 5e6 * (t * 2.7).cos())
                    .collect(),
                ..Speed::default()
            },
        });
    }
    model.details.insert(id(0), AppInfo::default());

    chat.open = Some(1);
    form.show_qr("https://example.com/this-is-only-a-demo");
    if page == Some("offer") {
        model.offer_steam = Some((id(0), true));
    }
    if page == Some("properties") {
        model.properties = Some(id(0));
    }
    model.page = match page {
        Some("game") => Page::Game(id(0)),
        Some("store") => Page::Store,
        Some("product") => Page::Product(903),
        Some("profile") => Page::Profile,
        Some("friends") => Page::Friends,
        Some("downloads") => Page::Downloads,
        Some("settings") => Page::Settings,
        Some("sign-in") => Page::SignIn,
        _ => Page::Library,
    };
}
