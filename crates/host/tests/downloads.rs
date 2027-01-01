//! Downloads, updates and uninstalls with a mock core, and a window that is played by this program.

mod common;

use std::fs;
use std::time::Instant;

use common::window::{self, *};
use common::{holds, message, publish_steam, wait_for, Mock, Proc, LONG, MENU_QUIT, MENU_RESUME};
use hushwisp_core::mock_app_id as app;
use hushwisp_ipc::{
    control, Act, Denial, HostMsg, Logon, Note, ParkReason, Part, Reach, Run, Stage, Step, UiMsg,
    Watch, Why, CAN_INSTALL, CAN_UNINSTALL, INSTALLED, INSTALL_KNOWN, LIMIT_OF_STEAM, PARTLY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_ENDSESSION;

const NO_JOB: u64 = 0;
const WAITS: u64 = 1;
const RUNS: u64 = 2;

/// So large that it never ends.
const ENDLESS: &str = ",signed_in=1,apps=20,size_mb=1000000";

fn query(mock: &Mock) -> u64 {
    mock.send(message(control::MSG_QUERY), control::QUERY_DOWNLOADS)
        .expect("answer")
}

#[track_caller]
fn wait_query(mock: &Mock, want: u64) {
    wait_for("downloads", 2 * LONG, || {
        (query(mock) == want).then_some(())
    });
}

/// Signed in, with a window that has its first pictures.
#[track_caller]
fn begin(extra: &str) -> (Mock, Proc, Window) {
    let mock = product(extra);
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.wait("folders", |msg| matches!(msg, HostMsg::Folders(_)));
    (mock, host, window)
}

fn row_flags(window: &Window, id: u32) -> Vec<u8> {
    let flags = |msg| match msg {
        HostMsg::RowState { id: of, flags } if of == id => Some(flags),
        _ => None,
    };
    window.messages().into_iter().filter_map(flags).collect()
}

fn set_games(mock: &Mock, games: u32) {
    fs::write(mock.data().join("games"), games.to_string()).unwrap();
}

/// Nothing was ordered after the end had begun.
fn assert_no_order_after_the_end(mock: &Mock) {
    let log = mock.log("host.log");
    let end = log.find("core.state state=stopping").expect("an end");
    let next = log[end..].find("host.start").map_or(log.len(), |n| end + n);
    assert!(!log[end..next].contains(" dl.order "), "{log}");
}

// --- The usual way ---

fn an_install_and_its_uninstall() {
    let (mock, host, window) = begin(",signed_in=1,apps=20,size_mb=300");
    let first = window.downloads().unwrap();
    assert!(first.reach == Reach::Change && first.run == Run::Idle && first.entries.is_empty());
    assert_eq!(first.limit_kbps, LIMIT_OF_STEAM);

    let info = window.look_at(app(1));
    assert_eq!((info.can, info.why), (CAN_INSTALL, Why::None));
    assert_eq!(info.needed, 300_000_000);
    let request = window.change(Act::Install, app(1), 0);
    assert_eq!(window.wait_answer(request), Why::None);
    // The button must be gone before the answer makes it work again.
    let messages = window.messages();
    let in_list = |msg: &HostMsg| matches!(msg, HostMsg::Downloads(d) if !d.entries.is_empty());
    let done = |msg: &HostMsg| matches!(msg, HostMsg::Done { .. });
    assert!(messages.iter().position(in_list) < messages.iter().position(done));

    window.wait_job(app(1), Step::Running);
    assert_eq!(query(&mock), RUNS);
    let end = window.wait_job(app(1), Step::Finished);
    assert_eq!((end.why, end.code), (Why::None, 0));
    assert_eq!(window.downloads().unwrap().run, Run::Idle);
    wait_query(&mock, NO_JOB);
    // On the game page the numbers move, although the Downloads tab is not open.
    let moving = |msg: &HostMsg| match msg {
        HostMsg::Downloads(d) => d
            .entries
            .iter()
            .any(|e| e.part == Part::Download && e.done > 0 && e.done < e.total && d.rate > 0),
        _ => false,
    };
    window.wait("progress", moving);
    let flags = row_flags(&window, app(1));
    assert!(flags[0] & PARTLY != 0 && flags[0] & INSTALLED == 0);
    assert_eq!(flags.last(), Some(&(INSTALL_KNOWN | INSTALLED)));
    assert!(!window.downloads().unwrap().held, "all of it was ours");
    assert_eq!(count(&mock, " dl.held "), 0);
    assert_eq!(count(&mock, "dl.end act=install why=none code=0"), 1);

    wait_for("new facts", LONG, || {
        window
            .app(app(1))
            .filter(|info| info.can & CAN_UNINSTALL != 0)
    });
    assert_eq!(window.ask(Act::Uninstall, app(1), 0), Why::None);
    window.wait_job(app(1), Step::Finished);
    wait_for("row", LONG, || {
        (row_flags(&window, app(1)).last() == Some(&INSTALL_KNOWN)).then_some(())
    });
    assert_eq!(count(&mock, "dl.end act=uninstall why=none"), 1);
    // Nobody has to read the whole library again.
    assert_eq!(count(&mock, "lib.read"), window.loads().len());
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert!(!risk_file(&mock).exists());
    mock.assert_logs_clean();
}

fn update_and_verify() {
    let (mock, _host, window) = begin(",signed_in=1,apps=20,size_mb=100");
    window.send(&UiMsg::Watch(Watch::Downloads));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    assert_eq!(window.ask(Act::Verify, app(6), 0), Why::None);
    assert_eq!(window.ask(Act::Verify, app(6), 0), Why::Busy);
    window.wait_job(app(9), Step::Finished);
    assert_eq!(window.wait_job(app(6), Step::Finished).part, Part::Check);
    let ids: Vec<_> = window
        .downloads()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(ids, [app(9), app(6)], "they stay in the list");
    assert_eq!(window.ask(Act::Remove, app(9), 0), Why::None);
    assert!(window.job(app(9)).is_none());
    mock.quit();
}

fn refusals() {
    let (mock, _host, window) = begin(",signed_in=1,apps=60");
    for (act, n, arg, why) in [
        (Act::Install, 7, 0, Why::Eula),
        (Act::Install, 8, 0, Why::NoSize),
        (Act::Install, 1, 1, Why::Space),
        (Act::Install, 1, 5, Why::Folder),
        (Act::Install, 6, 0, Why::State),
        (Act::Update, 6, 0, Why::State),
        (Act::Verify, 1, 0, Why::State),
        (Act::Uninstall, 3, 0, Why::Files),
        // Its page was never open.
        (Act::Uninstall, 6, 0, Why::State),
        (Act::Remove, 6, 0, Why::State),
        (Act::First, 6, 0, Why::State),
    ] {
        assert_eq!(window.ask(act, app(n), arg), why, "{} {n}", act.code());
    }
    for act in [Act::Pause, Act::Resume] {
        assert_eq!(window.ask(act, 0, 0), Why::None);
    }
    assert!(window.downloads().unwrap().entries.is_empty());
    assert_eq!(count(&mock, " dl.order "), 0);

    // Other content still needs these files.
    window.look_at(app(12));
    assert_eq!(window.ask(Act::Uninstall, app(12), 0), Why::None);
    assert_eq!(window.wait_job(app(12), Step::Failed).why, Why::Shared);
    mock.quit();
    mock.assert_logs_clean();
}

fn pause_and_resume() {
    let (mock, _host, window) = begin(",signed_in=1,apps=20,size_mb=400");
    window.send(&UiMsg::Watch(Watch::Downloads));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    window.wait_job(app(9), Step::Running);
    // In one go. The last one counts.
    let requests = [Act::Pause, Act::Resume, Act::Pause].map(|act| window.change(act, 0, 0));
    for request in requests {
        assert_eq!(window.wait_answer(request), Why::None);
    }
    window.wait_job(app(9), Step::Paused);
    assert_eq!(
        (window.downloads().unwrap().run, query(&mock)),
        (Run::Paused, WAITS)
    );
    std::thread::sleep(6 * SECOND);
    assert_eq!(window.job(app(9)).unwrap().step, Step::Paused);
    // A pause can last hours, so it must not cost more than doing nothing.
    let before = mock.core_wakes();
    std::thread::sleep(5 * SECOND);
    assert!(mock.core_wakes() - before <= 6);

    // What joins now waits as well.
    assert_eq!(window.ask(Act::Verify, app(6), 0), Why::None);
    std::thread::sleep(2 * SECOND);
    assert_eq!(window.job(app(6)).unwrap().step, Step::Waiting);
    assert_eq!(window.ask(Act::Resume, 0, 0), Why::None);
    window.wait_job(app(9), Step::Finished);
    window.wait_job(app(6), Step::Finished);
    assert!(!window.downloads().unwrap().held);
    mock.quit();
}

fn speed_limit() {
    let (mock, _host, window) = begin(ENDLESS);
    window.send(&UiMsg::Watch(Watch::Downloads));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    for (kbps, rate) in [(8_000, 1_000_000), (LIMIT_OF_STEAM, 100_000_000)] {
        assert_eq!(window.ask(Act::Limit, 0, kbps), Why::None);
        wait_for("rate", LONG, || {
            let d = window.downloads()?;
            ((d.limit_kbps, d.rate) == (kbps, rate)).then_some(())
        });
    }
    mock.quit();
    mock.assert_logs_clean();
}

fn a_game_stops_everything_until_it_ends() {
    let (mock, host, window) = begin(ENDLESS);
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    window.wait_job(app(9), Step::Running);
    set_games(&mock, 1);
    window.wait_run(Run::GameRuns);
    assert_eq!(query(&mock), WAITS);
    mock.menu(MENU_QUIT);
    window.wait("denial", |m| *m == HostMsg::Denied(Denial::GamesRunning));
    assert_eq!(window.ask(Act::Update, app(18), 0), Why::GameRuns);
    set_games(&mock, 0);
    window.wait_job(app(9), Step::Running);
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
}

/// Unwatched and without a window, on the usual ticks.
fn a_job_without_a_window() {
    let mock = product(",signed_in=1,apps=20,job=1,size_mb=500");
    let _host = signed_in_tray(&mock);
    wait_query(&mock, RUNS);
    let before = mock.core_wakes();
    std::thread::sleep(3 * SECOND);
    assert!((9..=16).contains(&(mock.core_wakes() - before)));
    wait_query(&mock, NO_JOB);
    assert_eq!(count(&mock, "dl.end act=update why=none"), 1);
    std::thread::sleep(SECOND);
    let before = mock.core_wakes();
    std::thread::sleep(11 * SECOND);
    let wakes = mock.core_wakes() - before;
    assert!((8..=11).contains(&wakes), "{wakes} in 11 s");
    wait_for("mark to go", LONG, || {
        (!risk_file(&mock).exists()).then_some(())
    });
    mock.quit();
    mock.assert_logs_clean();
}

fn a_new_window_gets_the_whole_picture() {
    let (mock, host, window) = begin(ENDLESS);
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    assert_eq!(window.ask(Act::Verify, app(6), 0), Why::None);
    window.wait_job(app(9), Step::Running);
    window.close();
    std::thread::sleep(SECOND);
    assert_eq!(query(&mock), RUNS, "it goes on");
    mock.show();
    let next = wait_window(&mock, Some(&window));
    next.wait_job(app(9), Step::Running);
    assert_eq!(next.job(app(6)).unwrap().step, Step::Waiting);
    next.wait(
        "folders",
        |msg| matches!(msg, HostMsg::Folders(f) if f.len() == 2),
    );

    // Nobody watches, so nothing is sent.
    next.wait_load();
    std::thread::sleep(SECOND);
    let quiet = next.messages().len();
    std::thread::sleep(4 * SECOND);
    assert_eq!(next.messages().len(), quiet);
    next.send(&UiMsg::Watch(Watch::Downloads));
    std::thread::sleep(5 * SECOND);
    let sent = next.messages().len() - quiet;
    assert!((4..=9).contains(&sent), "{sent} in 5 s");

    // The same process after a takeover, with the window that is open.
    let steam = mock.start_fake_steam();
    let parked = mock.wait_parked(&host, ParkReason::StockSteam, LONG);
    drop(steam);
    let last = wait_window(&mock, Some(&next));
    std::thread::sleep(SECOND);
    assert!(
        last.downloads().is_none(),
        "nothing is known without a core"
    );
    assert_eq!(last.ask(Act::Update, app(9), 0), Why::State);
    mock.menu(MENU_RESUME);
    last.wait_stage(Stage::In);
    last.wait_run(Run::Idle);
    assert!(
        last.downloads().unwrap().entries.is_empty(),
        "never handed over"
    );
    assert_eq!(mock.host().map(|host| host.pid), Some(parked.pid));
    assert_eq!(last.ask(Act::Update, app(9), 0), Why::None);
    mock.quit();
}

/// More pictures than the pipe queue has places. That is not a hang.
fn a_slow_reader_gets_everything() {
    let mock = product(",signed_in=1,apps=20,size_mb=3000");
    set_kind(&mock, "sleepy");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.send(&UiMsg::Watch(Watch::Downloads));
    let request = window.change(Act::Update, app(9), 0);
    window.wait_job(app(9), Step::Running);
    assert_eq!(window.wait_answer(request), Why::None);
    window.wait_job(app(9), Step::Finished);
    assert!(window.proc.alive() && !mock.host_log_has("ui.hangs"));
    mock.quit();
}

fn many_clicks() {
    let (mock, _host, window) = begin(",signed_in=1,apps=20");
    let start = Instant::now();
    for _ in 0..32 {
        assert_eq!(window.ask(Act::Update, app(6), 0), Why::State);
    }
    assert!(start.elapsed() < 5 * SECOND, "{:?}", start.elapsed());
    mock.quit();

    // The core thread hangs, so nobody takes a click away.
    let mock = product(",signed_in=1,hang=library");
    let (_host, window) = common::window::start(&mock);
    window.wait_stage(Stage::In);
    wait_stuck(&mock);
    let requests: Vec<_> = (0..17).map(|_| window.change(Act::Pause, 0, 0)).collect();
    assert_eq!(window.wait_answer(requests[16]), Why::QueueFull);
    let answers = |msg: &&HostMsg| matches!(msg, HostMsg::Done { .. });
    assert_eq!(window.messages().iter().filter(answers).count(), 1);
}

// --- What goes wrong ---

fn failing_jobs() {
    for (fail, act, n, why, code) in [
        ("disk", Act::Update, 9, Why::Steam, 12),
        ("net", Act::Install, 1, Why::Steam, 21),
        ("locked", Act::Update, 9, Why::Steam, 39),
        ("silent", Act::Update, 9, Why::NotStarted, 0),
        // It must not count as a check that found nothing.
        ("silent", Act::Verify, 6, Why::NotStarted, 0),
    ] {
        let (mock, _host, window) = begin(&format!(",signed_in=1,apps=20,dl_fail={fail}"));
        assert_eq!(window.ask(act, app(n), 0), Why::None);
        let end = window.wait_job(app(n), Step::Failed);
        assert_eq!((end.why, end.code), (why, code), "{fail}");
        assert_eq!(query(&mock), NO_JOB);
        let line = format!("dl.end act={} why={} code={code}", act.code(), why.code());
        assert_eq!(count(&mock, &line), 1);
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn an_error_costs_only_the_downloads() {
    let (mock, host, window) = begin(",signed_in=1,apps=20,dl_fail=error");
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    let end = window.wait_job(app(9), Step::Failed);
    assert_eq!(end.why, Why::Blocked);
    assert_eq!(window.ask(Act::Update, app(18), 0), Why::Blocked);
    assert_eq!(window.look_at(app(6)).why, Why::Blocked);
    assert_eq!(count(&mock, " dl.blocked"), 1);
    window.close();
    mock.show();
    let next = wait_window(&mock, Some(&window));
    next.wait_load();
    next.wait_stage(Stage::In);
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert!(!risk_file(&mock).exists());
}

fn killed_inside_an_order() {
    let mut mock = product(",signed_in=1,apps=20,hang=content");
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.wait_load();
    window.change(Act::Update, app(9), 0);
    wait_for("mark", LONG, || {
        (fs::read(risk_file(&mock)).ok()? == [4]).then_some(())
    });
    wait_stuck(&mock);
    host.kill();
    mock.set(",hang=none");

    let host = mock.start_ready(&[]);
    let next = wait_window(&mock, Some(&window));
    next.wait_stage(Stage::In);
    next.wait_load();
    assert_eq!(next.ask(Act::Update, app(9), 0), Why::Blocked);
    assert_eq!(next.downloads().unwrap().reach, Reach::None);
    assert!(!risk_file(&mock).exists());
    assert_eq!(count(&mock, " dl.order "), 0);
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));

    let _host = mock.start_ready(&[]);
    let last = wait_window(&mock, Some(&next));
    last.wait_stage(Stage::In);
    last.wait("folders", |msg| matches!(msg, HostMsg::Folders(_)));
    assert_eq!(last.ask(Act::Update, app(9), 0), Why::None);
    last.wait_job(app(9), Step::Finished);
    mock.quit();
}

/// It goes on by itself when the connection is back, a minute later.
fn a_lost_connection_fails_no_job() {
    let mock = product(",signed_in=1,apps=20,kick=3,size_mb=300");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.wait("folders", |msg| matches!(msg, HostMsg::Folders(_)));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    mock.wait_state("out", |s| s.logon == Logon::Out);
    std::thread::sleep(5 * SECOND);
    assert_eq!(window.job(app(9)).unwrap().step, Step::Running);
    assert_eq!(window.ask(Act::Update, app(18), 0), Why::SignedOut);
    wait_for("second logon", 80 * SECOND, || {
        (count(&mock, "core.log_on") == 2).then_some(())
    });
    window.wait_job(app(9), Step::Finished);
    assert_eq!(count(&mock, " dl.order "), 1, "no second order was needed");
    assert_eq!(count(&mock, " dl.stop "), 0);
}

/// Used elsewhere: nobody waits for that job any more.
fn a_sign_in_lost_for_good_drops_the_list() {
    let mock = product(",signed_in=1,apps=20,kick=6,size_mb=1000000");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.wait("folders", |msg| matches!(msg, HostMsg::Folders(_)));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    window.wait_note(Stage::Held, Note::UsedElsewhere);
    window.wait_run(Run::Idle);
    assert_eq!(query(&mock), NO_JOB);
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::SignedOut);
    mock.quit();
}

