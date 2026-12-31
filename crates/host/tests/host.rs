//! Whole product with a mock core. Build the workspace first: `fasteam-ui.exe` must be there.

mod common;

use std::time::{Duration, Instant};

use common::{
    close_window, fake_steam_with_registry, message, press_enter, wait_for, Mock, Proc, LONG,
    MENU_QUIT, MENU_RESUME,
};
use fasteam_ipc::{control, CoreState, ParkReason};
use windows_sys::Win32::System::ErrorReporting::WER_FAULT_REPORTING_FLAG_NOHEAP;
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_CLOSE, WM_ENDSESSION};

const SECOND: Duration = Duration::from_secs(1);

/// Not a test of its own: a copy of this program runs it to look like stock Steam.
#[test]
fn fake_steam_child() {
    if std::env::var_os("FASTEAM_TEST_FAKE_STEAM").is_some() {
        std::thread::sleep(Duration::from_secs(120));
    }
}

#[test]
fn command_line() {
    let mock = Mock::new("");
    let run = |args: &[&str]| mock.start(args).exit_code(LONG);
    assert_eq!(run(&["--version"]), Some(0));
    assert_eq!(run(&["--nonsense"]), Some(2));
    assert_eq!(run(&["--parked=none"]), Some(2));
    assert_eq!(run(&["--quit"]), Some(0), "nothing is running");
    assert!(mock.window().is_none());
}

#[test]
fn second_start_opens_the_window() {
    let mock = Mock::new("");
    let host = mock.start_ready(&["--tray"]);
    assert!(mock.last_ui_pid().is_none());

    assert_eq!(mock.start(&["--tray"]).exit_code(LONG), Some(0));
    assert_eq!(mock.start(&[]).exit_code(LONG), Some(0));
    let (_, ui) = mock.wait_ui();

    // Again while the window is open: no second window.
    assert_eq!(mock.start(&[]).exit_code(LONG), Some(0));
    std::thread::sleep(SECOND);
    assert_eq!(mock.last_ui_pid(), Some(ui.pid));

    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert_eq!(ui.exit_code(LONG), Some(0));
    assert_eq!(mock.value("pid"), Some(0));
    mock.assert_logs_clean();
}

/// Both programs can hold an account name, and the window a password.
#[test]
fn crash_reports_hold_no_heap() {
    let mock = Mock::new("");
    let host = mock.start_ready(&[]);
    let (_, ui) = mock.wait_ui();
    for process in [&host, &ui] {
        let flags = process.crash_report_flags();
        assert_eq!(flags, Some(WER_FAULT_REPORTING_FLAG_NOHEAP));
    }
    mock.quit();
}

#[test]
fn parallel_starts_leave_one_host() {
    let mock = Mock::new("");
    let all: Vec<Proc> = (0..20).map(|_| mock.start(&["--tray"])).collect();
    wait_for("19 of 20 to end", LONG, || {
        (all.iter().filter(|p| p.alive()).count() == 1).then_some(())
    });
    std::thread::sleep(SECOND);
    let (alive, ended): (Vec<_>, Vec<_>) = all.iter().partition(|p| p.alive());
    assert_eq!(alive.len(), 1);
    assert_eq!(mock.host().map(|h| h.pid), Some(alive[0].pid));
    assert!(ended.iter().all(|p| p.exit_code(LONG) == Some(0)));
    mock.wait_state("ready", |s| s.state == CoreState::Ready);
    mock.quit();
}

#[test]
fn takeover_by_process_then_resume() {
    let mock = Mock::new("");
    let old = mock.start_ready(&[]);
    let (_, old_ui) = mock.wait_ui();

    let steam = mock.start_fake_steam();
    let parked = mock.wait_parked(&old, ParkReason::StockSteam, Duration::from_secs(5));
    assert_eq!(old.exit_code(LONG), Some(0));
    assert_eq!(old_ui.exit_code(LONG), Some(0));
    assert!(mock.host_log_has("core.takeover by_registry=false"));
    assert_eq!(
        (mock.value("pid"), mock.value("ActiveUser")),
        (Some(0), Some(0))
    );

    // The window was open, so it is open again. Resume is refused while Steam runs.
    let (window, _ui) = mock.wait_ui();
    mock.menu(MENU_RESUME);
    let refused = || mock.log("host.log").matches("core.open_failed").count() == 1;
    wait_for("refused resume", LONG, || refused().then_some(()));
    mock.wait_state("parked again", |s| s.park == ParkReason::StockSteam);

    drop(steam);
    press_enter(window); // Resume has the focus
    mock.wait_state("ready again", |s| s.state == CoreState::Ready);
    assert_eq!(mock.host().map(|h| h.pid), Some(parked.pid), "same process");
    assert_eq!(mock.value("pid"), Some(parked.pid));
    mock.quit();
    mock.assert_logs_clean();
}

