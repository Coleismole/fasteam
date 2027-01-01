//! Starting a game, the page of a game and the strips. The host is made up here.

use hushwisp_ipc::{
    Cloud, DlcRow, GoalRow, LicenceRow, LicenceState, PlayMsg, PlayOption, PlayOrder, PlayWhy,
    RunAct, RunStep, Secret, See, TextState, UnsavedApp, CAN_ACCEPT, CAN_EDIT, CAN_IN_STEAM,
    CAN_PLAY, CAN_STOP, PART_FAILED, PART_FIRST, PART_LAST,
};

use hushwisp_ipc::{Act, AppInfo, Page as WebPage, Watch, Why, CAN_UNINSTALL, CAN_VERIFY};
use slint::LogicalPosition;

use super::*;

const APP: u32 = 2_000_000_060;
const OTHER: u32 = 2_000_000_070;
const NAME: &str = "Sample Program 6";

/// The page of `APP` in a window that is high enough to show all of it.
struct Page(Test);

impl std::ops::Deref for Page {
    type Target = Test;

    fn deref(&self) -> &Test {
        &self.0
    }
}

fn games() -> Table {
    let mut table = TableBuilder::default();
    table.push(&row(APP, NAME));
    table.push(&row(OTHER, "\u{30c6}\u{30b9}\u{30c8} 7"));
    table.finish(0, 0)
}

impl Page {
    fn new(name: &str) -> Self {
        let mut test = Test::new(&format!("play-{name}"));
        test.resize((960, 1600), 1.0);
        test.library(games());
        let page = Page(test);
        page.open_page(Some(APP));
        page.sent();
        page
    }

    fn open_page(&self, app: Option<u32>) {
        self.app.window.global::<Game>().invoke_back();
        self.settle();
        if let Some(app) = app {
            self.app.open_game(app);
        }
        self.settle();
    }

    /// Whether something has moved since the last call.
    fn moved(&self) -> bool {
        self.app.content.borrow_mut().take_moved()
    }

    fn sent(&self) -> Vec<PlayOrder> {
        let orders = self.0.sent().into_iter();
        orders
            .filter_map(|msg| match msg {
                UiMsg::Play(order) => Some(order),
                _ => None,
            })
            .collect()
    }

    fn buttons(&self) -> Vec<String> {
        // Those that are always there do not matter here.
        let mut all = self.labels(AccessibleRole::Button);
        all.retain(|label| !label.starts_with("Show ") && !label.starts_with("Hide "));
        all.retain(|label| !["Back", "Store page", "Workshop", "Details"].contains(&&**label));
        all
    }

    fn click(&self, label: &str) {
        self.0.click(&self.button(label));
    }

    /// The button that answers a question. Another one with the same word can stand beside it, but
    /// only this one says the whole question.
    fn confirm(&self, label: &str) {
        let all = self.with_role(AccessibleRole::Button).into_iter();
        let mut all = all.filter(|e| {
            let text = e.accessible_description().unwrap_or_default();
            e.accessible_label().is_some_and(|text| text == label) && text.len() > 40
        });
        self.0.click(&all.next().unwrap());
    }

    fn text(&self, want: &str) -> ElementHandle {
        self.find(AccessibleRole::Text, want)
            .unwrap_or_else(|| panic!("no {want:?} in {:?}", self.labels(AccessibleRole::Text)))
    }

    /// In all texts but the name at the top of the page.
    fn has_text(&self, part: &str) -> bool {
        let all = self.labels(AccessibleRole::Text);
        all.iter().any(|text| text != NAME && text.contains(part))
    }

    fn take(&self, msg: PlayMsg) {
        self.event(Event::Play(msg));
    }

    fn facts(&self, can: u8, why: PlayWhy, ways: &[(u32, &str)]) {
        self.take(facts(APP, can, why, ways));
    }

    fn run(&self, step: RunStep, why: PlayWhy, code: u8) {
        self.take(run(APP, step, why, code));
    }

    fn answer(&self, request: u32, why: PlayWhy) {
        self.take(PlayMsg::Answer {
            request,
            app: APP,
            why,
            code: 0,
        });
    }

    fn unsaved(&self, rows: &[(u32, PlayWhy, bool)]) {
        self.take(unsaved(rows));
    }
}

fn facts(app: u32, can: u8, why: PlayWhy, ways: &[(u32, &str)]) -> PlayMsg {
    let option = |(number, text): &(u32, &str)| PlayOption {
        number: *number,
        text: (*text).to_owned(),
    };
    PlayMsg::Play {
        app,
        can,
        why,
        cloud: Cloud::Same,
        always: false,
        options: ways.iter().map(option).collect(),
    }
}

fn run(app: u32, step: RunStep, why: PlayWhy, code: u8) -> PlayMsg {
    PlayMsg::Run {
        app,
        step,
        why,
        code,
        foreign: false,
        stays: false,
    }
}

fn unsaved(rows: &[(u32, PlayWhy, bool)]) -> PlayMsg {
    let row = |&(app, why, again): &_| UnsavedApp {
        app,
        why,
        again,
        in_steam: app != 0,
    };
    PlayMsg::Unsaved(rows.iter().map(row).collect())
}

fn act(request: u32, app: u32, what: RunAct) -> PlayOrder {
    PlayOrder::Act { request, app, what }
}

fn all_reasons() -> impl Iterator<Item = PlayWhy> {
    (0..=255).map_while(PlayWhy::from_u8)
}

#[test]
fn every_reason_has_its_text() {
    assert_eq!(all_reasons().count(), 32);
    for reason in all_reasons() {
        for text in [
            crate::play::why(reason, 1, None),
            crate::play::why_unsaved(reason, None),
        ] {
            assert_eq!(text.is_empty(), reason == PlayWhy::None, "{}", reason as u8);
            assert!(text.is_empty() || text.ends_with(['.', ')']), "{text}");
        }
    }
    let times = Some(["A".to_owned(), "B".to_owned()]);
    let clash = crate::play::why(PlayWhy::Conflict, 0, times);
    assert!(clash.contains("differ. This PC: A. Cloud: B. Nothing was changed."));
    let clash = crate::play::why(PlayWhy::Conflict, 0, None);
    assert!(clash.contains("differ. Nothing was changed."));
    for (code, part) in [
        (17, "shares"),
        (28, "Verify"),
        (33, "family"),
        (35, "another PC"),
        (46, "Windows"),
        (48, "used up"),
        (56, "used up"),
        (45, "Family settings"),
        (99, "error"),
    ] {
        let text = crate::play::why(PlayWhy::Steam, code, None);
        assert!(
            text.contains(part) && text.ends_with(&format!("(code {code})")),
            "{text}"
        );
    }
    assert_ne!(
        crate::play::why(PlayWhy::Offline, 0, None),
        crate::play::why_unsaved(PlayWhy::Offline, None)
    );
    let only_here = |only_here| text::Saves {
        only_here,
        ..Default::default()
    };
    assert_eq!(
        text::leaving(false, only_here(1)),
        "One save is only on this PC."
    );
    assert!(text::leaving(true, only_here(2)).starts_with("2 saves are only on this PC. There are"));
    assert_eq!(text::leaving(false, only_here(0)), "");
}

