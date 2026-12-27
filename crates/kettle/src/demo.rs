//! Sample data for trying the interface without an account. Every game and
//! person here is made up.

use crate::app::{Download, DownloadState, Model, Page, Speed};
use crate::backend::{Connection, Update};
use crate::pages::{friends, sign_in};
use kettle_core::community::{Achievement, FriendsWhoPlay, Group};
use kettle_core::content::install::Progress;
use kettle_core::library::Installed;
use kettle_core::session::{ChatMessage, Event, OwnedGame, Persona, Presence};
use kettle_core::store::{News, StoreItem};
use kettle_core::{AppInfo, Os};
use std::sync::Arc;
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
            account: "demo".into(),
            steam_id: ME,
        }));
    } else {
        updates.push(Update::Connection(Connection::SignedOut));
    }
    let id = |index: usize| 101 + index as u32 * 7;
    updates.push(Update::Games(
        GAMES
            .iter()
            .enumerate()
            .map(|(i, (name, minutes, days))| OwnedGame {
                id: id(i),
                name: (*name).into(),
                minutes_played: *minutes,
                minutes_recent: 0,
                last_played: if *minutes > 0 {
                    now - days * 86400 - 5000
                } else {
                    0
                },
            })
            .collect(),
    ));
    updates.push(Update::Installed {
        ours: [0, 1, 4, 8]
            .map(|i| Installed {
                id: id(i),
                name: GAMES[i].0.into(),
                folder: GAMES[i].0.into(),
                os: Os::current(),
                language: "english".into(),
                build_id: 1,
                branch: "public".into(),
                depots: Default::default(),
                size: 4_300_000_000 + 900_000_000 * i as u64,
                complete: true,
                launch: Vec::new(),
                files: Default::default(),
            })
            .into(),
        steam: Vec::new(),
    });
    updates.push(Update::Outdated(id(4)));
    updates.push(Update::Achievements {
        app: id(0),
        unlocked: 23,
        total: 41,
    });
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
    let ids: Vec<u64> = (1..=people.len() as u64).collect();
    updates.push(Update::Social(Event::Friends {
        ids: ids.clone(),
        removed: Vec::new(),
        requests: vec![50],
        full: true,
    }));
    updates.push(Update::Social(Event::Personas(
        people
            .iter()
            .zip(ids)
            .map(|((name, presence, game), steam_id)| Persona {
                steam_id,
                name: Some((*name).into()),
                presence: *presence,
                game: game.map(Into::into),
                ..Persona::default()
            })
            .collect(),
    )));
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
            .enumerate()
            .map(|(i, (mine, minutes, text))| ChatMessage {
                friend: 1,
                mine: *mine,
                text: (*text).into(),
                time: now - minutes * 60,
                ordinal: i as u32,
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
        rarity: "18.4".into(),
    };
    updates.push(Update::AchievementList {
        app: id(0),
        list: vec![
            achievement("First light", "Light every lamp on the pier", true),
            achievement("Return to sender", "Deliver ten letters", true),
            achievement("Timetable", "Run a full day without a delay", true),
            achievement("Fog signal", "Stop a train with only a lantern", false),
            achievement("Last post", "Hidden until you unlock it", false),
        ],
    });
    updates.push(Update::WhoPlays {
        app: id(0),
        friends: FriendsWhoPlay {
            playing: vec![2],
            recent: vec![(1, 340)],
            ever: vec![(4, 5100)],
        },
    });
    updates.push(Update::Groups(vec![Group {
        id: 9,
        name: "Tuesday co-op".into(),
        members_online: 4,
        channels: vec![(1, "Home".into()), (2, "planning".into())],
    }]));
    model.settings.favourites = [id(0), id(2)].into();
    let evenings = [id(4), id(10), id(13)].into();
    let collections = &mut model.settings.collections;
    collections.insert("Short evenings".into(), evenings);

    for update in updates {
        model.apply(update, form, Some(1));
    }
    model.unread.insert(3, 2);

    for (i, state, done) in [
        (3, DownloadState::Active, 62),
        (12, DownloadState::Queued, 0),
        (6, DownloadState::Paused, 35),
        (1, DownloadState::Finished, 100),
    ] {
        let total = 6_400_000_000 / (i as u64 + 1);
        model.downloads.push(Download {
            app: id(i),
            name: GAMES[i].0.into(),
            progress: Arc::new(Progress::sample(total * done / 100, total)),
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
    model.achievements.insert(id(0), (3, 5));
    for (id, name) in [(ME, "demo"), (50, "Harriet")] {
        let person = Persona {
            steam_id: id,
            name: Some(name.into()),
            ..Persona::default()
        };
        model.others.insert(id, person);
    }

    chat.open = Some(1);
    form.show_qr("https://example.com/this-is-only-a-demo");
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