fn something_foreign_beside_a_job() {
    let (mock, _host, window) = begin(&format!("{ENDLESS},foreign=9"));
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    assert_eq!(window.wait_job(app(9), Step::Failed).why, Why::Foreign);
    assert!(window.downloads().unwrap().held);
    assert_eq!(count(&mock, "dl.order act=update"), 3);
    mock.quit();

    // Once is no reason to give up.
    let (mock, _host, window) = begin(",signed_in=1,apps=20,size_mb=600,foreign=1");
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    window.wait_job(app(9), Step::Finished);
    assert_eq!(count(&mock, " dl.held "), 1);
    mock.quit();
}

// --- Ends ---

/// Brings a job into the given state.
fn prepare(what: &str, extra: &str) -> (Mock, Proc, Window) {
    let extra = format!("{ENDLESS},uninstall_ms=600000{extra}");
    let (mock, host, window) = begin(&extra);
    match what {
        "download" | "pause" => {
            assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
            window.wait_job(app(9), Step::Running);
            assert_eq!(window.ask(Act::Update, app(18), 0), Why::None);
            if what == "pause" {
                assert_eq!(window.ask(Act::Pause, 0, 0), Why::None);
                window.wait_job(app(9), Step::Paused);
            }
        }
        "verify" => {
            assert_eq!(window.ask(Act::Verify, app(6), 0), Why::None);
            window.wait_job(app(6), Step::Running);
        }
        _ => {
            window.look_at(app(6));
            assert_eq!(window.ask(Act::Uninstall, app(6), 0), Why::None);
            window.wait_job(app(6), Step::Running);
        }
    }
    (mock, host, window)
}

