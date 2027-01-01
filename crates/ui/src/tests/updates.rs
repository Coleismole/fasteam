//! The first page, the question after a sign-in, the tabs Settings and About, and the line about a
//! new version.

use hushwisp_ipc::{
    Link as To, Notify, Own, Pc, Presence, Show, Shown, Social, UiMsg, Update, UpdateAct,
    UpdateChoice, UpdateState, UpdateWhy, WebState, MAY_ANNOUNCE, WELCOME,
};

use super::*;

const NEW: [u16; 3] = [0, 6, 0];

const IDLE: Update = Update {
    state: UpdateState::Idle,
    ..Update::OFF
};

const FOUND: Update = Update {
    state: UpdateState::Found,
    version: NEW,
    date: *b"2027-02-01",
    size: 12_900_000,
    choice: UpdateChoice::Daily,
    ..Update::OFF
};

const INSTALLED_HERE: Pc = Pc {
    steam: true,
    installed: true,
    autostart: false,
};

/// Nobody has chosen what friends see.
const UNSET: Social = Social {
    can: MAY_ANNOUNCE,
    own: Presence::Unset,
    shown: Shown::Nothing,
    ..Social::START
};

impl Test {
    fn welcome(&self, update: Update, pc: Pc) {
        self.event(Event::State(Snapshot {
            state: CoreState::Parked,
            park: ParkReason::Welcome,
            ..Snapshot::START
        }));
        self.event(Event::Social(Social::START));
        self.event(Event::Pc(pc));
        self.event(Event::Update(update));
    }

    fn update(&self, update: Update) {
        self.event(Event::Update(update));
    }

    fn failed(&self, why: UpdateWhy, version: [u16; 3]) {
        self.update(Update {
            state: UpdateState::Failed,
            why,
            version,
            ..FOUND
        });
    }

    fn is_on(&self, label: &str) -> bool {
        self.button(label).accessible_enabled() == Some(true)
    }

    fn choice(&self, start: &str) -> ElementHandle {
        let found = self
            .with_role(AccessibleRole::RadioButton)
            .into_iter()
            .find(|e| e.accessible_label().unwrap_or_default().starts_with(start));
        found.unwrap_or_else(|| panic!("no choice {start}"))
    }

    fn tick(&self, start: &str) -> ElementHandle {
        let found = self
            .with_role(AccessibleRole::Checkbox)
            .into_iter()
            .find(|e| e.accessible_label().unwrap_or_default().starts_with(start));
        found.unwrap_or_else(|| panic!("no box {start}"))
    }

    fn has_words(&self, words: &str) -> bool {
        let texts = self.labels(AccessibleRole::Text);
        texts.iter().any(|text| text.contains(words))
    }
}

// ---- pictures ----

pub fn welcome(t: &Test) {
    t.welcome(IDLE, INSTALLED_HERE);
}

pub fn welcome_no_steam(t: &Test) {
    let pc = Pc {
        steam: false,
        installed: false,
        autostart: false,
    };
    t.welcome(IDLE, pc);
}

/// The lower part, with everything chosen.
pub fn welcome_end(t: &Test) {
    t.welcome(IDLE, INSTALLED_HERE);
    t.press(Key::Tab);
    t.press(Key::Space);
    // The two choices of updates, the menu of the notices, and the start with Windows.
    (0..4).for_each(|_| t.press(Key::Tab));
    t.press(Key::Backtab);
    t.press(Key::Backtab);
    t.press(Key::Space);
    (0..2).for_each(|_| t.press(Key::Tab));
}

pub fn announce(t: &Test) {
    t.control("1");
    t.stage(Stage::Qr);
    t.stage(Stage::Connecting);
    t.library(many(3));
    t.event(Event::Social(UNSET));
}

pub fn announce_later(t: &Test) {
    t.click(&t.button("Decide later"));
}

pub fn settings(t: &Test) {
    t.event(Event::Pc(INSTALLED_HERE));
    t.update(Update {
        choice: UpdateChoice::Daily,
        last_look: 1,
        ..IDLE
    });
    t.event(Event::Social(Social {
        notify: Notify::Name,
        ..Social::START
    }));
    t.control("7");
}

pub fn found(t: &Test) {
    t.update(FOUND);
}

pub fn ask(t: &Test) {
    t.click(&t.button("Update"));
}

pub fn not_installed(t: &Test) {
    t.click(&t.button("Cancel"));
    t.update(Update {
        why: UpdateWhy::NotInstalled,
        ..FOUND
    });
}

