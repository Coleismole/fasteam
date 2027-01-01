//! Starting games and the page of a game, through the whole core. The fakes of their methods are
//! those of the tests of `play.rs` and `extras.rs`.

use super::*;
use crate::config::LaunchText;
use crate::extras::tests as extra;
use crate::licence::LicenceState;
use crate::play::tests as play;
use crate::play::{Closed, Down, Prepare, Ready};
use hushwisp_ipc::Secret;
use hushwisp_ipc::{PlayReach, PlayWhy};
use std::time::Instant;

/// Slot of the engine, class, and what the getter notes.
pub(super) const IFACES: [(usize, &str, &str); 4] = [
    (14, "IClientUtilsMap", "get utils"),
    (24, "IClientRemoteStorageMap", "get storage"),
    (44, "IClientConfigStoreMap", "get config"),
    (21, "IClientUserStatsMap", "get stats"),
];

type Row = (&'static str, [u32; 2], usize);

fn table(class: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    for ((of, methods), targets) in play::TABLES.iter().zip(play::TARGETS) {
        if *of == class {
            let methods = methods.iter().zip(targets);
            rows.extend(methods.map(|(m, target)| (m.name, m.marks, target())));
        }
    }
    for (of, methods) in extra::tables() {
        if of == class {
            rows.extend(
                methods
                    .into_iter()
                    .map(|(m, target)| (m.name, m.marks, target)),
            );
        }
    }
    rows
}

pub(super) fn methods(class: &str) -> Vec<(&'static str, usize)> {
    table(class).into_iter().map(|row| (row.0, row.2)).collect()
}

/// Puts the marks into the code of all methods of `class` that we look for in the class `of`.
pub(super) fn mark(fake: &FakeImage, class: Class, of: &str) {
    let image = fake.image().ok().unwrap();
    // SAFETY: an object of the made-up image.
    let methods = unsafe { image.methods(class.obj) };
    for (name, marks, _) in table(of) {
        for (n, mark) in marks.iter().enumerate() {
            if let Some(code) = methods.get(name) {
                fake.put(code + 0x200 + n * 8, &mark.to_le_bytes());
            }
        }
    }
}

/// What changes a save, a game, or a setting that is shared with stock Steam.
fn changes() -> Vec<&'static str> {
    let orders = ["launch", "sync", "shutdown", "script", "ticket", "binaries"];
    let mut seen: Vec<_> = play::seen().into_iter().map(|call| call.0).collect();
    seen.retain(|call| orders.contains(call));
    seen.extend(extra::written().iter().map(|_| "set"));
    seen
}

const APP: u32 = extra::APP;

fn tested() -> Setup {
    Setup {
        tested: true,
        ..Setup::good()
    }
}