/// Nothing of the queue is left at the next start.
fn assert_ended_well(mock: &Mock) {
    assert_no_order_after_the_end(mock);
    assert!(!mock.host_log_has("host.watchdog"));
    assert!(!risk_file(mock).exists());
    mock.assert_logs_clean();
}

fn quit_with_a_job() {
    for what in ["download", "pause", "verify"] {
        let (mock, host, window) = prepare(what, "");
        // The click before the Quit is dropped or was never answered with yes and done.
        window.change(Act::Verify, app(12), 0);
        window.send(&UiMsg::Quit);
        assert_eq!(host.exit_code(LONG), Some(0), "{what}");
        assert_ended_well(&mock);
        let _host = signed_in_tray(&mock);
        std::thread::sleep(2 * SECOND);
        assert_eq!(query(&mock), NO_JOB, "{what}");
        mock.quit();
    }
}

fn takeover_with_a_job() {
    for what in ["download", "pause", "verify", "uninstall"] {
        let (mock, old, window) = prepare(what, "");
        let begin = Instant::now();
        let steam = mock.start_fake_steam();
        window.change(Act::Verify, app(12), 0);
        wait_for("core to close", TAKEOVER, || {
            mock.host_log_has("core.closed").then_some(())
        });
        assert!(begin.elapsed() < 5 * SECOND, "{what} {:?}", begin.elapsed());
        publish_steam(&mock, &steam);
        assert_eq!(old.exit_code(TAKEOVER), Some(0), "{what}");
        mock.wait_parked(&old, ParkReason::StockSteam, LONG);
        if what == "uninstall" {
            // It cannot be stopped, so all of the time is used.
            let (ms, done) = dl_stop(&mock);
            assert!((1_500..2_000).contains(&ms) && !done, "{ms} {done}");
        }
        assert_ended_well(&mock);
        assert_eq!(query(&mock), NO_JOB);
        mock.quit();
    }
}

