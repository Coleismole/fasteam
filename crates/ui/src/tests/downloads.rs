//! The tab Downloads, the page of a game and the questions. The host is made up here.

use hushwisp_ipc::{
    Act, AppInfo, Downloads as Picture, Entry, Folder as Place, Part, Reach, Run, Step, Watch, Why,
    CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, LIMIT_OF_STEAM, PARTLY,
};

use slint::LogicalPosition;

use super::*;

const GB: u64 = 1 << 30;
const PLACE: &str = r"X:\Made Up\steamapps\common\Amber Orchard";
const LEAVE: &str =
    "There are unfinished downloads. They stop now, and Steam or hushwisp can continue them later.";
const ALL: u8 = CAN_INSTALL | CAN_UPDATE | CAN_VERIFY | CAN_UNINSTALL;

fn job(id: u32, act: Act, step: Step) -> Entry {
    Entry {
        id,
        act,
        step,
        part: Part::Download,
        why: Why::None,
        code: 0,
        done: 0,
        total: 0,
    }
}

fn running(id: u32, percent: u64) -> Entry {
    Entry {
        done: (8 * GB * percent).div_ceil(100),
        total: 8 * GB,
        ..job(id, Act::Update, Step::Running)
    }
}

fn picture(run: Run, entries: Vec<Entry>) -> Picture {
    Picture {
        reach: Reach::Change,
        run,
        held: false,
        rate: 13_002_342,
        limit_kbps: LIMIT_OF_STEAM,
        entries,
    }
}

pub fn no_job() -> Picture {
    picture(Run::Idle, Vec::new())
}

fn places() -> Vec<Place> {
    let place = |index, usable, free, path: &str| Place {
        index,
        usable,
        free,
        total: 931 * GB,
        path: path.to_owned(),
    };
    vec![
        place(0, true, 40 * GB, r"C:\Program Files (x86)\Steam"),
        place(1, true, 512 * GB, r"X:\Made Up"),
        place(3, false, 0, r"Y:\Gone"),
    ]
}

fn info(id: u32, flags: u8, can: u8) -> AppInfo {
    AppInfo {
        id,
        flags: INSTALL_KNOWN | flags,
        can,
        why: Why::None,
        needed: 9 * GB,
        on_disk: 12 * GB,
        path: PLACE.to_owned(),
    }
}

impl Test {
    fn picture(&self, run: Run, entries: Vec<Entry>) {
        self.event(Event::Downloads(picture(run, entries)));
    }

    fn info(&self, info: AppInfo) {
        self.event(Event::App(info));
    }

    /// Opens the page of an app, wherever the window is.
    fn open(&self, id: u32) {
        self.app.window.global::<Main>().set_tab(Tab::Games);
        self.settle();
        let page = &self.app.window.global::<Game>();
        if page.get_open() {
            page.invoke_back();
        }
        let name = self.app.games.name(id).unwrap();
        let row = self.rows().iter().position(|n| *n == name).unwrap();
        let library = self.app.window.global::<Library>();
        library.invoke_select(row as i32);
        library.invoke_open();
        self.settle();
        assert!(page.get_open());
    }

    fn page_open(&self) -> bool {
        self.app.window.global::<Game>().get_open()
    }

    fn asks(&self) -> bool {
        self.app.window.global::<Ask>().get_open()
    }

    /// The changes that were sent since the last call, without their request numbers.
    fn changes(&self) -> Vec<(&'static str, u32, u32)> {
        let msgs = self.sent().into_iter();
        msgs.filter_map(|msg| match msg {
            UiMsg::Change { act, app, arg, .. } => Some((act.code(), app, arg)),
            _ => None,
        })
        .collect()
    }

    /// Answers the last request.
    fn done(&self, why: Why) {
        let request = self.app.content.borrow().last_request();
        self.event(Event::Done {
            request,
            why,
            code: 0,
        });
    }

    /// Without those of a game page that are always there.
    fn buttons(&self) -> Vec<String> {
        let mut buttons = self.labels(AccessibleRole::Button);
        buttons.retain(|label| label != "Store page" && label != "Workshop");
        buttons.retain(|label| !label.starts_with("Show "));
        buttons
    }

    fn enabled(&self, label: &str) -> bool {
        self.button(label).accessible_enabled() == Some(true)
    }

    fn items(&self) -> Vec<String> {
        self.labels(AccessibleRole::ListItem)
    }

    fn has_item(&self, label: &str) -> bool {
        self.items().iter().any(|item| item == label)
    }
}

/// A signed-in window with the made-up games of `variety`, folders and no job.
fn start(name: &str) -> Test {
    let test = Test::new(name);
    test.library(variety());
    test.picture(Run::Idle, Vec::new());
    test.event(Event::Folders(places()));
    test.sent();
    test
}

// ---- pictures, in the order of `views` ----

pub fn plain_game(t: &Test) {
    // The view before this one has lost the connection.
    t.ready(Logon::In);
    t.stage(Stage::In);
    t.picture(Run::Idle, Vec::new());
    t.event(Event::Folders(places()));
    t.open(3);
    t.info(AppInfo {
        path: String::new(),
        why: Why::Eula,
        ..info(3, 0, 0)
    });
}

pub fn installed_game(t: &Test) {
    let id = 2;
    t.open(id);
    t.info(AppInfo {
        path: format!(
            r"X:\Made Up\steamapps\common\{}",
            "AFolderNameWithoutAnySpaces".repeat(6)
        ),
        ..info(
            id,
            INSTALLED | UPDATE_NEEDED,
            CAN_UPDATE | CAN_VERIFY | CAN_UNINSTALL,
        )
    });
}

pub fn ask_install(t: &Test) {
    t.open(3);
    t.info(AppInfo {
        path: String::new(),
        ..info(3, 0, CAN_INSTALL)
    });
    t.click(&t.button("Install"));
}

pub fn game_with_job(t: &Test) {
    t.open(1);
    t.info(info(1, INSTALLED | UPDATE_NEEDED, CAN_UPDATE));
    t.picture(Run::Running, vec![running(1, 15)]);
}

pub fn all_jobs(t: &Test) {
    t.control("3");
    t.event(Event::RowState {
        id: 5,
        flags: INSTALL_KNOWN | PARTLY,
    });
    let failed = Entry {
        why: Why::Steam,
        code: 12,
        ..job(6, Act::Install, Step::Failed)
    };
    t.picture(
        Run::Running,
        vec![
            running(1, 15),
            job(3, Act::Install, Step::Waiting),
            job(228_980, Act::Update, Step::Waiting),
            failed,
        ],
    );
}

