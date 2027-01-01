//! Starting games with a mock core, which is the judge of every order, and a window that is played
//! by this program. No game and no Steam is ever started.

mod common;

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

use common::window::{self, *};
use common::{message, publish_steam, wait_for, Mock, Proc, LONG, MENU_QUIT};
use hushwisp_core::mock_app_id as app;
use hushwisp_ipc::{
    control, Act, CoreState, Denial, HostMsg, LicenceState, ParkReason, PlayMsg, PlayOrder,
    PlayWhy, RunAct, RunStep, See, Show, Stage, TextState, UiMsg, UnsavedApp, Watch, Why,
    CAN_ACCEPT, CAN_EDIT, CAN_IN_STEAM, CAN_PLAY, PART_FAILED, PART_LAST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_ENDSESSION, WM_QUERYENDSESSION};

const QUICK: &str = ",signed_in=1,apps=30,play_ms=800,sync_ms=100";
/// The game runs until the test ends it.
const LASTING: &str = ",signed_in=1,apps=30,play_ms=600000,sync_ms=100";
/// Entries of the menu of the tray.
const MENU_DOWNLOADS: usize = 6;

/// A game with its page open.
struct Test {
    mock: Mock,
    host: Proc,
    window: Window,
}

impl Test {
    #[track_caller]
    fn new(extra: &str) -> Self {
        Self::of(product(extra))
    }

    #[track_caller]
    fn of(mock: Mock) -> Self {
        let (host, window) = start(&mock);
        window.wait_stage(Stage::In);
        Self { mock, host, window }
    }

    fn query(&self) -> u64 {
        let query = message(control::MSG_QUERY);
        self.mock.send(query, control::QUERY_PLAY).expect("answer")
    }

    fn all(&self) -> Vec<PlayMsg> {
        let play = |msg| match msg {
            HostMsg::Play(msg) => Some(msg),
            _ => None,
        };
        self.window
            .messages()
            .into_iter()
            .filter_map(play)
            .collect()
    }

    fn steps(&self) -> Vec<(RunStep, PlayWhy)> {
        let step = |msg| match msg {
            PlayMsg::Run { step, why, .. } => Some((step, why)),
            _ => None,
        };
        self.all().into_iter().filter_map(step).collect()
    }

    fn step(&self) -> RunStep {
        self.steps().last().map_or(RunStep::Idle, |(step, _)| *step)
    }

    #[track_caller]
    fn wait_step(&self, step: RunStep) {
        wait_for(step.code(), LONG, || (self.step() == step).then_some(()));
    }

    /// How the run ended, once it has.
    #[track_caller]
    fn wait_end(&self, old: usize) -> (RunStep, PlayWhy) {
        wait_for("end of the run", 2 * LONG, || {
            let steps = self.steps();
            let end = *steps.get(old..)?.last()?;
            let over = matches!(end.0, RunStep::Ended | RunStep::Unsaved)
                || end.0 == RunStep::Idle && end.1 != PlayWhy::None;
            over.then_some(end)
        })
    }

    fn unsaved(&self) -> Vec<UnsavedApp> {
        let list = |msg| match msg {
            PlayMsg::Unsaved(list) => Some(list),
            _ => None,
        };
        self.all()
            .into_iter()
            .rev()
            .find_map(list)
            .unwrap_or_default()
    }

    /// The reasons of the list with the numbers of the mock.
    fn reasons(&self) -> Vec<(PlayWhy, bool)> {
        let unsaved = self.unsaved();
        unsaved.iter().map(|one| (one.why, one.again)).collect()
    }

    /// An order and its answer.
    #[track_caller]
    fn ask(&self, order: impl FnOnce(u32) -> PlayOrder) -> PlayWhy {
        let request = self.send(order);
        self.answer(request)
    }

    fn send(&self, order: impl FnOnce(u32) -> PlayOrder) -> u32 {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let request = LAST.fetch_add(1, SeqCst) + 1;
        self.window.send(&UiMsg::Play(order(request)));
        request
    }

    #[track_caller]
    fn answer(&self, wanted: u32) -> PlayWhy {
        wait_for("answer", LONG, || {
            self.all().into_iter().find_map(|msg| match msg {
                PlayMsg::Answer { request, why, .. } if request == wanted => Some(why),
                _ => None,
            })
        })
    }

    #[track_caller]
    fn start(&self, n: u32) -> PlayWhy {
        self.ask(|request| PlayOrder::Start {
            request,
            app: app(n),
            option: 0,
        })
    }

    #[track_caller]
    fn act(&self, n: u32, what: RunAct) -> PlayWhy {
        let app = if n == 0 { 0 } else { app(n) };
        self.ask(|request| PlayOrder::Act { request, app, what })
    }

    /// Starts a game and waits for the end of the run.
    #[track_caller]
    fn play(&self, n: u32) -> (RunStep, PlayWhy) {
        let old = self.steps().len();
        assert_eq!(self.start(n).code(), "none");
        self.wait_end(old)
    }

    #[track_caller]
    fn begin(&self, step: RunStep) {
        assert_eq!(self.start(6).code(), "none");
        self.wait_step(step);
    }

    fn open_page(&self, n: u32) {
        self.window.send(&UiMsg::Watch(Watch::App(app(n))));
    }