fn sign_out_with_a_job() {
    for what in ["download", "pause", "verify"] {
        let (mock, _host, window) = prepare(what, "");
        window.send(&UiMsg::SignOut);
        let late = window.change(Act::Verify, app(12), 0);
        let why = window.wait_answer(late);
        assert_eq!(why, Why::SignedOut, "{what}");
        window.wait_note(Stage::Out, Note::None);
        window.wait_run(Run::Idle);
        assert!(window.downloads().unwrap().entries.is_empty());
        assert_eq!(query(&mock), NO_JOB);
        assert!(!session_file(&mock).exists());
        mock.quit();
        assert_ended_well(&mock);
    }
}

fn end_of_session_with_a_job() {
    for what in ["download", "pause", "verify", "uninstall"] {
        let (mock, host, _window) = prepare(what, "");
        assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0));
        assert!(mock.host_log_has("host.session_end closed=true"), "{what}");
        assert_eq!(host.exit_code(LONG), Some(0));
        assert_ended_well(&mock);
    }
}

fn a_closed_window_stops_nothing() {
    for (what, left) in [
        ("download", RUNS),
        ("pause", WAITS),
        ("verify", RUNS),
        ("uninstall", RUNS),
    ] {
        let (mock, host, window) = prepare(what, "");
        window.change(Act::Verify, app(12), 0);
        window.close();
        std::thread::sleep(2 * SECOND);
        assert_eq!(query(&mock), left, "{what}");
        assert!(host.alive());
        host.kill();
    }
}

