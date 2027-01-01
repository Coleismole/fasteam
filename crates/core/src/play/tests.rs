//! The calls against a made-up image, whose methods are the functions below. Nothing of Valve's is
//! loaded.

use super::*;
use crate::cloud::{FolderId, Listing, Root};
use crate::library::{APPS_CLASS, MANAGER_CLASS};
use crate::pe::fake::{Class, FakeImage};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const APP: u32 = 2_000_000_060;

/// For the tests of the whole core: every method answers as for a game with everything in order.
/// The calls so far stay.
pub fn answer_well() {
    world(|w| {
        *w = World {
            answer: 1,
            state: 2,
            count: 1,
            left: Some(0),
            calls: std::mem::take(&mut w.calls),
            ..World::default()
        }
    });
}

/// From now on the methods that only give a number say no.
pub fn answer_no() {
    world(|w| w.answer = 0);
}

/// What the fake methods have seen, and what they answer.
#[derive(Default)]
struct World {
    calls: Vec<(&'static str, Vec<u64>)>,
    /// Of every method that only gives a number.
    answer: u64,
    count: u32,
    state: i32,
    syncing: Vec<u32>,
    launched: (u64, i32, u8),
    left: Option<u32>,
    /// The method that writes behind its buffer.
    overrun: &'static str,
    /// No text goes with a game.
    texts: Vec<String>,
}

thread_local!(static WORLD: RefCell<World> = RefCell::default());

fn world<R>(f: impl FnOnce(&mut World) -> R) -> R {
    WORLD.with_borrow_mut(f)
}

fn note(call: &'static str, arguments: &[u64]) -> u64 {
    world(|w| {
        w.calls.push((call, arguments.to_vec()));
        w.answer
    })
}

/// Writes `values` to `out`, and one more if this is the method that does so.
fn fill<T: Copy + Default>(call: &'static str, out: *mut T, values: &[T]) {
    // SAFETY: all buffers of `Calls` have thousands of spare bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(values.as_ptr(), out, values.len());
        if world(|w| w.overrun == call) {
            out.add(values.len()).write(T::default());
        }
    }
}

extern "system" fn options(_: Obj, app: u32, out: *mut u32, max: u32) -> u32 {
    note("options", &[app.into(), max.into()]);
    let numbers: Vec<u32> = (0..max).map(|n| n * 2).collect();
    fill("options", out, &numbers);
    world(|w| w.count)
}
extern "system" fn up_to_date(_: Obj, app: u32) -> u8 {
    note("up to date", &[app.into()]) as u8
}
extern "system" fn launch(
    _: Obj,
    game: *const u64,
    option: u32,
    source: u32,
    text: *const c_char,
) -> u64 {
    // SAFETY: a live number and a C string of the caller.
    let (game, text) = unsafe { (*game, CStr::from_ptr(text)) };
    world(|w| w.texts.push(text.to_str().unwrap().to_owned()));
    note("launch", &[game, option.into(), source.into()])
}
extern "system" fn shutdown(_: Obj, app: u32, force: u8) -> u8 {
    note("shutdown", &[app.into(), force.into()]) as u8
}
extern "system" fn ticket(_: Obj, app: u32, flag: u8) -> u8 {
    note("ticket", &[app.into(), flag.into()]) as u8
}
extern "system" fn binaries(_: Obj, app: u32, a: u8, b: u8, left: *mut u32) -> i32 {
    note("binaries", &[app.into(), a.into(), b.into()]);
    if let Some(n) = world(|w| w.left) {
        fill("binaries", left, &[n]);
    }
    1
}
extern "system" fn script(_: Obj, app: u32, uninstall: u8) -> u8 {
    note("script", &[app.into(), uninstall.into()]) as u8
}
extern "system" fn script_running(_: Obj) -> u32 {
    note("script running", &[]) as u32
}
extern "system" fn other_session(_: Obj, app: *mut u32) -> u8 {
    fill("other session", app, &[77]);
    note("other session", &[]) as u8
}
extern "system" fn result(
    _: Obj,
    handle: u64,
    out: *mut u8,
    size: u32,
    id: i32,
    failed: *mut u8,
) -> u8 {
    let (game, error, bad) = world(|w| w.launched);
    let mut data = vec![b'x'; size as usize];
    data[..8].copy_from_slice(&game.to_le_bytes());
    data[8..12].copy_from_slice(&error.to_le_bytes());
    fill("result", out, &data);
    fill("failed", failed, &[bad]);
    note("result", &[handle, size.into(), id as u64]) as u8
}
extern "system" fn cloud_of_account(_: Obj) -> u8 {
    note("cloud of account", &[]) as u8
}
extern "system" fn cloud_of_app(_: Obj, app: u32) -> u8 {
    note("cloud of app", &[app.into()]) as u8
}
extern "system" fn quota(_: Obj, app: u32, a: *mut u64, b: *mut u64) -> u8 {
    fill("quota", a, &[1000]);
    fill("quota left", b, &[900]);
    note("quota", &[app.into()]) as u8
}
extern "system" fn last_state(_: Obj, app: u32) -> i32 {
    note("last state", &[app.into()]);
    world(|w| w.state)
}
extern "system" fn state(_: Obj, app: u32) -> i32 {
    note("state", &[app.into()]);
    world(|w| w.state)
}
extern "system" fn syncing(_: Obj, app: u32) -> u8 {
    note("syncing", &[app.into()]);
    world(|w| w.syncing.contains(&app)).into()
}
extern "system" fn times(_: Obj, app: u32, here: *mut u32, there: *mut u32) -> u8 {
    fill("times", here, &[1_700_000_000]);
    fill("time there", there, &[1_700_000_001]);
    note("times", &[app.into()]) as u8
}
extern "system" fn sync(_: Obj, app: u32, mode: u32, flags: u64) -> u8 {
    note("sync", &[app.into(), mode.into(), flags]) as u8
}