pub fn refused(t: &Test) {
    t.click(&t.button("Update all"));
    t.done(Why::Eula);
    t.done(Why::Files);
}

pub fn end_of_list(t: &Test) {
    t.press(Key::Escape);
    (0..6).for_each(|_| t.press(Key::PageDown));
}

pub fn held(t: &Test) {
    (0..6).for_each(|_| t.press(Key::PageUp));
    t.event(Event::Downloads(Picture {
        held: true,
        ..picture(
            Run::Paused,
            vec![Entry {
                step: Step::Paused,
                ..running(1, 40)
            }],
        )
    }));
}

pub fn empty(t: &Test) {
    for id in [1, 2, 5] {
        t.event(Event::RowState {
            id,
            flags: INSTALL_KNOWN | INSTALLED,
        });
    }
    t.picture(Run::Idle, Vec::new());
}

pub fn no_core(t: &Test) {
    t.event(Event::Downloads(Picture {
        reach: Reach::None,
        ..picture(Run::Idle, Vec::new())
    }));
}

pub fn ask_quit(t: &Test) {
    t.picture(Run::Running, vec![running(1, 15)]);
    t.click(&t.button("Quit"));
    assert!(t.has_text(LEAVE));
}

// ---- game page ----

#[test]
fn a_page_opens_and_closes_where_the_list_was() {
    let mut test = Test::new("page-place");
    test.resize(SMALL, 1.0);
    test.library(many(300));
    test.picture(Run::Idle, Vec::new());
    let place = || {
        let items = test.with_role(AccessibleRole::ListItem);
        let of = |i: &ElementHandle| (i.accessible_item_index(), i.absolute_position().y as i32);
        items.iter().map(of).collect::<Vec<_>>()
    };
    test.press(Key::End);
    (0..40).for_each(|_| test.press(Key::UpArrow));
    let before = place();
    let current = test.app.window.global::<Library>().get_current();
    test.sent();

    for key in [Key::Escape, Key::Return] {
        // Enter opens it. Escape and the button Back, which has the focus, close it.
        test.press(Key::Return);
        assert!(test.page_open());
        assert!(matches!(test.sent()[..], [UiMsg::Watch(Watch::App(_))]));
        test.press(key);
        assert!(!test.page_open());
        assert!(test.sent() == [UiMsg::Watch(Watch::Nothing)]);
        assert_eq!(place(), before);
        assert_eq!(test.app.window.global::<Library>().get_current(), current);
    }
    test.click(&test.button("Details"));
    assert!(test.page_open());
    // Another tab and back shows it again.
    test.control("5");
    assert!(test.sent().last() == Some(&UiMsg::Watch(Watch::Nothing)));
    test.control("1");
    assert!(test.page_open());
    assert!(matches!(test.sent()[..], [UiMsg::Watch(Watch::App(_))]));
    // The search belongs to the list.
    test.control("f");
    assert!(!test.page_open());
    test.write("game 7");
    assert_eq!(test.rows()[0], "Made-up Game 7");
}

#[test]
fn a_double_click_opens_a_page() {
    let test = start("double");
    let row = test.with_role(AccessibleRole::ListItem)[1].clone();
    row.mock_single_click(PointerEventButton::Left);
    assert!(!test.page_open());
    row.mock_single_click(PointerEventButton::Left);
    test.settle();
    assert!(test.page_open());
}

#[test]
fn buttons_follow_what_the_host_allows() {
    let test = start("can");
    test.open(1);
    assert_eq!(test.buttons(), ["Back"], "nothing is known yet");
    for (can, flags, want) in [
        (CAN_INSTALL, 0, vec!["Back", "Install"]),
        (CAN_UPDATE, PARTLY, vec!["Back", "Continue"]),
        (CAN_UPDATE, INSTALLED, vec!["Back", "Update"]),
        (
            CAN_VERIFY | CAN_UNINSTALL,
            INSTALLED,
            vec!["Back", "Verify files", "Uninstall"],
        ),
        (0, INSTALLED, vec!["Back"]),
    ] {
        test.info(info(1, flags, can));
        assert_eq!(test.buttons(), want);
    }
    assert!(test.has_text("Steam does not allow this at the moment."));
    test.info(AppInfo {
        why: Why::Files,
        ..info(1, INSTALLED, CAN_VERIFY)
    });
    assert!(test.has_text(&text::why(Why::Files, 0)));
    assert!(test.has_text("Size on disk: 12.0 GB"));
    assert!(test.has_text(&format!("Folder: {PLACE}")));
    // Of another app: not for this page.
    test.info(info(3, 0, ALL));
    assert_eq!(test.buttons(), ["Back"]);
}

#[test]
fn no_uninstall_without_a_name_and_the_whole_folder() {
    let test = Test::new("unnamed");
    let mut table = TableBuilder::default();
    table.push(&row(1, "Alpha"));
    table.push(&row(2, ""));
    test.library(table.finish(0, 0));
    test.picture(Run::Idle, Vec::new());
    for path in ["", r"...ade Up\steamapps\common\Alpha"] {
        test.open(1);
        test.info(AppInfo {
            path: path.to_owned(),
            ..info(1, INSTALLED, ALL)
        });
        assert!(!test.buttons().iter().any(|b| b == "Uninstall"), "{path}");
        assert!(test.has_text(&text::why(Why::Folder, 0)));
    }
    test.app.window.global::<Library>().invoke_select(1);
    test.app.window.global::<Library>().invoke_open();
    test.settle();
    test.info(info(2, INSTALLED, ALL));
    assert!(test.buttons().iter().any(|b| b == "Verify files"));
    assert!(!test.buttons().iter().any(|b| b == "Uninstall"));
    // Not even if something calls it.
    test.app.window.global::<Game>().invoke_uninstall();
    test.settle();
    assert!(!test.asks());
}