pub fn loading(t: &Test) {
    t.update(Update {
        state: UpdateState::Loading,
        percent: 45,
        ..FOUND
    });
}

pub fn not_closed(t: &Test) {
    t.failed(UpdateWhy::NotClosed, NEW);
}

pub fn not_signed(t: &Test) {
    t.failed(UpdateWhy::Signature, [0; 3]);
}

pub fn about(t: &Test) {
    t.control("6");
}

pub fn about_result(t: &Test) {
    t.failed(UpdateWhy::Net, [0; 3]);
}

pub fn end(t: &Test) {
    t.update(Update::OFF);
    t.control("1");
}

// ---- the first page ----

#[test]
fn the_first_page_hides_everything_else() {
    let test = Test::new("welcome");
    test.welcome(IDLE, INSTALLED_HERE);
    assert!(test.labels(AccessibleRole::Tab).is_empty());
    test.control("7");
    assert_eq!(test.tab(), Tab::Games);
    // The text of the specification, word for word.
    for text in [
        "hushwisp is unofficial. Valve did not make, check or approve it.",
        "It may break the Steam Subscriber Agreement. Valve can restrict or close accounts for \
         that. You could lose access to your games.",
        "Quit hushwisp before you play. Cloud saves have not been tested with it.",
        "While it runs, updates that Steam starts by itself are held back.",
        "When you open Steam, hushwisp gives way.",
    ] {
        assert!(test.has_text(text), "{text}");
    }
    test.click(&test.button("Quit"));
    assert!(test.sent() == [UiMsg::Quit]);
    test.event(Event::Lost);
    assert!(test.has_text(text::LOST), "it does not hide this");
}

#[test]
fn nothing_starts_without_the_box_and_the_choice() {
    let test = Test::new("welcome-start");
    test.welcome(IDLE, INSTALLED_HERE);
    let once = || test.choice("Look for a new version once a day.");
    let never = || test.choice("Do not look");
    // Nothing is chosen before the user does it.
    assert_eq!(once().accessible_checked(), Some(false));
    assert_eq!(never().accessible_checked(), Some(false));
    let understood = || test.tick("I have understood this");
    assert_eq!(understood().accessible_checked(), Some(false));
    let start = || test.app.window.global::<ThisPc>().invoke_start();

    assert!(!test.is_on("Start hushwisp"));
    test.press(Key::Tab);
    test.press(Key::Return);
    assert_eq!(understood().accessible_checked(), Some(true));
    assert!(!test.is_on("Start hushwisp"), "without the choice");
    start();
    assert!(test.sent().is_empty(), "not even if something calls it");

    never().invoke_accessible_default_action();
    test.settle();
    assert!(test.sent() == [UiMsg::SetUpdates(UpdateChoice::Off)]);
    assert_eq!(never().accessible_checked(), Some(true));
    understood().invoke_accessible_default_action();
    test.settle();
    assert!(!test.is_on("Start hushwisp"), "without the box");
    understood().invoke_accessible_default_action();
    test.settle();
    once().invoke_accessible_default_action();
    test.settle();
    test.click(&test.button("Start hushwisp"));
    start();
    let want = [
        UiMsg::SetUpdates(UpdateChoice::Daily),
        UiMsg::Accept { text: WELCOME },
    ];
    assert!(test.sent() == want, "once, after the choice");

    // A refusal can be tried again.
    assert!(!test.is_on("Start hushwisp"));
    test.event(Event::Denied(Denial::NotNow));
    assert!(test.has_text(text::denied(Denial::NotNow)));
    assert!(test.is_on("Start hushwisp"));

    test.event(Event::State(Snapshot::START));
    assert_eq!(test.labels(AccessibleRole::Tab).len(), 7);
    assert!(test.has_text(text::STARTING));
}

#[test]
fn a_build_without_keys_asks_nothing_about_updates() {
    let test = Test::new("welcome-off");
    test.welcome(Update::OFF, INSTALLED_HERE);
    assert!(test.with_role(AccessibleRole::RadioButton).is_empty());
    test.press(Key::Tab);
    test.press(Key::Space);
    test.click(&test.button("Start hushwisp"));
    assert!(test.sent() == [UiMsg::Accept { text: WELCOME }]);
    test.event(Event::State(Snapshot::START));
    test.control("6");
    assert!(test.find(AccessibleRole::Button, "Look now").is_none());
    test.control("7");
    assert!(test.with_role(AccessibleRole::RadioButton).is_empty());
}