    /// What the page says about the game once the look at its files is done.
    #[track_caller]
    fn page(&self, n: u32) -> (u8, PlayWhy) {
        wait_for("page", LONG, || {
            self.all().into_iter().rev().find_map(|msg| match msg {
                PlayMsg::Play {
                    app: of, can, why, ..
                } if of == app(n) => (why != PlayWhy::Busy).then_some((can, why)),
                _ => None,
            })
        })
    }

    fn orders(&self) -> Vec<String> {
        orders(&self.mock)
    }

    /// No order that could have cost a save.
    #[track_caller]
    fn done(self) {
        self.mock.quit();
        assert_eq!(self.host.exit_code(LONG), Some(0));
        no_faults(&self.mock);
        self.mock.assert_logs_clean();
    }
}

fn journal(mock: &Mock) -> String {
    fs::read_to_string(mock.data().join("journal")).unwrap_or_default()
}

/// Mode and flags of each order for a save, and `start` for the start of a game.
fn orders(mock: &Mock) -> Vec<String> {
    let value = |line: &str, name: &str| {
        let at = line.split(' ').find_map(|part| part.strip_prefix(name));
        at.unwrap_or_default().to_owned()
    };
    let order = |line: &str| {
        if line.starts_with("LaunchApp") {
            return Some("start".to_owned());
        }
        let sync = line.starts_with("SynchronizeApp");
        sync.then(|| format!("{},{}", value(line, "mode="), value(line, "flags=")))
    };
    journal(mock).lines().filter_map(order).collect()
}

#[track_caller]
fn no_faults(mock: &Mock) {
    let journal = journal(mock);
    assert!(!journal.contains("fault"), "{journal}");
}

/// App, stage and reason of the entries on the disk.
fn note(mock: &Mock) -> Vec<(u8, u8)> {
    let data = fs::read(mock.data().join("play.bin")).unwrap_or_default();
    let count = data.get(5).map_or(0, |count| usize::from(*count));
    (0..count)
        .map(|n| (data[6 + n * 6 + 4], data[6 + n * 6 + 5]))
        .collect()
}

const GOOD: [&str; 3] = ["1,2", "start", "2,4"];

// --- The usual way ---

fn a_game_and_its_save() {
    let test = Test::new(QUICK);
    test.open_page(6);
    let (can, why) = test.page(6);
    assert_eq!(why.code(), "none");
    assert_eq!(can & (CAN_PLAY | CAN_IN_STEAM), CAN_PLAY | CAN_IN_STEAM);
    assert_eq!(test.query(), 0);
    let (step, why) = test.play(6);
    assert_eq!((step.code(), why.code()), ("ended", "none"));
    let steps: Vec<_> = test.steps().iter().map(|(step, _)| step.code()).collect();
    let order = [
        "preparing",
        "cloud",
        "starting",
        "running",
        "saving",
        "ended",
    ];
    let mut last = steps.iter();
    // A short one can be missing: the window gets what there is when it looks.
    let seen = order.iter().filter(|step| steps.contains(step));
    assert!(
        seen.clone().all(|step| last.any(|s| s == step)),
        "{steps:?}"
    );
    assert!(steps.contains(&"running"), "{steps:?}");
    assert_eq!(test.orders(), GOOD);
    assert!(test.unsaved().is_empty() && note(&test.mock).is_empty());
    wait_for("quiet", LONG, || (test.query() == 0).then_some(()));

    // Once more, as the core must have closed the last one.
    assert_eq!(test.play(6).0.code(), "ended");
    assert_eq!(test.orders(), [GOOD, GOOD].concat());
    test.done();
}

fn games_without_a_cloud_say_so() {
    let test = Test::new(QUICK);
    for (n, orders) in [(21, &["start"][..]), (22, &["4,2", "start", "4,4"])] {
        let old = test.orders().len();
        let messages = test.all().len();
        assert_eq!(test.play(n).0.code(), "ended");
        assert_eq!(&test.orders()[old..], orders, "{n}");
        for msg in &test.all()[messages..] {
            if let PlayMsg::Run { step, stays, .. } = msg {
                let moves = matches!(step, RunStep::Cloud | RunStep::Saving);
                assert_eq!(*stays, moves, "{}", step.code());
            }
        }
    }
    test.done();
}

/// Every value of `down`: nothing was started, and the record of the core is closed again.
fn a_download_that_is_not_good_starts_nothing() {
    for (down, why) in [
        ("conflict", "conflict"),
        ("other", "other-device"),
        ("fail", "cloud-failed"),
    ] {
        let test = Test::new(&format!("{QUICK},down={down}"));
        let (step, found) = test.play(6);
        assert_eq!((step.code(), found.code()), ("idle", why), "{down}");
        assert!(!test.orders().contains(&"start".to_owned()), "{down}");
        assert!(note(&test.mock).is_empty() && test.unsaved().is_empty());
        if why == "conflict" {
            let clash = |msg: &PlayMsg| matches!(msg, PlayMsg::Clash { .. });
            let all = test.all();
            let at = all.iter().position(clash).expect("the times of the saves");
            assert!(matches!(&all[at - 1], PlayMsg::Run { why, .. } if *why == PlayWhy::Conflict));
        }
        test.done();
    }
    let test = Test::new(&format!("{QUICK},down=twice"));
    assert_eq!(test.play(6).0.code(), "ended");
    test.done();
}