#[test]
fn uninstall_asks_and_enter_does_not_delete() {
    let test = start("uninstall");
    test.open(1);
    test.info(info(1, INSTALLED, ALL));
    let question = format!(
        "Uninstall Amber Orchard? This deletes the game's files in {PLACE}. Saves, mods and \
         Workshop content can be lost. Steam also runs the game's own uninstall program, if it \
         has one."
    );
    for key in [Key::Return, Key::Space, Key::Escape] {
        test.click(&test.button("Uninstall"));
        assert!(test.asks());
        assert!(test.has_text(&question));
        assert_eq!(test.buttons(), ["Back", "Uninstall", "Cancel"]);
        // Cancel has the focus.
        test.press(key);
        assert!(!test.asks(), "{key:?}");
        assert!(test.page_open());
        assert!(test.changes().is_empty());
    }
    // Only if the user goes there.
    test.click(&test.button("Uninstall"));
    test.press(Key::Backtab);
    test.press(Key::Return);
    assert_eq!(test.changes(), [("uninstall", 1, 0)]);
    assert!(!test.asks());
    // No second one before the answer.
    assert!(!test.enabled("Uninstall"));
    test.done(Why::GameRuns);
    assert!(test.enabled("Uninstall"));
    assert!(test.has_text("Close the running game first."));
    let text = test.find(AccessibleRole::Text, "Close the running game first.");
    let live = text.unwrap().accessible_live_region();
    assert_eq!(live, Some(AccessibleLiveness::Polite));
    // And Sign out was never locked.
    assert!(!test.app.state.borrow().busy);
}

#[test]
fn a_question_closes_when_its_app_changes() {
    let test = start("stale");
    let first = info(1, INSTALLED, ALL);
    let ask = |label| {
        test.open(1);
        test.info(first.clone());
        test.click(&test.button(label));
        assert!(test.asks());
        // Nothing has changed.
        test.info(first.clone());
        test.event(Event::Folders(places()));
        assert!(test.asks());
    };
    let elsewhere = AppInfo {
        path: format!("{PLACE} 2"),
        ..first.clone()
    };
    let updated = info(1, INSTALLED | UPDATE_NEEDED, ALL);
    let shut = info(1, INSTALLED, 0);
    for change in [elsewhere, updated, shut] {
        for label in ["Uninstall", "Verify files", "Install"] {
            ask(label);
            test.info(change.clone());
            assert!(!test.asks());
        }
    }
    // Its row is sometimes faster than the description. What is said again is no change.
    let row = |flags| Event::RowState {
        id: 1,
        flags: INSTALL_KNOWN | flags,
    };
    for flags in [0, INSTALLED | UPDATE_NEEDED] {
        for label in ["Uninstall", "Verify files", "Install"] {
            ask(label);
            test.event(row(INSTALLED));
            assert!(test.asks());
            test.event(row(flags));
            assert!(!test.asks(), "{label} {flags}");
        }
    }
    // The same in a new library, but not if only the playtime is new.
    let library = |flags| {
        let mut table = TableBuilder::default();
        table.push(&Row {
            flags,
            ..super::row(1, "Amber Orchard")
        });
        test.event(Event::Library(Box::new(table.finish(0, 0))));
    };
    ask("Uninstall");
    library(INSTALL_KNOWN | INSTALLED);
    assert!(test.asks());
    library(ALL_KNOWN | INSTALLED | UPDATE_NEEDED);
    assert!(!test.asks());
    test.library(variety());
    ask("Uninstall");
    test.picture(Run::Running, vec![running(1, 1)]);
    assert!(!test.asks());
    test.picture(Run::Idle, Vec::new());
    ask("Uninstall");
    test.control("3");
    assert!(!test.asks());
    ask("Uninstall");
    test.event(Event::Library(Box::new(many(0))));
    assert!(!test.asks() && !test.page_open());
    test.library(variety());
    ask("Uninstall");
    test.stage(Stage::Out);
    assert!(!test.asks() && !test.page_open());
    assert!(test.changes().is_empty());
}

#[test]
fn install_goes_to_the_chosen_folder() {
    let test = start("install");
    test.open(3);
    test.info(info(3, 0, CAN_INSTALL));
    test.click(&test.button("Install"));
    let folder = test.find(AccessibleRole::Combobox, "Folder").unwrap();
    // The one with the most free space, and none that cannot be used.
    assert_eq!(folder.accessible_value().as_deref(), Some(r"X:\Made Up"));
    assert!(test.has_text(
        "Install Copper Tide 2? Files that are already in the game's folder can be replaced."
    ));
    assert!(test.has_text("Needs 9.0 GB. Free: 512.0 GB."));
    test.click(&folder);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    assert!(test.has_text("Needs 9.0 GB. Free: 40.0 GB."));
    // New numbers do not move the choice.
    let mut now = places();
    now[0].free = 700 * GB;
    test.event(Event::Folders(now));
    assert!(test.has_text("Needs 9.0 GB. Free: 700.0 GB."));
    test.click(&test.button("Install"));
    assert_eq!(test.changes(), [("install", 3, 0)]);
    test.done(Why::None);

    test.click(&test.button("Install"));
    test.event(Event::Folders(places()[..1].to_vec()));
    assert!(!test.asks(), "the folder is gone");
    test.event(Event::Folders(places()[2..].to_vec()));
    test.click(&test.button("Install"));
    assert!(!test.asks());
    assert!(test.has_text(&text::why(Why::Folder, 0)));
    assert!(test.changes().is_empty());
}

#[test]
fn a_page_with_buttons_does_not_say_that_nothing_is_allowed() {
    let test = start("allowed");
    test.open(1);
    let flags = INSTALLED | UPDATE_NEEDED;
    let with = |can| AppInfo {
        why: Why::State,
        ..info(1, flags, can)
    };
    test.info(with(CAN_UPDATE | CAN_VERIFY));
    assert!(!test.has_text("Steam does not allow this at the moment."));
    test.info(with(0));
    assert!(test.has_text("Steam does not allow this at the moment."));
}

#[test]
fn verify_asks_and_update_does_not() {
    let test = start("verify");
    test.open(1);
    test.info(info(1, INSTALLED | UPDATE_NEEDED, CAN_UPDATE | CAN_VERIFY));
    test.click(&test.button("Verify files"));
    assert!(test.has_text(
        "Check the files of Amber Orchard? Changed or missing files are downloaded again. Mods \
         can be lost."
    ));
    test.click(&test.button("Verify"));
    assert_eq!(test.changes(), [("verify", 1, 0)]);
    test.done(Why::None);
    test.click(&test.button("Update"));
    test.press(Key::Return);
    assert_eq!(test.changes(), [("update", 1, 0)], "sent twice");
}