#[test]
fn the_word_play_needs_the_permission_of_the_host() {
    let test = Page::new("the_word_play_needs_the_permission_of_the_host");
    assert_eq!(test.buttons(), [""; 0]);
    for reason in all_reasons().skip(1) {
        test.facts(
            CAN_IN_STEAM | CAN_STOP | CAN_ACCEPT | CAN_EDIT,
            reason,
            &[(0, "")],
        );
        assert_eq!(test.buttons(), ["Start in Steam"]);
        test.text(&crate::play::why(reason, 0, None));
        assert!(!test.has_text("overlay"));
        // Not even if something presses it from outside.
        test.app.window.global::<PlayView>().invoke_start();
    }
    assert!(test.sent().is_empty());
    test.facts(CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &[(0, "")]);
    assert_eq!(test.buttons(), ["Play", "Start in Steam"]);
    assert!(test.has_text("No Steam overlay"));
    // The answer about another game changes nothing.
    test.take(PlayMsg::Play {
        app: OTHER,
        can: 0,
        why: PlayWhy::Gate,
        cloud: Cloud::None,
        always: true,
        options: vec![],
    });
    assert_eq!(test.buttons(), ["Play", "Start in Steam"]);
    test.open_page(None);
    test.settle();
    assert_eq!(test.buttons(), [""; 0]);
}

#[test]
fn the_line_about_the_cloud() {
    let test = Page::new("the_line_about_the_cloud");
    let mut seen = Vec::new();
    for state in (0..8).map(|v| Cloud::from_u8(v).unwrap()) {
        test.take(PlayMsg::Play {
            app: APP,
            can: 0,
            why: PlayWhy::Online,
            cloud: state,
            always: false,
            options: vec![],
        });
        let text = crate::play::cloud(state);
        test.text(text);
        assert!(!seen.contains(&text));
        seen.push(text);
    }
    test.take(PlayMsg::Play {
        app: APP,
        can: 0,
        why: PlayWhy::Gate,
        cloud: Cloud::Unknown,
        always: false,
        options: vec![],
    });
    assert!(!test.has_text("Cloud:"), "nobody has asked the core");
    test.facts(0, PlayWhy::Crashed, &[]);
    test.text("Cloud: up to date");
    test.unsaved(&[(APP, PlayWhy::Crashed, false)]);
    assert!(!test.has_text("Cloud:"), "it can be from before the game");
    test.unsaved(&[]);
    for step in [RunStep::Starting, RunStep::Running, RunStep::Saving] {
        test.run(step, PlayWhy::None, 0);
        assert!(!test.has_text("Cloud:"), "{}", step.code());
    }
    test.take(run(OTHER, RunStep::Running, PlayWhy::None, 0));
    test.text("Cloud: up to date");
}

#[test]
fn a_double_click_starts_one_game() {
    let test = Page::new("a_double_click_starts_one_game");
    test.facts(CAN_PLAY, PlayWhy::None, &[(2, "")]);
    let play = test.app.window.global::<PlayView>();
    play.invoke_start();
    play.invoke_start();
    test.settle();
    let start = |request, option| PlayOrder::Start {
        request,
        app: APP,
        option,
    };
    assert!(test.sent() == [start(1, 2)]);
    assert_eq!(test.button("Play").accessible_enabled(), Some(false));
    // An answer to something else.
    test.answer(9, PlayWhy::Update);
    test.click("Play");
    assert!(test.sent().is_empty());
    test.answer(1, PlayWhy::CloudUnknown);
    let text = test.text(&crate::play::why(PlayWhy::CloudUnknown, 0, None));
    assert_eq!(
        text.accessible_live_region(),
        Some(AccessibleLiveness::Polite)
    );
    test.click("Play");
    assert!(test.sent() == [start(2, 2)]);
    assert!(!test.has_text("does not know"), "the old answer is gone");
}

#[test]
fn several_ways_to_start() {
    let test = Page::new("several_ways_to_start");
    test.facts(
        CAN_PLAY | CAN_IN_STEAM,
        PlayWhy::None,
        &[(0, "One"), (7, "")],
    );
    test.click("Play");
    assert!(test.sent().is_empty());
    test.text(&format!("How do you want to start {NAME}?"));
    assert_eq!(test.buttons(), ["One", "Way 7", "Cancel"]);
    // The focus is on Cancel, so Enter starts nothing.
    test.press("\n");
    assert_eq!(test.buttons(), ["Play", "Start in Steam"]);
    test.click("Play");
    test.click("Way 7");
    assert!(
        test.sent()
            == [PlayOrder::Start {
                request: 1,
                app: APP,
                option: 7
            }]
    );
    test.answer(1, PlayWhy::None);
    // The question ends with the list that it was about.
    test.click("Play");
    test.facts(CAN_PLAY, PlayWhy::None, &[(1, "Other"), (7, "")]);
    assert_eq!(test.buttons(), ["Play"]);
    test.click("Play");
    test.facts(0, PlayWhy::GameRuns, &[]);
    assert_eq!(test.buttons(), [""; 0]);
}

#[test]
fn ways_that_look_alike_can_be_told_apart() {
    let test = Page::new("ways_that_look_alike");
    let shown = || -> Vec<String> {
        let ways = test.app.window.global::<PlayAsk>().get_ways();
        slint::Model::iter(&ways)
            .map(|way| way.text.into())
            .collect()
    };
    let name = "Sample Program The Complete Edition 2026";
    let (without, with) = (format!("{name} without mods"), format!("{name} with mods"));
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, &without), (1, &with)]);
    test.click("Play");
    assert_eq!(test.buttons(), [&*without, &with, "Cancel"]);
    let all = shown();
    assert!(all[0].ends_with(" without mods") && all[1].ends_with("6 with mods"));
    assert!(all.iter().all(|text| text.chars().count() <= 43));

    // The difference is in the part that goes.
    let way = |middle| format!("The start of the text {middle} and the end of the text");
    let (one, two) = (way("one"), way("two"));
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, &one), (1, &two), (2, "")]);
    test.click("Play");
    let all = shown();
    assert!(all[0].starts_with("1. The") && all[1].starts_with("2. The"));
    assert_eq!(
        test.buttons(),
        [
            &*format!("1. {one}"),
            &format!("2. {two}"),
            "Way 2",
            "Cancel"
        ]
    );
}

#[test]
fn a_message_that_was_read_stays_away() {
    let test = Page::new("a_message_that_was_read");
    let failed = || test.run(RunStep::Idle, PlayWhy::NotStarted, 0);
    failed();
    test.click("OK");
    // The host says both whenever the list changes.
    failed();
    test.unsaved(&[]);
    assert_eq!(test.buttons(), [""; 0]);
    test.run(RunStep::Idle, PlayWhy::Steam, 46);
    test.click("OK");
    test.run(RunStep::Preparing, PlayWhy::None, 0);
    test.run(RunStep::Idle, PlayWhy::Steam, 46);
    test.click("OK");
}