fn nothing_interrupts_an_uninstall() {
    let (mock, host, window) = begin(",signed_in=1,apps=20,uninstall_ms=6000");
    window.look_at(app(6));
    assert_eq!(window.ask(Act::Uninstall, app(6), 0), Why::None);
    window.wait_job(app(6), Step::Running);
    for (act, n) in [(Act::Update, 9), (Act::Remove, 6), (Act::Verify, 6)] {
        assert_eq!(window.ask(act, app(n), 0), Why::Busy);
    }
    assert_eq!(window.ask(Act::Pause, 0, 0), Why::None);
    window.send(&UiMsg::SignOut);
    window.send(&UiMsg::Quit);
    wait_for("denials", LONG, || {
        (window.denials(Denial::Busy) == 2).then_some(())
    });
    assert_eq!(count(&mock, "host.quit_denied why=busy"), 1);
    assert_eq!(window.view().map(|view| view.stage), Some(Stage::In));
    window.wait_job(app(6), Step::Finished);
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));

    // Behind a download it would delete long after the question.
    let (_mock, _host, window) = begin(ENDLESS);
    assert_eq!(window.ask(Act::Update, app(9), 0), Why::None);
    window.look_at(app(6));
    assert_eq!(window.ask(Act::Uninstall, app(6), 0), Why::Busy);
}