fn an_upload_that_is_not_good_stays_on_the_list() {
    for (up, why, again) in [
        ("conflict", "conflict", false),
        ("other", "cloud-failed", true),
        ("fail", "cloud-failed", true),
    ] {
        let test = Test::new(&format!("{QUICK},up={up}"));
        let (step, found) = test.play(6);
        assert_eq!((step.code(), found.code()), ("unsaved", why), "{up}");
        let reasons = test.reasons();
        assert_eq!(reasons.len(), 1, "{up}");
        assert_eq!((reasons[0].0.code(), reasons[0].1), (why, again), "{up}");
        assert_eq!(test.query(), control::PLAY_UNSAVED as u64);
        // No start of this game, and nobody may take its folder away.
        assert_eq!(test.start(6).code(), why);
        test.window.look_at(app(6));
        assert_eq!(test.window.ask(Act::Uninstall, app(6), 0), Why::Saving);
        assert_eq!(test.window.ask(Act::Verify, app(6), 0), Why::Saving);
        assert_eq!(test.orders(), GOOD, "{up}");
        // Steam does not say that it is safe.
        assert_ne!(test.act(6, RunAct::DoneInSteam).code(), "none", "{up}");
        assert_eq!(test.unsaved().len(), 1);
        test.done();
    }
    for up in ["late", "twice"] {
        let test = Test::new(&format!("{QUICK},up={up}"));
        assert_eq!(test.play(6).0.code(), "ended", "{up}");
        test.done();
    }
}

fn a_start_that_fails() {
    for (launch, why) in [("error", "steam"), ("zero", "steam")] {
        let test = Test::new(&format!("{QUICK},launch={launch}"));
        let (step, found) = test.play(6);
        assert_eq!((step.code(), found.code()), ("idle", why), "{launch}");
        assert!(note(&test.mock).is_empty());
        test.done();
    }
    let test = Test::new(&format!("{QUICK},script=run"));
    assert_eq!(test.play(6).0.code(), "ended");
    test.done();
}

fn folders_that_are_gone_get_no_exit_step() {
    for lose in ["install", "save", "empty"] {
        let test = Test::new(&format!("{QUICK},lose={lose}"));
        let (step, why) = test.play(6);
        assert_eq!((step.code(), why.code()), ("unsaved", "folder"), "{lose}");
        assert_eq!(test.orders(), ["1,2", "start"], "{lose}");
        assert_eq!(note(&test.mock), [(2, PlayWhy::Folder as u8)], "{lose}");
        // Steam would delete in the cloud what it does not find.
        let why = test.act(6, RunAct::InSteam).code();
        assert!(why == "folder" || why == "not-installed", "{lose}: {why}");
        test.done();
    }
}

fn what_is_refused() {
    let test = Test::new(QUICK);
    for (n, why) in [
        (7, "licence"),
        (23, "cloud-unknown"),
        (24, "online"),
        (25, "anti-cheat"),
        (26, "online"),
        (29, "cloud-unknown"),
    ] {
        test.open_page(n);
        let (can, found) = test.page(n);
        assert_eq!((can & CAN_PLAY, found.code()), (0, why), "{n}");
        let (step, found) = test.play(n);
        assert_eq!((step.code(), found.code()), ("idle", why), "{n}");
    }
    assert_eq!(test.act(6, RunAct::AlwaysOn).code(), "none");
    assert_eq!(test.start(6).code(), "always");
    assert_eq!(test.act(6, RunAct::AlwaysOff).code(), "none");
    assert_eq!(test.act(6, RunAct::Stop).code(), "failed");
    assert_eq!(test.act(6, RunAct::Cancel).code(), "failed");
    assert!(test.orders().is_empty());
    test.done();

    for accounts in [0, 2] {
        let test = Test::new(&format!("{QUICK},accounts={accounts}"));
        test.open_page(6);
        assert_eq!(test.page(6).1.code(), "account");
        assert_eq!(test.start(6).code(), "account");
        assert!(test.orders().is_empty());
        test.done();
    }
}

fn two_clicks_start_one_game() {
    let test = Test::new(LASTING);
    let order = |request| PlayOrder::Start {
        request,
        app: app(6),
        option: 0,
    };
    let requests = [test.send(order), test.send(order)];
    let answers = requests.map(|request| test.answer(request).code());
    assert_eq!(answers, ["none", "busy"]);
    test.wait_step(RunStep::Running);
    assert_eq!(test.start(21).code(), "busy");
    for act in [Act::Uninstall, Act::Verify, Act::Install] {
        assert_eq!(test.window.ask(act, app(21), 0), Why::Saving);
    }
    assert_eq!(test.act(6, RunAct::InSteam).code(), "busy");
    assert_eq!(test.act(6, RunAct::Stop).code(), "none");
    assert_eq!(test.wait_end(0).0.code(), "ended");
    assert_eq!(test.orders(), GOOD);
    test.done();
}