#[test]
fn a_run_from_start_to_end() {
    let test = Page::new("a_run_from_start_to_end");
    for (step, text, button) in [
        (RunStep::Preparing, format!("Preparing {NAME}"), "Cancel"),
        (
            RunStep::Cloud,
            "Loading saves from the cloud".to_owned(),
            "Cancel",
        ),
        (RunStep::Starting, format!("Starting {NAME}"), ""),
        (RunStep::Running, format!("{NAME} is running"), "Stop"),
        (
            RunStep::Saving,
            "Saving to the cloud. Keep the PC on.".to_owned(),
            "",
        ),
    ] {
        test.run(step, PlayWhy::None, 0);
        let strip = test.text(&text);
        assert_eq!(
            strip.accessible_live_region(),
            Some(AccessibleLiveness::Polite)
        );
        let buttons: Vec<_> = Some(button).into_iter().filter(|b| !b.is_empty()).collect();
        assert_eq!(test.buttons(), buttons);
    }
    for (step, why) in [
        (RunStep::Ended, PlayWhy::None),
        (RunStep::Ended, PlayWhy::Cancelled),
        (RunStep::Unsaved, PlayWhy::Offline),
        (RunStep::Idle, PlayWhy::None),
    ] {
        test.run(step, why, 0);
        assert!(!test.has_text(NAME) && test.buttons().is_empty());
    }
    // A start that failed is told until the user has read it.
    test.run(RunStep::Ended, PlayWhy::Steam, 46);
    test.text(&format!(
        "{NAME}: Windows could not start this game. (code 46)"
    ));
    test.click("OK");
    assert!(!test.has_text(NAME) && test.sent().is_empty());
}

#[test]
fn a_save_that_stays_here_is_not_promised_to_the_cloud() {
    let test = Page::new("a_save_that_stays_here_is_not_promised_to_the_cloud");
    for step in [RunStep::Cloud, RunStep::Saving] {
        test.take(PlayMsg::Run {
            app: APP,
            step,
            why: PlayWhy::None,
            code: 0,
            foreign: false,
            stays: true,
        });
        test.text("Saves stay on this PC");
        assert!(!test.has_text("cloud"));
    }
}

#[test]
fn a_new_conflict_does_not_show_the_times_of_an_old_one() {
    let clash = PlayMsg::Clash {
        app: APP,
        here: 300,
        cloud: 360,
    };
    let test = Page::new("a_new_conflict_does_not_show_the_times_of_an_old_one");
    test.run(RunStep::Idle, PlayWhy::Conflict, 0);
    test.take(clash);
    assert!(test.has_text("This PC: 1 Jan 1970, 00:05. Cloud: 1 Jan 1970, 00:06."));
    test.run(RunStep::Preparing, PlayWhy::None, 0);
    test.run(RunStep::Cloud, PlayWhy::None, 0);
    test.run(RunStep::Idle, PlayWhy::Conflict, 0);
    assert!(test.has_text("differ. Nothing was changed."));
    test.run(RunStep::Idle, PlayWhy::None, 0);

    let conflict = [(OTHER, PlayWhy::Conflict, false)];
    test.unsaved(&conflict);
    test.take(PlayMsg::Clash {
        app: OTHER,
        here: 420,
        cloud: 480,
    });
    assert!(test.has_text("This PC: 1 Jan 1970, 00:07. Cloud: 1 Jan 1970, 00:08."));
    test.unsaved(&conflict);
    assert!(test.has_text("differ. Nothing was changed.") && !test.has_text("1 Jan 1970, 00:07"));
}

#[test]
fn cancel_and_stop() {
    let test = Page::new("cancel_and_stop");
    test.run(RunStep::Cloud, PlayWhy::None, 0);
    test.click("Cancel");
    assert!(test.sent() == [act(1, APP, RunAct::Cancel)]);
    assert_eq!(test.buttons(), [""; 0]);
    test.answer(1, PlayWhy::None);

    test.run(RunStep::Running, PlayWhy::None, 0);
    test.click("Stop");
    assert!(test.sent().is_empty());
    test.text(&format!(
        "Stop {NAME}? Progress that the game has not saved is lost."
    ));
    test.press("\n");
    assert!(test.sent().is_empty(), "the focus was on Cancel");
    assert_eq!(test.buttons(), ["Stop"]);
    test.click("Stop");
    test.confirm("Stop");
    assert!(test.sent() == [act(2, APP, RunAct::Stop)]);
    test.text("Stopping");
    assert_eq!(test.buttons(), [""; 0]);
    test.answer(2, PlayWhy::None);
    test.run(RunStep::Running, PlayWhy::None, 0);
    test.text("Stopping");
    mock_elapsed_time(Duration::from_secs(31));
    test.settle();
    test.text("The game does not react. Close it in its own window.");
    test.run(RunStep::Saving, PlayWhy::None, 0);
    assert!(!test.has_text("react"));
}

#[test]
fn a_question_ends_with_the_game() {
    let test = Page::new("a_question_ends_with_the_game");
    test.run(RunStep::Running, PlayWhy::None, 0);
    test.click("Stop");
    test.run(RunStep::Saving, PlayWhy::None, 0);
    assert!(!test.has_text("?") && test.buttons().is_empty());
}

#[test]
fn a_game_that_hushwisp_did_not_start() {
    let test = Page::new("a_game_that_hushwisp_did_not_start");
    let run = |step, why| {
        test.take(PlayMsg::Run {
            app: 5,
            step,
            why,
            code: 0,
            foreign: true,
            stays: false,
        });
    };
    run(RunStep::Running, PlayWhy::None);
    test.text("A game is running");
    assert_eq!(test.buttons(), [""; 0]);
    run(RunStep::Idle, PlayWhy::Foreign);
    assert!(test.has_text("A game: This game was not started by hushwisp"));
    test.click("OK");
    assert!(!test.has_text("A game"));
}

