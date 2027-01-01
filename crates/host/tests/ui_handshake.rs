//! Window processes that misbehave. A copy of this program takes the place of `hushwisp-ui.exe`.

#![allow(clippy::print_stdout)] // reports like the usual test program

mod common;

use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use common::{folder, wait_for, Mock, Proc, EXE, LONG};
use hushwisp_ipc::{read_host, write_ui, CoreState, UiMsg, BUILD_ID, PROTO};

const MODE: &str = "HUSHWISP_TEST_UI";

type Case = (&'static str, fn());

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--link") {
        return play_window(&std::env::var(MODE).unwrap_or_default());
    }
    if std::env::var_os("HUSHWISP_TEST_FAKE_STEAM").is_some() {
        return std::thread::sleep(Duration::from_secs(120));
    }
    let cases: [Case; 7] = [
        ("silent_window", || rejected("silent", "ui.mismatch")),
        ("wrong_build", || rejected("wrong-build", "ui.mismatch")),
        ("wrong_build_seen_by_window", || {
            rejected("exit-4", "ui.mismatch");
        }),
        ("garbage", || rejected("garbage", "ui.protocol_error")),
        ("deaf_window", deaf_window),
        ("quit_during_teardown", quit_during_teardown),
        (
            "quit_at_any_moment_of_parking",
            quit_at_any_moment_of_parking,
        ),
    ];
    let listing = args.iter().any(|arg| arg == "--list");
    let filters: Vec<_> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    for (name, run) in cases {
        if listing {
            println!("{name}: test");
        } else if filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str())) {
            run();
            println!("test {name} ... ok");
        }
    }
    if !listing {
        let _ = fs::remove_dir_all(folder());
    }
}

fn play_window(mode: &str) {
    let mut stdout = io::stdout().lock();
    let mut hello = |build| {
        let msg = UiMsg::Hello {
            proto: PROTO,
            build,
        };
        write_ui(&mut stdout, &msg).unwrap();
    };
    match mode {
        "wrong-build" => hello(BUILD_ID ^ 1),
        "exit-4" => std::process::exit(4),
        "garbage" => {
            stdout.write_all(&[0xff; 64]).unwrap();
            stdout.flush().unwrap();
        }
        // Takes the first message, says hello and never reads again.
        "deaf" => {
            read_host(&mut io::stdin()).unwrap();
            hello(BUILD_ID);
        }
        _ => {
            let _ = io::stdin().read(&mut []);
        }
    }
    std::thread::sleep(Duration::from_secs(60));
}

/// A folder with the real host and our own window.
fn host_with_fake_window(mode: &str) -> Mock {
    std::env::set_var(MODE, mode);
    let dir: PathBuf = folder().join("fake-ui");
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("hushwisp.exe");
    if !exe.exists() {
        fs::copy(EXE, &exe).unwrap();
        fs::copy(
            std::env::current_exe().unwrap(),
            dir.join("hushwisp-ui.exe"),
        )
        .unwrap();
    }
    Mock::new("").with_exe(exe)
}

/// The window is ended, the host reports `event`, and the core keeps running.
fn rejected(mode: &str, event: &str) {
    let mock = host_with_fake_window(mode);
    let host = mock.start_ready(&[]);
    wait_for(event, LONG, || mock.host_log_has(event).then_some(()));
    let pid = mock.last_ui_pid().expect("window was started");
    let gone = || Proc::open(pid).is_none_or(|ui| !ui.alive());
    wait_for("window to end", LONG, || gone().then_some(()));

    let wakes = mock.core_wakes();
    wait_for("core to tick", LONG, || {
        (mock.core_wakes() > wakes).then_some(())
    });
    assert_eq!(mock.snapshot().map(|s| s.state), Some(CoreState::Ready));
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    mock.assert_logs_clean();
}

fn deaf_window() {
    let mock = host_with_fake_window("deaf");
    let _host = mock.start_ready(&[]);
    // Enough to fill the pipe and then the queue behind it.
    wait_for("window to be given up", LONG, || {
        (0..100).for_each(|_| mock.show());
        mock.host_log_has("ui.hangs").then_some(())
    });
    mock.wait_state("ready", |s| s.state == CoreState::Ready);
}

/// While the old host waits for a window that ignores its goodbye, nobody reads its messages. A
/// Quit from that time must still prevent the parked successor.
fn quit_during_teardown() {
    let mock = host_with_fake_window("deaf");
    let host = mock.start_ready(&[]);
    wait_for("window", LONG, || mock.last_ui_pid());
    let _steam = mock.start_fake_steam();
    wait_for("teardown", LONG, || {
        mock.host_log_has("core.closed").then_some(())
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(host.alive(), "still waits for the window");
    let quit = mock.start(&["--quit"]);
    assert_eq!(quit.exit_code(LONG), Some(0));
    assert_eq!(host.exit_code(LONG), Some(0));
    std::thread::sleep(Duration::from_secs(1));
    assert!(mock.window().is_none(), "no parked successor is left");
}

/// The old host is gone and its successor not there yet for a few milliseconds. A `--quit` in that
/// gap once reported success while the successor came up.
fn quit_at_any_moment_of_parking() {
    for delay in (0..200).step_by(8) {
        let mock = Mock::new(",refuse=5,open_ms=60");
        let host = mock.start(&["--tray"]);
        // Before this line is logged, a --quit rightly finds nothing to end.
        wait_for("host", LONG, || {
            mock.host_log_has("host.start").then_some(())
        });
        std::thread::sleep(Duration::from_millis(delay));
        let quit = mock.start(&["--quit"]);
        assert_eq!(quit.exit_code(LONG), Some(0), "delay {delay}");
        std::thread::sleep(Duration::from_millis(400));
        assert!(mock.window().is_none(), "left over at delay {delay}");
        assert!(host.exit_code(LONG).is_some());
    }
}