#[test]
fn open_menu_does_not_delay_a_takeover() {
    let mock = Mock::new("");
    let old = mock.start_ready(&["--tray"]);
    mock.open_menu();
    assert!(mock.snapshot().is_some(), "still answers");
    let _steam = mock.start_fake_steam();
    mock.wait_parked(&old, ParkReason::StockSteam, Duration::from_secs(5));
    assert_eq!(old.exit_code(LONG), Some(0));
    mock.quit();
}

#[test]
fn takeover_by_registry() {
    // With this tick only the registry can tell in time.
    let mock = Mock::new(",tick_ms=60000");
    let old = mock.start_ready(&["--tray"]);
    wait_for("first step", LONG, || {
        mock.host_log_has("core.connected").then_some(())
    });
    std::thread::sleep(SECOND);

    let steam = fake_steam_with_registry(&mock);
    let parked = mock.wait_parked(&old, ParkReason::StockSteam, Duration::from_secs(5));
    assert_eq!(old.exit_code(LONG), Some(0));
    assert!(mock.host_log_has("core.takeover by_registry=true"));
    // The values of the other Steam survive our shutdown.
    assert_eq!(mock.value("pid"), Some(steam.0.pid));
    assert_eq!(mock.value("ActiveUser"), Some(42));
    assert!(mock.last_ui_pid().is_none(), "no window was open before");

    drop(steam);
    mock.menu(MENU_RESUME);
    mock.wait_state("ready again", |s| s.state == CoreState::Ready);
    assert_eq!(mock.value("pid"), Some(parked.pid));
    mock.quit();
}

#[test]
fn steam_already_running() {
    let mock = Mock::new("");
    let _steam = mock.start_fake_steam();
    let host = mock.start(&["--tray"]);
    mock.wait_state("parked", |s| s.park == ParkReason::StockSteam);
    assert!(host.alive() && !mock.host_log_has("core.ready"));
    // A parked host does nothing at all.
    let wakes = mock.core_wakes();
    std::thread::sleep(3 * SECOND);
    assert_eq!(mock.core_wakes(), wakes);
    mock.quit();
}

#[test]
fn hanging_close_is_cut_off() {
    let mock = Mock::new(",close_hang=1");
    let old = mock.start_ready(&[]);
    let (_, old_ui) = mock.wait_ui();
    let _steam = mock.start_fake_steam();
    wait_for("takeover", LONG, || {
        mock.host_log_has("core.takeover").then_some(())
    });
    assert_eq!(old.exit_code(Duration::from_secs(7)), Some(1));
    mock.wait_parked(&old, ParkReason::StockSteam, Duration::from_secs(5));
    assert!(!old_ui.alive());
    // The successor clears the pid that the old process could not clear, on its core thread.
    wait_for("pid to go", LONG, || {
        (mock.value("pid") == Some(0)).then_some(())
    });
    mock.wait_ui();
    mock.quit();
    mock.assert_logs_clean();
}

#[test]
fn hanging_step_is_cut_off() {
    let mock = Mock::new(",step_hang_after=3");
    let old = mock.start_ready(&["--tray"]);
    let mut wakes = u32::MAX;
    wait_for("hang", LONG, || {
        std::thread::sleep(3 * SECOND);
        let before = std::mem::replace(&mut wakes, mock.core_wakes());
        (before == wakes).then_some(())
    });
    let steam = fake_steam_with_registry(&mock);
    assert_eq!(old.exit_code(Duration::from_secs(7)), Some(1));
    mock.wait_parked(&old, ParkReason::StockSteam, Duration::from_secs(5));
    assert_eq!(mock.value("pid"), Some(steam.0.pid));
    mock.quit();
}