#[test]
fn saves_that_are_not_in_the_cloud() {
    let test = Page::new("saves_that_are_not_in_the_cloud");
    test.unsaved(&[(OTHER, PlayWhy::Offline, true)]);
    let title = test.text("1 save is not in the cloud");
    assert_eq!(
        title.accessible_live_region(),
        Some(AccessibleLiveness::Assertive)
    );
    test.text("The connection was lost. This save is only on this PC.");
    assert_eq!(
        test.buttons(),
        ["Try again", "Start in Steam", "Done in Steam"]
    );
    test.click("Try again");
    assert!(test.has_text("on another PC or device since then? If so, start it in Steam instead."));
    test.press("\n");
    assert!(test.sent().is_empty());
    // One wrong click must not take the only trace of a save away.
    test.click("Done in Steam");
    assert!(test.sent().is_empty());
    assert!(test.has_text("in Steam, and did Steam show the cloud as up to date?"));
    test.press("\n");
    assert!(test.sent().is_empty());
    test.click("Done in Steam");
    test.unsaved(&[]);
    assert!(!test.has_text("Did you start"), "it is off the list");
    test.unsaved(&[(OTHER, PlayWhy::Offline, true)]);
    test.click("Done in Steam");
    test.confirm("Done in Steam");
    assert!(test.sent() == [act(1, OTHER, RunAct::DoneInSteam)]);
    assert_eq!(test.button("Try again").accessible_enabled(), Some(false));
    test.take(PlayMsg::Answer {
        request: 1,
        app: OTHER,
        why: PlayWhy::CloudFailed,
        code: 0,
    });
    test.text("Steam does not say yet that this save is in the cloud.");
    for (request, why, text) in [
        (2, PlayWhy::SignedOut, "The connection was lost. This save"),
        (3, PlayWhy::Busy, "Something else has to finish first."),
    ] {
        test.click("Try again");
        test.confirm("Try again");
        assert!(test.sent() == [act(request, OTHER, RunAct::SaveAgain)]);
        test.unsaved(&[(OTHER, PlayWhy::Crashed, true)]);
        test.take(PlayMsg::Answer {
            request,
            app: OTHER,
            why,
            code: 0,
        });
        assert!(test.has_text(text) && !test.has_text("starts games only"));
    }

    // Two more, one of them the list itself.
    test.take(PlayMsg::Clash {
        app: APP,
        here: 300,
        cloud: 360,
    });
    test.unsaved(&[
        (0, PlayWhy::Disk, false),
        (OTHER, PlayWhy::Offline, false),
        (APP, PlayWhy::Conflict, false),
    ]);
    assert_eq!(test.app.play.saves().only_here, 2);
    test.text("2 saves are not in the cloud");
    test.text("The list of saves that are only on this PC was damaged.");
    let one = [
        "Done in Steam",
        "Start in Steam",
        "Done in Steam",
        "Start in Steam",
        "Done in Steam",
    ];
    // The strips leave the page its room. What does not fit comes with the focus.
    assert_eq!(test.buttons(), one[..3]);
    test.open_page(Some(APP));
    test.press(Key::Backtab);
    assert_eq!(test.buttons().last().unwrap(), "Done in Steam");
    test.take(PlayMsg::Clash {
        app: APP,
        here: 300,
        cloud: 360,
    });
    assert!(test.has_text("This PC: 1 Jan 1970, 00:05. Cloud: 1 Jan 1970, 00:06."));
    test.facts(CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &[(0, "")]);
    test.run(RunStep::Running, PlayWhy::None, 0);
    test.click("Show launch options");
    test.shot("game-play-all");
    test.open_page(None);
    test.run(RunStep::Idle, PlayWhy::None, 0);
    test.app.window.global::<RunView>().invoke_done(0);
    test.settle();
    assert!(test.sent().is_empty() && test.has_text("Have you checked in Steam"));
    test.confirm("Done in Steam");
    assert!(test.sent() == [act(4, 0, RunAct::DoneInSteam)]);
    test.unsaved(&[]);
    assert!(!test.has_text("cloud") && test.buttons().is_empty());

    // A build that can not hand games over does not offer it.
    test.take(PlayMsg::Unsaved(vec![UnsavedApp {
        app: OTHER,
        why: PlayWhy::Crashed,
        again: false,
        in_steam: false,
    }]));
    assert_eq!(test.buttons(), ["Done in Steam"]);
}

#[test]
fn a_later_try_and_a_start_in_steam_after_their_questions() {
    let test = Page::new("a_later_try_and_a_start_in_steam_after_their_questions");
    test.unsaved(&[(APP, PlayWhy::Offline, true)]);
    test.click("Try again");
    test.confirm("Try again");
    assert!(test.sent() == [act(1, APP, RunAct::SaveAgain)]);
    test.answer(1, PlayWhy::None);
    test.click("Start in Steam");
    test.text(&format!(
        "hushwisp closes its connection, and Steam starts {NAME}. Downloads here stop."
    ));
    test.confirm("Start in Steam");
    assert!(test.sent() == [act(2, APP, RunAct::InSteam)]);
    test.answer(2, PlayWhy::None);
    test.unsaved(&[]);

    // The same from the page.
    test.facts(CAN_IN_STEAM, PlayWhy::Online, &[]);
    test.click("Start in Steam");
    assert!(test.sent().is_empty());
    test.confirm("Start in Steam");
    assert!(test.sent() == [act(3, APP, RunAct::InSteam)]);
}

#[test]
fn always_in_steam_is_what_the_host_says() {
    let test = Page::new("always_in_steam_is_what_the_host_says");
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, "")]);
    let tick = || {
        let boxes = test.with_role(AccessibleRole::Checkbox);
        assert_eq!(boxes.len(), 1);
        boxes.into_iter().next().unwrap()
    };
    assert_eq!(tick().accessible_checked(), Some(false));
    tick().mock_single_click(PointerEventButton::Left);
    test.settle();
    assert!(test.sent() == [act(1, APP, RunAct::AlwaysOn)]);
    assert_eq!(
        tick().accessible_checked(),
        Some(false),
        "not before the host says so"
    );
    test.answer(1, PlayWhy::None);
    test.take(PlayMsg::Play {
        app: APP,
        can: 0,
        why: PlayWhy::Always,
        cloud: Cloud::Same,
        always: true,
        options: vec![],
    });
    assert_eq!(tick().accessible_checked(), Some(true));
    tick().mock_single_click(PointerEventButton::Left);
    assert!(test.sent() == [act(2, APP, RunAct::AlwaysOff)]);
}

#[test]
fn launch_options() {
    let test = Page::new("launch_options");
    let secret = |text: &str| Secret::from_vec(text.as_bytes().to_vec());
    let text = |state, text: &str| {
        let text = secret(text);
        test.take(PlayMsg::LaunchText {
            app: APP,
            state,
            text,
        });
    };
    test.facts(CAN_EDIT, PlayWhy::Online, &[]);
    assert!(
        test.with_role(AccessibleRole::TextInput).is_empty(),
        "folded"
    );
    test.click("Show launch options");
    assert!(test.sent().is_empty(), "it comes with the page");
    let view = test.app.window.global::<ExtraView>();
    test.text("Steam did not tell the launch options.");
    text(TextState::Known, "-w");
    assert_eq!(view.get_launch_text(), "-w");
    assert!(view.get_launch_editable() && !view.get_launch_changed());
    test.click("Save for Steam too");
    assert!(test.sent().is_empty());

    let edit = |new: &str| {
        view.set_launch_text(new.into());
        view.invoke_launch_edited(new.into());
        test.settle();
    };
    edit("-x");
    // The host tells the old one once more. What was typed stays.
    text(TextState::Known, "-w");
    assert_eq!(view.get_launch_text(), "-x");
    test.click("Save for Steam too");
    let save = |request, new: &str| PlayOrder::SetText {
        request,
        app: APP,
        text: secret(new),
    };
    assert!(test.sent() == [save(1, "-x")]);
    test.answer(1, PlayWhy::None);
    test.text("Saved.");
    assert!(!view.get_launch_changed());
    edit("-y");
    test.click("Save for Steam too");
    assert!(test.sent() == [save(2, "-y")]);
    test.answer(2, PlayWhy::Failed);
    test.text("Steam did not take the change.");
    assert_eq!(view.get_launch_text(), "-y");

    edit(&"a".repeat(1025));
    test.text("Too long: 1025 of 1024 bytes.");
    test.click("Save for Steam too");
    view.invoke_save_launch();
    assert!(test.sent().is_empty());
    edit("-y");
    test.run(RunStep::Running, PlayWhy::None, 0);
    assert!(!view.get_launch_editable() && !view.get_launch_changed());
    test.run(RunStep::Idle, PlayWhy::None, 0);
    assert!(view.get_launch_changed());

    // Another page begins anew.
    test.open_page(Some(APP));
    test.facts(CAN_EDIT, PlayWhy::Online, &[]);
    text(TextState::OnlyShown, "long");
    test.click("Show launch options");
    assert_eq!(view.get_launch_text(), "long");
    assert!(!view.get_launch_editable());
    test.text("This text can only be changed in Steam.");
    test.open_page(None);
    test.settle();
    assert_eq!(view.get_launch_text(), "");
}