pub const TARGETS: [&[fn() -> usize]; 5] = [
    &[|| options as *const () as usize],
    &[
        || up_to_date as *const () as usize,
        || launch as *const () as usize,
        || shutdown as *const () as usize,
    ],
    &[
        || ticket as *const () as usize,
        || binaries as *const () as usize,
        || script as *const () as usize,
        || script_running as *const () as usize,
        || other_session as *const () as usize,
    ],
    &[|| result as *const () as usize],
    &[
        || cloud_of_account as *const () as usize,
        || cloud_of_app as *const () as usize,
        || quota as *const () as usize,
        || last_state as *const () as usize,
        || state as *const () as usize,
        || syncing as *const () as usize,
        || times as *const () as usize,
        || sync as *const () as usize,
    ],
];
pub const TABLES: [(&str, &[Method]); 5] = [
    (APPS_CLASS, &APPS),
    (MANAGER_CLASS, &MANAGER),
    ("IClientUserMap", &USER),
    (UTILS_CLASS, &UTILS),
    (STORAGE_CLASS, &STORAGE),
];

/// What is wrong with the image.
#[derive(Clone, Copy, PartialEq)]
enum Damage {
    None,
    Missing(&'static str),
    Mark(&'static str, usize),
    Class(usize),
}

fn all_methods() -> impl Iterator<Item = &'static Method> {
    TABLES.iter().flat_map(|(_, methods)| methods.iter())
}

/// The image has to live as long as the calls.
fn build(damage: Damage, trust: Trust) -> (FakeImage, Option<Calls>) {
    let mut fake = FakeImage::new();
    let mut classes = Vec::new();
    for (n, (class, methods)) in TABLES.iter().enumerate() {
        let named: Vec<(&str, usize)> = methods
            .iter()
            .zip(TARGETS[n])
            .map(|(method, target)| {
                let gone = damage == Damage::Missing(method.name);
                (if gone { "SomethingElse" } else { method.name }, target())
            })
            .collect();
        let name = if damage == Damage::Class(n) {
            "IClientOtherMap"
        } else {
            class
        };
        let class: Class = fake.add_class(name, &named);
        for (slot, method) in methods.iter().enumerate() {
            // SAFETY: the table that was just made.
            let code = unsafe { *((class.vtable + slot * 8) as *const usize) };
            for (n, mark) in method.marks.iter().enumerate() {
                let wrong = damage == Damage::Mark(method.name, n);
                let mark = if wrong { mark ^ 1 } else { *mark };
                fake.put(code + 0x40 + n * 8, &mark.to_le_bytes());
            }
        }
        classes.push(class.obj);
    }
    let image = fake.image().ok().unwrap();
    // SAFETY: the image was made above and is returned with the result.
    let calls = unsafe {
        let methods = [0, 1, 2].map(|n| image.methods_of(classes[n], TABLES[n].0));
        let [apps, manager, user] = [0, 1, 2].map(|n| (classes[n], &methods[n]));
        Calls::new(&image, trust, apps, manager, user, classes[4], classes[3])
    };
    (fake, calls)
}

fn calls() -> (FakeImage, Calls) {
    world(|w| {
        *w = World {
            answer: 1,
            state: 2,
            ..World::default()
        }
    });
    let (fake, calls) = build(Damage::None, Trust::Tested);
    (fake, calls.unwrap())
}

pub fn seen() -> Vec<(&'static str, Vec<u64>)> {
    world(|w| std::mem::take(&mut w.calls))
}

#[test]
fn every_method_must_be_there_in_the_known_form() {
    let made = |damage, trust| build(damage, trust).1.is_some();
    assert!(made(Damage::None, Trust::Tested));
    assert!(!made(Damage::None, Trust::Compatible));
    for method in all_methods() {
        assert!(
            !made(Damage::Missing(method.name), Trust::Tested),
            "{}",
            method.name
        );
        for n in 0..2 {
            assert!(
                !made(Damage::Mark(method.name, n), Trust::Tested),
                "{}",
                method.name
            );
        }
    }
    for n in 0..TABLES.len() {
        assert!(!made(Damage::Class(n), Trust::Tested));
    }
}

#[test]
fn nothing_dangerous_is_ever_looked_up() {
    const NEVER: [&str; 15] = [
        "CancelCurrentAndPendingOperations",
        "ResolveSyncConflict",
        "GetPendingRemoteOperationInfo",
        "ResetFileRequestState",
        "SetCloudEnabledForAccount",
        "SetCloudEnabledForApp",
        "RunAutoCloudOnAppLaunch",
        "RunAutoCloudOnAppExit",
        "LoadLocalFileInfoCache",
        "EvaluateRemoteStorageSyncState",
        "BKickOtherPlayingSession",
        "AcceptAllEULAs",
        "AcceptEULA",
        "AddShortcut",
        "RemoveShortcut",
    ];
    assert_eq!(all_methods().count(), 18);
    assert!(all_methods().all(|method| !NEVER.contains(&method.name)));
    assert_eq!((GET_STORAGE_IFACE, GET_UTILS_IFACE), (24, 14));
}

#[test]
fn arguments_of_every_call() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.left) = (3, Some(0)));
    assert_eq!(calls.options(APP).unwrap(), Some(vec![0, 2, 4]));
    assert!(calls.up_to_date(APP));
    assert_eq!(calls.launch(APP, 7), 1);
    assert!(calls.shut_down(APP) && calls.ticket(APP) && calls.binaries(APP).unwrap());
    assert!(calls.script(APP) && calls.script_running() == 1 && calls.other_session().unwrap());
    assert_eq!(calls.cloud_on(APP), (true, true));
    assert_eq!(calls.quota(APP).unwrap(), Some((1000, 900)));
    assert_eq!((calls.last_state(APP), calls.state(APP)), (2, 2));
    assert!(!calls.syncing(APP));
    assert_eq!(
        calls.times(APP).unwrap(),
        Some((1_700_000_000, 1_700_000_001))
    );
    for order in [
        Order::Down,
        Order::Note,
        Order::Up,
        Order::Look,
        Order::Again,
    ] {
        assert!(calls.sync(APP, order));
    }
    let app = u64::from(APP);
    let want: Vec<(&str, Vec<u64>)> = vec![
        ("options", vec![app, 16]),
        ("up to date", vec![app]),
        ("launch", vec![app, 7, 0]),
        ("shutdown", vec![app, 0]),
        ("ticket", vec![app, 1]),
        ("binaries", vec![app, 0, 1]),
        ("script", vec![app, 0]),
        ("script running", vec![]),
        ("other session", vec![]),
        ("cloud of account", vec![]),
        ("cloud of app", vec![app]),
        ("quota", vec![app]),
        ("last state", vec![app]),
        ("state", vec![app]),
        ("syncing", vec![app]),
        ("times", vec![app]),
        ("sync", vec![app, 1, 2]),
        ("sync", vec![app, 4, 2]),
        ("sync", vec![app, 2, 4]),
        ("sync", vec![app, 4, 4]),
        ("sync", vec![app, 2, 0]),
    ];
    assert_eq!(seen(), want);
    assert_eq!(world(|w| w.texts.clone()), [""]);
}