#[test]
fn the_first_page_knows_this_pc() {
    let test = Test::new("welcome-pc");
    let none = Pc {
        steam: false,
        installed: false,
        autostart: false,
    };
    test.welcome(IDLE, none);
    assert!(test.has_text("Steam is not installed for this Windows user."));
    test.button("Get Steam").invoke_accessible_default_action();
    test.button("Look again").invoke_accessible_default_action();
    assert!(test.sent() == [UiMsg::Open(To::GetSteam), UiMsg::FindSteam]);
    let autostart = || test.tick("Start hushwisp when I sign in to Windows");
    assert_eq!(autostart().accessible_enabled(), Some(false));

    test.event(Event::Pc(INSTALLED_HERE));
    assert!(test.has_words("Steam was found on this PC."));
    assert!(test.find(AccessibleRole::Button, "Get Steam").is_none());
    autostart().invoke_accessible_default_action();
    assert!(test.sent() == [UiMsg::SetAutostart(true)]);
    // It shows what the host says.
    test.event(Event::Pc(INSTALLED_HERE));
    assert_eq!(autostart().accessible_checked(), Some(false));

    let notices = test.find(AccessibleRole::Combobox, "Notices").unwrap();
    assert_eq!(
        notices.accessible_value().as_deref(),
        Some("Without a name")
    );
    // The keys still work after the button is gone.
    test.press(Key::Tab);
    test.press(Key::Space);
    assert_eq!(
        test.tick("I have understood this").accessible_checked(),
        Some(true)
    );
}

#[test]
fn a_held_key_ticks_no_box() {
    let test = Test::new("welcome-held");
    test.welcome(
        IDLE,
        Pc {
            steam: false,
            ..INSTALLED_HERE
        },
    );
    let box_is_on = || test.tick("I have understood this").accessible_checked() == Some(true);
    // The box, two choices, "Get Steam", "Look again": the consent is not for that button.
    test.press(Key::Tab);
    test.press(Key::Tab);
    test.press(Key::Tab);
    test.push(Key::Return);
    test.hold(Key::Return);
    assert!(test.sent() == [UiMsg::FindSteam]);
    assert!(!box_is_on());

    test.press(Key::Tab);
    for on in [true, false] {
        test.push(Key::Space);
        test.hold(Key::Space);
        assert_eq!(box_is_on(), on);
    }
    test.push(Key::Return);
    test.hold(Key::Return);
    assert!(box_is_on());
}

#[test]
fn the_keys_reach_the_whole_first_page() {
    let mut test = Test::new("welcome-keys");
    test.resize(SMALL, 1.0);
    test.welcome(IDLE, INSTALLED_HERE);
    let visible = |element: ElementHandle| {
        let (at, size) = (element.absolute_position(), element.size());
        // Below are the line and the buttons.
        at.y >= 26.0 && at.y + size.height <= SMALL.1 as f32 - 50.0
    };
    test.press(Key::Tab);
    assert!(visible(test.tick("I have understood this")));
    test.press(Key::Tab);
    assert!(visible(test.choice("Look for a new version once a day.")));
    test.press(Key::Tab);
    test.press(Key::Tab);
    test.press(Key::Tab);
    assert!(visible(
        test.tick("Start hushwisp when I sign in to Windows")
    ));
    test.press(Key::Space);
    assert!(test.sent() == [UiMsg::SetAutostart(true)]);
}

// ---- after the first sign-in ----

#[test]
fn a_new_sign_in_asks_what_friends_see() {
    let test = Test::new("announce");
    test.ready(Logon::Out);
    let asks = || test.has_text("How should your friends see you?");
    // A saved sign-in does not ask.
    test.library(many(3));
    test.event(Event::Social(UNSET));
    assert!(!asks());

    test.stage(Stage::Out);
    test.stage(Stage::Qr);
    test.stage(Stage::Connecting);
    test.library(many(3));
    assert!(asks());
    // The focus is on "Decide later".
    test.sent();
    test.press(Key::Return);
    assert!(!asks() && test.sent().is_empty());
    assert_eq!(test.rows().len(), 3);
    // Not again before the next sign-in.
    test.event(Event::Social(Social::START));
    test.event(Event::Social(UNSET));
    assert!(!asks());

    test.stage(Stage::Out);
    test.stage(Stage::Guard);
    test.stage(Stage::Connecting);
    test.library(many(3));
    assert!(asks());
    test.sent();
    test.click(&test.button("Invisible"));
    assert!(test.sent() == [UiMsg::Own(Own::State(Presence::Invisible))]);
    test.event(Event::Social(Social {
        own: Presence::Invisible,
        shown: Shown::Invisible,
        ..UNSET
    }));
    assert!(!asks());

    // With the gate shut there is nothing to choose.
    test.stage(Stage::Out);
    test.stage(Stage::Qr);
    test.stage(Stage::Connecting);
    test.library(many(3));
    test.event(Event::Social(Social { can: 0, ..UNSET }));
    assert!(!asks());
    // A click on a notice about a game goes to the game.
    test.event(Event::Social(UNSET));
    assert!(asks());
    test.event(Event::Show(Show::Game(1)));
    assert!(!asks());
}