/// Only an explicit second Quit, after the balloon, may end a core that does not answer.
#[test]
fn unanswered_quit_is_forced_only_by_a_second_one() {
    let mock = Mock::new(",step_hang_after=1");
    let host = mock.start_ready(&["--tray"]);
    std::thread::sleep(2 * SECOND);
    let said = |event: &str| mock.host_log_has(event);

    let asked = Instant::now();
    mock.menu(MENU_QUIT);
    std::thread::sleep(5 * SECOND);
    // Impatience is not consent: nothing was said about force yet. It also buys no extra time.
    mock.menu(MENU_QUIT);
    std::thread::sleep(3 * SECOND);
    assert!(host.alive() && !said("host.quit_unanswered"));
    wait_for("balloon", LONG, || {
        said("host.quit_unanswered").then_some(())
    });
    let waited = asked.elapsed().as_secs();
    assert!((9..13).contains(&waited), "{waited} s");
    std::thread::sleep(3 * SECOND);
    assert!(host.alive() && !said("host.quit_forced"));

    let quit = mock.start(&["--quit"]);
    assert_eq!(quit.exit_code(LONG), Some(0));
    assert_eq!(host.exit_code(LONG), Some(1));
    assert!(said("host.quit_forced") && !said("host.watchdog"));
    std::thread::sleep(SECOND);
    assert!(mock.window().is_none() && !said("host.relaunched"));
    assert_eq!(mock.value("pid"), Some(host.pid), "nobody could clear it");

    let next = mock.start_ready(&["--tray"]);
    assert!(said("core.repaired"));
    assert_eq!(mock.value("pid"), Some(next.pid));
    mock.assert_logs_clean();
}

#[test]
fn start_during_a_slow_end_is_not_lost() {
    let mock = Mock::new(",close_hang=1");
    let old = mock.start_ready(&["--tray"]);
    mock.menu(MENU_QUIT);
    mock.wait_state("stopping", |s| s.state == CoreState::Stopping);
    let next = [mock.start(&["--tray"]), mock.start(&[])];
    assert_eq!(old.exit_code(LONG), Some(1));
    // One of the two takes over, the other hands its request to it.
    mock.wait_state("ready again", |s| s.state == CoreState::Ready);
    let host = mock.host().expect("host").pid;
    assert!(next.iter().any(|p| p.pid == host));
    let other = next.iter().find(|p| p.pid != host).unwrap();
    assert_eq!(other.exit_code(LONG), Some(0));
    mock.wait_ui();
}

#[test]
fn a_running_game_blocks_quit_and_takeover() {
    let mock = Mock::new(",games=1");
    let host = mock.start_ready(&["--tray"]);
    let quit = mock.start(&["--quit"]);
    assert_eq!(quit.exit_code(LONG), Some(3));
    assert!(mock.host_log_has("host.quit_denied"));
    // That was longer than the clock of an unanswered Quit.
    assert!(!mock.host_log_has("host.quit_unanswered"));
    assert_eq!(mock.snapshot().map(|s| s.state), Some(CoreState::Ready));

    let _steam = mock.start_fake_steam();
    mock.wait_state("waiting", |s| {
        s.state == CoreState::Stopping && s.games == 1
    });
    let wakes = mock.core_wakes();
    // Well past the watchdog.
    std::thread::sleep(8 * SECOND);
    assert!(
        host.alive() && mock.core_wakes() > wakes,
        "core still ticks"
    );
    mock.menu(MENU_QUIT);
    std::thread::sleep(2 * SECOND);
    assert!(host.alive());
    assert_eq!(mock.log("host.log").matches("host.quit_denied").count(), 2);
}

#[test]
fn refused_build_parks_in_a_new_process() {
    let mock = Mock::new(",refuse=5,open_ms=300");
    let first = mock.start(&["--tray"]);
    mock.wait_parked(&first, ParkReason::Refused, LONG);
    assert_eq!(mock.snapshot().map(|s| s.detail), Some(5));
    assert_eq!(first.exit_code(LONG), Some(0));
    // Closing the hidden window means quit.
    let parked = mock.host().expect("host");
    mock.post(WM_CLOSE, 0);
    assert_eq!(parked.exit_code(LONG), Some(0));
}

