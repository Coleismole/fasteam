//! Starting a game and the page of a game, drawn into memory. Nothing appears on the screen.
//!
//! These parts are not in the window yet, and their messages not in `fasteam-ipc`. So this program
//! puts them into a window of its own and takes in the files of both. Once they are joined, these
//! tests belong to `src/tests`.
#![allow(dead_code, unused_imports)]

// The messages and what they need.
#[path = "../../ipc/src/content.rs"]
mod content;
#[path = "../../ipc/src/library.rs"]
mod library;
#[path = "../../ipc/src/play.rs"]
mod messages;
#[path = "../../ipc/src/social.rs"]
mod social;
#[path = "../../ipc/src/types.rs"]
mod types;
#[path = "../../ipc/src/web.rs"]
mod web;
#[path = "../../ipc/src/wire.rs"]
mod wire;

#[path = "../src/fonts.rs"]
mod fonts;
#[path = "../src/play.rs"]
mod play;
#[path = "../src/text.rs"]
mod text;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use content::*;
use fasteam_ipc::Secret;
use i_slint_backend_testing::{
    get_mocked_time, mock_elapsed_time, AccessibleLiveness, AccessibleRole, ElementHandle,
    ElementQuery,
};
use library::*;
use messages::*;
use play::{Games, Hooks, Views};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, PhysicalSize, PlatformError, Rgb8Pixel};
use social::*;
use types::*;
use web::*;
use wire::*;

/// library.rs wants these from lib.rs. They name the files of covers, which is no matter here.
const FNV_OFFSET: u64 = 0;
fn fnv1a(hash: u64, _: &[u8]) -> u64 {
    hash
}

slint::slint! {
    #[edition = "1.19"]
    import { ScrollView } from "std-widgets.slint";
    import { Aim } from "../src/ui/state.slint";
    import { AskPlace, PlayAsk, PlayPart, PlayView, RunStrips, RunView, UnsavedItem } from "../src/ui/play.slint";
    import { DlcItem, ExtraPart, ExtraView, Fold, GoalItem, LicenceItem } from "../src/ui/extras.slint";
    export { Aim, AskPlace, PlayAsk, PlayView, RunView, UnsavedItem, DlcItem, ExtraView, Fold, GoalItem, LicenceItem }

    export component Demo inherits Window {
        scroll := ScrollView {
            content-width: self.visible-width;
            content-height: max(self.visible-height, parts.preferred-height);
            parts := VerticalLayout {
                width: scroll.visible-width;
                alignment: start;
                spacing: 12px;
                RunStrips { }
                PlayPart { }
                ExtraPart { }
            }
        }
    }
}

struct Screen(Rc<MinimalSoftwareWindow>);

impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(get_mocked_time())
    }
}

const APP: u32 = 2_000_000_060;
const OTHER: u32 = 2_000_000_070;
const NAME: &str = "Sample Program 6";

struct Test {
    window: Demo,
    screen: Rc<MinimalSoftwareWindow>,
    games: Rc<Games>,
    sent: Rc<RefCell<Vec<PlayOrder>>>,
    moved: Rc<Cell<u32>>,
}

fn views<'a>(window: &'a Demo) -> Views<'a> {
    Views {
        ask: window.global::<PlayAsk>(),
        play: window.global::<PlayView>(),
        run: window.global::<RunView>(),
        extra: window.global::<ExtraView>(),
    }
}