#[test]
fn answers_that_are_not_what_they_seem() {
    let (_image, calls) = calls();
    world(|w| w.count = 16);
    assert_eq!(calls.options(APP).unwrap().map(|all| all.len()), Some(16));
    world(|w| w.count = 17);
    assert_eq!(calls.options(APP).unwrap(), None);
    world(|w| w.count = u32::MAX);
    assert_eq!(calls.options(APP).unwrap(), None);
    // A core that writes nothing has not said that nothing is left.
    for (left, done) in [(None, false), (Some(1), false), (Some(0), true)] {
        world(|w| w.left = left);
        assert_eq!(calls.binaries(APP).unwrap(), done);
    }
    world(|w| w.answer = 0);
    assert_eq!(calls.quota(APP).unwrap(), None);
    assert_eq!(calls.times(APP).unwrap(), None);
}

#[test]
fn the_answer_to_a_start() {
    let (_image, calls) = calls();
    let app = u64::from(APP);
    let ask = |there: u64, launched| {
        world(|w| (w.answer, w.launched) = (there, launched));
        calls.launch_result(APP, 5).unwrap()
    };
    assert_eq!(ask(0, (app, 0, 0)), Launch::Wait);
    assert_eq!(ask(1, (app, 0, 0)), Launch::Started);
    assert_eq!(ask(1, (app, 46, 0)), Launch::Failed(PlayWhy::Steam, 46));
    assert_eq!(ask(1, (app, 0, 1)), Launch::Failed(PlayWhy::Steam, 0));
    assert_eq!(ask(1, (app + 1, 0, 0)), Launch::Failed(PlayWhy::Steam, 0));
    assert_eq!(ask(1, (app, 1000, 0)), Launch::Failed(PlayWhy::Steam, 0));
    assert_eq!(ask(1, (app, -1, 0)), Launch::Failed(PlayWhy::Steam, 0));
    assert_eq!(seen()[0], ("result", vec![5, 524, 1_270_027]));
}