// ---- Settings and About ----

#[test]
fn settings_tab() {
    let test = Test::new("settings");
    test.library(many(3));
    settings(&test);
    test.sent();
    assert_eq!(test.tab(), Tab::Settings);
    let once = || test.choice("Look for a new version once a day.");
    assert_eq!(once().accessible_checked(), Some(true));
    // Tab stops at each choice, and only Space or Return chooses.
    test.press(Key::Tab);
    test.press(Key::Tab);
    assert!(test.sent().is_empty());
    test.press(Key::Space);
    assert!(test.sent() == [UiMsg::SetUpdates(UpdateChoice::Off)]);
    assert_eq!(once().accessible_checked(), Some(false));

    let notices = test.find(AccessibleRole::Combobox, "Notices").unwrap();
    test.click(&notices);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::Own(Own::Notices(Notify::Off))]);
    test.click(&test.tick("Start hushwisp when I sign in to Windows"));
    assert!(test.sent() == [UiMsg::SetAutostart(true)]);
    assert!(test.has_words("Windows' own list of startup apps can still switch this off."));

    // The tab Friends leads here.
    test.control("2");
    test.click(&test.button("Choose in Settings"));
    assert_eq!(test.tab(), Tab::Settings);
}

#[test]
fn about_tab() {
    let test = Test::new("about");
    test.library(many(3));
    test.update(Update {
        choice: UpdateChoice::Off,
        ..IDLE
    });
    test.control("6");
    test.sent();
    assert!(test.has_text(text::VERSION) && test.has_text(&text::build()));
    assert!(test.has_text("hushwisp has never looked for a new version."));
    test.click(&test.button("Look now"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Look)]);
    test.update(Update {
        state: UpdateState::Looking,
        ..IDLE
    });
    assert!(test.has_text(text::LOOKING) && !test.is_on("Look now"));
    test.update(IDLE);
    assert!(test.has_text(text::NOTHING_NEWER) && test.is_on("Look now"));
    test.update(Update {
        why: UpdateWhy::WentBack,
        version: NEW,
        ..IDLE
    });
    assert!(test.has_words("Version 0.6.0 did not start on this PC."));

    test.click(&test.button("Licences of these parts"));
    test.click(&test.button("Page of the project"));
    assert!(test.sent() == [UiMsg::Open(To::Licences), UiMsg::Open(To::Project)]);
    test.event(Event::Lost);
    test.control("6");
    assert!(!test.is_on("Look now"));
}

// ---- the line about a new version ----

#[test]
fn an_update_is_asked_first() {
    let test = Test::new("update");
    test.library(many(3));
    test.update(FOUND);
    test.sent();
    let line = "Version 0.6.0 of 1 February 2027 is available.";
    for tab in ["1", "2", "3", "4", "5", "6", "7"] {
        test.control(tab);
        assert!(test.has_text(line), "{tab}");
    }
    test.sent();
    test.click(&test.button("What is new"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::OpenPage)]);

    test.click(&test.button("Update"));
    let question = "Update to version 0.6.0? hushwisp loads 13 MB from GitHub, closes, and starts \
                    again. A running download stops, and the list of downloads is lost.";
    assert!(test.has_text(question));
    // The focus is on Cancel.
    test.press(Key::Return);
    assert!(test.sent().is_empty() && test.has_text(line));
    // And the keys still work.
    test.control("4");
    assert_eq!(test.tab(), Tab::Store);

    test.event(Event::Social(Social {
        web: WebState::Open,
        ..Social::START
    }));
    test.click(&test.button("Update"));
    assert!(test.has_text(&format!("{question} The web window closes.")));
    test.click(&test.button("Update"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Install(NEW))]);

    test.update(Update {
        state: UpdateState::Loading,
        percent: 45,
        ..FOUND
    });
    assert!(test.has_text("45%"));
    test.click(&test.button("Cancel"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Cancel)]);
    test.update(FOUND);
    test.click(&test.button("Skip this version"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Skip(NEW))]);
    test.update(IDLE);
    assert!(!test.has_text(line));
    test.control("7");
    assert_eq!(test.tab(), Tab::Settings);
}