/// The core goes on deleting without a sign-in, so it is not closed under it.
fn a_lost_sign_in_does_not_free_the_way_during_an_uninstall() {
    let (_mock, host, window) = begin(",signed_in=1,apps=20,kick=6,uninstall_ms=8000");
    window.look_at(app(6));
    assert_eq!(window.ask(Act::Uninstall, app(6), 0), Why::None);
    window.wait_note(Stage::Held, Note::UsedElsewhere);
    window.send(&UiMsg::SignOut);
    window.send(&UiMsg::Quit);
    wait_for("denials", LONG, || {
        (window.denials(Denial::Busy) == 2).then_some(())
    });
    assert_eq!(window.job(app(6)).unwrap().step, Step::Running);
    window.wait_job(app(6), Step::Finished);
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));
}

// --- Privacy ---

fn nothing_about_games_leaves_the_pipe() {
    let (mock, host, window) = begin(",signed_in=1,apps=20,size_mb=737");
    let path = window.look_at(app(1)).path;
    assert!(path.is_empty(), "not installed");
    assert_eq!(window.ask(Act::Install, app(1), 0), Why::None);
    window.wait_job(app(1), Step::Finished);
    let info = wait_for("path", LONG, || {
        window.app(app(1)).filter(|info| !info.path.is_empty())
    });
    assert_eq!(window.ask(Act::Limit, 0, 73_737), Why::None);
    assert_eq!(window.ask(Act::Uninstall, app(1), 0), Why::None);
    window.wait_job(app(1), Step::Finished);
    let lines = host.command_line() + &window.proc.command_line();
    mock.quit();
    let markers = [
        info.path.as_str(),
        r"X:\Mock",
        "steamapps",
        "737000000",
        "737",
        &app(1).to_string(),
    ];
    let mut files = 0;
    for entry in fs::read_dir(mock.data().join("logs")).unwrap() {
        let data = fs::read(entry.unwrap().path()).unwrap();
        for marker in markers.iter().filter(|marker| **marker != "737") {
            assert!(!holds(&data, marker.as_bytes()), "{marker}");
        }
        files += 1;
    }
    assert!(files > 0 && lines.contains("--link"));
    for marker in &markers[..4] {
        // The size is in the settings of the mock, in MB.
        assert!(!lines.contains(marker), "{marker}");
    }
    mock.assert_logs_clean();
}