#[test]
fn writing_behind_a_buffer_is_an_error() {
    let (_image, calls) = calls();
    world(|w| w.left = Some(0));
    let failed = |method| {
        world(|w| w.overrun = method);
        [
            calls.options(APP).is_err(),
            calls.binaries(APP).is_err(),
            calls.other_session().is_err(),
            calls.launch_result(APP, 1).is_err(),
            calls.quota(APP).is_err(),
            calls.times(APP).is_err(),
        ]
    };
    assert_eq!(failed(""), [false; 6]);
    for (method, which) in [
        ("options", 0),
        ("binaries", 1),
        ("other session", 2),
        ("result", 3),
        ("failed", 3),
        ("quota", 4),
        ("quota left", 4),
        ("times", 5),
        ("time there", 5),
    ] {
        let failed = failed(method);
        assert!(
            failed.iter().enumerate().all(|(n, f)| *f == (n == which)),
            "{method}"
        );
    }
}

#[test]
fn events_and_their_layout() {
    let game = |ended: u8, id: u64| {
        let mut data = vec![0xEE; 20];
        data[4] = ended;
        data[5..13].copy_from_slice(&id.to_le_bytes());
        event(1_020_030, &data)
    };
    let app = 0x12_3456;
    assert_eq!(
        game(0, app),
        Some(PlayEvent::Game {
            app: 0x12_3456,
            ended: false
        })
    );
    assert_eq!(
        game(1, app),
        Some(PlayEvent::Game {
            app: 0x12_3456,
            ended: true
        })
    );
    // Not an app, but a program that the user has added.
    assert_eq!(game(0, app | 2 << 24), None);
    assert_eq!(game(0, 0), None);
    let strange = |cloud| Some(PlayEvent::Strange { cloud });
    assert_eq!(game(2, app), strange(false));
    for size in [0, 4, 19, 21] {
        assert_eq!(event(1_020_030, &vec![0; size]), strange(false));
        assert_eq!(event(1_250_001, &vec![0; size]), strange(true));
        assert_eq!(event(1_250_002, &vec![0; size]), strange(true));
        assert_eq!(event(1_020_025, &vec![0; size]), Some(PlayEvent::Binaries));
        // It holds the name of a file.
        assert_eq!(event(1_250_003, &vec![0; size]), None);
    }
    let mut data = Vec::new();
    for word in [7u32, 60, 99] {
        data.extend(word.to_le_bytes());
    }
    for (id, up) in [(1_250_001, false), (1_250_002, true)] {
        let want = PlayEvent::Synced {
            app: 7,
            up,
            result: 60,
        };
        assert_eq!(event(id, &data), Some(want));
    }
}