#[test]
fn a_page_shows_its_job() {
    let test = start("page-job");
    test.open(1);
    test.info(info(
        1,
        INSTALLED | UPDATE_NEEDED,
        CAN_UPDATE | CAN_UNINSTALL,
    ));
    test.click(&test.button("Uninstall"));
    test.picture(Run::Running, vec![running(1, 15)]);
    assert_eq!(test.buttons(), ["Back", "Pause", "Remove from queue"]);
    assert!(test.has_text("Amber Orchard, downloading, 15 percent"));
    assert!(test.has_text("State: Downloading"));
    // The button with the focus is gone, but the keys still work.
    test.press(Key::Escape);
    assert!(!test.page_open());
    test.open(1);
    test.info(info(1, INSTALLED | UPDATE_NEEDED, CAN_UPDATE));

    test.click(&test.button("Pause"));
    assert_eq!(test.changes(), [("pause", 0, 0)]);
    test.done(Why::None);
    let paused = Entry {
        step: Step::Paused,
        ..running(1, 15)
    };
    test.picture(Run::Paused, vec![paused]);
    test.click(&test.button("Resume"));
    assert_eq!(test.changes(), [("resume", 0, 0)]);
    test.done(Why::None);

    test.picture(Run::Running, vec![running(1, 20)]);
    test.click(&test.button("Remove from queue"));
    assert!(test.has_text(
        "Stop Amber Orchard? What was downloaded stays on the disk. Steam may finish it later."
    ));
    test.press(Key::Return);
    assert!(test.changes().is_empty());
    test.click(&test.button("Remove from queue"));
    test.click(&test.button("Stop"));
    assert_eq!(test.changes(), [("remove", 1, 0)]);
    test.done(Why::None);

    // An uninstall cannot be stopped.
    let uninstall = Entry {
        part: Part::Remove,
        ..job(1, Act::Uninstall, Step::Running)
    };
    test.picture(Run::Running, vec![uninstall]);
    assert_eq!(test.buttons(), ["Back"]);
    assert!(test.has_text("Amber Orchard, uninstalling"));
}

// ---- Downloads ----

#[test]
fn the_tab_lists_jobs_updates_and_folders() {
    let mut test = start("tab");
    test.resize((960, 1400), 1.0);
    all_jobs(&test);
    assert!(test.sent() == [UiMsg::Watch(Watch::Downloads)]);
    assert!(test.has_text("Downloading at 12.4 MB/s"));
    for want in [
        "Amber Orchard, downloading, 15 percent",
        "Copper Tide 2, in the queue",
        "Other Steam content, in the queue",
        "Updates and unfinished installs. This list can be out of date. Steam looks for updates \
         only while it is open.",
        r"X:\Made Up. 512.0 GB free of 931.0 GB",
        r"Y:\Gone. The folder of this game or library cannot be used.",
        "Library folders. Add or remove folders in Steam.",
    ] {
        assert!(test.has_item(want), "{want} not in {:?}", test.items());
    }
    let failed = "Not enough free space on this drive. (code 12)";
    assert!(test.items().iter().any(|item| item.ends_with(failed)));
    assert!(test
        .items()
        .iter()
        .any(|item| item.ends_with(". Not finished")));
    // The second one is next already.
    let count = |label: &str| test.buttons().iter().filter(|b| *b == label).count();
    assert_eq!((count("Do next"), count("Remove")), (1, 4));
    assert_eq!(
        (count("Update"), count("Continue"), count("Update all")),
        (1, 1, 1)
    );

    test.click(&test.button("Do next"));
    assert_eq!(test.changes(), [("first", 228_980, 0)]);
    test.done(Why::State);
    assert!(test.has_text("Steam does not allow this at the moment."));
    // The running one asks, the others do not.
    test.click(&test.button("Remove"));
    assert!(test.changes().is_empty() && test.asks());
    test.press(Key::Return);
    assert!(!test.asks());
    let second = test.with_role(AccessibleRole::Button);
    let second: Vec<_> = second
        .iter()
        .filter(|b| b.accessible_label().as_deref() == Some("Remove"))
        .collect();
    test.click(second[1]);
    assert_eq!(test.changes(), [("remove", 3, 0)]);
    test.done(Why::Busy);
    let busy = format!("Copper Tide 2: {}", text::why(Why::Busy, 0));
    assert!(test.has_text(&busy));
}

#[test]
fn what_the_core_allows() {
    let test = start("reach");
    test.control("3");
    let labels = || test.items().join("|");
    assert!(!labels().contains(text::NO_CHANGE) && !labels().contains(text::HELD));
    assert!(test.has_text(text::NO_DOWNLOAD));
    assert!(!test.enabled("Pause all"));
    let show = |reach, held| {
        test.event(Event::Downloads(Picture {
            reach,
            held,
            ..picture(Run::Idle, Vec::new())
        }));
    };
    show(Reach::Hold, true);
    assert!(labels().contains(text::NO_CHANGE) && labels().contains(text::HELD));
    assert!(!labels().contains(text::NO_BRAKE));
    assert_eq!(test.buttons(), ["Pause all"], "no way to change something");
    let limit = test.find(AccessibleRole::Combobox, "Speed limit").unwrap();
    assert_eq!(limit.accessible_enabled(), Some(false));
    show(Reach::None, false);
    assert!(labels().contains(text::NO_CHANGE) && labels().contains(text::NO_BRAKE));
    for (run, want) in [
        (Run::Paused, text::PAUSED),
        (Run::GameRuns, text::GAME_RUNS),
        (Run::Running, "Downloading at 12.4 MB/s"),
    ] {
        test.picture(run, vec![running(1, 1)]);
        assert!(test.has_text(want));
    }
    // Between two jobs nothing is downloading at any speed.
    test.picture(Run::Running, vec![job(1, Act::Update, Step::Waiting)]);
    assert!(test.has_text("Waiting"));
}