fn a_cancel_before_the_start() {
    let test = Test::new(&format!("{LASTING},sync_ms=3000"));
    test.begin(RunStep::Cloud);
    assert_eq!(test.act(6, RunAct::Cancel).code(), "none");
    let (step, why) = test.wait_end(0);
    assert_eq!((step.code(), why.code()), ("idle", "cancelled"));
    assert!(!test.orders().contains(&"start".to_owned()));
    assert!(note(&test.mock).is_empty());
    test.done();

    // A game must not open long after its window was closed.
    let test = Test::new(&format!("{LASTING},sync_ms=3000"));
    test.begin(RunStep::Cloud);
    test.window.close();
    wait_for("end", LONG, || {
        test.mock
            .host_log_has("play.end why=cancelled")
            .then_some(())
    });
    assert!(!test.orders().contains(&"start".to_owned()));
    test.done();
}

// --- Quit, sign out, setup ---

/// Asks as the menu does, and waits for the answer.
#[track_caller]
fn denied_quit(test: &Test, want: Denial) {
    let old = test.window.denials(want);
    let since = Instant::now();
    test.mock.menu(MENU_QUIT);
    wait_for("denial", 2 * SECOND, || {
        (test.window.denials(want) > old).then_some(())
    });
    assert!(since.elapsed() < 2 * SECOND);
    assert!(test.host.alive());
}

fn quit_during_a_run() {
    let test = Test::new(&format!("{LASTING},sync_ms=2000"));
    test.begin(RunStep::Cloud);
    denied_quit(&test, Denial::Saving);
    let (step, why) = test.wait_end(0);
    assert_eq!((step.code(), why.code()), ("idle", "cancelled"));
    let old = test.steps().len();
    test.begin(RunStep::Running);
    denied_quit(&test, Denial::GamesRunning);
    // The setup gets its no as well, and soon.
    let since = Instant::now();
    let setup = test.mock.start(&["--quit-for-setup"]);
    assert_eq!(setup.exit_code(LONG), Some(3));
    assert!(since.elapsed() < 3 * SECOND);
    let out = test.window.denials(Denial::GamesRunning);
    test.window.send(&UiMsg::SignOut);
    wait_for("denial", LONG, || {
        (test.window.denials(Denial::GamesRunning) > out).then_some(())
    });
    assert_eq!(test.act(6, RunAct::Stop).code(), "none");
    test.wait_step(RunStep::Saving);
    denied_quit(&test, Denial::Saving);
    let setup = test.mock.start(&["--quit-for-setup"]);
    assert_eq!(setup.exit_code(LONG), Some(3));
    assert_eq!(test.wait_end(old).0.code(), "ended");
    test.done();
}

/// Before the first order a Quit is taken at once.
fn quit_while_preparing() {
    let test = Test::new(&format!("{LASTING},script=never"));
    test.begin(RunStep::Preparing);
    // The look at the files is over, and the script runs.
    std::thread::sleep(4 * SECOND);
    assert_eq!(test.step().code(), "preparing");
    denied_quit(&test, Denial::NotNow);
    test.host.kill();
    no_faults(&test.mock);
}

/// After a minute the next Quit is taken, but not one of the setup.
fn a_save_that_never_ends() {
    let test = Test::new(&format!("{QUICK},up=silent"));
    test.begin(RunStep::Saving);
    denied_quit(&test, Denial::Saving);
    std::thread::sleep(Duration::from_secs(61));
    let setup = test.mock.start(&["--quit-for-setup"]);
    assert_eq!(setup.exit_code(LONG), Some(3));
    test.mock.menu(MENU_QUIT);
    assert_eq!(test.host.exit_code(LONG), Some(0));
    assert_eq!(note(&test.mock).len(), 1);
    let (host, window) = start(&test.mock);
    let test = Test {
        host,
        window,
        ..test
    };
    wait_for("list", LONG, || (test.unsaved().len() == 1).then_some(()));
    assert_eq!(test.orders(), GOOD);
    test.done();
}

fn a_sign_out_keeps_the_list() {
    let test = Test::new(&format!("{QUICK},up=fail"));
    assert_eq!(test.play(6).0.code(), "unsaved");
    assert!(test.reasons()[0].1, "can be tried again");
    test.window.send(&UiMsg::SignOut);
    test.window.wait_stage(Stage::Out);
    wait_for("no more tries", LONG, || {
        (!test.reasons()[0].1).then_some(())
    });
    assert_eq!(note(&test.mock), [(2, PlayWhy::CloudFailed as u8)]);
    assert_eq!(test.orders(), GOOD);
    test.done();
}

// --- Takeover and end of session ---

fn line_of(mock: &Mock, event: &str) -> Option<usize> {
    mock.log("host.log").lines().position(|l| l.contains(event))
}

fn a_takeover_waits_for_the_game_and_its_save() {
    let test = Test::new(LASTING);
    test.begin(RunStep::Running);
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    wait_for("takeover", LONG, || {
        test.mock.host_log_has("core.takeover").then_some(())
    });
    // Longer than the clock of a takeover without a run.
    std::thread::sleep(7 * SECOND);
    assert!(test.host.alive() && !test.mock.host_log_has("core.log_off"));
    denied_quit(&test, Denial::GamesRunning);
    test.host.kill();
    no_faults(&test.mock);
}