#[test]
fn killed_window_can_be_opened_again() {
    let mock = Mock::new("");
    let host = mock.start_ready(&[]);
    let (_, first) = mock.wait_ui();
    first.kill();
    wait_for("exit code", LONG, || {
        mock.host_log_has("ui.exited code=77").then_some(())
    });
    std::thread::sleep(SECOND);
    assert_eq!(mock.last_ui_pid(), Some(first.pid), "no automatic respawn");
    assert!(host.alive());

    mock.show();
    let (window, second) = wait_for("new window", LONG, || {
        mock.ui().filter(|(_, ui)| ui.pid != first.pid)
    });
    close_window(window);
    assert_eq!(second.exit_code(LONG), Some(0));
    assert!(host.alive());
    mock.quit();
}

#[test]
fn fifty_windows_leak_nothing() {
    let mock = Mock::new("");
    let host = mock.start_ready(&["--tray"]);
    let mut last = 0;
    let mut cycle = || {
        mock.show();
        let (window, ui) = wait_for("window", LONG, || {
            mock.ui().filter(|(_, ui)| ui.pid != last)
        });
        last = ui.pid;
        close_window(window);
        assert_eq!(ui.exit_code(Duration::from_secs(3)), Some(0));
        // Until the host has noticed, it would send Focus to the old window.
        wait_for("cleanup", LONG, || {
            let log = mock.log("host.log");
            (log.matches("ui.exited").count() == log.matches("ui.started").count()).then_some(())
        });
    };
    // The first ones load system libraries that stay.
    (0..3).for_each(|_| cycle());
    std::thread::sleep(SECOND);
    let before = (host.handles(), host.threads());
    (0..50).for_each(|_| cycle());
    let near = |a: u32, b: u32| a.abs_diff(b) <= 5;
    let start = Instant::now();
    loop {
        let now = (host.handles(), host.threads());
        if near(before.0, now.0) && near(before.1, now.1) {
            break;
        }
        assert!(start.elapsed() < LONG, "before {before:?}, now {now:?}");
        std::thread::sleep(SECOND / 10);
    }
    mock.quit();
}

/// The other library tests use a window that is played by the test.
#[test]
fn the_real_window_takes_a_library() {
    let mock = Mock::new(",signed_in=1,apps=2000");
    let host = mock.start_ready(&[]);
    let (window, ui) = mock.wait_ui();
    let sent = || mock.send(message(control::MSG_QUERY), control::QUERY_LIBRARY) == Some(1);
    wait_for("library", LONG, || sent().then_some(()));
    std::thread::sleep(3 * SECOND);
    assert!(ui.alive() && host.alive() && sent());
    close_window(window);
    assert_eq!(ui.exit_code(LONG), Some(0));
    wait_for("cleanup", LONG, || (!sent()).then_some(()));
    mock.quit();
    mock.assert_logs_clean();
}

#[test]
fn window_offers_restart_when_the_host_dies() {
    let mock = Mock::new("");
    let host = mock.start_ready(&[]);
    let (window, ui) = mock.wait_ui();
    host.kill();
    assert_eq!(mock.value("pid"), Some(host.pid), "nobody could clear it");
    wait_for("window to notice", LONG, || {
        mock.log("ui.log").contains("ui.host_lost").then_some(())
    });
    std::thread::sleep(SECOND);
    assert!(ui.alive());

    press_enter(window); // Restart has the focus
    assert_eq!(ui.exit_code(LONG), Some(0));
    mock.wait_state("ready again", |s| s.state == CoreState::Ready);
    assert!(mock.host_log_has("core.repaired"));
    assert_eq!(mock.value("pid"), mock.host().map(|h| h.pid));
    mock.quit();
    mock.assert_logs_clean();
}

#[test]
fn end_of_session_closes_the_core() {
    let mock = Mock::new(",games=1");
    let host = mock.start_ready(&["--tray"]);
    // Windows may end the process as soon as this message returns.
    assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0));
    assert!(mock.host_log_has("core.closed"));
    assert!(mock.host_log_has("host.session_end closed=true"));
    assert_eq!(mock.value("pid"), Some(0));
    assert_eq!(host.exit_code(LONG), Some(0));
}