/// A game with everything in order, for the parts that other modules answer.
struct Good;

impl Known for Good {
    fn signed_in(&self) -> bool {
        true
    }
    fn games(&self) -> Option<u32> {
        Some(0)
    }
    fn text(&self, _: u32, key: &CStr) -> Result<String, CoreError> {
        Ok(match key.to_str().unwrap() {
            "common/type" => "game",
            "common/category/category_2" | "common/category/category_23" => "1",
            "ufs/quota" => "1000",
            "config/launch/0/executable" => "sample.exe",
            _ => "",
        }
        .to_owned())
    }
    fn install_state(&self, _: u32) -> Result<Option<u32>, CoreError> {
        Ok(Some(STATE_INSTALLED))
    }
    fn install_dir(&self, _: u32) -> Result<Option<String>, CoreError> {
        Ok(Some("M:\\game".to_owned()))
    }
    fn may_remove(&self, _: u32) -> Result<bool, CoreError> {
        Ok(true)
    }
    fn licences_accepted(&self, _: u32) -> Result<bool, CoreError> {
        Ok(true)
    }
    fn last_played(&self, _: u32) -> Result<Option<u32>, CoreError> {
        Ok(Some(10))
    }
}

impl Disk for Good {
    fn list(&self, _: &Path) -> Result<Listing, bool> {
        Ok(Box::new(std::iter::empty()))
    }
    fn id(&self, _: &Path) -> Option<FolderId> {
        Some(FolderId {
            volume: 1,
            file: [1; 16],
        })
    }
    fn is_fixed(&self, _: &Path) -> bool {
        true
    }
    fn made(&self, _: &Path) -> Option<u64> {
        Some(10)
    }
    fn known(&self, _: Root) -> Option<PathBuf> {
        None
    }
}

fn steam(calls: &Calls) -> Steam<'_> {
    Steam {
        valve: calls,
        known: &Good,
        disk: &Good,
    }
}

/// The calls that change something.
fn orders() -> Vec<(&'static str, Vec<u64>)> {
    const CHANGING: [&str; 7] = [
        "launch", "shutdown", "ticket", "binaries", "script", "sync", "result",
    ];
    seen()
        .into_iter()
        .filter(|(call, _)| CHANGING.contains(call))
        .collect()
}

fn open(play: &mut Play, steam: Steam) -> Result<OpenRun, PlayWhy> {
    assert_eq!(
        play.prepare(steam, APP, Prepare::Rules).unwrap(),
        Ready::Done
    );
    play.run_open(steam, APP, 0).unwrap()
}