#[test]
fn achievements_and_dlc_are_loaded_when_they_are_opened() {
    let test = Page::new("achievements_and_dlc_are_loaded_when_they_are_opened");
    test.facts(0, PlayWhy::Online, &[]);
    let see = |what| PlayOrder::See { what, app: APP };
    let goal = |achieved, hidden, name: &str| GoalRow {
        achieved,
        hidden,
        time: if achieved { 540 } else { 0 },
        name: name.to_owned(),
        text: if name.is_empty() { "" } else { "Do it" }.to_owned(),
    };
    test.click("Show achievements");
    assert!(test.sent() == [see(See::Goals)]);
    test.text("Asking Steam...");
    let part = |flags, goals| {
        test.take(PlayMsg::Goals {
            app: APP,
            flags,
            goals,
        });
    };
    part(
        PART_FIRST,
        vec![goal(true, true, "First"), goal(false, true, "")],
    );
    part(PART_LAST, vec![goal(false, false, "Third")]);
    let want = [
        "First. Do it. Achieved 1 Jan 1970, 00:09",
        "Hidden achievement. Not achieved",
        "Third. Do it. Not achieved",
    ];
    assert_eq!(test.labels(AccessibleRole::ListItem), want);
    assert!(!test.has_text("Asking"));
    // Shown again without asking again.
    test.click("Hide achievements");
    assert!(test.labels(AccessibleRole::ListItem).is_empty());
    test.click("Show achievements");
    assert!(test.sent().is_empty());
    // Only those in sight exist.
    part(
        PART_FIRST | PART_LAST,
        vec![goal(true, false, "Many"); 1000],
    );
    let rows = test.labels(AccessibleRole::ListItem).len();
    assert!((3..30).contains(&rows), "{rows}");
    test.click("Hide achievements");

    test.click("Show DLC");
    assert!(test.sent() == [see(See::Dlc)]);
    let part = |flags, dlc| {
        test.take(PlayMsg::Extras {
            app: APP,
            flags,
            dlc,
        });
    };
    part(PART_FAILED, vec![]);
    assert!(test.has_text("Steam knows no DLC"));
    test.click("Hide DLC");
    test.click("Show DLC");
    assert!(test.sent() == [see(See::Dlc)], "it had failed");
    let dlc = |id, installed, name: &str| DlcRow {
        id,
        installed,
        name: name.to_owned(),
    };
    part(3, vec![dlc(11, true, "Ab"), dlc(12, false, "")]);
    let want = ["Ab. Installed", "DLC 12. Not installed"];
    assert_eq!(test.labels(AccessibleRole::ListItem), want);
    test.text("Switch DLC on or off in Steam.");
}

#[test]
fn a_licence_is_accepted_only_after_its_page_was_open() {
    let test = Page::new("a_licence_is_accepted_only_after_its_page_was_open");
    let licence = |state| {
        test.take(PlayMsg::Licences {
            app: APP,
            licences: vec![LicenceRow {
                id: "60_eula_0".to_owned(),
                version: 3,
                state,
            }],
        });
    };
    test.facts(CAN_ACCEPT, PlayWhy::Licence, &[]);
    assert!(!test
        .labels(AccessibleRole::Button)
        .contains(&"Show licence".to_owned()));
    licence(LicenceState::Open);
    test.click("Show licence");
    test.text(
        "This accepts version 3 of the licence for your Steam account. Steam will not ask again.",
    );
    test.click("I accept");
    test.app
        .window
        .global::<ExtraView>()
        .invoke_accept_licence(0);
    assert!(test.sent().is_empty());
    test.click("Read the licence");
    let id = "60_eula_0".to_owned();
    assert!(test.sent() == [PlayOrder::ReadLicence { app: APP, id }]);
    licence(LicenceState::PageOpen);
    test.click("I accept");
    test.app
        .window
        .global::<ExtraView>()
        .invoke_accept_licence(0);
    assert!(
        test.sent()
            == [PlayOrder::Accept {
                request: 1,
                app: APP,
                version: 3,
                id: "60_eula_0".to_owned()
            }]
    );
    licence(LicenceState::Accepted);
    test.text("Version 3 of the licence is accepted.");
    assert!(!test.buttons().contains(&"I accept".to_owned()));
    licence(LicenceState::InSteam);
    test.text("Accept it in Steam.");
    // A build that may not accept says the same.
    licence(LicenceState::Open);
    test.facts(0, PlayWhy::Licence, &[]);
    test.text("Accept it in Steam.");
    assert_eq!(test.buttons(), [""; 0]);
}

#[test]
fn whatever_moves_a_button_is_told() {
    let test = Page::new("whatever_moves_a_button_is_told");
    let moved = || test.moved();
    moved();
    test.settle();
    assert!(!moved());
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, "")]);
    assert!(moved());
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, "")]);
    assert!(!moved());
    test.run(RunStep::Cloud, PlayWhy::None, 0);
    assert!(moved());
    test.unsaved(&[(OTHER, PlayWhy::Offline, true)]);
    assert!(moved());
    test.click("Show DLC");
    assert!(moved());
    test.click("Play");
    assert!(moved(), "a second click must not hit what comes next");
}

#[test]
fn hostile_names_stay_inside_the_window() {
    let mut test = Page::new("hostile_names_stay_inside_the_window");
    let long = "W".repeat(64);
    let ways: Vec<_> = (0..16).map(|n| (n, long.as_str())).collect();
    test.facts(CAN_PLAY | CAN_IN_STEAM, PlayWhy::Folder, &ways);
    test.click("Show achievements");
    test.click("Play");
    test.take(PlayMsg::Goals {
        app: APP,
        flags: 3,
        goals: vec![
            GoalRow {
                achieved: true,
                hidden: false,
                time: 1,
                name: "W".repeat(128),
                text: "W".repeat(255),
            };
            3
        ],
    });
    // As narrow as the window can be. The height shows everything, because what has scrolled away is
    // not found.
    test.0.resize((640, 2400), 1.0);
    test.shot("game-play-hostile");
    assert!(test.labels(AccessibleRole::ListItem).len() >= 2);
    for role in [
        AccessibleRole::Button,
        AccessibleRole::Text,
        AccessibleRole::ListItem,
    ] {
        for element in test.with_role(role) {
            let (at, size) = (element.absolute_position(), element.size());
            let label = element.accessible_label().unwrap_or_default();
            assert!(
                at.x >= 0.0 && at.x + size.width <= 640.5,
                "{label} at {at:?} {size:?}"
            );
        }
    }
}

// ---- pictures, in the order of `views` ----