fn a_takeover_after_the_game() {
    for (extra, ends, want) in [
        ("", "ended", &GOOD[..]),
        // Stock Steam has thrown us out: it has the files by now.
        (",kicked=1", "unsaved", &GOOD[..2]),
    ] {
        let test = Test::new(&format!(
            ",signed_in=1,apps=30,play_ms=9000,sync_ms=100{extra}"
        ));
        test.begin(RunStep::Running);
        let steam = test.mock.start_fake_steam();
        publish_steam(&test.mock, &steam);
        assert_eq!(test.host.exit_code(2 * LONG), Some(0));
        let (step, why) = *test.steps().last().unwrap();
        assert_eq!(step.code(), ends, "{}", why.code());
        assert_eq!(test.orders(), want, "{ends}");
        let end = line_of(&test.mock, " play.end ").expect("an end");
        assert!(end < line_of(&test.mock, "core.closed").unwrap());
        if let Some(off) = line_of(&test.mock, " core.log_off ") {
            assert!(end < off, "the log-off comes after the save");
        }
        let parked = test
            .mock
            .wait_parked(&test.host, ParkReason::StockSteam, LONG);
        assert_eq!(note(&test.mock).len(), usize::from(ends == "unsaved"));
        no_faults(&test.mock);
        test.mock.quit();
        assert_eq!(parked.exit_code(LONG), Some(0));
    }
}

/// The watchdog gives an upload its time, and no more.
fn a_takeover_with_a_save_that_hangs() {
    let test = Test::new(&format!("{QUICK},up=silent"));
    test.begin(RunStep::Saving);
    let since = Instant::now();
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    assert!(test.host.exit_code(Duration::from_secs(40)).is_some());
    let took = since.elapsed();
    assert!((29..38).contains(&took.as_secs()), "{took:?}");
    assert!(!test.mock.host_log_has("host.watchdog"));
    assert_eq!(note(&test.mock).len(), 1);
    no_faults(&test.mock);
}

/// It hangs inside the first order for a save. The next process starts nothing.
fn a_core_that_hangs_in_an_order() {
    let test = Test::new(&format!("{QUICK},hang=cloud"));
    assert_eq!(test.start(6).code(), "none");
    wait_for("order", LONG, || (test.orders().len() == 1).then_some(()));
    let since = Instant::now();
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    assert!(test.host.exit_code(Duration::from_secs(45)).is_some());
    let took = since.elapsed().as_secs();
    assert!((34..40).contains(&took), "{took}");
    assert!(test.mock.host_log_has("host.watchdog"));
    test.mock
        .wait_parked(&test.host, ParkReason::StockSteam, LONG);
    assert_eq!(note(&test.mock), [(1, PlayWhy::Crashed as u8)]);
    drop(steam);
    test.mock.resume_after_steam();
    let window = wait_window(&test.mock, Some(&test.window));
    window.wait_stage(Stage::In);
    let test = Test { window, ..test };
    assert_eq!(test.start(21).code(), "blocked");
    assert_eq!(test.orders().len(), 1);
    test.mock.quit();
}

fn the_windows_session_ends() {
    let test = Test::new(LASTING);
    assert_eq!(test.mock.send(WM_QUERYENDSESSION, 0), Some(1));
    test.begin(RunStep::Running);
    wait_for("a question", LONG, || {
        (test.mock.send(WM_QUERYENDSESSION, 0) == Some(0)).then_some(())
    });
    test.mock.post(WM_ENDSESSION, 1);
    wait_for("end", LONG, || {
        test.mock.host_log_has("host.session_end").then_some(())
    });
    assert_eq!(
        test.orders(),
        ["1,2", "start"],
        "no exit step for a game that runs"
    );
    assert_eq!(note(&test.mock), [(2, PlayWhy::Crashed as u8)]);
    no_faults(&test.mock);
}

/// The game ends first, and the end of the session comes before our next look at it.
fn the_windows_session_ends_after_the_game() {
    let test = Test::new(",signed_in=1,apps=30,play_ms=3000,sync_ms=100,tick_ms=6000");
    test.begin(RunStep::Running);
    std::thread::sleep(Duration::from_millis(3300));
    assert_eq!(test.orders().len(), 2, "not seen yet");
    test.mock.post(WM_ENDSESSION, 1);
    wait_for("end", LONG, || {
        test.mock.host_log_has("host.session_end").then_some(())
    });
    assert_eq!(test.orders(), GOOD);
    assert!(note(&test.mock).is_empty());
    no_faults(&test.mock);
}

/// And a start that is under way does not go on because of that look.
fn the_windows_session_ends_before_the_start() {
    let test = Test::new(&format!("{QUICK},tick_ms=6000,sync_ms=3000"));
    test.begin(RunStep::Cloud);
    std::thread::sleep(3 * SECOND);
    test.mock.post(WM_ENDSESSION, 1);
    wait_for("end", LONG, || {
        test.mock.host_log_has("host.session_end").then_some(())
    });
    assert!(!test.orders().contains(&"start".to_owned()));
    no_faults(&test.mock);
}

fn the_windows_session_ends_during_a_takeover() {
    let test = Test::new(LASTING);
    test.begin(RunStep::Running);
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    wait_for("takeover", LONG, || {
        test.mock.host_log_has("core.takeover").then_some(())
    });
    std::thread::sleep(2 * SECOND);
    test.mock.post(WM_ENDSESSION, 1);
    wait_for("end", LONG, || {
        test.mock.host_log_has("host.session_end").then_some(())
    });
    assert!(test.mock.host_log_has("host.session_end closed=true"));
    no_faults(&test.mock);
}