#[test]
fn update_all_waits_for_each_answer() {
    let test = Test::new("update-all");
    let mut table = TableBuilder::default();
    for id in 1..=5 {
        table.push(&Row {
            flags: ALL_KNOWN | INSTALLED | UPDATE_NEEDED,
            ..row(id, &format!("Game {id}"))
        });
    }
    test.library(table.finish(0, 0));
    test.picture(Run::Idle, Vec::new());
    test.control("3");
    test.click(&test.button("Update all"));
    assert_eq!(test.changes(), [("update", 1, 0)]);
    assert!(!test.enabled("Update all"));
    test.done(Why::None);
    assert_eq!(test.changes(), [("update", 2, 0)]);
    // Refused for a reason of its own: the others may still work.
    test.done(Why::Eula);
    assert_eq!(test.changes(), [("update", 3, 0)]);
    // Somebody has put the next one into the list meanwhile.
    test.picture(Run::Running, vec![running(4, 1)]);
    test.done(Why::None);
    assert_eq!(test.changes(), [("update", 5, 0)]);
    test.done(Why::None);
    assert!(test.changes().is_empty());
    assert!(test.enabled("Update all"));

    test.picture(Run::Idle, Vec::new());
    test.click(&test.button("Update all"));
    test.done(Why::QueueFull);
    assert_eq!(test.changes(), [("update", 1, 0)]);
    assert!(test.has_text("Game 1: The list is full."));
    // The end of the sign-in ends it, too, and a late answer starts nothing.
    test.click(&test.button("Update all"));
    let request = test.app.content.borrow().last_request();
    test.changes();
    test.stage(Stage::Out);
    let late = Event::Done {
        request,
        why: Why::None,
        code: 0,
    };
    test.event(late);
    assert!(test.changes().is_empty());
}

#[test]
fn a_speed_limit_is_sent_and_follows_the_host() {
    let test = start("limit");
    test.control("3");
    let limit = test.find(AccessibleRole::Combobox, "Speed limit").unwrap();
    let value = || limit.accessible_value().unwrap_or_default().to_string();
    assert_eq!(value(), "As set in Steam");
    test.click(&limit);
    test.press(Key::DownArrow);
    test.press(Key::DownArrow);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    // The first is on its way, of the others only the last one counts.
    assert_eq!(test.changes(), [("limit", 0, 5_000)]);
    assert_eq!(value(), "25 Mbit/s");
    test.done(Why::None);
    assert_eq!(test.changes(), [("limit", 0, 25_000)]);
    assert_eq!(value(), "25 Mbit/s");
    test.done(Why::SignedOut);
    assert_eq!(value(), "As set in Steam", "what the host has");
    test.event(Event::Downloads(Picture {
        limit_kbps: 100_000,
        ..picture(Run::Idle, Vec::new())
    }));
    assert_eq!(value(), "100 Mbit/s");
    test.click(&limit);
    (0..5).for_each(|_| test.press(Key::UpArrow));
    test.press(Key::Return);
    assert_eq!(test.changes(), [("limit", 0, 50_000)]);
    test.done(Why::None);
    assert_eq!(test.changes(), [("limit", 0, LIMIT_OF_STEAM)]);
}

#[test]
fn the_focus_stays_with_its_game() {
    let test = Test::new("job-focus");
    test.library(many(5));
    let queue = |ids: &[u32]| {
        let jobs = ids.iter().map(|&id| job(id, Act::Update, Step::Waiting));
        test.picture(Run::Paused, jobs.collect());
    };
    queue(&[1, 2, 3]);
    test.control("3");
    test.sent();
    // From Resume over the speed limit to the first Remove, then to the two buttons of the second.
    (0..4).for_each(|_| test.press(Key::Tab));
    queue(&[3, 1, 2]);
    test.press(Key::Return);
    assert_eq!(test.changes(), [("remove", 2, 0)]);
    // Its line goes. The next Return must not remove another one, and the keys still work.
    test.done(Why::None);
    queue(&[3, 1]);
    test.press(Key::Return);
    assert!(test.changes().is_empty());
    test.control("5");
    assert_eq!(test.tab(), Tab::Account);
}

#[test]
fn a_new_job_beside_one_that_failed() {
    let test = Test::new("two-jobs");
    test.library(many(5));
    test.control("3");
    let failed = Entry {
        why: Why::NotStarted,
        ..job(1, Act::Update, Step::Failed)
    };
    let jobs = |entries: Vec<Entry>, want: &[&str]| {
        test.picture(Run::Running, entries);
        let items = test.items();
        assert_eq!(items[..want.len()], *want);
        assert!(items[want.len()].starts_with(text::UNFINISHED), "{items:?}");
    };
    let (bad, good, other) = (
        "Made-up Game 1. Steam did not start this download.",
        "Made-up Game 1, downloading, 5 percent",
        "Made-up Game 2, in the queue",
    );
    let waits = job(2, Act::Update, Step::Waiting);
    jobs(vec![failed, waits], &[bad, other]);
    jobs(vec![failed, running(1, 5), waits], &[bad, good, other]);
    jobs(vec![running(1, 5), waits, failed], &[good, other, bad]);
    jobs(vec![waits, running(1, 5)], &[other, good]);
    // The page shows the one that goes on.
    test.open(1);
    assert!(test.has_text(good));
}

#[test]
fn long_lists_exist_only_where_they_are_seen() {
    let test = Test::new("long");
    let mut table = TableBuilder::default();
    for id in 1..=500 {
        table.push(&Row {
            flags: ALL_KNOWN | INSTALLED | UPDATE_NEEDED,
            ..row(id, &format!("Game {id}"))
        });
    }
    test.library(table.finish(0, 0));
    test.picture(Run::Idle, Vec::new());
    test.control("3");
    assert!(test.items().len() < 40, "{}", test.items().len());
    // All of them can be reached with Tab alone.
    test.press(Key::Tab);
    test.press(Key::Tab);
    test.sent();
    (0..60).for_each(|_| test.press(Key::Tab));
    test.press(Key::Return);
    assert_eq!(test.changes(), [("update", 60, 0)]);
    let button = test.with_role(AccessibleRole::Button);
    assert!(button
        .iter()
        .all(|b| b.absolute_position().y > 0.0 || b.size().height > 0.0));
    (0..200).for_each(|_| test.press(Key::PageDown));
    assert!(test.has_item("Library folders. Add or remove folders in Steam."));
}

#[test]
fn numbers_are_drawn_at_most_once_per_second() {
    let test = start("redraw");
    test.control("3");
    test.picture(Run::Running, vec![running(1, 10)]);
    assert!(test.has_item("Amber Orchard, downloading, 10 percent"));
    test.picture(Run::Running, vec![running(1, 11)]);
    assert!(test.has_item("Amber Orchard, downloading, 10 percent"));
    std::thread::sleep(Duration::from_secs(1));
    test.picture(Run::Running, vec![running(1, 12)]);
    assert!(test.has_item("Amber Orchard, downloading, 12 percent"));
    // A new state never waits.
    let paused = Entry {
        step: Step::Paused,
        ..running(1, 13)
    };
    test.picture(Run::Paused, vec![paused]);
    assert!(test.has_item("Amber Orchard, paused, 13 percent"));
}

