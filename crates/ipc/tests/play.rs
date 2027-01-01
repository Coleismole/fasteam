//! The messages about starting games and the page of a game.
//!
//! `src/play.rs` does not belong to the library yet, because lib.rs, wire.rs and `PROTO` change only
//! when the host and the window know these messages. So this program takes in the library once more,
//! with that file. Once lib.rs has `mod play;`, everything above `to` becomes `use fasteam_ipc::*;`.
#![allow(dead_code, unused_imports)]

#[path = "../src/content.rs"]
mod content;
#[path = "../src/library.rs"]
mod library;
#[path = "../src/play.rs"]
mod play;
#[path = "../src/secret.rs"]
mod secret;
#[path = "../src/social.rs"]
mod social;
#[path = "../src/types.rs"]
mod types;
#[path = "../src/web.rs"]
mod web;
#[path = "../src/wire.rs"]
mod wire;

use content::*;
use library::*;
use play::*;
use secret::*;
use social::*;
use std::io::{ErrorKind, Read};
use types::*;
use web::*;
use wire::*;

/// library.rs wants these from lib.rs. They name the files of covers, which is no matter here.
const FNV_OFFSET: u64 = 0;
fn fnv1a(hash: u64, _: &[u8]) -> u64 {
    hash
}

fn to(m: &PlayMsg) -> Vec<u8> {
    let mut out = Vec::new();
    write_play(&mut out, m).unwrap();
    out
}

fn from(m: &PlayOrder) -> Vec<u8> {
    let mut out = Vec::new();
    write_order(&mut out, m).unwrap();
    out
}

fn page(m: &LicencePage) -> Vec<u8> {
    let mut out = Vec::new();
    write_licence_page(&mut out, m).unwrap();
    out
}

fn secret(text: &str) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

fn goal(bits: u8, time: u32, name: &str, text: &str) -> GoalRow {
    GoalRow {
        achieved: bits & 1 != 0,
        hidden: bits & 2 != 0,
        time,
        name: name.to_owned(),
        text: text.to_owned(),
    }
}

fn dlc(id: u32, name: &str) -> DlcRow {
    DlcRow {
        id,
        installed: true,
        name: name.to_owned(),
    }
}

fn option(number: u32, text: &str) -> PlayOption {
    PlayOption {
        number,
        text: text.to_owned(),
    }
}

fn licence(id: &str, version: i32, state: LicenceState) -> LicenceRow {
    LicenceRow {
        id: id.to_owned(),
        version,
        state,
    }
}

const APP: u32 = 10;
const ID: &str = "10_eula_0";

/// The vectors of the spec, and one more of each kind with everything at its limit.
fn all_to() -> Vec<PlayMsg> {
    let unsaved = |app, why, again| UnsavedApp { app, why, again };
    vec![
        PlayMsg::Play {
            app: APP,
            can: CAN_PLAY | CAN_IN_STEAM,
            why: PlayWhy::None,
            cloud: Cloud::Same,
            always: false,
            options: vec![option(0, "Hi")],
        },
        PlayMsg::Run {
            app: APP,
            step: RunStep::Running,
            why: PlayWhy::None,
            code: 0,
            foreign: false,
            stays: false,
        },
        PlayMsg::Unsaved(vec![unsaved(APP, PlayWhy::Offline, true)]),
        PlayMsg::LaunchText {
            app: APP,
            state: TextState::Known,
            text: secret("-w"),
        },
        PlayMsg::Licences {
            app: APP,
            licences: vec![licence(ID, 1, LicenceState::Open)],
        },
        PlayMsg::Goals {
            app: APP,
            flags: PART_FIRST | PART_LAST,
            goals: vec![goal(1, 256, "Ab", "")],
        },
        PlayMsg::Extras {
            app: APP,
            flags: PART_FIRST | PART_LAST,
            dlc: vec![dlc(11, "Ab")],
        },
        PlayMsg::Groups {
            flags: PART_FIRST | PART_LAST,
            kind: GroupKind::Favourites,
            name: String::new(),
            apps: vec![APP],
        },
        PlayMsg::Answer {
            request: 7,
            app: APP,
            why: PlayWhy::Conflict,
            code: 0,
        },
        PlayMsg::Clash {
            app: APP,
            here: 256,
            cloud: 512,
        },
        // The largest ones.
        PlayMsg::Play {
            app: u32::MAX,
            can: 31,
            why: PlayWhy::Failed,
            cloud: Cloud::Busy,
            always: true,
            options: vec![option(u32::MAX, &"\u{e4}".repeat(32)); 16],
        },
        PlayMsg::Unsaved(
            std::iter::once(unsaved(0, PlayWhy::Disk, false))
                .chain((1..33).map(|app| unsaved(app, PlayWhy::Foreign, false)))
                .collect(),
        ),
        PlayMsg::LaunchText {
            app: APP,
            state: TextState::OnlyShown,
            text: secret(&"a".repeat(1024)),
        },
        PlayMsg::LaunchText {
            app: APP,
            state: TextState::Unknown,
            text: secret(""),
        },
        PlayMsg::Licences {
            app: APP,
            licences: vec![licence(&"a".repeat(64), i32::MIN, LicenceState::PageOpen); 10],
        },
        PlayMsg::Licences {
            app: APP,
            licences: vec![licence("", 0, LicenceState::InSteam)],
        },
        PlayMsg::Goals {
            app: APP,
            flags: 4,
            goals: vec![goal(3, 1, &"n".repeat(128), &"t".repeat(255)); 10],
        },
        PlayMsg::Goals {
            app: APP,
            flags: 0,
            goals: vec![goal(2, 0, "", ""); 255],
        },
        PlayMsg::Extras {
            app: APP,
            flags: 0,
            dlc: vec![dlc(1, &"n".repeat(128)); 30],
        },
        PlayMsg::Groups {
            flags: 15,
            kind: GroupKind::Dynamic,
            name: "n".repeat(128),
            apps: vec![u32::MAX; 900],
        },
    ]
}