/// The click wakes the thread, and in the same round it finds stock Steam.
fn a_sign_out_with_a_takeover_waits_for_the_game() {
    let test = Test::new(",signed_in=1,apps=30,play_ms=9000,sync_ms=100,tick_ms=5000");
    test.begin(RunStep::Running);
    let steam = test.mock.start_fake_steam();
    test.window.send(&UiMsg::SignOut);
    assert_eq!(test.host.exit_code(3 * LONG), Some(0));
    assert_eq!(test.orders(), GOOD);
    assert!(note(&test.mock).is_empty());
    assert!(
        !test.mock.data().join("session.bin").exists(),
        "the sign-out still counts"
    );
    no_faults(&test.mock);
    drop(steam);
}

/// The icon of the old process is gone before anybody could read its balloon.
fn a_lost_save_is_told_after_a_takeover() {
    let test = Test::new(",signed_in=1,apps=30,play_ms=5000,sync_ms=100,up=silent");
    test.begin(RunStep::Running);
    test.window.close();
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    assert!(test.host.exit_code(Duration::from_secs(60)).is_some());
    let parked = test
        .mock
        .wait_parked(&test.host, ParkReason::StockSteam, LONG);
    assert!(parked.command_line().contains("--not-saved"));
    wait_for("balloon", LONG, || {
        (count(&test.mock, "play.told") == 1).then_some(())
    });
    assert_eq!(note(&test.mock).len(), 1);
    test.mock.quit();
}

/// A start that is cancelled leaves no run, so a core that hangs then gets only the short time.
fn a_takeover_before_the_start_has_the_short_clock() {
    let test = Test::new(&format!("{QUICK},script=never,hang=log-off"));
    test.begin(RunStep::Preparing);
    std::thread::sleep(SECOND);
    let since = Instant::now();
    let steam = test.mock.start_fake_steam();
    publish_steam(&test.mock, &steam);
    assert!(test.host.exit_code(Duration::from_secs(45)).is_some());
    let took = since.elapsed().as_secs();
    assert!((4..12).contains(&took), "{took}");
    assert!(test.mock.host_log_has("host.watchdog"));
    assert!(test.orders().is_empty());
    test.mock
        .wait_parked(&test.host, ParkReason::StockSteam, LONG);
    test.mock.quit();
}

// --- After a crash ---

fn killed_while_the_game_runs() {
    let test = Test::new(LASTING);
    test.begin(RunStep::Running);
    assert_eq!(note(&test.mock), [(2, PlayWhy::Crashed as u8)]);
    test.host.kill();
    let old = test.orders();
    let (host, window) = start(&test.mock);
    let test = Test {
        host,
        window,
        ..test
    };
    test.window.wait_stage(Stage::In);
    wait_for("list", LONG, || (test.unsaved().len() == 1).then_some(()));
    assert_eq!(test.reasons()[0].0.code(), "crashed");
    assert!(!test.reasons()[0].1);
    assert_ne!(test.start(6).code(), "none");
    assert_ne!(test.act(6, RunAct::SaveAgain).code(), "none");
    std::thread::sleep(3 * SECOND);
    assert_eq!(
        test.orders(),
        old,
        "nothing is sent for the run of another process"
    );
    // The mark of the last process stops all starts in this one.
    test.mock.quit();
    assert_eq!(test.host.exit_code(LONG), Some(0));
}

fn a_damaged_list_stops_every_start() {
    let mock = product(QUICK);
    fs::create_dir_all(mock.data()).unwrap();
    fs::write(mock.data().join("play.bin"), b"FSP1\x01\xFFrubbish").unwrap();
    let test = Test::of(mock);
    wait_for("entry without a game", LONG, || {
        (test.unsaved().first().map(|one| one.app) == Some(0)).then_some(())
    });
    assert_eq!(test.start(6).code(), "disk");
    test.window.look_at(app(6));
    assert_eq!(test.window.ask(Act::Uninstall, app(6), 0), Why::Saving);
    assert_eq!(test.act(0, RunAct::DoneInSteam).code(), "none");
    assert!(!test.mock.data().join("play.bad").exists());
    assert_eq!(test.play(6).0.code(), "ended");
    test.done();

    // One of a newer version is not touched.
    let mock = product(QUICK);
    fs::create_dir_all(mock.data()).unwrap();
    fs::write(mock.data().join("play.bin"), "FSP1\x02").unwrap();
    let test = Test::of(mock);
    assert_eq!(test.start(6).code(), "disk");
    assert_eq!(
        fs::read(test.mock.data().join("play.bin")).unwrap(),
        b"FSP1\x02"
    );
    test.done();
}

fn a_game_that_somebody_else_has_started() {
    let test = Test::new(&format!("{LASTING},foreign_game=1,play_ms=4000"));
    wait_for("foreign game", LONG, || {
        test.all()
            .iter()
            .any(|msg| matches!(msg, PlayMsg::Run { foreign: true, .. }))
            .then_some(())
    });
    wait_for("entry", LONG, || {
        (test.step() == RunStep::Unsaved).then_some(())
    });
    assert_eq!(test.reasons()[0].0.code(), "foreign");
    assert!(test.orders().is_empty(), "nothing is ever sent for it");
    test.done();
}