fn show(t: &Test, msg: PlayMsg) {
    t.event(Event::Play(msg));
}

/// What every game gets while the gates are shut.
fn gate(app: u32) -> PlayMsg {
    PlayMsg::Play {
        app,
        can: 0,
        why: PlayWhy::Gate,
        cloud: Cloud::Unknown,
        always: false,
        options: vec![],
    }
}

fn open(t: &Test, id: u32) {
    t.app.window.global::<Main>().set_tab(Tab::Games);
    t.app.open_game(id);
    t.settle();
}

fn describe(t: &Test, id: u32) {
    t.event(Event::App(AppInfo {
        id,
        flags: INSTALL_KNOWN | INSTALLED,
        can: CAN_VERIFY | CAN_UNINSTALL,
        why: Why::None,
        needed: 0,
        on_disk: 9 << 30,
        path: r"X:\Made Up\steamapps\common\Amber Orchard".to_owned(),
    }));
}

pub fn shut_gate(t: &Test) {
    open(t, 1);
    describe(t, 1);
    show(t, gate(1));
}

pub fn ready(t: &Test) {
    show(
        t,
        facts(1, CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &[(0, "")]),
    );
}

pub fn ways(t: &Test) {
    let ways = [(0, "With DirectX 12"), (1, "Level editor"), (2, "")];
    show(t, facts(1, CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &ways));
    t.click(&t.button("Play"));
}

pub fn launch_text(t: &Test) {
    t.click(&t.button("Cancel"));
    show(
        t,
        facts(1, CAN_IN_STEAM | CAN_EDIT, PlayWhy::Online, &[(0, "")]),
    );
    show(
        t,
        PlayMsg::LaunchText {
            app: 1,
            state: TextState::Known,
            text: Secret::from_vec(b"-windowed".to_vec()),
        },
    );
    t.app
        .window
        .global::<ExtraView>()
        .invoke_toggle(Fold::LaunchOptions);
    tab(t, 9);
}

/// The page follows the focus.
fn tab(t: &Test, times: usize) {
    (0..times).for_each(|_| t.press(Key::Tab));
}

pub fn goals(t: &Test) {
    let view = t.app.window.global::<ExtraView>();
    view.invoke_toggle(Fold::LaunchOptions);
    view.invoke_toggle(Fold::Achievements);
    let goal = |n: u32| GoalRow {
        achieved: n % 2 == 0,
        hidden: n == 3,
        time: 1_700_000_000,
        name: format!("Made-up goal {n}"),
        text: "Find every one of the hidden orchards".to_owned(),
    };
    show(
        t,
        PlayMsg::Goals {
            app: 1,
            flags: PART_FIRST | PART_LAST,
            goals: (0..40).map(goal).collect(),
        },
    );
    tab(t, 12);
}

pub fn licence(t: &Test) {
    let view = t.app.window.global::<ExtraView>();
    view.invoke_toggle(Fold::Achievements);
    show(t, facts(1, CAN_ACCEPT, PlayWhy::Licence, &[]));
    let row = |id: &str, state| LicenceRow {
        id: id.to_owned(),
        version: 2,
        state,
    };
    let licences = vec![
        row("1_eula_0", LicenceState::PageOpen),
        row("1_eula_1", LicenceState::Accepted),
    ];
    show(t, PlayMsg::Licences { app: 1, licences });
    view.invoke_toggle(Fold::Licence);
    tab(t, 4);
}

pub fn running(t: &Test) {
    t.app.window.global::<Game>().invoke_back();
    show(t, run(2, RunStep::Running, PlayWhy::None, 0));
}

pub fn ask_stop(t: &Test) {
    t.click(&t.button("Stop"));
}

pub fn not_saved(t: &Test) {
    t.click(&t.button("Cancel"));
    show(t, run(0, RunStep::Idle, PlayWhy::None, 0));
    show(
        t,
        unsaved(&[
            (1, PlayWhy::Offline, true),
            (2, PlayWhy::Folder, false),
            (3, PlayWhy::Conflict, false),
        ]),
    );
}

pub fn ask_again(t: &Test) {
    t.click(&t.button("Try again"));
}

pub fn menu(t: &Test) {
    t.click(&t.button("Cancel"));
    show(t, unsaved(&[]));
    right_click(t, 1);
}

pub fn menu_end(t: &Test) {
    t.press(Key::Escape);
}

fn right_click(t: &Test, row: usize) {
    let at = t.with_role(AccessibleRole::ListItem)[row].absolute_position();
    let position = LogicalPosition::new(at.x + 100.0, at.y + 20.0);
    let button = PointerEventButton::Right;
    t.screen
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    t.screen
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    t.settle();
}

// ---- in the window ----

/// Every label in the window, of whatever role.
fn words(t: &Test) -> Vec<String> {
    let text = |e: ElementHandle| {
        let label = e.accessible_label().unwrap_or_default();
        format!("{label} {}", e.accessible_description().unwrap_or_default())
    };
    t.all().into_iter().map(text).collect()
}

#[test]
fn no_window_shows_play_while_the_gates_are_shut() {
    let mut test = Test::new("play-gates");
    test.resize((960, 1600), 1.0);
    test.library(variety());
    let check = |place: &str| {
        for text in words(&test) {
            let mut words = text.split(|c: char| !c.is_alphanumeric());
            assert!(!words.any(|word| word == "Play"), "{place}: {text}");
        }
        for label in ["Play", "Start in Steam", "I accept", "Stop"] {
            assert!(
                test.find(AccessibleRole::Button, label).is_none(),
                "{place}"
            );
        }
    };
    show(&test, run(0, RunStep::Idle, PlayWhy::None, 0));
    show(&test, unsaved(&[]));
    for key in ["1", "2", "3", "4", "5", "6", "7"] {
        test.control(key);
        check(key);
    }
    test.control("1");
    right_click(&test, 0);
    check("menu");
    test.press(Key::Escape);
    for id in 1..=8 {
        open(&test, id);
        describe(&test, id);
        show(&test, gate(id));
        assert!(test.has_text("hushwisp does not start games yet. Steam does it."));
        for fold in ["launch options", "achievements", "DLC"] {
            test.click(&test.button(&format!("Show {fold}")));
        }
        check("page");
        test.sent();
        // Not even if something outside of the window presses it.
        let view = test.app.window.global::<PlayView>();
        view.invoke_start();
        view.invoke_in_steam();
        let ask = test.app.window.global::<PlayAsk>();
        ask.invoke_way(0);
        ask.invoke_yes();
        assert!(test.sent().is_empty());
    }
}

#[test]
fn the_strips_stand_on_every_tab_but_the_first_page() {
    let test = Test::new("play-strips");
    test.library(variety());
    show(&test, run(1, RunStep::Running, PlayWhy::None, 0));
    show(&test, unsaved(&[(2, PlayWhy::Offline, true)]));
    for key in ["1", "2", "3", "4", "5", "6", "7"] {
        test.control(key);
        assert!(test.has_text("Amber Orchard is running"), "{key}");
        assert!(test.has_text("1 save is not in the cloud"), "{key}");
        test.button("Stop");
    }
    // Without a sign-in there are no names, and the saves are still only here.
    test.stage(Stage::Out);
    assert!(test.has_text("A game is running") && test.has_text("1 save is not in the cloud"));
    test.event(Event::Lost);
    assert!(!test.has_text("A game is running") && !test.has_text("1 save is not in the cloud"));
    assert!(test.find(AccessibleRole::Button, "Stop").is_none());
}