// --- Attended build ---

#[cfg(feature = "attended")]
mod scripts {
    use super::*;

    fn run(mock: &Mock, name: &str) -> String {
        let host = mock.start(&["--tray", &format!("--content-test={name}")]);
        assert_eq!(host.exit_code(6 * LONG), Some(0), "{name}");
        let log = mock.log("host.log");
        assert!(!log.contains("readable=true"), "no real folders");
        log
    }

    fn passed(log: &str) {
        assert!(!log.contains("probe.content.stopped"), "{log}");
        assert!(log.contains("probe.content.step"), "{log}");
        assert!(!log.contains("host.relaunched"));
    }

    pub fn content_scripts() {
        for name in ["read", "hold", "cycle"] {
            let mock = product(",signed_in=1,apps=20,size_mb=20");
            let log = run(&mock, name);
            passed(&log);
            let orders = log.matches(" dl.order ").count();
            match name {
                "cycle" => {
                    assert_eq!(log.matches("probe.content.end step=finished").count(), 8);
                    assert!(orders > 10);
                    let logged = |event: &str| log.matches(event).count();
                    assert_eq!(logged("probe.content.longest_step ms="), 2);
                    assert_eq!(logged("probe.content.pause at_work=true"), 4);
                    assert!(logged("probe.content.first_error code=0") >= 8);
                }
                _ => assert_eq!(orders, 0),
            }
            mock.assert_logs_clean();
        }
    }