/// Sections 4.1 and 10 of docs/phase5/SPEC.md, written down a second time.
#[rustfmt::skip]
const LISTED: [(&str, &str, [u32; 2]); 30] = [
    ("IClientAppsMap", "GetAvailableLaunchOptions", [0xFB478CD5, 0xFD558026]),
    ("IClientAppManagerMap", "BIsAppUpToDate", [0x5016B41B, 0x5251B59A]),
    ("IClientAppManagerMap", "LaunchApp", [0x0F248F73, 0x1142C57D]),
    ("IClientAppManagerMap", "ShutdownApp", [0x056CCDDD, 0x078B42E8]),
    ("IClientUserMap", "BUpdateAppOwnershipTicket", [0xCEDD4F18, 0xCF1B1592]),
    ("IClientUserMap", "RequestCustomBinaries", [0x08711E2C, 0x08B15AB0]),
    ("IClientUserMap", "RunInstallScript", [0x269F7B82, 0x26F4E25C]),
    ("IClientUserMap", "IsInstallScriptRunning", [0x1603FB11, 0x1659A0EC]),
    ("IClientUserMap", "BIsOtherSessionPlaying", [0x77870812, 0x783BAD6F]),
    ("IClientUtilsMap", "GetAPICallResult", [0x2D3D397B, 0x2EE05B1E]),
    ("IClientRemoteStorageMap", "IsCloudEnabledForAccount", [0x8694E9A5, 0x89D1573E]),
    ("IClientRemoteStorageMap", "IsCloudEnabledForApp", [0x88A727BE, 0x8BE41359]),
    ("IClientRemoteStorageMap", "GetQuota", [0xC2E7346C, 0xC61BC1E5]),
    ("IClientRemoteStorageMap", "GetLastKnownSyncState", [0x927210A5, 0x95BF3A82]),
    ("IClientRemoteStorageMap", "GetRemoteStorageSyncState", [0x0A033094, 0x0D509972]),
    ("IClientRemoteStorageMap", "IsAppSyncInProgress", [0xD3E00EF9, 0xD72CF9D5]),
    ("IClientRemoteStorageMap", "GetConflictingFileTimestamps", [0xA7FAC644, 0xAB453B16]),
    ("IClientRemoteStorageMap", "SynchronizeApp", [0x7B22F652, 0x7E6B731C]),
    ("IClientConfigStoreMap", "GetInt", [0xFED466A8, 0x0244078C]),
    ("IClientConfigStoreMap", "SetInt", [0x9DA58962, 0xA11D4967]),
    ("IClientConfigStoreMap", "GetString", [0x51D86408, 0x5548C1EF]),
    ("IClientConfigStoreMap", "SetString", [0xB94BF8CA, 0xBCC475D2]),
    ("IClientUserStatsMap", "RequestCurrentStats", [0x2770122A, 0x2A38D2EF]),
    ("IClientUserStatsMap", "GetNumAchievements", [0xBA52364A, 0xBD1A3A0C]),
    ("IClientUserStatsMap", "GetAchievementName", [0x1447DBA8, 0x17101E6B]),
    ("IClientUserStatsMap", "GetAchievement", [0x26BA179F, 0x298B7587]),
    ("IClientUserStatsMap", "GetAchievementDisplayAttribute", [0xB46E22BB, 0xB74D48DB]),
    ("IClientAppsMap", "GetDLCCount", [0x6EFFB35C, 0x711700D3]),
    ("IClientAppsMap", "BGetDLCDataByIndex", [0xA6889CCF, 0xA8A1644C]),
    ("IClientAppManagerMap", "IsAppDlcInstalled", [0xCDBD8C79, 0xCFE6D5B0]),
];

#[test]
fn only_the_listed_methods_of_games_are_resolved() {
    let classes = ["IClientAppsMap", "IClientAppManagerMap", "IClientUserMap"];
    let classes = classes.into_iter().chain(IFACES.map(|iface| iface.1));
    let mut found: Vec<_> = classes
        .flat_map(|class| {
            table(class)
                .into_iter()
                .map(move |row| (class, row.0, row.1))
        })
        .collect();
    let mut listed = LISTED.to_vec();
    found.sort_unstable();
    listed.sort_unstable();
    assert_eq!(found, listed);
    assert!(listed.iter().all(|row| !NEVER_RESOLVED.contains(&row.1)));
    assert_eq!(
        [
            GET_UTILS_IFACE,
            GET_STORAGE_IFACE,
            GET_CONFIG_IFACE,
            GET_STATS_IFACE
        ],
        IFACES.map(|iface| iface.0)
    );
}

/// A signed-in core with one installed game, for which all rules are kept once its licence is
/// accepted.
fn ready() -> (Test, SteamCore) {
    let (test, mut core) = content_ready();
    guard::fake::install(&test.steam_dir, APP, "Play");
    let dir = test.steam_dir.join(r"steamapps\common\Play");
    std::fs::create_dir(dir.join("saves")).unwrap();
    std::fs::write(dir.join(r"saves\one"), b"1").unwrap();
    world(|w| {
        w.set_state(APP, 4);
        let dir = dir.to_str().unwrap().to_owned();
        w.disk.installed.insert(APP, (1, 1000, dir));
        for (key, text) in [
            ("common/type", "game"),
            ("common/category/category_2", "1"),
            ("common/category/category_23", "1"),
            ("common/eulas/0/id", "70_eula_0"),
            ("common/eulas/0/url", extra::PAGE),
            ("common/eulas/0/version", "1"),
            ("config/launch/0/executable", "sample.exe"),
            ("ufs/quota", "1000"),
            ("ufs/savefiles/0/root", "gameinstall"),
            ("ufs/savefiles/0/path", "saves"),
        ] {
            w.data.insert((APP, key), text.as_bytes().to_vec());
        }
    });
    play::answer_well();
    extra::reset();
    core.extras().unwrap().licence_pages(extra::PAGES);
    calls();
    (test, core)
}