#[test]
fn a_strip_that_goes_leaves_the_keys_working() {
    let test = Test::new("play-strip-keys");
    test.library(variety());
    test.control("5");
    show(&test, run(1, RunStep::Running, PlayWhy::None, 0));
    test.sent();
    test.click(&test.button("Stop"));
    // Cancel has the focus, and Enter answers once.
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.control("1");
    assert!(test.tab() == Tab::Games);
    test.click(&test.button("Stop"));
    show(&test, run(1, RunStep::Saving, PlayWhy::None, 0));
    assert!(test.find(AccessibleRole::Button, "Cancel").is_none());
    test.control("5");
    assert!(test.tab() == Tab::Account);
    show(&test, run(1, RunStep::Idle, PlayWhy::None, 0));
    test.control("1");
    assert!(test.tab() == Tab::Games);

    // Backwards, the next button has the focus before the last one has lost it.
    for back in 0..=2 {
        show(&test, unsaved(&[(1, PlayWhy::Offline, true)]));
        test.click(&test.button("Done in Steam"));
        // Cancel. The focus is above the list now.
        test.press(Key::Return);
        let go = || {
            (0..3).for_each(|_| test.press(Key::Tab));
            (0..back).for_each(|_| test.press(Key::Backtab));
        };
        go();
        test.press(Key::Return);
        let ask = test.app.window.global::<PlayAsk>().get_confirm();
        assert_eq!(ask, ["Done in Steam", "Start in Steam", "Try again"][back]);
        test.press(Key::Return);
        go();
        show(&test, unsaved(&[]));
        test.control("5");
        assert!(test.tab() == Tab::Account, "{back}");
        test.control("1");
        assert!(test.tab() == Tab::Games, "{back}");
    }
}

/// Enter and the space key that are held down repeat themselves.
fn hold(t: &Test, key: Key) {
    let text: SharedString = key.into();
    t.screen
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    for _ in 0..5 {
        t.screen
            .dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
        t.settle();
    }
    t.screen.dispatch_event(WindowEvent::KeyReleased { text });
    t.settle();
}

#[test]
fn a_held_key_starts_and_accepts_nothing() {
    let test = Page::new("held-key");
    let ways = [(0, "One"), (1, "Two")];
    for key in [Key::Return, Key::Space] {
        test.open_page(Some(APP));
        test.facts(CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &ways);
        test.press(Key::Tab);
        // The question comes, and the key that is still down chooses nothing in it.
        hold(&test, key);
        assert!(test.sent().is_empty());
    }
    // The box is ticked once, not again and again.
    test.open_page(Some(APP));
    test.facts(0, PlayWhy::Online, &[]);
    test.press(Key::Tab);
    hold(&test, Key::Space);
    assert!(test.sent() == [act(1, APP, RunAct::AlwaysOn)]);
}

/// Two clicks at one place, 120 ms apart.
fn double_click(t: &Test, element: &ElementHandle) {
    t.hurry.set(true);
    let at = element.absolute_position();
    let size = element.size();
    let position = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
    let button = PointerEventButton::Left;
    for _ in 0..2 {
        t.screen
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        t.settle();
        t.screen
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        t.settle();
        mock_elapsed_time(Duration::from_millis(100));
    }
    t.hurry.set(false);
    t.settle();
}

#[test]
fn a_double_click_does_one_thing() {
    let test = Page::new("double");
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, "One"), (1, "Two")]);
    double_click(&test, &test.button("Play"));
    assert!(test.sent().is_empty(), "the second one hit a way to start");
    test.0.click(&test.button("Cancel"));

    let tick = test.with_role(AccessibleRole::Checkbox).remove(0);
    double_click(&test, &tick);
    assert!(test.sent() == [act(1, APP, RunAct::AlwaysOn)]);

    test.run(RunStep::Running, PlayWhy::None, 0);
    double_click(&test, &test.button("Stop"));
    assert!(test.sent().is_empty());
}

#[test]
fn a_click_on_what_has_just_moved_does_nothing() {
    let test = Page::new("moved");
    test.facts(CAN_PLAY, PlayWhy::None, &[(0, "")]);
    test.hurry.set(true);
    // The strip pushes the page down.
    test.run(RunStep::Ended, PlayWhy::NotStarted, 0);
    test.click("Play");
    let tick = test.with_role(AccessibleRole::Checkbox).remove(0);
    test.0.click(&tick);
    test.click("OK");
    assert!(test.sent().is_empty() && test.has_text("Steam did not start the game."));
    test.hurry.set(false);
    test.settle();
    test.click("Play");
    assert_eq!(test.sent().len(), 1);
}

#[test]
fn the_menu_of_a_game() {
    let test = Test::new("play-menu");
    test.library(variety());
    let choose = |steps: usize| {
        (0..steps).for_each(|_| test.press(Key::DownArrow));
        test.press(Key::Return);
    };
    let page = || test.app.window.global::<Game>().get_open();
    let back = || {
        test.app.window.global::<Game>().invoke_back();
        test.settle();
        test.sent();
    };
    let first = test.app.games.entry(1).unwrap().name;
    let row = test
        .rows()
        .iter()
        .position(|name| first == name.as_str())
        .unwrap();
    test.sent();

    right_click(&test, row);
    choose(1);
    assert!(page());
    assert!(test.sent() == [UiMsg::Watch(Watch::App(1))]);
    back();
    right_click(&test, row);
    choose(2);
    let what = RunAct::OpenFolder;
    let folder = PlayOrder::Act {
        request: 1,
        app: 1,
        what,
    };
    assert!(test.sent() == [UiMsg::Play(folder)] && !page());
    let why = PlayWhy::Folder;
    show(
        &test,
        PlayMsg::Answer {
            request: 1,
            app: 1,
            why,
            code: 0,
        },
    );
    assert!(test.has_text("The folder of this game could not be opened."));
    test.control("2");
    test.control("1");
    assert!(!test.has_text("The folder of this game could not be opened."));
    test.sent();

    for (steps, page) in [(3, WebPage::StoreApp), (4, WebPage::Workshop)] {
        // With the keyboard it is about the game that is selected.
        test.press(Key::Menu);
        choose(steps);
        assert!(test.sent() == [UiMsg::Web { page, id: 1 }]);
    }
    right_click(&test, row);
    choose(5);
    let (what, app) = (See::Goals, 1);
    let want = [
        UiMsg::Watch(Watch::App(1)),
        UiMsg::Play(PlayOrder::See { what, app }),
    ];
    assert!(test.sent() == want && test.has_text("Asking Steam..."));
    back();

    for (steps, act) in [(6, Act::Verify), (7, Act::Uninstall)] {
        right_click(&test, row);
        choose(steps);
        let ask = test.app.window.global::<Ask>();
        assert!(
            page() && !ask.get_open(),
            "the host has to describe it first"
        );
        describe(&test, 1);
        assert!(ask.get_open());
        assert_eq!(ask.get_confirm(), text::act(act));
        test.press(Key::Return);
        assert!(!ask.get_open());
        let changed = |msg: &UiMsg| matches!(msg, UiMsg::Change { .. });
        assert!(!test.sent().iter().any(changed));
        back();
    }
    // What was chosen is forgotten if no description comes soon, or with the page.
    right_click(&test, row);
    choose(7);
    mock_elapsed_time(Duration::from_secs(3));
    describe(&test, 1);
    assert!(!test.app.window.global::<Ask>().get_open());
    back();

    // A game that is not here has no folder.
    let other = test.app.games.entry(3).unwrap().name;
    let row = test
        .rows()
        .iter()
        .position(|name| other == name.as_str())
        .unwrap();
    right_click(&test, row);
    choose(2);
    assert!(!test.sent().iter().any(|m| matches!(m, UiMsg::Play(_))));
}