    pub fn a_stopped_install_is_cleaned_up() {
        // At the slow limit half of it takes 8 s.
        let mock = product(",signed_in=1,apps=20,size_mb=10");
        let log = run(&mock, "stop");
        passed(&log);
        assert!(log.contains("dl.stop"));
        // This mock forgets what was installed, so there is nothing to clean.
        let log = run(&mock, "clean");
        assert!(log.contains("probe.content.limit same_in_new_process=true"));
        passed(&log);
        // Without a note nothing is touched.
        let mock = product(",signed_in=1,apps=20");
        let log = run(&mock, "clean");
        assert!(log.contains("probe.content.stopped why=no-test-app"));
        assert_eq!(log.matches(" dl.order ").count(), 0);
    }

    pub fn a_script_meets_steam() {
        let mock = product(",signed_in=1,apps=20,size_mb=10");
        let old = mock.start_ready(&["--tray", "--content-test=takeover"]);
        wait_for("half of it", 6 * LONG, || {
            let steps = count(&mock, "probe.content.step step=percent");
            (steps == 2).then_some(())
        });
        let _steam = mock.start_fake_steam();
        assert_eq!(old.exit_code(TAKEOVER), Some(0));
        let parked = mock.wait_parked(&old, ParkReason::StockSteam, LONG);
        assert!(!parked.command_line().contains("content-test"));
        mock.quit();
    }

    /// Only one hushwisp at a time, and a window could disturb the script.
    pub fn a_script_is_alone() {
        let mock = product(",signed_in=1,apps=20,size_mb=1000000");
        let host = mock.start(&["--content-test=cycle"]);
        wait_for("script", 2 * LONG, || {
            mock.host_log_has("probe.content.start").then_some(())
        });
        mock.show();
        let second = mock.start(&["--content-test=read"]);
        assert_eq!(second.exit_code(LONG), Some(4));
        assert!(mock.host_log_has("probe.content.stopped why=already-running"));
        std::thread::sleep(SECOND);
        assert_eq!(count(&mock, " ui.started "), 0);
        assert!(host.alive());
        mock.quit();
        assert_eq!(host.exit_code(LONG), Some(0));
    }

    pub fn a_script_without_a_sign_in_ends() {
        let mock = product("");
        let log = run(&mock, "cycle");
        assert!(log.contains("probe.content.stopped why=sign-in"));
        assert_eq!(log.matches(" dl.order ").count(), 0);
    }
}

// --- Main ---

fn main() {
    if window::play_part() {
        return;
    }
    macro_rules! cases {
        ($($name:path),* $(,)?) => { [$((stringify!($name), $name as fn())),*] };
    }
    #[cfg(feature = "attended")]
    let attended = cases![
        scripts::content_scripts,
        scripts::a_stopped_install_is_cleaned_up,
        scripts::a_script_meets_steam,
        scripts::a_script_without_a_sign_in_ends,
        scripts::a_script_is_alone,
    ];
    #[cfg(not(feature = "attended"))]
    let attended: [Case; 0] = [];
    // The longest ones first, so that they do not have to be waited for alone.
    let cases = cases![
        failing_jobs,
        a_lost_connection_fails_no_job,
        a_slow_reader_gets_everything,
        a_job_without_a_window,
        a_new_window_gets_the_whole_picture,
        pause_and_resume,
        something_foreign_beside_a_job,
        an_install_and_its_uninstall,
        update_and_verify,
        refusals,
        speed_limit,
        a_game_stops_everything_until_it_ends,
        many_clicks,
        an_error_costs_only_the_downloads,
        killed_inside_an_order,
        a_sign_in_lost_for_good_drops_the_list,
        quit_with_a_job,
        takeover_with_a_job,
        sign_out_with_a_job,
        end_of_session_with_a_job,
        a_closed_window_stops_nothing,
        nothing_interrupts_an_uninstall,
        a_lost_sign_in_does_not_free_the_way_during_an_uninstall,
        nothing_about_games_leaves_the_pipe,
    ];
    window::run_all(cases.into_iter().chain(attended).collect());
}