#[test]
fn only_a_new_state_is_said_aloud() {
    let test = start("live");
    let live = || {
        let texts = test.with_role(AccessibleRole::Text).into_iter();
        let live = texts.filter(|t| t.accessible_live_region() == Some(AccessibleLiveness::Polite));
        live.map(|t| t.accessible_label().unwrap_or_default().to_string())
            .filter(|label| !label.is_empty())
            .collect::<Vec<_>>()
    };
    test.event(Event::Library(Box::new(many(3))));
    assert_eq!(live(), [""; 0]);
    // On every tab.
    for tab in ["1", "2", "3"] {
        test.control(tab);
        test.picture(Run::Running, vec![running(1, 10)]);
        assert_eq!(live(), ["Made-up Game 1, downloading"]);
        test.picture(Run::Running, vec![running(1, 60)]);
        assert_eq!(live(), ["Made-up Game 1, downloading"]);
        test.picture(Run::Idle, vec![job(1, Act::Update, Step::Finished)]);
        assert_eq!(live(), ["Made-up Game 1, finished"]);
    }
}

// ---- the rest of the window ----

#[test]
fn one_row_changes_and_the_list_stays() {
    let mut test = Test::new("patch");
    test.resize(SMALL, 1.0);
    test.library(many(200));
    test.press(Key::End);
    (0..20).for_each(|_| test.press(Key::UpArrow));
    let library = test.app.window.global::<Library>();
    let state = |row: usize| test.app.games.row_data(row).unwrap().state;
    let (current, place) = (library.get_current(), library.get_scroll_y());
    assert!(place < -1000.0);
    let playtime = test.app.games.row_data(180).unwrap().playtime;

    let id = 181;
    let flags = INSTALL_KNOWN | INSTALLED;
    test.event(Event::RowState { id, flags });
    assert_eq!(state(180), "Installed");
    assert_eq!(test.app.games.row_data(180).unwrap().playtime, playtime);
    test.picture(
        Run::Running,
        vec![running(id, 1), job(9, Act::Verify, Step::Waiting)],
    );
    assert_eq!(
        (state(180).as_str(), state(8).as_str()),
        ("Downloading", "In the queue")
    );
    let label = "Made-up Game 181. Downloading. ";
    assert!(test.items().iter().any(|item| item.starts_with(label)));
    test.picture(Run::Idle, vec![job(id, Act::Update, Step::Finished)]);
    assert_eq!(
        (state(180).as_str(), state(8).as_str()),
        ("Installed", "Not installed")
    );
    // Of an app that has no row.
    test.event(Event::RowState { id: 4_000, flags });
    assert_eq!(
        (library.get_current(), library.get_scroll_y()),
        (current, place)
    );

    // A filter shows the row as soon as it fits.
    library.set_show(1);
    library.invoke_filter_edited();
    assert_eq!(test.rows(), ["Made-up Game 181"]);
    test.event(Event::RowState { id: 5, flags });
    assert_eq!(test.rows(), ["Made-up Game 5", "Made-up Game 181"]);
}

#[test]
fn the_host_hears_again_what_we_watch() {
    let test = start("watch");
    test.control("3");
    assert!(test.sent() == [UiMsg::Watch(Watch::Downloads)]);
    // A lost connection changes nothing, a new sign-in starts from nothing.
    test.ready(Logon::Connecting);
    test.ready(Logon::In);
    assert!(test.sent().is_empty());
    test.stage(Stage::Connecting);
    assert!(test.sent().is_empty());
    test.stage(Stage::In);
    assert!(test.sent() == [UiMsg::Watch(Watch::Downloads)]);
    test.control("6");
    assert!(test.sent() == [UiMsg::Watch(Watch::Nothing)]);
}

#[test]
fn signed_out_shows_the_way_in() {
    let test = Test::new("tab-out");
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    test.control("3");
    assert!(test.has_text("Sign in first."));
    test.click(&test.button("Show QR code"));
    assert!(test.sent() == [UiMsg::StartQr]);
    test.stage(Stage::Working);
    // Also without a library.
    test.stage(Stage::In);
    assert!(!test.has_text("Sign in first."));
    assert!(test.sent() == [UiMsg::Watch(Watch::Downloads)]);
}

#[test]
fn quit_and_sign_out_ask_while_there_are_downloads() {
    let test = start("leave");
    test.control("5");
    test.picture(Run::Running, vec![running(1, 10)]);
    test.sent();
    for (label, want) in [("Quit", UiMsg::Quit), ("Sign out", UiMsg::SignOut)] {
        test.click(&test.button(label));
        assert!(test.has_text(LEAVE));
        test.press(Key::Return);
        assert!(!test.has_text(LEAVE) && test.sent().is_empty());
        test.click(&test.button(label));
        test.click(&test.button(label));
        assert!(test.sent() == [want]);
        test.event(Event::Denied(Denial::Busy));
        assert!(test.has_text("A game is being uninstalled. Wait until it has finished."));
    }
    // The download ends while the question stands.
    test.click(&test.button("Quit"));
    test.picture(Run::Idle, Vec::new());
    assert!(!test.has_text(LEAVE));
    test.click(&test.button("Quit"));
    assert!(test.sent() == [UiMsg::Quit]);

    // One that waits or is paused would be lost, too. One that has ended would not.
    for (step, asks) in [
        (Step::Waiting, true),
        (Step::Paused, true),
        (Step::Failed, false),
        (Step::Finished, false),
    ] {
        test.picture(Run::Paused, vec![job(1, Act::Update, step)]);
        test.click(&test.button("Quit"));
        assert_eq!((test.has_text(LEAVE), test.sent().is_empty()), (asks, asks));
        if asks {
            // Cancel.
            test.press(Key::Return);
        }
    }

    // Also where the library is still being read.
    let uninstall = job(1, Act::Uninstall, Step::Running);
    test.event(Event::Gap(LibGap::Unavailable));
    test.control("1");
    test.sent();
    test.picture(Run::Running, vec![running(1, 10)]);
    test.click(&test.button("Quit"));
    assert!(test.has_text(LEAVE) && test.sent().is_empty());
    // The host refuses that by itself, and nothing would stop.
    test.picture(Run::Running, vec![uninstall]);
    test.click(&test.button("Quit"));
    assert!(test.sent() == [UiMsg::Quit]);
}