impl Test {
    fn new() -> Self {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Screen(screen.clone()))).unwrap();
        let window = Demo::new().unwrap();
        // The window has its own test for clicks that were aimed at something else.
        window.global::<Aim>().on_steady(|| true);
        let (sent, moved) = (Rc::<RefCell<Vec<_>>>::default(), Rc::<Cell<u32>>::default());
        let (out, count) = (sent.clone(), moved.clone());
        let games = Games::new(Hooks {
            send: Box::new(move |order| out.borrow_mut().push(order)),
            name: Box::new(|app| match app {
                APP => NAME.to_owned(),
                OTHER => "\u{30c6}\u{30b9}\u{30c8} 7".to_owned(),
                _ => String::new(),
            }),
            time: Box::new(|seconds| format!("time {seconds}")),
            moved: Box::new(move || count.set(count.get() + 1)),
        });
        let weak = window.as_weak();
        let shown = Rc::downgrade(&games);
        let refresh = move || {
            if let (Some(window), Some(games)) = (weak.upgrade(), shown.upgrade()) {
                games.show(&views(&window));
            }
        };
        games.connect(&views(&window), Rc::new(refresh));
        window.show().unwrap();
        screen.set_size(PhysicalSize::new(960, 1600));
        let test = Test {
            window,
            screen,
            games,
            sent,
            moved,
        };
        test.games.open_page(Some(APP));
        test.show();
        test
    }

    fn show(&self) {
        self.games.show(&views(&self.window));
        self.settle();
    }

    fn settle(&self) -> Vec<Rgb8Pixel> {
        let size = self.screen.size();
        let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
        for _ in 0..3 {
            mock_elapsed_time(Duration::from_millis(200));
            self.screen.request_redraw();
            self.screen.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, size.width as usize);
            });
        }
        pixels
    }

    /// With `FASTEAM_SHOTS=<folder>` the view is also written there as a picture.
    fn shot(&self, name: &str) {
        let pixels = self.settle();
        assert!(pixels.iter().any(|p| *p != pixels[0]), "{name} is empty");
        if let Some(folder) = std::env::var_os("FASTEAM_SHOTS") {
            let size = self.screen.size();
            let mut out = format!("P6 {} {} 255\n", size.width, size.height).into_bytes();
            out.extend(pixels.iter().flat_map(|p| [p.r, p.g, p.b]));
            let file = std::path::Path::new(&folder).join(format!("play-{name}.ppm"));
            std::fs::write(file, out).unwrap();
        }
    }

    fn take(&self, msg: PlayMsg) {
        self.games.take(msg);
        self.show();
    }

    fn sent(&self) -> Vec<PlayOrder> {
        self.sent.borrow_mut().drain(..).collect()
    }

    fn with_role(&self, role: AccessibleRole) -> Vec<ElementHandle> {
        ElementQuery::from_root(&self.window)
            .match_accessible_role(role)
            .find_all()
    }

    fn labels(&self, role: AccessibleRole) -> Vec<String> {
        let label = |e: &ElementHandle| e.accessible_label().unwrap_or_default().into();
        self.with_role(role).iter().map(label).collect()
    }

    fn buttons(&self) -> Vec<String> {
        // Those that are always there do not matter here.
        let mut all = self.labels(AccessibleRole::Button);
        all.retain(|label| !label.starts_with("Show ") && !label.starts_with("Hide "));
        all
    }

    fn button(&self, label: &str) -> ElementHandle {
        let all = self.with_role(AccessibleRole::Button);
        all.into_iter()
            .find(|e| e.accessible_label().is_some_and(|text| text == label))
            .unwrap_or_else(|| panic!("no button {label}"))
    }

    fn click(&self, label: &str) {
        self.button(label)
            .mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    /// The button that answers a question. Another one with the same word can stand beside it, but
    /// only this one says the whole question.
    fn confirm(&self, label: &str) {
        let all = self.with_role(AccessibleRole::Button).into_iter();
        let mut all = all.filter(|e| {
            let text = e.accessible_description().unwrap_or_default();
            e.accessible_label().is_some_and(|text| text == label) && text.len() > 40
        });
        let button = all.next().unwrap();
        button.mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    fn press(&self, text: &str) {
        let text: slint::SharedString = text.into();
        self.screen
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.screen
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.settle();
    }

    fn text(&self, want: &str) -> ElementHandle {
        let all = self.with_role(AccessibleRole::Text);
        let found = all
            .into_iter()
            .find(|e| e.accessible_label().is_some_and(|text| text == want));
        found.unwrap_or_else(|| panic!("no {want:?} in {:?}", self.labels(AccessibleRole::Text)))
    }

    fn has_text(&self, part: &str) -> bool {
        let all = self.labels(AccessibleRole::Text);
        all.iter().any(|text| text.contains(part))
    }

    fn facts(&self, can: u8, why: PlayWhy, ways: &[(u32, &str)]) {
        let option = |(number, text): &(u32, &str)| PlayOption {
            number: *number,
            text: (*text).to_owned(),
        };
        self.take(PlayMsg::Play {
            app: APP,
            can,
            why,
            cloud: Cloud::Same,
            always: false,
            options: ways.iter().map(option).collect(),
        });
    }

    fn run(&self, step: RunStep, why: PlayWhy, code: u8) {
        self.take(PlayMsg::Run {
            app: APP,
            step,
            why,
            code,
            foreign: false,
            stays: false,
        });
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
        let row = |&(app, why, again): &_| UnsavedApp { app, why, again };
        self.take(PlayMsg::Unsaved(rows.iter().map(row).collect()));
    }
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
        for text in [play::why(reason, 1, None), play::why_unsaved(reason, None)] {
            assert_eq!(text.is_empty(), reason == PlayWhy::None, "{}", reason as u8);
            assert!(text.is_empty() || text.ends_with(['.', ')']), "{text}");
        }
    }
    let times = Some(["A".to_owned(), "B".to_owned()]);
    let clash = play::why(PlayWhy::Conflict, 0, times);
    assert!(clash.contains("differ. This PC: A. Cloud: B. Nothing was changed."));
    let clash = play::why(PlayWhy::Conflict, 0, None);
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
        let text = play::why(PlayWhy::Steam, code, None);
        assert!(
            text.contains(part) && text.ends_with(&format!("(code {code})")),
            "{text}"
        );
    }
    assert_ne!(
        play::why(PlayWhy::Offline, 0, None),
        play::why_unsaved(PlayWhy::Offline, None)
    );
    assert_eq!(play::only_here(1), "One save is only on this PC.");
}