#[test]
fn the_menu_stays_with_its_game() {
    let test = Test::new("play-menu-moved");
    test.library(variety());
    test.app.window.global::<Library>().set_show(1);
    test.app.window.global::<Library>().invoke_filter_edited();
    test.settle();
    assert_eq!(test.rows().len(), 2);
    test.sent();
    right_click(&test, 1);
    // The one above it goes while the menu is open.
    let flags = INSTALL_KNOWN | INSTALLED;
    test.event(Event::RowState {
        id: 2,
        flags: INSTALL_KNOWN,
    });
    test.press(Key::DownArrow);
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::Watch(Watch::App(1))]);
    test.app.window.global::<Game>().invoke_back();
    test.settle();
    test.sent();
    // A click that was aimed at the row that stood there.
    test.hurry.set(true);
    test.event(Event::RowState { id: 2, flags });
    right_click(&test, 0);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    test.hurry.set(false);
    let opened = |id| UiMsg::Watch(Watch::App(id));
    assert!(!test.sent().contains(&opened(2)));
}

#[test]
fn quit_and_sign_out_ask_while_a_save_is_only_here() {
    let test = Test::new("play-leave");
    test.library(variety());
    test.control("5");
    let quit_says = |want: &str| {
        test.click(&test.button("Quit"));
        assert!(test.sent().is_empty() && test.has_text(want), "{want}");
        test.press(Key::Return);
        assert!(test.sent().is_empty());
    };
    test.sent();
    show(&test, unsaved(&[(0, PlayWhy::Disk, false)]));
    quit_says(text::LIST_DAMAGED);
    show(&test, unsaved(&[]));
    show(&test, run(1, RunStep::Saving, PlayWhy::None, 0));
    quit_says(
        "A save is still being copied to the Steam cloud. If that is stopped, it may stay only on \
         this PC.",
    );
    show(&test, run(1, RunStep::Ended, PlayWhy::None, 0));
    show(&test, unsaved(&[(1, PlayWhy::Offline, true)]));
    test.click(&test.button("Quit"));
    assert!(test.sent().is_empty() && test.has_text("One save is only on this PC."));
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.click(&test.button("Sign out"));
    assert!(test.has_text("One save is only on this PC."));
    test.click(&test.button("Sign out"));
    assert!(test.sent() == [UiMsg::SignOut]);
}

#[test]
fn a_refused_quit_says_what_goes_on() {
    let test = Test::new("play-denied");
    test.library(variety());
    for (step, stays, want) in [
        (RunStep::Cloud, false, text::STILL_STARTING),
        (RunStep::Saving, false, text::STILL_SAVING),
        (RunStep::Saving, true, text::STILL_BUSY),
    ] {
        show(
            &test,
            PlayMsg::Run {
                app: 1,
                step,
                why: PlayWhy::None,
                code: 0,
                foreign: false,
                stays,
            },
        );
        test.event(Event::Denied(Denial::Saving));
        assert!(test.has_text(want));
        assert_eq!(want.contains("cloud"), want == text::STILL_SAVING);
    }
}

#[test]
fn a_tab_that_is_left_keeps_no_question_and_no_half_list() {
    let test = Page::new("left");
    test.facts(CAN_IN_STEAM, PlayWhy::Online, &[]);
    test.click("Show achievements");
    test.click("Start in Steam");
    test.0.control("5");
    test.0.control("1");
    assert_eq!(test.buttons(), ["Start in Steam"]);
    assert!(!test.has_text("Asking"));
    test.sent();
    // So it can be asked again.
    test.click("Show achievements");
    let (what, app) = (See::Goals, APP);
    assert!(test.sent() == [PlayOrder::See { what, app }]);
}

#[test]
fn a_page_question_gives_way_to_another_one() {
    let test = Page::new("two-questions");
    describe(&test, APP);
    test.facts(CAN_IN_STEAM, PlayWhy::Online, &[]);
    test.click("Start in Steam");
    test.click("Uninstall");
    assert_eq!(test.buttons(), ["Uninstall", "Cancel"]);
    test.press(Key::Return);
    assert!(!test.has_text("hushwisp closes its connection"));
    assert!(test.sent().is_empty());
}

#[test]
fn nothing_of_a_page_is_left_for_the_next_user() {
    let test = Page::new("next-user");
    let text = Secret::from_vec(b"+password made-up".to_vec());
    let state = TextState::Known;
    test.take(PlayMsg::LaunchText {
        app: APP,
        state,
        text,
    });
    let view = test.app.window.global::<ExtraView>();
    assert!(view.get_launch_text().contains("made-up"));
    test.stage(Stage::Out);
    assert_eq!(view.get_launch_text(), "");
}

#[test]
fn a_licence_that_is_accepted_gives_the_focus_back() {
    let test = Page::new("licence-focus");
    let licence = |state| {
        let id = "60_eula_0".to_owned();
        let licences = vec![LicenceRow {
            id,
            version: 3,
            state,
        }];
        test.take(PlayMsg::Licences { app: APP, licences });
    };
    test.facts(CAN_ACCEPT, PlayWhy::Licence, &[]);
    licence(LicenceState::PageOpen);
    test.click("Show licence");
    test.click("I accept");
    assert_eq!(test.sent().len(), 1);
    test.answer(1, PlayWhy::None);
    licence(LicenceState::Accepted);
    // Back has it.
    test.press(Key::Return);
    assert!(!test.app.window.global::<Game>().get_open());
}

#[test]
fn a_question_on_the_page_is_in_sight() {
    let mut test = Test::new("play-in-sight");
    test.resize(SMALL, 1.0);
    test.library(variety());
    open(&test, 2);
    describe(&test, 2);
    let ways = [(0, "One"), (1, "Two"), (2, "Three")];
    show(&test, facts(2, CAN_PLAY, PlayWhy::None, &ways));
    test.press(Key::Tab);
    test.press(Key::Return);
    for label in ["One", "Cancel"] {
        let button = test.button(label);
        let (at, size) = (button.absolute_position(), button.size());
        assert!(at.y > 60.0 && at.y + size.height <= 480.5, "{label} {at:?}");
    }
    test.press(Key::Return);
    assert!(!test.sent().iter().any(|msg| matches!(msg, UiMsg::Play(_))));
}