#[test]
fn nothing_of_one_user_is_left_for_the_next() {
    let test = start("next-user");
    test.open(1);
    test.info(info(1, INSTALLED, ALL));
    test.picture(Run::Running, vec![running(1, 10)]);
    test.app.window.global::<Downloads>().invoke_pause();
    test.stage(Stage::Leaving);
    test.stage(Stage::Out);
    test.library(many(3));
    test.sent();
    test.control("3");
    let all: Vec<_> = test
        .all()
        .iter()
        .filter_map(|e| e.accessible_label())
        .collect();
    assert!(!all.iter().any(|label| label.contains("Amber")), "{all:?}");
    assert!(test.has_text(text::NO_DOWNLOAD));
    // Not locked by a click of before.
    test.picture(Run::Running, vec![running(1, 10)]);
    test.click(&test.button("Pause all"));
    assert_eq!(test.changes(), [("pause", 0, 0)]);
}

// ---- the place of a click ----

const UPDATABLE: u8 = ALL_KNOWN | INSTALLED | UPDATE_NEEDED;

/// Games that all need an update.
fn updates(count: u32) -> Table {
    let mut table = TableBuilder::default();
    for id in 1..=count {
        table.push(&Row {
            flags: UPDATABLE,
            ..row(id, &format!("Game {id}"))
        });
    }
    table.finish(0, 0)
}

fn waits(id: u32) -> Entry {
    job(id, Act::Update, Step::Waiting)
}

/// The Downloads tab with nine updates and these jobs.
fn list(name: &str, size: (u32, u32), jobs: Vec<Entry>) -> Test {
    let mut test = Test::new(name);
    test.resize(size, 1.0);
    test.library(updates(9));
    test.control("3");
    let run = if jobs.is_empty() {
        Run::Idle
    } else {
        Run::Running
    };
    test.picture(run, jobs);
    test.sent();
    test
}

impl Test {
    fn nth(&self, label: &str, n: usize) -> ElementHandle {
        let buttons = self.with_role(AccessibleRole::Button).into_iter();
        let same = |b: &ElementHandle| b.accessible_label().as_deref() == Some(label);
        buttons.filter(same).nth(n).unwrap()
    }

    /// A place on a button: 0 is its top, 1 its bottom.
    fn place(&self, button: &ElementHandle, down: f32) -> LogicalPosition {
        let (at, size) = (button.absolute_position(), button.size());
        LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height * down)
    }

    fn down(&self, position: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.screen
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.screen
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.settle();
    }

    fn up(&self, position: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.screen
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        self.settle();
    }

    /// Clicks a place, whatever is there.
    fn click_at(&self, position: LogicalPosition) {
        self.down(position);
        self.up(position);
    }

    fn wait(&self, ms: u64) {
        mock_elapsed_time(Duration::from_millis(ms));
    }
}

#[test]
fn a_double_click_on_update_starts_one_game() {
    for (jobs, nth, size) in (0..18).map(|n| (n / 6, n / 2 % 3, [LARGE, (960, 900)][n % 2])) {
        // One window per thread.
        let case = move || {
            let mut entries: Vec<_> = [running(9, 5), waits(8)].into_iter().take(jobs).collect();
            let name = format!("double-{jobs}-{nth}-{}", size.1);
            let test = list(&name, size, entries.clone());
            let place = test.place(&test.nth("Update", nth), 0.5);
            test.hurry.set(true);
            test.click_at(place);
            let id = nth as u32 + 1;
            assert_eq!(test.changes(), [("update", id, 0)]);
            test.done(Why::None);
            entries.push(if jobs == 0 { running(id, 0) } else { waits(id) });
            test.picture(Run::Running, entries);
            test.click_at(place);
            assert_eq!(test.changes(), [], "{name}");
            assert!(!test.asks());
        };
        std::thread::spawn(case).join().unwrap();
    }
}

#[test]
fn a_double_click_on_remove_takes_one_job_out() {
    let test = list(
        "double-remove",
        LARGE,
        vec![running(1, 5), waits(2), waits(3), waits(4)],
    );
    let place = test.place(&test.nth("Remove", 1), 0.5);
    test.hurry.set(true);
    test.click_at(place);
    assert_eq!(test.changes(), [("remove", 2, 0)]);
    test.done(Why::None);
    let rest = vec![running(1, 5), waits(3), waits(4)];
    test.picture(Run::Running, rest);
    test.click_at(place);
    assert_eq!(test.changes(), []);
    // The time counts from when the button goes down, however long it is held.
    test.wait(400);
    test.down(place);
    test.wait(300);
    test.up(place);
    assert_eq!(test.changes(), []);
    // Later it is a click like any other.
    test.click_at(place);
    assert_eq!(test.changes(), [("remove", 3, 0)]);
}

#[test]
fn a_double_click_on_update_all_removes_nothing() {
    let test = list("double-all", LARGE, vec![running(9, 3)]);
    let place = test.place(&test.button("Update all"), 0.5);
    test.hurry.set(true);
    test.click_at(place);
    assert_eq!(test.changes(), [("update", 1, 0)]);
    test.done(Why::None);
    test.picture(Run::Running, vec![running(9, 3), waits(1)]);
    assert_eq!(test.changes(), [("update", 2, 0)]);
    test.click_at(place);
    assert_eq!(test.changes(), []);
}

#[test]
fn a_refusal_moves_no_line() {
    for size in [SMALL, LARGE] {
        for down in [0.05, 0.5, 0.95] {
            let case = move || {
                let name = format!("refusal-{}-{down}", size.0);
                let test = list(&name, size, Vec::new());
                let button = test.nth("Update", 2);
                let place = test.place(&button, down);
                let still = || assert_eq!(test.place(&test.nth("Update", 2), down), place);
                // It appears with the answer and goes with the next click. Slowly, so that only
                // the place counts.
                for _ in 0..3 {
                    test.click_at(place);
                    assert_eq!(test.changes(), [("update", 3, 0)]);
                    still();
                    test.done(Why::Eula);
                    assert!(test.has_text(&format!("Game 3: {}", text::why(Why::Eula, 0))));
                    still();
                }
            };
            std::thread::spawn(case).join().unwrap();
        }
    }
}