#[test]
fn a_whole_run_and_its_orders() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.left, w.answer) = (1, Some(0), 1));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let facts = play.facts(steam, APP).unwrap();
    assert!(facts.can && facts.cloud == Cloud::Same && facts.options.len() == 1);

    // Not without the look at the files directly before it.
    assert_eq!(
        play.run_open(steam, APP, 0).unwrap().err(),
        Some(PlayWhy::Failed)
    );
    assert_eq!(
        play.prepare(steam, APP, Prepare::Rules).unwrap(),
        Ready::Done
    );
    assert_eq!(
        play.run_open(steam, APP, 3).unwrap().err(),
        Some(PlayWhy::Option)
    );
    let mut run = open(&mut play, steam).ok().unwrap();
    assert_eq!(play.run_down(steam, &mut run, None).unwrap(), Down::Wait);
    // Ours can come one step after that of an earlier job.
    assert_eq!(play.run_down(steam, &mut run, Some(1)).unwrap(), Down::Wait);
    let clash = play.run_down(steam, &mut run, Some(60)).unwrap();
    assert_eq!(clash, Down::Bad(PlayWhy::Conflict));
    assert_eq!(play.run_down(steam, &mut run, Some(1)).unwrap(), Down::Wait);
    assert_eq!(play.run_down(steam, &mut run, Some(1)).unwrap(), Down::Good);
    world(|w| w.answer = 0); // no other session, but a start would give no handle
    play.run_start(steam, &mut run).unwrap();
    play.run_start(steam, &mut run).unwrap();
    assert_eq!(
        play.run_started(steam, &run).unwrap(),
        Launch::Failed(PlayWhy::Steam, 0)
    );
    world(|w| (w.answer, w.syncing) = (1, vec![0]));
    // It is one of another game, but the core does one job at a time.
    let Closed::Wait(run) = play.run_close(steam, run, true).unwrap() else {
        panic!("sent behind another sync");
    };
    world(|w| w.syncing.clear());
    assert!(matches!(
        play.run_close(steam, run, true).unwrap(),
        Closed::Upload
    ));
    world(|w| w.state = 5);
    assert_eq!(play.save_again(steam, APP).unwrap(), Again::Sent);
    assert!(play.stop_game(steam, APP));

    let app = u64::from(APP);
    let want: Vec<(&str, Vec<u64>)> = vec![
        ("sync", vec![app, 1, 2]),
        ("launch", vec![app, 0, 0]),
        ("sync", vec![app, 2, 4]),
        ("sync", vec![app, 2, 0]),
        ("shutdown", vec![app, 0]),
    ];
    assert_eq!(orders(), want);
}

#[test]
fn an_exit_step_without_a_good_download_or_a_connection_uploads_nothing() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    for (seen, online, how) in [(Some(60), true, 4), (Some(1), false, 4), (Some(1), true, 2)] {
        let mut play = Play::with(Gates {
            play: true,
            read: true,
        });
        let mut run = open(&mut play, steam).ok().unwrap();
        play.run_down(steam, &mut run, seen).unwrap();
        play.run_down(steam, &mut run, seen).unwrap();
        orders();
        play.run_close(steam, run, online).unwrap();
        assert_eq!(orders(), [("sync", vec![APP.into(), how, 4])]);
    }
}

/// "Same" after a game can be the state from before it, and so can "newer here".
#[test]
fn only_a_state_that_has_changed_shows_that_new_files_were_found() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    for (before, after, found) in [(2, 2, false), (2, 5, true), (5, 5, false)] {
        let mut play = Play::with(Gates {
            play: true,
            read: true,
        });
        world(|w| w.state = before);
        let mut run = open(&mut play, steam).ok().unwrap();
        for _ in 0..2 {
            play.run_down(steam, &mut run, Some(1)).unwrap();
        }
        play.run_close(steam, run, false).unwrap();
        world(|w| w.state = after);
        assert_eq!(play.saved(steam, APP).found, found, "{before} {after}");
        world(|w| w.state = 2);
        let again = play.save_again(steam, APP).unwrap();
        assert_eq!(again == Again::Done, found, "{before} {after}");
    }
}

#[test]
fn an_exit_step_needs_the_rules_from_before_the_start() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let run = open(&mut play, steam).ok().unwrap();
    orders();
    // The user has switched the cloud off.
    world(|w| w.answer = 0);
    let closed = play.run_close(steam, run, true).unwrap();
    assert!(matches!(closed, Closed::Refused(PlayWhy::Folder)) && orders().is_empty());
}

#[test]
fn after_an_error_of_the_cloud_no_order_goes_out() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let run = open(&mut play, steam).ok().unwrap();
    orders();
    play.notice(PlayEvent::Strange { cloud: true });
    let closed = play.run_close(steam, run, true).unwrap();
    assert!(matches!(closed, Closed::Refused(PlayWhy::Crashed)));
    assert!(play.reach(true) == PlayReach::None && orders().is_empty());

    // The same if a call does it.
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let run = open(&mut play, steam).ok().unwrap();
    orders();
    world(|w| w.overrun = "quota");
    assert!(play.cloud_kind(steam, APP).is_err());
    let closed = play.run_close(steam, run, true).unwrap();
    assert!(matches!(closed, Closed::Refused(PlayWhy::Crashed)) && orders().is_empty());

    // Any other error still leaves the exit step.
    world(|w| w.overrun = "");
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let mut run = open(&mut play, steam).ok().unwrap();
    play.run_down(steam, &mut run, Some(1)).unwrap();
    play.run_down(steam, &mut run, Some(1)).unwrap();
    play.notice(PlayEvent::Strange { cloud: false });
    assert_eq!(
        play.prepare(steam, APP, Prepare::Rules).unwrap(),
        Ready::No(PlayWhy::Failed)
    );
    assert!(matches!(
        play.run_close(steam, run, true).unwrap(),
        Closed::Upload
    ));
}