/// What no build that is shipped can do before the live tests.
fn open_gates(test: &Test, core: &mut SteamCore) {
    let image = test._fake.image().ok().unwrap();
    let (apps, manager, ifaces) = world(|w| (w.apps_iface, w.manager_iface, w.play_ifaces));
    core.play = Play::with(crate::play::Gates {
        play: true,
        read: true,
    });
    // SAFETY: objects of the image, which lives as long as `test`.
    core.extras = unsafe {
        let methods = [(apps, "IClientAppsMap"), (manager, "IClientAppManagerMap")];
        let [of_apps, of_manager] = methods.map(|(obj, class)| image.methods_of(obj, class));
        Extras::new(
            &image,
            Trust::Tested,
            (apps, &of_apps),
            (manager, &of_manager),
            [ifaces[2], ifaces[3]],
            extras::Gates {
                read: true,
                accept: true,
                text: true,
            },
        )
    };
    core.extras().unwrap().licence_pages(extra::PAGES);
}

/// Presses every button of the page, then tries a whole run and everything after it.
fn press_everything(core: &mut SteamCore) {
    let text = Secret::from_vec(b"-w".to_vec());
    let now = Instant::now();
    let page = core.extras().unwrap();
    let _ = page.licences(APP).unwrap();
    let _ = page.accept(APP, "70_eula_0", 1).unwrap();
    let _ = page.launch_text(APP);
    let _ = page.set_launch_text(APP, &text, false);
    if let Some(mut goals) = page.goals(APP, now) {
        page.look(&mut goals, now).unwrap();
    }
    page.dlc(APP).unwrap();

    play::answer_no();
    let game = core.play().unwrap();
    for step in [Prepare::OtherSession, Prepare::Ticket, Prepare::Quiet] {
        game.prepare(APP, step).unwrap();
    }
    play::answer_well();
    for step in [Prepare::Binaries, Prepare::Script, Prepare::Script] {
        game.prepare(APP, step).unwrap();
    }
    game.play_facts(APP).unwrap();
    while game.prepare(APP, Prepare::Rules).unwrap() == Ready::Wait {}
    if let Ok(mut run) = game.run_open(APP, 0).unwrap() {
        while game.run_down(&mut run, Some(1)).unwrap() != Down::Good {}
        play::answer_no();
        game.run_start(&mut run).unwrap();
        play::answer_well();
        game.run_started(&run).unwrap();
        assert!(matches!(game.run_close(run, true).unwrap(), Closed::Upload));
    }
    game.saved(APP).unwrap();
    game.save_again(APP).unwrap();
    game.cloud_kind(APP).unwrap();
    game.settled(APP).unwrap();
    game.clash(APP).unwrap();
    game.stop_game(APP).unwrap();
}