fn downloads_wait_for_a_game() {
    let test = Test::new(&format!("{QUICK},size_mb=1000000"));
    test.window.send(&UiMsg::Watch(Watch::Downloads));
    assert_eq!(test.window.ask(Act::Update, app(9), 0), Why::None);
    test.window.wait_job(app(9), hushwisp_ipc::Step::Running);
    assert_eq!(test.play(6).0.code(), "ended");
    test.window.wait_run(hushwisp_ipc::Run::GameRuns);
    test.window.wait_run(hushwisp_ipc::Run::Running);
    test.done();
}

// --- Start in Steam ---

fn start_in_steam() {
    let test = Test::new(QUICK);
    assert_eq!(test.act(1, RunAct::InSteam).code(), "not-installed");
    assert_eq!(test.act(24, RunAct::InSteam).code(), "none");
    let parked = test
        .mock
        .wait_parked(&test.host, ParkReason::StockSteam, LONG);
    let file = test.mock.data().join("steam-start");
    let link = |n| format!("-- \"steam://rungameid/{}\"", app(n));
    assert_eq!(fs::read_to_string(&file).unwrap(), link(24));
    assert_eq!(test.mock.snapshot().unwrap().detail, 0);
    let started = line_of(&test.mock, "handover.started").unwrap();
    assert!(line_of(&test.mock, "core.closed").unwrap() < started);

    // It also works without a core.
    fs::remove_file(&file).unwrap();
    let window = wait_window(&test.mock, Some(&test.window));
    let test = Test {
        host: parked,
        window,
        ..test
    };
    wait_for("window", LONG, || (!test.all().is_empty()).then_some(()));
    assert_eq!(test.start(6).code(), "signed-out");
    assert_eq!(test.act(6, RunAct::InSteam).code(), "none");
    assert_eq!(fs::read_to_string(&file).unwrap(), link(6));
    assert_eq!(test.mock.snapshot().unwrap().state, CoreState::Parked);
    assert!(test.host.alive() && test.orders().is_empty());
    test.done();
}

// --- The page of a game ---

fn licence(test: &Test) -> Option<(String, i32, LicenceState)> {
    test.all().into_iter().rev().find_map(|msg| match msg {
        PlayMsg::Licences { app: of, licences } if of == app(7) => licences
            .into_iter()
            .next()
            .map(|one| (one.id, one.version, one.state)),
        _ => None,
    })
}

#[track_caller]
fn wait_licence(test: &Test, want: LicenceState) -> (String, i32) {
    wait_for("licence", LONG, || {
        licence(test)
            .filter(|one| one.2 == want)
            .map(|one| (one.0, one.1))
    })
}

fn a_licence_is_read_before_it_is_accepted() {
    let test = Test::new(QUICK);
    test.open_page(7);
    let (id, version) = wait_licence(&test, LicenceState::Open);
    let accept = |id: &str, version| {
        let id = id.to_owned();
        test.ask(|request| PlayOrder::Accept {
            request,
            app: app(7),
            version,
            id,
        })
    };
    assert_eq!(
        accept(&id, version).code(),
        "licence",
        "its page was never open"
    );
    assert_eq!(test.window.ask(Act::Install, app(7), 0), Why::Eula);

    let old = count(&test.mock, "web.started");
    test.window.send(&UiMsg::Play(PlayOrder::ReadLicence {
        app: app(7),
        id: "other".to_owned(),
    }));
    test.window.send(&UiMsg::Play(PlayOrder::ReadLicence {
        app: app(7),
        id: id.clone(),
    }));
    wait_licence(&test, LicenceState::PageOpen);
    assert_eq!(count(&test.mock, "web.started"), old + 1);
    assert_eq!(test.page(7).0 & CAN_ACCEPT, CAN_ACCEPT);
    assert_eq!(accept(&id, version + 1).code(), "failed");
    assert!(!journal(&test.mock).contains("SetInt"));
    assert_eq!(accept(&id, version).code(), "none");
    wait_licence(&test, LicenceState::Accepted);
    assert_eq!(journal(&test.mock).matches("SetInt").count(), 1);
    assert_eq!(test.window.ask(Act::Install, app(7), 0), Why::None);
    test.done();
}

fn launch_text(test: &Test, n: u32) -> Option<(TextState, Vec<u8>)> {
    test.all().into_iter().rev().find_map(|msg| match msg {
        PlayMsg::LaunchText {
            app: of,
            state,
            text,
        } if of == app(n) => Some((state, text.as_bytes().to_vec())),
        _ => None,
    })
}

fn launch_options_are_private() {
    const MARK: &str = "+password hunter2mark";
    let test = Test::new(LASTING);
    test.open_page(6);
    wait_for("text", LONG, || launch_text(&test, 6));
    assert_eq!(test.page(6).0 & CAN_EDIT, CAN_EDIT);
    let set = |n, text: &str| {
        let text = secret(text);
        test.ask(|request| PlayOrder::SetText {
            request,
            app: app(n),
            text,
        })
    };
    assert_eq!(set(21, "x").code(), "failed", "not the open page");
    assert_eq!(set(6, &"a".repeat(1024)).code(), "none");
    assert_eq!(set(6, MARK).code(), "none");
    wait_for("new text", LONG, || {
        launch_text(&test, 6).filter(|(_, text)| text == MARK.as_bytes())
    });
    test.begin(RunStep::Running);
    assert_ne!(set(6, "y").code(), "none", "not while a game runs");
    assert_eq!(test.act(6, RunAct::Stop).code(), "none");
    assert_eq!(test.wait_end(0).0.code(), "ended");
    for entry in fs::read_dir(test.mock.data()).unwrap() {
        let path = entry.unwrap().path();
        let data = fs::read(&path).unwrap_or_default();
        assert!(!common::holds(&data, b"hunter2mark"), "{path:?}");
    }
    assert!(!test.mock.host_log_has("hunter2mark"));
    test.done();
}