#[test]
fn the_word_play_needs_the_permission_of_the_host() {
    let test = Test::new();
    assert_eq!(test.buttons(), [""; 0]);
    for reason in all_reasons().skip(1) {
        test.facts(
            CAN_IN_STEAM | CAN_STOP | CAN_ACCEPT | CAN_EDIT,
            reason,
            &[(0, "")],
        );
        assert_eq!(test.buttons(), ["Start in Steam"]);
        test.text(&play::why(reason, 0, None));
        assert!(!test.has_text("overlay"));
        // Not even if something presses it from outside.
        test.window.global::<PlayView>().invoke_start();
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
    test.games.open_page(None);
    test.show();
    assert_eq!(test.buttons(), [""; 0]);
}

#[test]
fn the_line_about_the_cloud() {
    let test = Test::new();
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
        let text = play::cloud(state);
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
}

#[test]
fn a_double_click_starts_one_game() {
    let test = Test::new();
    test.facts(CAN_PLAY, PlayWhy::None, &[(2, "")]);
    let play = test.window.global::<PlayView>();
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
    let text = test.text(&play::why(PlayWhy::CloudUnknown, 0, None));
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
    let test = Test::new();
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
fn a_run_from_start_to_end() {
    let test = Test::new();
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
    let test = Test::new();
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
        here: 5,
        cloud: 6,
    };
    let test = Test::new();
    test.run(RunStep::Idle, PlayWhy::Conflict, 0);
    test.take(clash);
    assert!(test.has_text("This PC: time 5. Cloud: time 6."));
    test.run(RunStep::Preparing, PlayWhy::None, 0);
    test.run(RunStep::Cloud, PlayWhy::None, 0);
    test.run(RunStep::Idle, PlayWhy::Conflict, 0);
    assert!(test.has_text("differ. Nothing was changed."));
    test.run(RunStep::Idle, PlayWhy::None, 0);

    let conflict = [(OTHER, PlayWhy::Conflict, false)];
    test.unsaved(&conflict);
    test.take(PlayMsg::Clash {
        app: OTHER,
        here: 7,
        cloud: 8,
    });
    assert!(test.has_text("This PC: time 7. Cloud: time 8."));
    test.unsaved(&conflict);
    assert!(test.has_text("differ. Nothing was changed.") && !test.has_text("time 7"));
}

#[test]
fn cancel_and_stop() {
    let test = Test::new();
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
    let test = Test::new();
    test.run(RunStep::Running, PlayWhy::None, 0);
    test.click("Stop");
    test.run(RunStep::Saving, PlayWhy::None, 0);
    assert!(!test.has_text("?") && test.buttons().is_empty());
}

#[test]
fn a_game_that_fasteam_did_not_start() {
    let test = Test::new();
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
    assert!(test.has_text("A game: This game was not started by fasteam"));
    test.click("OK");
    assert!(!test.has_text("A game"));
}

#[test]
fn saves_that_are_not_in_the_cloud() {
    let test = Test::new();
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
    test.click("Done in Steam");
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
        here: 5,
        cloud: 6,
    });
    test.unsaved(&[
        (0, PlayWhy::Disk, false),
        (OTHER, PlayWhy::Offline, false),
        (APP, PlayWhy::Conflict, false),
    ]);
    assert_eq!(test.games.unsaved(), 2);
    test.text("2 saves are not in the cloud");
    test.text("The list of saves that are only on this PC was damaged.");
    let one = [
        "Done in Steam",
        "Start in Steam",
        "Done in Steam",
        "Start in Steam",
        "Done in Steam",
    ];
    assert_eq!(test.buttons(), one);
    test.take(PlayMsg::Clash {
        app: APP,
        here: 5,
        cloud: 6,
    });
    assert!(test.has_text("This PC: time 5. Cloud: time 6."));
    test.facts(CAN_PLAY | CAN_IN_STEAM, PlayWhy::None, &[(0, "")]);
    test.run(RunStep::Running, PlayWhy::None, 0);
    test.click("Show launch options");
    test.shot("all");
    test.games.open_page(None);
    test.run(RunStep::Idle, PlayWhy::None, 0);
    test.click("Done in Steam");
    assert!(test.sent() == [act(4, 0, RunAct::DoneInSteam)]);
    test.unsaved(&[]);
    assert!(!test.has_text("cloud") && test.buttons().is_empty());
}