#[test]
fn a_run_that_was_dropped_blocks_the_next_start_of_the_same_game() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    let run = open(&mut play, steam).ok().unwrap();
    assert_eq!(open(&mut play, steam).err(), Some(PlayWhy::Busy));
    drop(run);
    orders();
    assert_eq!(open(&mut play, steam).err(), Some(PlayWhy::Crashed));
    assert!(orders().is_empty());
}

#[test]
fn an_unclear_install_script_is_only_good_if_the_game_has_run_since() {
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 0));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: true,
        read: true,
    });
    // Played at the very second in which the folder was made: not later.
    let ready = play.prepare(steam, APP, Prepare::Script).unwrap();
    assert_eq!(ready, Ready::No(PlayWhy::Script));
    world(|w| w.answer = 1);
    for _ in 0..2 {
        // The number of an app that runs its script is 1 here, so it is another one.
        let ready = play.prepare(steam, APP, Prepare::Script).unwrap();
        assert!(matches!(ready, Ready::Wait | Ready::Done));
    }
    let scripts = seen().iter().filter(|(call, _)| *call == "script").count();
    assert_eq!(scripts, 2);
}

/// The shipped program reads since R-1 of the live tests, and starts nothing until the G tests have
/// passed.
#[test]
fn shut_gates_stop_everything_before_the_core_is_asked() {
    const { assert!(!PROVEN_PLAY && PROVEN_READ) };
    let (_image, calls) = calls();
    world(|w| (w.count, w.answer) = (1, 1));
    let steam = steam(&calls);
    let mut play = Play::with(Gates {
        play: false,
        read: false,
    });
    let facts = play.facts(steam, APP).unwrap();
    assert!(!facts.can && facts.why == PlayWhy::Gate && facts.cloud == Cloud::Unknown);
    for step in [
        Prepare::Rules,
        Prepare::OtherSession,
        Prepare::Ticket,
        Prepare::Binaries,
        Prepare::Script,
        Prepare::Quiet,
    ] {
        let ready = play.prepare(steam, APP, step).unwrap();
        assert_eq!(ready, Ready::No(PlayWhy::Gate));
    }
    assert_eq!(
        play.run_open(steam, APP, 0).unwrap().err(),
        Some(PlayWhy::Gate)
    );
    assert_eq!(
        play.save_again(steam, APP).unwrap(),
        Again::No(PlayWhy::Gate)
    );
    assert!(!play.stop_game(steam, APP));
    assert_eq!(play.cloud_kind(steam, APP).unwrap(), None);
    assert!(!play.settled(steam, APP).unwrap() && !play.watches_saves());
    assert_eq!(play.clash(steam, APP).unwrap(), None);
    assert_eq!(play.saved(steam, APP).judge(Some(1)), Down::Wait);
    assert_eq!(seen(), []);

    // Without the gate for reading nobody could say when a save is safe.
    let mut play = Play::with(Gates {
        play: true,
        read: false,
    });
    let ready = play.prepare(steam, APP, Prepare::Rules).unwrap();
    assert!(ready == Ready::No(PlayWhy::Gate) && !play.watches_saves());
    assert_eq!(seen(), []);

    // With the other gate open, as it is shipped, it only reads.
    let mut play = Play::new();
    let facts = play.facts(steam, APP).unwrap();
    assert!(!facts.can && facts.why == PlayWhy::Gate && facts.cloud == Cloud::Same);
    assert!(play.watches_saves() && play.settled(steam, APP).unwrap());
    assert!(orders().is_empty());
}

/// The slots of the engine and the marks were read out of the DLL file. This only holds the forms
/// of the table together with those of the documentation.
#[test]
fn no_mark_occurs_twice() {
    let mut marks: Vec<u32> = all_methods().flat_map(|method| method.marks).collect();
    marks.sort_unstable();
    marks.dedup();
    assert_eq!(marks.len(), 36);
}