fn achievements_and_dlc() {
    let test = Test::new(&format!("{QUICK},goals=300,dlc=5"));
    test.open_page(6);
    test.page(6);
    test.window.send(&UiMsg::Play(PlayOrder::See {
        what: See::Goals,
        app: app(6),
    }));
    test.window.send(&UiMsg::Play(PlayOrder::See {
        what: See::Dlc,
        app: app(6),
    }));
    test.window.send(&UiMsg::Play(PlayOrder::See {
        what: See::Groups,
        app: 0,
    }));
    let count = |goals: bool| {
        let (mut rows, mut last) = (0, false);
        for msg in test.all() {
            match msg {
                PlayMsg::Goals {
                    goals: of, flags, ..
                } if goals => {
                    rows += of.len();
                    last |= flags & PART_LAST != 0;
                }
                PlayMsg::Extras { dlc, flags, .. } if !goals => {
                    rows += dlc.len();
                    last |= flags & PART_LAST != 0;
                }
                _ => {}
            }
        }
        last.then_some(rows)
    };
    assert_eq!(wait_for("achievements", LONG, || count(true)), 300);
    assert_eq!(wait_for("dlc", LONG, || count(false)), 5);
    // Collections are a matter of the next phase.
    test.window.wait("groups", |msg| {
        matches!(msg, HostMsg::Play(PlayMsg::Groups { flags, .. }) if flags & PART_FAILED != 0)
    });
    assert_eq!(test.act(6, RunAct::OpenFolder).code(), "none");
    assert!(test.mock.host_log_has("host.open what=folder"));
    test.mock.menu(MENU_DOWNLOADS);
    test.window.wait("downloads tab", |msg| {
        *msg == HostMsg::Show(Show::Downloads)
    });
    test.done();
}

// --- Attended build ---

/// The scripts of R-1 and R-3 against the mock. They order nothing.
#[cfg(feature = "attended")]
fn scripts_only_read() {
    let mock = product(QUICK);
    let host = mock.start(&["--tray", "--play-test=read"]);
    assert_eq!(host.exit_code(6 * LONG), Some(0));
    for line in [
        "probe.play.rounds equal=true",
        "probe.play.goals there=true",
    ] {
        assert!(mock.host_log_has(line), "{line}");
    }
    assert!(!mock.host_log_has("probe.play.stopped") && journal(&mock).is_empty());
    mock.assert_logs_clean();

    let mock = product(QUICK);
    let host = mock.start(&["--tray", "--play-test=handover"]);
    assert_eq!(host.exit_code(2 * LONG), Some(0));
    let parked = mock.wait_parked(&host, ParkReason::StockSteam, LONG);
    assert!(!parked.command_line().contains("play-test"));
    let link = fs::read_to_string(mock.data().join("steam-start")).unwrap();
    assert_eq!(link, "-- \"steam://open/games\"");
    mock.quit();
}

fn main() {
    if window::play_part() {
        return;
    }
    macro_rules! cases {
        ($($name:path),* $(,)?) => { [$((stringify!($name), $name as fn())),*] };
    }
    let cases = cases![
        a_save_that_never_ends,
        a_takeover_with_a_save_that_hangs,
        a_core_that_hangs_in_an_order,
        a_takeover_waits_for_the_game_and_its_save,
        a_takeover_after_the_game,
        a_download_that_is_not_good_starts_nothing,
        an_upload_that_is_not_good_stays_on_the_list,
        folders_that_are_gone_get_no_exit_step,
        what_is_refused,
        quit_during_a_run,
        a_cancel_before_the_start,
        killed_while_the_game_runs,
        a_game_and_its_save,
        games_without_a_cloud_say_so,
        a_start_that_fails,
        two_clicks_start_one_game,
        quit_while_preparing,
        a_sign_out_keeps_the_list,
        the_windows_session_ends,
        the_windows_session_ends_after_the_game,
        the_windows_session_ends_before_the_start,
        the_windows_session_ends_during_a_takeover,
        a_sign_out_with_a_takeover_waits_for_the_game,
        a_lost_save_is_told_after_a_takeover,
        a_takeover_before_the_start_has_the_short_clock,
        a_damaged_list_stops_every_start,
        a_game_that_somebody_else_has_started,
        downloads_wait_for_a_game,
        start_in_steam,
        a_licence_is_read_before_it_is_accepted,
        launch_options_are_private,
        achievements_and_dlc,
    ];
    #[cfg(feature = "attended")]
    let attended = cases![scripts_only_read];
    #[cfg(not(feature = "attended"))]
    let attended: [Case; 0] = [];
    window::run_all(cases.into_iter().chain(attended).collect());
}
