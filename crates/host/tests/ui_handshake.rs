//! Window processes that misbehave. A copy of this program takes the place of `fasteam-ui.exe`.

#![allow(clippy::print_stdout)] // reports like the usual test program

mod common;

use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use common::{folder, wait_for, Mock, Proc, EXE, LONG};
use fasteam_ipc::{read_host, write_ui, CoreState, UiMsg, BUILD_ID, PROTO};

const MODE: &str = "FASTEAM_TEST_UI";

type Case = (&'static str, fn());

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--link") {
        return play_window(&std::env::var(MODE).unwrap_or_default());
    }
    let cases: [Case; 5] = [
        ("silent_window", || rejected("silent", "ui.mismatch")),
        ("wrong_build", || rejected("wrong-build", "ui.mismatch")),
        ("wrong_build_seen_by_window", || {
            rejected("exit-4", "ui.mismatch");
        }),
        ("garbage", || rejected("garbage", "ui.protocol_error")),
        ("deaf_window", deaf_window),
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
    let exe = dir.join("fasteam.exe");
    if !exe.exists() {
        fs::copy(EXE, &exe).unwrap();
        fs::copy(std::env::current_exe().unwrap(), dir.join("fasteam-ui.exe")).unwrap();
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