#[test]
fn a_question_about_an_old_version_goes_away() {
    let test = Test::new("update-changed");
    test.library(many(3));
    test.update(FOUND);
    test.click(&test.button("Update"));
    test.update(Update {
        version: [0, 7, 0],
        ..FOUND
    });
    test.sent();
    assert!(!test.has_words("hushwisp loads"));
    assert!(test.has_words("Version 0.7.0"));
    // Not even if something calls it.
    test.app.window.global::<Updates>().invoke_yes();
    assert!(test.sent().is_empty());
}

#[test]
fn every_reason_is_shown_somewhere() {
    let test = Test::new("update-whys");
    test.library(many(3));
    test.update(IDLE);
    test.control("6");
    for why in (1..=u8::MAX).filter_map(UpdateWhy::from_u8) {
        for state in [UpdateState::Found, UpdateState::Failed] {
            test.update(Update {
                state,
                why,
                ..FOUND
            });
            let text = text::update_why(why, "0.6.0");
            assert!(test.has_words(&text), "{} {}", state.code(), why.code());
        }
        test.failed(why, [0; 3]);
        let text = text::update_why(why, "0.0.0");
        assert!(test.has_words(&text), "a look: {}", why.code());
    }
}

#[test]
fn a_failure_can_be_closed_and_tried_again() {
    let test = Test::new("update-failed");
    test.library(many(3));
    test.failed(UpdateWhy::NotClosed, NEW);
    test.sent();
    test.click(&test.button("Try again"));
    assert!(test.sent().is_empty(), "asks first");
    test.click(&test.button("Update"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Install(NEW))]);
    test.click(&test.button("Close"));
    assert!(!test.has_words("Version 0.6.0"));
    // The same once more changes nothing, but something new is shown.
    test.failed(UpdateWhy::NotClosed, NEW);
    assert!(!test.has_words("Version 0.6.0"));
    test.failed(UpdateWhy::Signature, [0; 3]);
    assert!(test.has_words("not signed by us"));
    assert!(test.find(AccessibleRole::Button, "Try again").is_none());
    test.click(&test.button("Page of the project"));
    assert!(test.sent() == [UiMsg::Open(To::Project)]);
    test.event(Event::Lost);
    assert!(!test.has_words("not signed by us"));
}

#[test]
fn a_failure_before_the_restart_is_looked_for_again() {
    let test = Test::new("update-failed-before");
    test.library(many(3));
    let failed = Update {
        state: UpdateState::Failed,
        why: UpdateWhy::Disk,
        size: 0,
        date: [0; 10],
        ..FOUND
    };
    test.update(failed);
    test.sent();
    assert!(test.has_words("Version 0.6.0 was not installed."));
    test.click(&test.button("Try again"));
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Look)]);
    assert!(!test.has_words("hushwisp loads"));
    test.update(FOUND);
    test.click(&test.button("Update"));
    assert!(test.has_words("Update to version 0.6.0?"));
}

/// `crates/bench/src/update.rs` presses these keys. Its messages carry no Shift.
#[test]
fn the_benchmark_finds_its_buttons() {
    let test = Test::new("update-bench");
    test.library(many(3));
    test.event(Event::Pc(INSTALLED_HERE));
    test.update(IDLE);
    test.sent();
    test.control("6");
    test.press_after(Key::Tab, 1, Key::Return);
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Look)]);
    test.update(FOUND);
    test.control("7");
    test.press_after(Key::Tab, 6, Key::Return);
    assert!(test.has_words("hushwisp loads"));
    test.press_after(Key::Tab, 6, Key::Return);
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Install(NEW))]);
    test.update(Update {
        state: UpdateState::Loading,
        ..FOUND
    });
    test.control("6");
    test.control("7");
    test.press_after(Key::Tab, 6, Key::Return);
    assert!(test.sent() == [UiMsg::Update(UpdateAct::Cancel)]);
}