#[test]
fn a_later_try_and_a_start_in_steam_after_their_questions() {
    let test = Test::new();
    test.unsaved(&[(APP, PlayWhy::Offline, true)]);
    test.click("Try again");
    test.confirm("Try again");
    assert!(test.sent() == [act(1, APP, RunAct::SaveAgain)]);
    test.answer(1, PlayWhy::None);
    test.click("Start in Steam");
    test.text(&format!(
        "fasteam closes its connection, and Steam starts {NAME}. Downloads here stop."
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
    let test = Test::new();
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
    let test = Test::new();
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
    let view = test.window.global::<ExtraView>();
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
    test.games.open_page(Some(APP));
    test.facts(CAN_EDIT, PlayWhy::Online, &[]);
    text(TextState::OnlyShown, "long");
    test.click("Show launch options");
    assert_eq!(view.get_launch_text(), "long");
    assert!(!view.get_launch_editable());
    test.text("This text can only be changed in Steam.");
    test.games.open_page(None);
    test.show();
    assert_eq!(view.get_launch_text(), "");
}

#[test]
fn achievements_and_dlc_are_loaded_when_they_are_opened() {
    let test = Test::new();
    test.facts(0, PlayWhy::Online, &[]);
    let see = |what| PlayOrder::See { what, app: APP };
    let goal = |achieved, hidden, name: &str| GoalRow {
        achieved,
        hidden,
        time: if achieved { 9 } else { 0 },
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
        "First. Do it. Achieved time 9",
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
    let test = Test::new();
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
    test.window.global::<ExtraView>().invoke_accept_licence(0);
    assert!(test.sent().is_empty());
    test.click("Read the licence");
    let id = "60_eula_0".to_owned();
    assert!(test.sent() == [PlayOrder::ReadLicence { app: APP, id }]);
    licence(LicenceState::PageOpen);
    test.click("I accept");
    test.window.global::<ExtraView>().invoke_accept_licence(0);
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
    let test = Test::new();
    let moved = || test.moved.replace(0) > 0;
    moved();
    test.show();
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
    assert!(!moved(), "only the state of the button has changed");
}

#[test]
fn hostile_names_stay_inside_the_window() {
    let test = Test::new();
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
    test.screen.set_size(PhysicalSize::new(640, 2400));
    test.shot("hostile");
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