#[test]
fn the_shipped_core_starts_no_game_moves_no_save_and_changes_no_setting() {
    let (test, mut core) = ready();
    press_everything(&mut core);
    // Not one of the methods, also none of those that only read.
    assert_eq!(play::seen(), []);
    assert_eq!(extra::written(), []);
    let game = core.play().unwrap();
    assert!(game.play_reach() == PlayReach::Full && !game.watches_saves());
    let facts = game.play_facts(APP).unwrap();
    assert!(!facts.can && facts.why == PlayWhy::Gate);
    assert_eq!(game.run_open(APP, 0).unwrap().err(), Some(PlayWhy::Gate));
    let page = core.extras().unwrap();
    assert!(page.launch_text(APP) == LaunchText::Unknown);
    let licences = page.licences(APP).unwrap();
    assert!(licences.len() == 1 && licences[0].state == LicenceState::InSteam);

    // With open gates the same steps do reach them, so the lines above say something.
    open_gates(&test, &mut core);
    press_everything(&mut core);
    let seen = changes();
    for call in ["launch", "shutdown", "script", "ticket", "binaries"] {
        assert!(seen.contains(&call), "{call}: {seen:?}");
    }
    let number = |call| seen.iter().filter(|c| **c == call).count();
    assert_eq!((number("sync"), number("set")), (2, 2), "{seen:?}");
    assert!(!calls().contains(&"bad arguments"));
}

#[test]
fn another_build_has_neither() {
    let (_test, mut core) = running(Setup::good());
    assert!(core.play().is_none() && core.extras().is_none());
    drop(core);
    for name in ["LaunchApp", "ShutdownApp", "BIsAppUpToDate"] {
        let mut setup = tested();
        rename(&mut setup.manager, name);
        let (_test, mut core) = running(setup);
        assert!(core.play().is_none(), "{name}");
        // Each item of the page is for itself. Downloads and the rest go on.
        assert!(core.extras().is_some() && core.reach() == Reach::Change);
    }
}

/// What the engine hands out for one of the new slots is nothing, or not what it was.
#[test]
fn a_wrong_object_costs_only_what_needs_it() {
    for (which, (_, _, name)) in IFACES.into_iter().enumerate() {
        for class in [None, Some("IClientOtherMap")] {
            let mut setup = tested();
            setup.play_classes[which] = class;
            let (test, mut core) = running(setup);
            assert!(core.sign_in.is_some() && core.reach() == Reach::Change);
            assert!(core.social_reach() == crate::SocialReach::Full, "{name}");
            assert_eq!(core.play().is_some(), which >= 2, "{name}");
            open_gates(&test, &mut core);
            extra::reset();
            let page = core.extras().unwrap();
            let text = page.launch_text(APP);
            assert_eq!(text == LaunchText::Unknown, name == "get config", "{name}");
            let goals = page.goals(APP, Instant::now());
            assert_eq!(goals.is_none(), name == "get stats", "{name}");
            assert!(!calls().contains(&"bad arguments"));
        }
    }
}

#[test]
fn a_log_off_ends_everything() {
    let (test, mut core) = ready();
    open_gates(&test, &mut core);
    core.begin_log_off().unwrap();
    play::seen();
    let page = core.extras().unwrap();
    let accepted = page.accept(APP, "70_eula_0", 1).unwrap();
    assert_eq!(accepted, Err(PlayWhy::SignedOut));
    let text = Secret::from_vec(b"-w".to_vec());
    let written = page.set_launch_text(APP, &text, false);
    assert_eq!(written, Err(PlayWhy::SignedOut));
    press_everything(&mut core);
    let seen = changes();
    assert!(
        !seen.iter().any(|c| ["sync", "launch", "set"].contains(c)),
        "{seen:?}"
    );
}