#[test]
fn a_line_that_goes_by_itself_misleads_no_click() {
    let test = list("aim", LARGE, vec![running(1, 5), waits(2), waits(3)]);
    let place = test.place(&test.nth("Remove", 1), 0.5);
    test.hurry.set(true);
    let next = || test.picture(Run::Running, vec![running(2, 5), waits(3), waits(4)]);
    next();
    test.click_at(place);
    assert_eq!(test.changes(), []);
    // A key has no place: the focus stays with its game.
    test.app.window.global::<Downloads>().set_focused("".into());
    test.nth("Remove", 1).invoke_accessible_default_action();
    assert_eq!(test.changes(), [("remove", 3, 0)]);
    test.done(Why::None);
    // Numbers alone hold nothing up.
    test.wait(600);
    test.picture(Run::Running, vec![running(2, 6), waits(3), waits(4)]);
    test.click_at(place);
    assert_eq!(test.changes(), [("remove", 3, 0)]);
}

#[test]
fn a_double_click_on_a_page_does_one_thing() {
    let test = start("double-page");
    test.open(1);
    let update = info(1, INSTALLED | UPDATE_NEEDED, CAN_UPDATE);
    for down in [0.5, 0.875] {
        test.info(update.clone());
        let place = test.place(&test.button("Update"), down);
        test.sent();
        test.hurry.set(true);
        test.click_at(place);
        assert_eq!(test.changes(), [("update", 1, 0)]);
        test.done(Why::None);
        test.picture(Run::Running, vec![running(1, 0)]);
        test.click_at(place);
        assert_eq!(test.changes(), [], "{down}");
        test.hurry.set(false);
        test.picture(Run::Idle, Vec::new());
    }
    // Nor does it answer a question that has only just appeared.
    test.info(info(1, INSTALLED, CAN_UNINSTALL));
    test.hurry.set(true);
    test.click(&test.button("Uninstall"));
    let yes = test.place(&test.button("Uninstall"), 0.5);
    test.click_at(yes);
    assert_eq!(test.changes(), []);
    assert!(test.asks());
    test.wait(600);
    test.click_at(yes);
    assert_eq!(test.changes(), [("uninstall", 1, 0)]);
}

// ---- focus and questions ----

#[test]
fn an_old_question_does_not_come_back() {
    let test = start("again");
    let one = |id| test.picture(Run::Running, vec![running(id, 1)]);
    let none = || test.picture(Run::Idle, Vec::new());
    test.control("5");
    let quit = || {
        one(1);
        test.click(&test.button("Quit"));
        assert!(test.has_text(LEAVE));
        none();
        one(2);
        assert!(!test.has_text(LEAVE));
    };
    quit();
    // The page that stands in for the library.
    test.event(Event::Gap(LibGap::Unavailable));
    test.control("1");
    quit();
    assert!(!test.sent().contains(&UiMsg::Quit));
}

#[test]
fn an_ended_line_leaves_the_new_job_alone() {
    let failed = Entry {
        why: Why::NotStarted,
        ..job(1, Act::Update, Step::Failed)
    };
    let test = list("ended", LARGE, vec![running(2, 1), failed, waits(1)]);
    let count = || test.buttons().iter().filter(|b| *b == "Remove").count();
    assert_eq!(count(), 2);
    let new = test.place(&test.nth("Remove", 1), 0.5);
    test.click_at(new);
    assert_eq!(test.changes(), [("remove", 1, 0)]);
    test.done(Why::None);
    // Alone it can go.
    test.picture(Run::Running, vec![running(2, 1), failed]);
    assert_eq!(count(), 2);
}

#[test]
fn a_tab_that_is_left_keeps_no_focus() {
    let test = list("left", LARGE, Vec::new());
    let focused = || test.app.window.global::<Downloads>().get_focused();
    (0..3).for_each(|_| test.press(Key::Tab));
    assert_eq!(focused(), "update 1/button");
    test.control("5");
    assert_eq!(focused(), "");
    test.control("3");
    assert_eq!(focused(), "");
}

#[test]
fn a_page_takes_the_focus_only_from_its_own_buttons() {
    let test = start("own-focus");
    test.open(1);
    test.info(info(1, INSTALLED, CAN_VERIFY));
    // On the tabs, where Enter shows the tab that is open.
    test.press(Key::Backtab);
    test.picture(Run::Running, vec![running(1, 1)]);
    test.press(Key::Return);
    assert!(test.page_open());
    // On a button that goes: the keys must still work.
    test.press(Key::Tab);
    test.press(Key::Tab);
    test.picture(Run::Idle, Vec::new());
    test.info(info(1, INSTALLED, CAN_VERIFY));
    test.press(Key::Return);
    assert!(!test.page_open(), "Back has it");
    // On a button that stays.
    test.open(1);
    test.info(info(1, INSTALLED, CAN_VERIFY));
    test.press(Key::Tab);
    test.info(info(1, INSTALLED, CAN_VERIFY | CAN_UNINSTALL));
    test.press(Key::Return);
    assert!(test.asks());
}

#[test]
fn both_answers_say_what_they_answer() {
    let test = start("describe");
    test.open(1);
    test.info(info(1, INSTALLED, ALL));
    test.click(&test.button("Uninstall"));
    for label in ["Uninstall", "Cancel"] {
        let text = test.button(label).accessible_description();
        assert!(text.unwrap().starts_with("Uninstall Amber Orchard? "));
    }
}

#[test]
fn update_all_tells_every_reason() {
    let test = list("reasons", LARGE, Vec::new());
    let run = |whys: &[Why]| {
        test.click(&test.button("Update all"));
        for id in 0..9 {
            test.done(*whys.get(id).unwrap_or(&Why::None));
        }
        assert_eq!(test.changes().len(), 9);
    };
    run(&[Why::Eula, Why::None, Why::Space, Why::Eula]);
    let (eula, space) = (text::why(Why::Eula, 0), text::why(Why::Space, 0));
    assert!(test.has_text(&format!("3 updates were refused. {eula} {space}")));
    run(&[Why::None, Why::Space]);
    assert!(test.has_text(&format!("Game 2: {space}")));
    run(&[]);
    assert!(!test.items().is_empty() && !test.has_text(&format!("Game 2: {space}")));
}
