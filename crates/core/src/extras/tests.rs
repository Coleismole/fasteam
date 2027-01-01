//! The calls of section 10 against a made-up image, whose methods are the functions below. Nothing
//! of Valve's is loaded, and no store of Steam is touched.

use super::*;
use crate::config::{self, CONFIG_CLASS, GET_CONFIG_IFACE};
use crate::goals::{self, Goal, GET_STATS_IFACE, STATS_CLASS};
use crate::library::{APPS_CLASS, MANAGER_CLASS};
use crate::licence::{all_accepted, LicenceState};
use crate::pe::fake::{Class, FakeImage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::time::Duration;

pub const APP: u32 = 2_000_000_070;
const OPEN: Gates = Gates {
    read: true,
    accept: true,
    text: true,
};
pub const PAGES: &str = "store.example/eula/";
pub const PAGE: &str = "https://store.example/eula/70_eula_0";

#[derive(Clone, Default)]
struct FakeGoal {
    id: &'static str,
    achieved: Option<u32>,
    /// The core does not say whether it is achieved.
    unknown: bool,
    hidden: Option<&'static str>,
    name: &'static str,
    text: &'static str,
}

/// What the fake core holds, and what it was asked.
#[derive(Default)]
struct World {
    numbers: HashMap<String, i32>,
    texts: HashMap<String, CString>,
    /// Every call of a setter: store, key and value.
    written: Vec<(i32, String, String)>,
    /// The setters say yes and do nothing.
    forgets: bool,
    /// So many of the next calls of `GetInt` fail. The wrapper then returns 0, not the default.
    failing: usize,
    /// From the next call of `SetInt` on, every call fails.
    breaks: bool,
    null: bool,
    requests: Vec<(u32, u32)>,
    goals: Vec<FakeGoal>,
    /// The last text that was handed out. The next one takes its place, as in the core.
    shared: Vec<u8>,
    dlc: Vec<(u32, u8, &'static str)>,
    overrun: &'static str,
}

thread_local!(static WORLD: RefCell<World> = RefCell::default());

fn world<R>(f: impl FnOnce(&mut World) -> R) -> R {
    WORLD.with_borrow_mut(f)
}

fn string(text: *const c_char) -> String {
    // SAFETY: a C string of the caller.
    unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned()
}

/// Writes `value` to `out`, and one more if this is the method that does so.
fn fill<T: Copy>(call: &'static str, out: *mut T, value: T) {
    // SAFETY: all buffers have thousands of spare bytes.
    unsafe {
        out.write(value);
        if world(|w| w.overrun == call) {
            out.add(1).write(value);
        }
    }
}

fn shared(text: &[u8]) -> *const c_char {
    world(|w| {
        w.shared.fill(b'!');
        w.shared.clear();
        w.shared.reserve(8192);
        w.shared.extend_from_slice(text);
        w.shared.push(0);
        w.shared.as_ptr().cast()
    })
}

extern "system" fn get_int(_: Obj, store: i32, key: *const c_char, or: i32) -> i32 {
    assert_eq!((store, or), (3, -1));
    world(|w| {
        if w.failing > 0 {
            w.failing -= 1;
            return 0;
        }
        *w.numbers.get(&string(key)).unwrap_or(&or)
    })
}
extern "system" fn set_int(_: Obj, store: i32, key: *const c_char, value: i32) -> u8 {
    world(|w| {
        w.written.push((store, string(key), value.to_string()));
        if w.breaks {
            w.failing = usize::MAX;
            return;
        }
        if !w.forgets {
            w.numbers.insert(string(key), value);
        }
    });
    1
}
extern "system" fn get_string(
    _: Obj,
    store: i32,
    key: *const c_char,
    or: *const c_char,
) -> *const c_char {
    assert_eq!((store, string(or).as_str()), (3, ""));
    if world(|w| w.null) {
        return std::ptr::null();
    }
    let text = world(|w| w.texts.get(&string(key)).cloned()).unwrap_or_default();
    shared(text.as_bytes())
}
extern "system" fn set_string(_: Obj, store: i32, key: *const c_char, text: *const c_char) -> u8 {
    world(|w| {
        w.written.push((store, string(key), string(text)));
        if !w.forgets {
            w.texts
                .insert(string(key), CString::new(string(text)).unwrap());
        }
    });
    1
}
extern "system" fn request(_: Obj, app: u32, what: u32) -> u8 {
    world(|w| w.requests.push((app, what)));
    1
}
extern "system" fn number(_: Obj, app: u32) -> i32 {
    assert_eq!(app, APP);
    world(|w| w.goals.len() as i32)
}
extern "system" fn goal_name(_: Obj, app: u32, index: i32) -> *const c_char {
    assert_eq!(app, APP);
    shared(world(|w| w.goals[index as usize].id).as_bytes())
}
fn goal(id: *const c_char) -> FakeGoal {
    let id = string(id);
    world(|w| w.goals.iter().find(|goal| goal.id == id).cloned()).unwrap()
}
extern "system" fn got(_: Obj, _: u32, id: *const c_char, yes: *mut u8, time: *mut u32) -> u8 {
    let FakeGoal {
        achieved, unknown, ..
    } = goal(id);
    fill("achieved", yes, achieved.is_some().into());
    // The core may leave a time behind also if there is none.
    fill("time", time, achieved.unwrap_or(5));
    (!unknown).into()
}
extern "system" fn attribute(
    _: Obj,
    _: u32,
    id: *const c_char,
    key: *const c_char,
    flag: u8,
) -> *const c_char {
    assert_eq!(flag, 0);
    let goal = goal(id);
    match string(key).as_str() {
        "name" => shared(goal.name.as_bytes()),
        "desc" => shared(goal.text.as_bytes()),
        "hidden" => goal
            .hidden
            .map_or(std::ptr::null(), |h| shared(h.as_bytes())),
        other => panic!("{other}"),
    }
}
extern "system" fn dlc_count(_: Obj, app: u32) -> i32 {
    assert_eq!(app, APP);
    world(|w| w.dlc.len() as i32)
}
extern "system" fn dlc_data(
    _: Obj,
    app: u32,
    index: i32,
    id: *mut u32,
    available: *mut u8,
    name: *mut u8,
    size: i32,
) -> u8 {
    assert_eq!((app, size), (APP, NAME_BUFFER as i32));
    let (number, there, text) = world(|w| w.dlc[index as usize]);
    fill("dlc", id, number);
    fill("available", available, 1);
    // SAFETY: the texts of the tests fit.
    unsafe { name.copy_from_nonoverlapping(text.as_ptr(), text.len()) };
    there
}
extern "system" fn dlc_installed(_: Obj, app: u32, dlc: u32) -> u8 {
    assert_eq!(app, APP);
    (dlc % 2).try_into().unwrap()
}

pub fn tables() -> [(&'static str, Vec<(Method, usize)>); 4] {
    let [request_, number_, name_, got_, attribute_] = goals::METHODS;
    let [get_int_, set_int_, get_string_, set_string_] = config::METHODS;
    let [count_, data_] = APPS;
    let [installed_] = MANAGER;
    [
        (
            APPS_CLASS,
            vec![
                (count_, dlc_count as *const () as usize),
                (data_, dlc_data as *const () as usize),
            ],
        ),
        (
            MANAGER_CLASS,
            vec![(installed_, dlc_installed as *const () as usize)],
        ),
        (
            CONFIG_CLASS,
            vec![
                (get_int_, get_int as *const () as usize),
                (set_int_, set_int as *const () as usize),
                (get_string_, get_string as *const () as usize),
                (set_string_, set_string as *const () as usize),
            ],
        ),
        (
            STATS_CLASS,
            vec![
                (request_, request as *const () as usize),
                (number_, number as *const () as usize),
                (name_, goal_name as *const () as usize),
                (got_, got as *const () as usize),
                (attribute_, attribute as *const () as usize),
            ],
        ),
    ]
}

/// What is wrong with the image.
#[derive(Clone, Copy, PartialEq)]
enum Damage {
    None,
    Missing(&'static str),
    Mark(&'static str, usize),
    Class(&'static str),
}

/// The image has to live as long as the result.
fn build(damage: Damage, trust: Trust, gates: Gates) -> (FakeImage, Option<Extras>) {
    let mut fake = FakeImage::new();
    let mut classes = Vec::new();
    for (class, methods) in tables() {
        let named: Vec<(&str, usize)> = methods
            .iter()
            .map(|(method, target)| {
                let gone = damage == Damage::Missing(method.name);
                (if gone { "SomethingElse" } else { method.name }, *target)
            })
            .collect();
        let name = if damage == Damage::Class(class) {
            "IClientOtherMap"
        } else {
            class
        };
        let made: Class = fake.add_class(name, &named);
        for (slot, (method, _)) in methods.iter().enumerate() {
            // SAFETY: the table that was just made.
            let code = unsafe { *((made.vtable + slot * 8) as *const usize) };
            for (n, mark) in method.marks.iter().enumerate() {
                let wrong = damage == Damage::Mark(method.name, n);
                let mark = if wrong { mark ^ 1 } else { *mark };
                fake.put(code + 0x40 + n * 8, &mark.to_le_bytes());
            }
        }
        classes.push(made.obj);
    }
    let image = fake.image().ok().unwrap();
    // SAFETY: the image was made above and is returned with the result.
    let mut extras = unsafe {
        let apps = image.methods_of(classes[0], APPS_CLASS);
        let manager = image.methods_of(classes[1], MANAGER_CLASS);
        Extras::new(
            &image,
            trust,
            (classes[0], &apps),
            (classes[1], &manager),
            [classes[2], classes[3]],
            gates,
        )
    };
    if let Some(extras) = &mut extras {
        extras.set_pages(PAGES);
    }
    (fake, extras)
}

fn extras(gates: Gates) -> (FakeImage, Extras) {
    world(|w| *w = World::default());
    let (fake, extras) = build(Damage::None, Trust::Tested, gates);
    (fake, extras.unwrap())
}

/// The other parts of the core.
struct Around {
    signed_in: bool,
    games: Option<u32>,
    data: HashMap<String, String>,
}

impl Around {
    /// With the licences `(number, id, url, version)`.
    fn new(licences: &[(u32, &str, &str, &str)]) -> Self {
        let mut data = HashMap::new();
        for (n, id, url, version) in licences {
            for (part, text) in [("id", id), ("url", url), ("version", version)] {
                data.insert(format!("common/eulas/{n}/{part}"), (*text).to_owned());
            }
        }
        Self {
            signed_in: true,
            games: Some(0),
            data,
        }
    }
}

impl Known for Around {
    fn signed_in(&self) -> bool {
        self.signed_in
    }
    fn games(&self) -> Option<u32> {
        self.games
    }
    fn text(&self, app: u32, key: &CStr) -> Result<String, CoreError> {
        assert_eq!(app, APP);
        let text = self.data.get(key.to_str().unwrap());
        Ok(text.cloned().unwrap_or_default())
    }
    fn install_state(&self, _: u32) -> Result<Option<u32>, CoreError> {
        unreachable!()
    }
    fn install_dir(&self, _: u32) -> Result<Option<String>, CoreError> {
        unreachable!()
    }
    fn may_remove(&self, _: u32) -> Result<bool, CoreError> {
        unreachable!()
    }
    fn licences_accepted(&self, _: u32) -> Result<bool, CoreError> {
        unreachable!()
    }
    fn last_played(&self, _: u32) -> Result<Option<u32>, CoreError> {
        unreachable!()
    }
}

fn key(name: &str) -> String {
    format!("Software\\Valve\\Steam\\Apps\\{APP}\\{name}")
}

/// For the tests of the whole core.
pub fn reset() {
    world(|w| *w = World::default());
}

pub fn store_of(app: u32, name: &str, value: i32) {
    let key = format!("Software\\Valve\\Steam\\Apps\\{app}\\{name}");
    world(|w| w.numbers.insert(key, value));
}

fn store(name: &str, value: i32) {
    world(|w| w.numbers.insert(key(name), value));
}

fn store_text(text: &[u8]) {
    world(|w| {
        w.texts
            .insert(key("LaunchOptions"), CString::new(text).unwrap())
    });
}

pub fn written() -> Vec<(i32, String, String)> {
    world(|w| std::mem::take(&mut w.written))
}

fn secret(text: &str) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

/// Which items work: reading numbers, accepting, reading the text, writing it, achievements, DLC.
fn items(extras: &Extras) -> [bool; 6] {
    world(|w| *w = World::default());
    let around = Around::new(&[(0, "70_eula_0", PAGE, "1")]);
    store("70_eula_0", 1);
    let read = all_accepted(&extras.licences(&around, APP).unwrap());
    world(|w| w.numbers.clear());
    let accept = extras.accept(&around, APP, "70_eula_0", 1).unwrap().is_ok();
    store_text(b"-a");
    [
        read,
        accept,
        extras.launch_text(APP) == LaunchText::Known(secret("-a")),
        extras
            .set_launch_text(&around, APP, &secret("-b"), false)
            .is_ok(),
        extras.goals(APP, Instant::now()).is_some(),
        extras.dlc(APP).unwrap().is_some(),
    ]
}

#[test]
fn the_shipped_page_reads_and_changes_nothing() {
    // Each gate is opened in a commit of its own, after its live test.
    let gates = Gates::PROVEN;
    assert_eq!([gates.read, gates.accept, gates.text], [true, false, false]);
    let (_image, extras) = extras(gates);
    assert_eq!(items(&extras), [true, false, true, false, true, true]);
    world(|w| assert!(w.written.is_empty()));
}

#[test]
fn a_shut_gate_leaves_nothing_to_call() {
    for bits in 0..8 {
        let [read, accept, text] = [1, 2, 4].map(|bit| bits & bit != 0);
        let (_image, extras) = extras(Gates { read, accept, text });
        let want = [read, read && accept, read, read && text, read, read];
        assert_eq!(items(&extras), want);
        let keys: Vec<String> = written().into_iter().map(|(_, key, _)| key).collect();
        assert_eq!(keys.contains(&key("70_eula_0")), want[1]);
        assert_eq!(keys.contains(&key("LaunchOptions")), want[3]);
    }
}

#[test]
fn a_missing_or_changed_method_switches_off_its_own_item_only() {
    assert!(build(Damage::None, Trust::Compatible, OPEN).1.is_none());
    // Accepting and writing need to read, too.
    let without = |name: &str| match name {
        "GetInt" => [false, false, true, true, true, true],
        "SetInt" => [true, false, true, true, true, true],
        "GetString" => [true, true, false, false, true, true],
        "SetString" => [true, true, true, false, true, true],
        "GetDLCCount" | "BGetDLCDataByIndex" | "IsAppDlcInstalled" => {
            [true, true, true, true, true, false]
        }
        _ => [true, true, true, true, false, true],
    };
    for (class, methods) in tables() {
        for (method, _) in &methods {
            let name = method.name;
            for damage in [
                Damage::Missing(name),
                Damage::Mark(name, 0),
                Damage::Mark(name, 1),
            ] {
                let (_image, extras) = build(damage, Trust::Tested, OPEN);
                assert_eq!(items(&extras.unwrap()), without(name), "{name}");
                // A setter is not even tried if its success could not be seen.
                if name == "GetInt" || name == "GetString" {
                    assert_eq!(written().len(), 1, "{name}");
                }
            }
        }
        let (_image, extras) = build(Damage::Class(class), Trust::Tested, OPEN);
        let want = match class {
            CONFIG_CLASS => [false, false, false, false, true, true],
            STATS_CLASS => without("GetAchievement"),
            _ => without("GetDLCCount"),
        };
        // The methods of the first two are looked up under their class by the caller.
        assert_eq!(items(&extras.unwrap()), want, "{class}");
    }
}

#[test]
fn nothing_dangerous_is_ever_looked_up() {
    const ALL: [&str; 12] = [
        "GetDLCCount",
        "BGetDLCDataByIndex",
        "IsAppDlcInstalled",
        "GetInt",
        "SetInt",
        "GetString",
        "SetString",
        "RequestCurrentStats",
        "GetNumAchievements",
        "GetAchievementName",
        "GetAchievement",
        "GetAchievementDisplayAttribute",
    ];
    // Section 10.
    const NEVER: [&str; 12] = [
        "SetAchievement",
        "ClearAchievement",
        "StoreStats",
        "ResetAllStats",
        "IndicateAchievementProgress",
        "UploadLeaderboardScore",
        "SetDlcEnabled",
        "SetActiveBeta",
        "CheckBetaPassword",
        "BHasCachedCredentials",
        "SetAccountNameForCachedCredentialLogin",
        "DestroyCachedCredentials",
    ];
    let names: Vec<&str> = tables()
        .iter()
        .flat_map(|(_, methods)| methods.iter().map(|(method, _)| method.name))
        .collect();
    assert_eq!(names, ALL);

    // The table above is ours. This is what the code can look up.
    const SOURCES: [&str; 5] = [
        include_str!("../extras.rs"),
        include_str!("../config.rs"),
        include_str!("../goals.rs"),
        include_str!("../licence.rs"),
        include_str!("../json.rs"),
    ];
    let mut made = Vec::new();
    for source in SOURCES {
        for (at, _) in source.match_indices("of(") {
            let word = source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            if !word {
                let name = source[at + 3..].trim_start().strip_prefix('"');
                made.push(name.and_then(|name| name.split('"').next()).unwrap());
            }
        }
        // The other ways to make one.
        for other in ["Method {", "filling("] {
            assert!(!source.contains(other), "{other}");
        }
        for never in NEVER {
            assert!(!source.contains(never), "{never}");
        }
    }
    assert_eq!(made, ALL);
    assert_eq!((GET_CONFIG_IFACE, GET_STATS_IFACE), (44, 21));
}

#[test]
fn state_of_a_licence() {
    use LicenceState::{Accepted, InSteam, Open};
    let (_image, extras) = extras(OPEN);
    let state = |entry: (u32, &str, &str, &str)| {
        let all = extras.licences(&Around::new(&[entry]), APP).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all_accepted(&all), all[0].state == Accepted);
        all[0].state
    };
    let id = "70_eula_0";
    // Not asked yet, an older version, this one, a newer one.
    assert_eq!(state((0, id, PAGE, "3")), Open);
    for (stored, want) in [(0, Open), (2, Open), (3, Accepted), (4, Accepted)] {
        store(id, stored);
        assert_eq!(state((0, id, PAGE, "3")), want, "{stored}");
    }
    // No version is version 0, and then the older form counts too.
    world(|w| w.numbers.clear());
    assert_eq!(state((4, id, PAGE, "")), Open);
    store("ViewedLaunchEULA", 0);
    assert_eq!(state((4, id, PAGE, "")), Open);
    store("ViewedLaunchEULA", 1);
    assert_eq!(state((4, id, PAGE, "")), Accepted);
    assert_eq!(state((4, id, PAGE, "1")), Open);
    // What we do not know cannot be accepted here.
    assert_eq!(state((0, id, "https://example.com/", "1")), InSteam);
    assert_eq!(state((0, id, PAGE, "x")), InSteam);
    assert_eq!(state((0, "", PAGE, "1")), InSteam);
    store("LaunchOptions", 9);
    assert_eq!(state((0, "LaunchOptions", PAGE, "1")), InSteam);
    assert!(written().is_empty());
}

#[test]
fn a_failed_call_is_not_version_0() {
    let (_image, extras) = extras(OPEN);
    let id = "70_eula_0";
    for version in ["", "0"] {
        let mut around = Around::new(&[(0, id, PAGE, version)]);
        let state = |around: &Around| extras.licences(around, APP).unwrap()[0].state;
        // All calls fail, or only the first.
        for failing in [usize::MAX, 1] {
            world(|w| w.failing = failing);
            assert_eq!(state(&around), LicenceState::InSteam);
            world(|w| w.failing = failing);
            let accepted = extras.accept(&around, APP, id, 0).unwrap();
            assert_eq!(accepted, Err(PlayWhy::Licence));
        }
        assert!(written().is_empty());

        // It breaks while it is accepted.
        world(|w| (w.failing, w.breaks) = (0, true));
        let accepted = extras.accept(&around, APP, id, 0).unwrap();
        assert_eq!(accepted, Err(PlayWhy::Failed));
        assert_eq!(written().len(), 1);

        // A real 0 counts, but not for somebody who is signed out.
        world(|w| (w.failing, w.breaks) = (0, false));
        assert_eq!(extras.accept(&around, APP, id, 0).unwrap(), Ok(()));
        assert_eq!(state(&around), LicenceState::Accepted);
        around.signed_in = false;
        assert_eq!(state(&around), LicenceState::InSteam);
        world(|w| w.numbers.clear());
        written();
    }
}

#[test]
fn a_list_of_licences() {
    let (_image, extras) = extras(OPEN);
    let read = |around: &Around| extras.licences(around, APP).unwrap();
    assert!(read(&Around::new(&[])).is_empty() && !all_accepted(&[]));
    // A version alone is no licence. The older form is only for the first one.
    store("ViewedLaunchEULA", 1);
    let around = Around::new(&[
        (0, "", "", "7"),
        (2, "a_0", PAGE, "0"),
        (3, "a_1", PAGE, ""),
    ]);
    let all = read(&around);
    let states: Vec<LicenceState> = all.iter().map(|licence| licence.state).collect();
    assert_eq!(states, [LicenceState::Accepted, LicenceState::InSteam]);
    assert!(!all_accepted(&all));
    store("a_1", 0);
    assert!(all_accepted(&read(&around)));

    // Ten fit. An eleventh cannot be shown, but it counts.
    let ids: Vec<String> = (0..11).map(|n| format!("b_{n}")).collect();
    let entries: Vec<(u32, &str, &str, &str)> = (0..)
        .zip(&ids)
        .map(|(n, id)| (n, id.as_str(), PAGE, "1"))
        .collect();
    for id in &ids {
        store(id, 1);
    }
    assert!(all_accepted(&read(&Around::new(&entries[..10]))));
    let all = read(&Around::new(&entries));
    assert!(all.len() == 10 && !all_accepted(&all));
}

#[test]
fn accepting_a_licence() {
    let (_image, extras) = extras(OPEN);
    let id = "70_eula_0";
    let mut around = Around::new(&[(0, id, PAGE, "3"), (1, "70_eula_1", "", "1")]);
    let accept = |around: &Around, id, version| extras.accept(around, APP, id, version).unwrap();
    // Another version, another id, one that only Steam can show.
    for (id, version) in [(id, 2), (id, 4), (id, -1), ("70_eula_2", 3), ("", 0)] {
        assert_eq!(accept(&around, id, version), Err(PlayWhy::Failed));
    }
    assert_eq!(accept(&around, "70_eula_1", 1), Err(PlayWhy::Licence));
    around.signed_in = false;
    assert_eq!(accept(&around, id, 3), Err(PlayWhy::SignedOut));
    around.signed_in = true;
    assert!(written().is_empty());

    world(|w| w.forgets = true);
    assert_eq!(accept(&around, id, 3), Err(PlayWhy::Failed));
    world(|w| w.forgets = false);
    assert_eq!(written().len(), 1);
    assert_eq!(accept(&around, id, 3), Ok(()));
    assert_eq!(written(), [(3, key(id), "3".to_owned())]);
    // Once is enough, and a newer one is never taken back.
    assert_eq!(accept(&around, id, 3), Ok(()));
    store(id, 5);
    assert_eq!(accept(&around, id, 3), Ok(()));
    assert!(written().is_empty());
}

#[test]
fn the_launch_text_as_it_is() {
    let (_image, extras) = extras(OPEN);
    let text = || extras.launch_text(APP);
    let known = |text: &str| LaunchText::Known(secret(text));
    let shown = |text: &str| LaunchText::OnlyShown(secret(text));
    assert_eq!(text(), known(""));
    store_text("+connect \u{E4} %command%".as_bytes());
    assert_eq!(text(), known("+connect \u{E4} %command%"));
    store_text("a".repeat(1024).as_bytes());
    assert_eq!(text(), known(&"a".repeat(1024)));
    store_text("a".repeat(1025).as_bytes());
    assert_eq!(text(), shown(&"a".repeat(1024)));
    store_text(("a".repeat(1023) + "\u{E4}b").as_bytes());
    assert_eq!(text(), shown(&"a".repeat(1023)));
    store_text(b"a\nb");
    assert_eq!(text(), shown("ab"));
    store_text("a\u{202E}b".as_bytes());
    assert_eq!(text(), shown("ab"));
    store_text(b"a\xFFb");
    assert_eq!(text(), shown("a\u{FFFD}b"));
    world(|w| w.null = true);
    assert_eq!(text(), LaunchText::Unknown);
    assert_eq!(extras.launch_text(0), LaunchText::Unknown);
    assert!(!format!("{:?}", known("-secret")).contains("secret"));
}

#[test]
fn writing_the_launch_text() {
    let (_image, extras) = extras(OPEN);
    let mut around = Around::new(&[]);
    let set = |around: &Around, text: &str, run_open| {
        extras.set_launch_text(around, APP, &secret(text), run_open)
    };
    store_text(b"-old");
    assert_eq!(set(&around, "-new", true), Err(PlayWhy::Busy));
    for games in [None, Some(1)] {
        around.games = games;
        assert_eq!(set(&around, "-new", false), Err(PlayWhy::GameRuns));
    }
    around.games = Some(0);
    around.signed_in = false;
    assert_eq!(set(&around, "-new", false), Err(PlayWhy::SignedOut));
    around.signed_in = true;
    for bad in [&"a".repeat(1025), "a\nb", "a\0b", "\u{202E}"] {
        assert_eq!(set(&around, bad, false), Err(PlayWhy::Failed));
    }
    let broken = Secret::from_vec(vec![b'a', 0xFF]);
    let failed = extras.set_launch_text(&around, APP, &broken, false);
    assert_eq!(failed, Err(PlayWhy::Failed));
    let nobody = extras.set_launch_text(&around, 0, &secret("a"), false);
    assert_eq!(nobody, Err(PlayWhy::Unsupported));
    // Nothing to do.
    assert_eq!(set(&around, "-old", false), Ok(()));
    // A text that cannot be changed here stays.
    for strange in [&b"a\nb"[..], &[b'a'; 1025]] {
        store_text(strange);
        assert_eq!(set(&around, "-new", false), Err(PlayWhy::Unsupported));
    }
    store_text(b"-old");
    world(|w| w.null = true);
    assert_eq!(set(&around, "-new", false), Err(PlayWhy::Unsupported));
    world(|w| w.null = false);
    assert!(written().is_empty());

    world(|w| w.forgets = true);
    assert_eq!(set(&around, "-new", false), Err(PlayWhy::Failed));
    world(|w| w.forgets = false);
    written();
    for text in ["-new \u{E4}", &"a".repeat(1024), ""] {
        assert_eq!(set(&around, text, false), Ok(()));
        let want = (3, key("LaunchOptions"), text.to_owned());
        assert_eq!(written(), [want]);
    }
}

/// All that come until the last one, and how many looks that took.
fn walk(extras: &Extras) -> (Vec<Goal>, usize) {
    let now = Instant::now();
    let mut walk = extras.goals(APP, now).unwrap();
    let mut all = Vec::new();
    for looks in 1.. {
        match extras.look(&mut walk, now).unwrap() {
            Look::Some { goals, last } => {
                all.extend(goals);
                if last {
                    return (all, looks);
                }
            }
            _ => panic!("nothing there"),
        }
    }
    unreachable!()
}

#[test]
fn achievements() {
    let (_image, extras) = extras(OPEN);
    let goal = |id, achieved, hidden| FakeGoal {
        id,
        achieved,
        hidden,
        name: "A\u{202E}\nb",
        text: "Do it",
        ..FakeGoal::default()
    };
    world(|w| {
        w.goals = vec![
            goal("open", None, Some("0")),
            goal("done", Some(1_700_000_000), Some("")),
            goal("secret", None, Some("1")),
            goal("found", Some(7), Some("1")),
            goal("unknown", None, None),
            goal("", None, Some("0")),
        ];
    });
    let (all, looks) = walk(&extras);
    assert_eq!(world(|w| std::mem::take(&mut w.requests)), [(APP, 3)]);
    let seen: Vec<_> = all
        .iter()
        .map(|g| {
            (
                g.achieved,
                g.hidden,
                g.time,
                g.name.as_str(),
                g.text.as_str(),
            )
        })
        .collect();
    let want = [
        (false, false, 0, "Ab", "Do it"),
        (true, false, 1_700_000_000, "Ab", "Do it"),
        (false, true, 0, "", ""),
        (true, true, 7, "Ab", "Do it"),
        (false, true, 0, "", ""),
    ];
    assert_eq!((&seen[..], looks), (&want[..], 1));
}

#[test]
fn many_achievements_and_long_texts() {
    let (_image, extras) = extras(OPEN);
    let long: &'static str = "\u{E4}".repeat(3000).leak();
    world(|w| {
        w.goals = (0..1200)
            .map(|n| FakeGoal {
                id: format!("goal{n}").leak(),
                hidden: Some("0"),
                name: long,
                text: long,
                ..FakeGoal::default()
            })
            .collect();
    });
    let (all, looks) = walk(&extras);
    assert_eq!((all.len(), looks), (1000, 20));
    assert!(all
        .iter()
        .all(|g| g.name == long[..128] && g.text == long[..254]));
}

#[test]
fn achievements_that_come_late_or_never() {
    let (_image, extras) = extras(OPEN);
    let start = Instant::now();
    let mut goals = extras.goals(APP, start).unwrap();
    let after = |ms| start + Duration::from_millis(ms);
    for ms in [0, 9_999] {
        assert!(matches!(
            extras.look(&mut goals, after(ms)).unwrap(),
            Look::Wait
        ));
    }
    let nothing = extras.look(&mut goals, after(10_000)).unwrap();
    assert!(matches!(nothing, Look::Nothing));
    world(|w| {
        w.goals = vec![FakeGoal {
            id: "a",
            ..FakeGoal::default()
        }]
    });
    for overrun in ["achieved", "time"] {
        world(|w| w.overrun = overrun);
        let mut goals = extras.goals(APP, start).unwrap();
        assert!(extras.look(&mut goals, start).is_err(), "{overrun}");
    }
    assert!(extras.goals(0, start).is_none());
}

#[test]
fn an_achievement_that_the_core_does_not_know_is_left_out() {
    let (_image, extras) = extras(OPEN);
    let start = Instant::now();
    let after = |ms| start + Duration::from_millis(ms);
    let goal = |id, unknown| FakeGoal {
        id,
        unknown,
        hidden: Some("0"),
        name: id,
        ..FakeGoal::default()
    };
    world(|w| w.goals = vec![goal("a", true), goal("b", true)]);
    let mut goals = extras.goals(APP, start).unwrap();
    let mut look = |ms| extras.look(&mut goals, after(ms)).unwrap();
    assert!(matches!(look(0), Look::Wait));
    assert!(matches!(look(9_999), Look::Wait));
    assert!(matches!(look(10_000), Look::Nothing));
    // It starts with the first one again once there is an answer.
    world(|w| w.goals[0].unknown = false);
    let Look::Some { goals, last } = look(9_999) else {
        panic!("nothing there")
    };
    assert!(last && goals.len() == 1 && goals[0].name == "a");
}

#[test]
fn dlc() {
    let (_image, extras) = extras(OPEN);
    let read = || extras.dlc(APP).unwrap().unwrap();
    assert!(read().is_empty() && extras.dlc(0).unwrap().is_none());
    world(|w| {
        w.dlc = vec![
            (11, 1, "A\u{202E}b"),
            (12, 1, ""),
            (13, 0, "no"),
            (0, 1, "no"),
        ]
    });
    let seen: Vec<_> = read()
        .into_iter()
        .map(|dlc| (dlc.id, dlc.installed, dlc.name))
        .collect();
    assert_eq!(seen, [(11, true, "Ab".into()), (12, false, String::new())]);
    world(|w| w.dlc = vec![(11, 1, "a"); 600]);
    assert_eq!(read().len(), 512);
    for overrun in ["dlc", "available"] {
        world(|w| w.overrun = overrun);
        assert!(extras.dlc(APP).is_err(), "{overrun}");
    }
}