#[test]
fn notices_about_games_and_saves() {
    let (_test, mut core) = running(tested());
    let game = |ended: u8| {
        let mut data = vec![0; 20];
        data[4] = ended;
        data[5..9].copy_from_slice(&APP.to_le_bytes());
        data
    };
    let small: Vec<u8> = [10u32, 1, 3].iter().flat_map(|n| n.to_le_bytes()).collect();
    let mut events = |callbacks: Vec<(i32, Vec<u8>)>| {
        world(|w| w.callbacks = callbacks.into());
        // None of them is for the rest of the host.
        core.step(&mut |event| assert!(matches!(event, CoreEvent::Logon(_))))
            .unwrap();
        let reach = core.play().unwrap().play_reach();
        (core.play_events(), reach)
    };
    // The id of this app needs more than 24 bits, so it is no plain app for this notice.
    assert_eq!(events(vec![(1_020_030, game(0))]).0, []);
    let mut plain = game(1);
    plain[5..9].copy_from_slice(&10u32.to_le_bytes());
    let (seen, reach) = events(vec![
        (1_020_030, plain),
        (1_250_001, small.clone()),
        (1_250_002, small.clone()),
        (1_020_025, vec![]),
        // The name of a file.
        (1_250_003, vec![0; 300]),
    ]);
    let synced = |up| PlayEvent::Synced {
        app: 10,
        up,
        result: 1,
    };
    let ended = PlayEvent::Game {
        app: 10,
        ended: true,
    };
    let want = [ended, synced(false), synced(true), PlayEvent::Binaries];
    assert_eq!(seen, want);
    assert!(reach == PlayReach::Full);
    // Another size: no game is started any more, and the host hears of it too.
    let (seen, reach) = events(vec![(1_250_002, small[..8].to_vec())]);
    assert_eq!(seen, [PlayEvent::Strange { cloud: true }]);
    assert!(reach == PlayReach::None);
}

#[test]
fn notices_that_nobody_takes_do_not_pile_up() {
    let (_test, mut core) = running(tested());
    for _ in 0..3 {
        world(|w| w.callbacks = vec![(1_020_025, vec![])].into());
        core.step(&mut |_| {}).unwrap();
    }
    assert_eq!(core.play_events(), [PlayEvent::Binaries]);
    assert_eq!(core.play_events(), []);
}

#[test]
fn an_install_needs_an_accepted_licence() {
    let (test, mut core) = ready();
    world(|w| {
        for (key, text) in [
            ("common/eulas/0/id", "70_eula_0"),
            ("common/eulas/0/version", "1"),
        ] {
            w.data.insert((20, key), text.as_bytes().to_vec());
        }
    });
    let order = |core: &mut SteamCore| core.order(&INSTALL).unwrap();
    let key = "70_eula_0";
    extra::store_of(20, key, 1);
    // Accepted, but this build may not look.
    assert_eq!(order(&mut core), Answer::No(Why::Eula, 0));
    open_gates(&test, &mut core);
    assert_eq!(order(&mut core), Answer::Sent);
    extra::store_of(20, key, 0);
    assert_eq!(order(&mut core), Answer::No(Why::Eula, 0));
    extra::store_of(20, key, 1);
    // One of a DLC that would come along still counts, accepted or not.
    world(|w| {
        w.owned = vec![20, 21];
        w.data.insert((20, "extended/listofdlc"), b"21".to_vec());
        w.data.insert((21, "common/type"), b"dlc".to_vec());
        w.data
            .insert((21, "common/eulas/0/id"), b"70_eula_0".to_vec());
    });
    extra::store_of(21, key, 1);
    assert_eq!(order(&mut core), Answer::No(Why::Eula, 0));
}

#[test]
fn a_rule_about_saves_that_was_cut_off_is_none() {
    let (test, mut core) = ready();
    open_gates(&test, &mut core);
    extra::store_of(APP, "70_eula_0", 1);
    let game = core.play().unwrap();
    while game.play_facts(APP).unwrap().why == PlayWhy::Busy {}
    assert!(game.play_facts(APP).unwrap().can);
    world(|w| {
        let long = [b"saves\\".repeat(85), b"s".to_vec()].concat();
        assert_eq!(long.len(), 511);
        w.data.insert((APP, "ufs/savefiles/0/path"), long);
    });
    assert!(!game.play_facts(APP).unwrap().can);
}

#[test]
fn a_rule_about_saves_that_is_no_utf8_is_none() {
    let (test, mut core) = ready();
    open_gates(&test, &mut core);
    extra::store_of(APP, "70_eula_0", 1);
    world(|w| {
        let name = b"sav\xFFes".to_vec();
        w.data.insert((APP, "ufs/savefiles/0/path"), name);
    });
    let game = core.play().unwrap();
    while game.play_facts(APP).unwrap().why == PlayWhy::Busy {}
    let facts = game.play_facts(APP).unwrap();
    assert_eq!((facts.can, facts.why), (false, PlayWhy::Folder));
}