fn all_from() -> Vec<PlayOrder> {
    let mut all = vec![
        PlayOrder::Start {
            request: 7,
            app: APP,
            option: 0,
        },
        PlayOrder::Act {
            request: 7,
            app: APP,
            what: RunAct::Stop,
        },
        PlayOrder::SetText {
            request: 7,
            app: APP,
            text: secret("-w"),
        },
        PlayOrder::Accept {
            request: 7,
            app: APP,
            version: 1,
            id: ID.to_owned(),
        },
        PlayOrder::ReadLicence {
            app: APP,
            id: ID.to_owned(),
        },
        PlayOrder::See {
            what: See::Goals,
            app: APP,
        },
        PlayOrder::See {
            what: See::Groups,
            app: 0,
        },
        PlayOrder::Act {
            request: 0,
            app: 0,
            what: RunAct::DoneInSteam,
        },
        PlayOrder::Accept {
            request: 1,
            app: 1,
            version: -1,
            id: "_".repeat(64),
        },
    ];
    all.extend(["", &"a".repeat(1024)].map(|text| PlayOrder::SetText {
        request: 1,
        app: 1,
        text: secret(text),
    }));
    all
}

fn hex(text: &str) -> Vec<u8> {
    let bytes = text.split_whitespace();
    bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

#[test]
fn golden_vectors() {
    let want = [
        "10 00 17 00 0A 00 00 00 03 00 03 00 01 00 00 00 00 02 48 69",
        "08 00 18 00 0A 00 00 00 04 00 00 00",
        "07 00 19 00 01 0A 00 00 00 19 01",
        "09 00 1A 00 0A 00 00 00 01 02 00 2D 77",
        "14 00 1B 00 0A 00 00 00 01 09 31 30 5F 65 75 6C 61 5F 30 01 00 00 00 00",
        "0F 00 1C 00 0A 00 00 00 03 01 01 00 01 00 00 02 41 62 00",
        "0E 00 1D 00 0A 00 00 00 03 01 0B 00 00 00 01 02 41 62",
        "09 00 1E 00 03 00 00 01 00 0A 00 00 00",
        "0A 00 1F 00 07 00 00 00 0A 00 00 00 0D 00",
        "0C 00 20 00 0A 00 00 00 00 01 00 00 00 02 00 00",
    ];
    for (m, want) in all_to().iter().zip(want) {
        assert_eq!(to(m), hex(want), "{m:?}");
    }
    let want = [
        "0C 00 93 00 07 00 00 00 0A 00 00 00 00 00 00 00",
        "09 00 94 00 07 00 00 00 0A 00 00 00 01",
        "0C 00 95 00 07 00 00 00 0A 00 00 00 02 00 2D 77",
        "16 00 96 00 07 00 00 00 0A 00 00 00 01 00 00 00 09 31 30 5F 65 75 6C 61 5F 30",
        "0E 00 97 00 0A 00 00 00 09 31 30 5F 65 75 6C 61 5F 30",
        "05 00 98 00 01 0A 00 00 00",
    ];
    for (m, want) in all_from().iter().zip(want) {
        assert_eq!(from(m), hex(want), "{m:?}");
    }
    let m = LicencePage {
        app: APP,
        id: ID.to_owned(),
    };
    let want = "0E 00 05 00 0A 00 00 00 09 31 30 5F 65 75 6C 61 5F 30";
    assert_eq!(page(&m), hex(want));
    assert_eq!(read_licence_page(&mut &page(&m)[..]).unwrap(), Some(m));
}

#[test]
fn round_trip_and_every_cut() {
    for m in all_to() {
        let frame = to(&m);
        assert_eq!(read_play(&mut &frame[..]).unwrap(), Some(m));
        assert!((1..frame.len()).all(|cut| read_play(&mut &frame[..cut]).is_err()));
    }
    for m in all_from() {
        let frame = from(&m);
        assert_eq!(read_order(&mut &frame[..]).unwrap(), Some(m));
        assert!((1..frame.len()).all(|cut| read_order(&mut &frame[..cut]).is_err()));
    }
}

#[test]
fn the_flags_of_a_run() {
    for flags in 0..=255 {
        let frame = [8, 0, 0x18, 0, 10, 0, 0, 0, 4, 0, 0, flags];
        let read = read_play(&mut &frame[..]);
        if flags > 3 {
            assert!(read.is_err());
            continue;
        }
        let read = read.unwrap().unwrap();
        assert_eq!(to(&read), frame);
        let PlayMsg::Run { foreign, stays, .. } = read else {
            panic!();
        };
        assert_eq!((foreign, stays), (flags & 1 != 0, flags & 2 != 0));
    }
}

/// The joining of these messages is only possible while nobody else uses their kinds.
#[test]
fn no_kind_is_used_twice() {
    for m in all_to() {
        assert!(read_host(&mut &to(&m)[..]).is_err(), "{m:?}");
    }
    for m in all_from() {
        assert!(read_ui(&mut &from(&m)[..]).is_err(), "{m:?}");
    }
    let m = LicencePage {
        app: 1,
        id: "a".to_owned(),
    };
    assert!(read_to_web(&mut &page(&m)[..]).is_err());
}

#[test]
fn what_breaks_a_limit_is_not_written() {
    let refused = |m: PlayMsg| {
        let mut out = Vec::new();
        let error = write_play(&mut out, &m).unwrap_err();
        assert!(
            error.kind() == ErrorKind::InvalidInput && out.is_empty(),
            "{m:?}"
        );
    };
    let play = |app, can, options| PlayMsg::Play {
        app,
        can,
        why: PlayWhy::None,
        cloud: Cloud::None,
        always: false,
        options,
    };
    refused(play(0, 1, vec![]));
    refused(play(1, 32, vec![]));
    refused(play(1, 1, vec![option(0, ""); 17]));
    refused(play(1, 1, vec![option(0, &"a".repeat(65))]));
    refused(play(1, 1, vec![option(0, "a\0b")]));
    let unsaved = |app, why, again| UnsavedApp { app, why, again };
    refused(PlayMsg::Unsaved(vec![unsaved(0, PlayWhy::Offline, false)]));
    refused(PlayMsg::Unsaved(vec![unsaved(0, PlayWhy::Disk, true)]));
    refused(PlayMsg::Unsaved(vec![unsaved(1, PlayWhy::Disk, true); 34]));
    for (state, text) in [
        (TextState::Known, "a".repeat(1025)),
        (TextState::Known, "a\0".to_owned()),
        (TextState::Unknown, "a".to_owned()),
    ] {
        let text = secret(&text);
        refused(PlayMsg::LaunchText {
            app: 1,
            state,
            text,
        });
    }
    refused(PlayMsg::LaunchText {
        app: 1,
        state: TextState::Known,
        text: Secret::from_vec(vec![0xFF]),
    });
    for bad in ["a/b", "a b", "\u{e4}", "a.", &"a".repeat(65)] {
        refused(PlayMsg::Licences {
            app: 1,
            licences: vec![licence(bad, 1, LicenceState::InSteam)],
        });
    }
    refused(PlayMsg::Licences {
        app: 1,
        licences: vec![licence("", 1, LicenceState::Open)],
    });
    refused(PlayMsg::Licences {
        app: 1,
        licences: vec![licence("a", 1, LicenceState::Open); 11],
    });
    for (flags, goals) in [
        (8, vec![]),
        // Would tell the user what Steam hides from him.
        (0, vec![goal(2, 0, "a", "")]),
        (0, vec![goal(2, 0, "", "a")]),
        (0, vec![goal(1, 0, &"n".repeat(129), "")]),
        (0, vec![goal(1, 0, "", &"n".repeat(256))]),
        (0, vec![goal(1, 0, "", ""); 256]),
        (0, vec![goal(1, 0, &"n".repeat(128), &"t".repeat(255)); 11]),
    ] {
        refused(PlayMsg::Goals {
            app: 1,
            flags,
            goals,
        });
    }
    refused(PlayMsg::Extras {
        app: 1,
        flags: 0,
        dlc: vec![dlc(0, "a")],
    });
    for (flags, name, apps) in [
        (16, "", vec![1]),
        (0, "a\0", vec![1]),
        (0, "", vec![0]),
        (0, "", vec![1; 901]),
    ] {
        refused(PlayMsg::Groups {
            flags,
            kind: GroupKind::Collection,
            name: name.to_owned(),
            apps,
        });
    }
    refused(PlayMsg::Clash {
        app: 0,
        here: 1,
        cloud: 1,
    });

    let refused = |m: PlayOrder| {
        let mut out = Vec::new();
        assert!(
            write_order(&mut out, &m).is_err() && out.is_empty(),
            "{m:?}"
        );
    };
    refused(PlayOrder::Start {
        request: 1,
        app: 0,
        option: 0,
    });
    for what in (1..=8).map(|v| RunAct::from_u8(v).unwrap()) {
        if what != RunAct::DoneInSteam {
            let (request, app) = (1, 0);
            refused(PlayOrder::Act { request, app, what });
        }
    }
    refused(PlayOrder::SetText {
        request: 1,
        app: 1,
        text: secret(&"a".repeat(1025)),
    });
    for id in ["", "a\\b", "..", &"a".repeat(65)] {
        let id = id.to_owned();
        refused(PlayOrder::ReadLicence {
            app: 1,
            id: id.clone(),
        });
        refused(PlayOrder::Accept {
            request: 1,
            app: 1,
            version: 1,
            id,
        });
    }
    for (what, app) in [(See::Goals, 0), (See::Dlc, 0), (See::Groups, 1)] {
        refused(PlayOrder::See { what, app });
    }
}

#[test]
fn long_lists_are_split_into_frames() {
    let goals: Vec<_> = (0..1000)
        .map(|n| {
            goal(
                1,
                n,
                &"n".repeat(n as usize % 129),
                &"t".repeat(n as usize % 256),
            )
        })
        .collect();
    let parts = split_goals(goals.clone());
    for goals in &parts {
        to(&PlayMsg::Goals {
            app: 1,
            flags: 0,
            goals: goals.clone(),
        });
    }
    assert!(parts.len() < 70, "{}", parts.len());
    assert!(parts.concat() == goals);
    // Short ones reach the count before the size.
    let short = split_goals(vec![goal(1, 1, "", ""); 256]);
    assert!(short.iter().map(Vec::len).eq([255, 1]));
    let parts = split_dlc(vec![dlc(1, &"n".repeat(128)); 512]);
    for dlc in &parts {
        to(&PlayMsg::Extras {
            app: 1,
            flags: 0,
            dlc: dlc.clone(),
        });
    }
    assert_eq!(parts.concat().len(), 512);
    assert!(split_dlc(Vec::new()).iter().map(Vec::len).eq([0]));
}

#[test]
fn nothing_private_is_printed() {
    for m in all_to() {
        let text = format!("{m:?}");
        assert!(text.bytes().all(|b| b.is_ascii_alphabetic()), "{text}");
    }
    for m in all_from() {
        let text = format!("{m:?}");
        assert!(text.bytes().all(|b| b.is_ascii_alphabetic()), "{text}");
    }
}

#[test]
fn random_buffers_never_panic() {
    // Xorshift: the same numbers in every run.
    let mut seed = 0x5EED_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as u8
    };
    let good: Vec<_> = all_to()[..10].iter().map(to).collect();
    let orders: Vec<_> = all_from()[..7].iter().map(from).collect();
    let all: Vec<_> = good.iter().chain(&orders).collect();
    let mut decoded = [0; 2];
    for round in 0..100_000 {
        let frame: Vec<u8> = if round % 2 == 0 {
            (0..24).map(|_| next()).collect()
        } else {
            // A good one with a few other bytes.
            let mut frame = all[round / 2 % all.len()].clone();
            for _ in 0..1 + next() % 3 {
                let at = 4 + usize::from(next()) % (frame.len() - 4);
                frame[at] = next() % 12;
            }
            frame
        };
        if let Ok(Some(m)) = read_play(&mut &frame[..]) {
            assert!(read_play(&mut &to(&m)[..]).unwrap() == Some(m));
            decoded[0] += 1;
        }
        if let Ok(Some(m)) = read_order(&mut &frame[..]) {
            assert!(read_order(&mut &from(&m)[..]).unwrap() == Some(m));
            decoded[1] += 1;
        }
        let _ = read_licence_page(&mut &frame[..]);
    }
    assert!(decoded.iter().all(|n| *n > 1000), "only {decoded:?}");
    // A body above the limit is refused before it is read.
    let long = [&[8, 0x10, 0x1C, 0][..], &[0; 5000]].concat();
    let mut r = &long[..];
    assert!(matches!(read_play(&mut r), Err(ReadError::Protocol)));
    assert_eq!(r.bytes().count(), 5000);
}
