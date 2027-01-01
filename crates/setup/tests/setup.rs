//! The whole setup against a made-up PC. Its own `main`, because copies of this program also play
//! hushwisp.exe and its parts.
#![allow(clippy::print_stdout)]
#![allow(clippy::zombie_processes)] // the job of the rig ends them all

#[path = "setup/rig.rs"]
mod rig;
#[path = "setup/stand_in.rs"]
mod stand_in;
#[path = "setup/windows.rs"]
mod windows;

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

use hushwisp_ipc::{brand, CoreState, ParkReason};
use rig::{ask, finish, id_from, junction, names, run, version_of, wait, wide};
use rig::{Pc, Version, SETUP};
use stand_in::{CRASHES, DOES_NOT_RUN, GAME, GOOD, HANGS};

/// Set in the process that runs the tests on the hidden desktop.
const INSIDE: &str = "HUSHWISP_SETUP_TESTS_INSIDE";

const OLD: Version = (0, 5, GOOD);
const NEW: Version = (0, 6, GOOD);
const CRASHING: Version = (0, 6, CRASHES);

const TESTS: &[(&str, fn())] = &[
    ("arguments", arguments),
    ("install_update_uninstall", install_update_uninstall),
    ("start_with_windows", start_with_windows),
    ("what_ran_comes_back", what_ran_comes_back),
    ("newer_version_stays", newer_version_stays),
    ("killed_at_every_step", killed_at_every_step),
    ("first_install_killed", first_install_killed),
    ("killed_while_going_back", killed_while_going_back),
    ("installing_after_a_kill", installing_after_a_kill),
    ("same_bad_setup_after_a_kill", same_bad_setup_after_a_kill),
    (
        "killed_setup_with_a_running_host",
        killed_setup_with_a_running_host,
    ),
    ("locked_file", locked_file),
    ("full_disk", full_disk),
    ("bad_new_version", bad_new_version),
    ("bad_first_version", bad_first_version),
    ("foreign_things_in_the_way", foreign_things_in_the_way),
    ("two_setups", two_setups),
    ("start_while_it_prepares", start_while_it_prepares),
    ("start_while_it_replaces", start_while_it_replaces),
    ("a_game_runs", a_game_runs),
    ("damaged_programs", damaged_programs),
    ("unreadable_journal", unreadable_journal),
    ("uninstall_killed", uninstall_killed),
    ("data_go_only_on_request", data_go_only_on_request),
    ("foreign_data_stay", foreign_data_stay),
    ("other_entries_stay", other_entries_stay),
    ("rights", rights),
    (
        "newer_version_stays_after_a_kill",
        newer_version_stays_after_a_kill,
    ),
    ("settling_meets_a_locked_file", settling_meets_a_locked_file),
    (
        "bad_first_version_after_a_kill",
        bad_first_version_after_a_kill,
    ),
    (
        "good_first_version_after_a_kill",
        good_first_version_after_a_kill,
    ),
    ("scanner", scanner),
    ("read_only_file", read_only_file),
    ("recovering_without_writing", recovering_without_writing),
    ("linked_data_folders", linked_data_folders),
    ("uninstall_locked", uninstall_locked),
    (
        "uninstall_with_the_other_places_taken",
        uninstall_with_the_other_places_taken,
    ),
    (
        "uninstall_with_widened_rights",
        uninstall_with_widened_rights,
    ),
    ("locked_data", locked_data),
    ("windows_install", windows::install),
    ("windows_update", windows::update),
    ("windows_uninstall", windows::uninstall),
];

fn main() {
    let own = std::env::current_exe().unwrap();
    if own
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("hushwisp")
    {
        std::process::exit(stand_in::main(&own));
    }
    if std::env::var_os(INSIDE).is_none() {
        std::process::exit(rig::on_a_hidden_desktop());
    }
    let wanted: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with("--"))
        .collect();
    if std::env::args().any(|arg| arg == "--list") {
        TESTS.iter().for_each(|(name, _)| println!("{name}: test"));
        return;
    }
    let chosen = |name: &str| wanted.is_empty() || wanted.iter().any(|part| name.contains(part));
    let tests: Vec<_> = TESTS.iter().filter(|(name, _)| chosen(name)).collect();
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((name, test)) = tests.get(next.fetch_add(1, SeqCst)) {
                    let start = std::time::Instant::now();
                    let ok = std::panic::catch_unwind(test).is_ok();
                    failed.fetch_add((!ok).into(), SeqCst);
                    let word = if ok { "ok" } else { "FAILED" };
                    println!(
                        "test {name} ... {word} ({:.1} s)",
                        start.elapsed().as_secs_f32()
                    );
                }
            });
        }
    });
    let failed = failed.into_inner();
    println!("\n{} passed; {failed} failed", tests.len() - failed);
    if failed == 0 {
        rig::remove_root();
    }
    std::process::exit((failed > 0).into());
}

// ---- normal ways ----

fn arguments() {
    let pc = Pc::new("args");
    for (args, code) in [("--version", 0), ("--uninstall", 2), ("--quiet x", 2)] {
        assert_eq!(run(pc.setup(NEW, args, &[])), code, "{args}");
    }
    let without = |args: &str| {
        let mut command = std::process::Command::new(SETUP);
        command.args(args.split_whitespace());
        run(command)
    };
    for (args, code) in [
        ("--version", 0),
        ("", 2),
        ("--quiet", 2),
        ("--update --then=tray", 2),
    ] {
        assert_eq!(without(args), code, "{args}");
    }
    assert_eq!(names(&pc.pc()), ["Temp"], "nothing may be written");
}

fn install_update_uninstall() {
    let pc = Pc::new("normal");
    for version in [OLD, OLD, NEW] {
        assert_eq!(pc.install(version, &[]), 0);
        assert_eq!(pc.whole(), version);
        pc.tidy();
        let (a, b, c) = version;
        assert_eq!(pc.entry("DisplayVersion"), Some(format!("{a}.{b}.{c}")));
        assert!(pc.link().exists());
        assert_eq!(pc.autostart(), None);
        assert!(pc.state().is_none(), "nothing ran, so nothing is started");
    }
    let program = |name: &str| pc.file(name).display().to_string();
    let uninstall = format!(
        "\"{}\" --uninstall --mock={}",
        program("hushwisp-setup.exe"),
        pc.id
    );
    let size: u64 = names(&pc.programs())
        .iter()
        .map(|name| fs::metadata(pc.file(name)).unwrap().len())
        .sum();
    for (name, value) in [
        ("DisplayName", "hushwisp".to_owned()),
        ("Publisher", brand::PUBLISHER.to_owned()),
        ("DisplayIcon", program("hushwisp.exe")),
        ("InstallLocation", pc.programs().display().to_string()),
        ("URLInfoAbout", brand::PROJECT.to_owned()),
        ("QuietUninstallString", format!("{uninstall} --quiet")),
        ("UninstallString", uninstall),
        ("EstimatedSize", (size / 1024).to_string()),
        ("NoModify", "1".to_owned()),
        ("NoRepair", "1".to_owned()),
    ] {
        assert_eq!(pc.entry(name), Some(value), "{name}");
    }

    fs::write(pc.data().join("settings.bin"), "mine").unwrap();
    pc.trace();
    assert_eq!(pc.uninstall("", &[]), 0);
    assert_eq!(pc.trace(), ["0.6.0 --quit-for-setup", "0.6.0 --repair"]);
    assert_eq!(pc.entry("DisplayName"), None);
    assert!(!pc.programs().exists() && !pc.link().exists());
    assert!(pc.data().join("settings.bin").exists());
    // The program that did it moved here. Nothing else may be left.
    let moved = names(&pc.pc().join("Temp"));
    assert!(moved.len() <= 1 && moved.iter().all(|name| name.starts_with("hushwisp-setup-")));
    assert_eq!(
        names(&pc.pc()),
        ["Programs", "Start Menu", "Temp", "hushwisp"]
    );
}

fn start_with_windows() {
    let pc = Pc::new("autostart");
    assert_eq!(run(pc.setup(OLD, "--quiet --autostart", &[])), 0);
    let line = format!(
        "\"{}\" --tray --mock=id={}",
        pc.file("hushwisp.exe").display(),
        pc.id
    );
    assert_eq!(pc.autostart(), Some(line.clone()));
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(
        pc.autostart(),
        Some(line),
        "an update leaves the choice alone"
    );
    assert_eq!(pc.uninstall("", &[]), 0);
    assert_eq!(pc.autostart(), None);
}

fn what_ran_comes_back() {
    let pc = Pc::new("back-in-tray");
    assert_eq!(pc.install(OLD, &[]), 0);
    let mut host = pc.start("");
    pc.wait_for_host();
    pc.trace();
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(
        host.wait().unwrap().code(),
        Some(0),
        "it was asked, not ended"
    );
    assert_eq!(pc.trace(), ["0.5.0 --quit-for-setup", "0.6.0 --tray"]);
    assert_eq!(pc.whole(), NEW);
    pc.tidy();
    let result = fs::read_to_string(pc.data().join(r"update\result")).unwrap();
    assert_eq!(
        result,
        "hushwisp-result 1\ncode 0\nfrom 0.5.0\nto 0.6.0\nend\n"
    );

    // Parked, and by a click in the window.
    pc.quit();
    pc.start("--tray --parked=stock-steam:7");
    pc.wait_for_host();
    pc.trace();
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(pc.trace()[1], "0.6.0 --tray --parked=stock-steam:7");
    let state = pc.state().unwrap();
    assert_eq!(
        (state.state, state.park),
        (CoreState::Parked, ParkReason::StockSteam)
    );
    for (then, args) in [
        ("window", "0.6.0 --parked=stock-steam:7"),
        ("parked", "0.6.0 --tray --parked=stock-steam:7"),
        ("tray", "0.6.0 --tray --parked=stock-steam:7"),
    ] {
        let args_of_setup = format!("--update --quiet --then={then}");
        assert_eq!(run(pc.setup(NEW, &args_of_setup, &[])), 0);
        assert_eq!(pc.trace()[1], args);
    }
    assert_eq!(pc.uninstall("", &[]), 0, "it closes a running one");
    assert!(pc.state().is_none() && !pc.programs().exists());
}

fn newer_version_stays() {
    let pc = Pc::new("newer");
    assert_eq!(pc.install(NEW, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    assert_eq!(pc.install(OLD, &[]), 5);
    assert_eq!(pc.whole(), NEW);
    pc.tidy();
    assert!(pc.state().is_some());
}

// ---- power cuts ----

/// Every step of an update, in order.
const STEPS: [&str; 17] = [
    "cleaned",
    "written",
    "checked",
    "closed",
    "copied",
    "setup",
    "journal",
    "moved hushwisp-ui.exe",
    "moved hushwisp-web.exe",
    "moved README.txt",
    "moved THIRD-PARTY.txt",
    "moved LICENSE.txt",
    "moved hushwisp.exe",
    "trying",
    "answered",
    "entry",
    "no journal",
];

fn stop_at(step: &str) -> String {
    format!("STOP={step}")
}

/// The user starts hushwisp after the power came back. Afterwards one whole version runs.
fn start_again(pc: &Pc, step: &str) -> Version {
    // In real life the power also takes the host with it.
    pc.quit();
    pc.start("");
    wait(&format!("a whole version after '{step}'"), || {
        pc.state().is_some() && !pc.journal().exists()
    });
    // The setup may still be tidying up.
    wait("the end of the setup", || !pc.file("setup.lock").exists());
    pc.whole()
}

fn killed_at_every_step() {
    let pc = Pc::new("killed");
    for (i, step) in STEPS.iter().enumerate() {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0, "{step}");
        fs::write(pc.data().join("settings.bin"), "mine").unwrap();
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(NEW, &[&stop_at(step)]), 99, "{step}");
        let version = start_again(&pc, step);
        // From the journal on it goes forward.
        assert_eq!(version, if i < 6 { OLD } else { NEW }, "{step}");
        let (a, b, c) = version;
        assert_eq!(
            pc.entry("DisplayVersion"),
            Some(format!("{a}.{b}.{c}")),
            "{step}"
        );
        assert_eq!(fs::read(pc.data().join("settings.bin")).unwrap(), b"mine");

        // And the next setup leaves nothing behind.
        assert_eq!(pc.install(NEW, &[]), 0, "{step}");
        assert_eq!(pc.whole(), NEW, "{step}");
        pc.tidy();
        pc.quit();
    }
}

fn first_install_killed() {
    let pc = Pc::new("first");
    for step in STEPS {
        pc.wipe();
        assert_eq!(pc.install(NEW, &[&stop_at(step)]), 99, "{step}");
        if pc.file("hushwisp.exe").exists() {
            assert_eq!(start_again(&pc, step), NEW, "{step}");
            assert!(pc.entry("DisplayVersion").is_some(), "{step}");
        }
        assert_eq!(pc.install(NEW, &[]), 0, "{step}");
        assert_eq!(pc.whole(), NEW, "{step}");
        pc.tidy();
        pc.quit();
    }
}

fn killed_while_going_back() {
    let pc = Pc::new("back");
    // "trying": the new version crashes, and nobody has noticed yet.
    for step in ["trying", "back", "one back"] {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(CRASHING, &[&stop_at(step)]), 99, "{step}");
        assert_eq!(start_again(&pc, step), OLD, "{step}");
        pc.tidy();
        assert_eq!(pc.entry("DisplayVersion").as_deref(), Some("0.5.0"));
    }
    // Once more, with the repair cut off, too.
    assert_eq!(pc.install(CRASHING, &[&stop_at("one back")]), 99);
    let cut = pc.installed("--recover --quiet --then=tray", &[&stop_at("one back")]);
    assert_eq!(run(cut), 99);
    assert_eq!(start_again(&pc, "the repair"), OLD);
}

fn installing_after_a_kill() {
    let pc = Pc::new("again");
    for (version, step) in [
        (NEW, "journal"),
        (NEW, "moved README.txt"),
        (NEW, "trying"),
        (CRASHING, "one back"),
    ] {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(version, &[&stop_at(step)]), 99, "{step}");
        assert_eq!(pc.install((0, 7, GOOD), &[]), 0, "{step}");
        assert_eq!(pc.whole(), (0, 7, GOOD), "{step}");
        pc.tidy();
        assert_eq!(pc.uninstall("", &[]), 0);
    }
}

/// The version on trial does not start, and the same setup is run once more instead of hushwisp.
fn same_bad_setup_after_a_kill() {
    let pc = Pc::new("same-bad");
    assert_eq!(pc.install(OLD, &[]), 0);
    for step in ["journal", "moved README.txt", "trying"] {
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(CRASHING, &[&stop_at(step)]), 99, "{step}");
        let again = pc.setup(CRASHING, "--update --quiet --then=tray", &[]);
        assert_eq!(run(again), 1, "{step}");
        assert_eq!(
            pc.whole(),
            OLD,
            "{step}: the good version must not get lost"
        );
        pc.wait_for_host();
        pc.quit();
    }
}

/// The setup was killed on trial, but the new hushwisp runs. It is closed and comes back.
fn killed_setup_with_a_running_host() {
    let pc = Pc::new("runs-on");
    for (next, args, code) in [
        (NEW, "0.6.0 --tray", 0),
        ((0, 6, DOES_NOT_RUN), "0.5.0 --tray", 7),
    ] {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(NEW, &[&stop_at("entry")]), 99);
        assert_eq!(pc.entry("DisplayVersion").as_deref(), Some("0.6.0"));
        pc.wait_for_host();
        pc.trace();
        assert_eq!(pc.install(next, &[]), code);
        pc.wait_for_host();
        assert_eq!(pc.trace().last().unwrap(), args);
        let version = pc.whole();
        assert_eq!(version, if code == 0 { NEW } else { OLD });
        let (a, b, c) = version;
        assert_eq!(pc.entry("DisplayVersion"), Some(format!("{a}.{b}.{c}")));
        pc.wait_for_host();
        pc.tidy();
    }
}

// ---- things that go wrong ----

fn locked_file() {
    let pc = Pc::new("locked");
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    // Others may read it, but neither write nor delete.
    let lock = || {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .share_mode(1)
            .open(pc.file("hushwisp-web.exe"))
            .unwrap()
    };
    let held = lock();
    assert_eq!(pc.install(NEW, &["LIMIT_MS=1500"]), 1);
    drop(held);
    assert_eq!(pc.whole(), OLD);
    pc.tidy();
    pc.wait_for_host();
    let result = fs::read_to_string(pc.data().join(r"update\result")).unwrap();
    assert!(
        result.contains("\ncode 1\nfrom 0.5.0\nto 0.6.0\n"),
        "{result}"
    );

    let held = lock();
    let setup = pc.setup(NEW, "--quiet", &[]).spawn().unwrap();
    wait("the replacing", || pc.journal().exists());
    std::thread::sleep(Duration::from_secs(5));
    drop(held);
    assert_eq!(finish(setup), 0);
    assert_eq!(pc.whole(), NEW);
}

fn full_disk() {
    let pc = Pc::new("full");
    assert_eq!(pc.install(NEW, &["FREE=1000000"]), 6);
    assert!(!pc.programs().exists());
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    assert_eq!(pc.install(NEW, &["FREE=1000000"]), 6);
    assert_eq!(pc.whole(), OLD);
    pc.tidy();
    assert!(pc.state().is_some());
}

fn bad_new_version() {
    let pc = Pc::new("bad");
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    for (kind, code) in [(CRASHES, 1), (HANGS, 1), (DOES_NOT_RUN, 7)] {
        pc.trace();
        assert_eq!(pc.install((0, 6, kind), &["LIMIT_MS=5000"]), code, "{kind}");
        assert_eq!(pc.whole(), OLD, "{kind}");
        pc.tidy();
        pc.wait_for_host();
        assert_eq!(pc.entry("DisplayVersion").as_deref(), Some("0.5.0"));
        if kind == DOES_NOT_RUN {
            assert!(pc.trace().is_empty(), "the old one was not even asked");
        } else {
            assert_eq!(pc.trace().last().unwrap(), "0.5.0 --tray");
            // Not the code of a file that could not be replaced: the host does not offer it again.
            let result = fs::read_to_string(pc.data().join(r"update\result")).unwrap();
            assert!(result.contains("\ncode 10\n"), "{result}");
        }
    }
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(pc.whole(), NEW);
}

fn bad_first_version() {
    let pc = Pc::new("bad-first");
    let args = "--update --quiet --then=tray";
    assert_eq!(run(pc.setup(CRASHING, args, &[])), 1);
    assert!(!pc.programs().exists(), "nothing of it stays");
    assert_eq!(pc.entry("DisplayName"), None);
    assert!(!pc.link().exists());
    assert_eq!(pc.install((0, 6, DOES_NOT_RUN), &[]), 7);
    assert!(!pc.programs().exists());
}

fn foreign_things_in_the_way() {
    let pc = Pc::new("foreign");
    let other = pc.pc().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("keep"), "x").unwrap();

    // Instead of the program folder: a link, a file, a folder of something else.
    fs::create_dir(pc.pc().join("Programs")).unwrap();
    junction(&pc.programs(), &other);
    assert_eq!(pc.install(NEW, &[]), 1);
    fs::remove_dir(pc.programs()).unwrap();
    fs::write(pc.programs(), "x").unwrap();
    assert_eq!(pc.install(NEW, &[]), 1);
    fs::remove_file(pc.programs()).unwrap();
    fs::create_dir(pc.programs()).unwrap();
    fs::write(pc.file("other.exe"), "x").unwrap();
    assert_eq!(pc.install(NEW, &[]), 1);
    assert_eq!(names(&pc.programs()), ["other.exe"]);
    fs::remove_file(pc.file("other.exe")).unwrap();

    // An empty one is fine. Then a link and a foreign DLL where the setup works.
    assert_eq!(pc.install(OLD, &[]), 0);
    for name in ["new", "old"] {
        junction(&pc.file(name), &other);
        assert_eq!(pc.install(NEW, &[]), 1);
        assert_eq!(pc.whole(), OLD);
        assert!(pc.file(name).exists());
        fs::remove_dir(pc.file(name)).unwrap();

        fs::create_dir(pc.file(name)).unwrap();
        fs::write(pc.file(name).join("version.dll"), "x").unwrap();
        fs::write(pc.file(name).join("README.txt"), "x").unwrap();
        assert_eq!(pc.install(NEW, &[]), 1);
        assert_eq!(pc.whole(), OLD);
        assert_eq!(names(&pc.file(name)), ["README.txt", "version.dll"]);
        fs::remove_dir_all(pc.file(name)).unwrap();
    }

    // A file of the user beside the programs survives everything.
    fs::write(pc.file("mine.txt"), "x").unwrap();
    junction(&pc.file("old"), &other);
    assert_eq!(pc.uninstall("--delete-data", &[]), 0);
    assert_eq!(names(&pc.programs()), ["mine.txt", "old"]);
    assert_eq!(names(&other), ["keep"]);
    assert_eq!(pc.entry("DisplayName"), None);
}

fn two_setups() {
    let pc = Pc::new("two");
    assert_eq!(pc.install(OLD, &[]), 0);
    let first = pc
        .setup(NEW, "--quiet", &["PAUSE=checked"])
        .spawn()
        .unwrap();
    wait("the first setup", || pc.file("setup.lock").exists());
    assert_eq!(pc.install(NEW, &[]), 4);
    assert_eq!(pc.uninstall("", &[]), 4);
    assert_eq!(run(pc.installed("--recover --quiet", &[])), 4);
    assert_eq!(finish(first), 0);
    assert_eq!(pc.whole(), NEW);
}

// Two halves, because one after the other takes minutes.
fn start_while_it_prepares() {
    start_during("start-1", &STEPS[..8]);
}

fn start_while_it_replaces() {
    start_during("start-2", &STEPS[8..]);
}

fn start_during(name: &str, steps: &[&str]) {
    let pc = Pc::new(name);
    for step in steps {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        pc.start("--tray");
        pc.wait_for_host();
        let pause = format!("PAUSE={step}");
        let mut setup = pc.setup(NEW, "--quiet", &[&pause]).spawn().unwrap();
        // One start after the other, like an impatient user.
        while setup.try_wait().unwrap().is_none() {
            let args = format!("--tray --mock=id={}", pc.id);
            let mut command = std::process::Command::new(pc.file("hushwisp.exe"));
            command.args(args.split(' '));
            // While the file is being replaced Windows may not find it.
            if let Ok(mut host) = command.spawn() {
                std::thread::sleep(Duration::from_millis(200));
                let _ = host.try_wait();
            }
        }
        let code = finish(setup);
        let version = pc.whole();
        assert_eq!(version, if code == 0 { NEW } else { OLD }, "{step}: {code}");
        assert!(code == 0 || code == 3, "{step}: {code}");
        wait("a running hushwisp", || pc.state().is_some());
        pc.quit();
    }
}

fn a_game_runs() {
    let pc = Pc::new("game");
    assert_eq!(pc.install(OLD, &[]), 0);
    let mut host = pc.start_with("--tray", &[GAME]);
    pc.wait_for_host();
    for _ in 0..2 {
        assert_eq!(pc.install(NEW, &[]), 3);
        assert_eq!(pc.uninstall("--delete-data", &[]), 3);
    }
    assert!(host.try_wait().unwrap().is_none(), "it must go on");
    assert_eq!(pc.whole(), OLD);
    pc.tidy();
    assert!(pc.entry("DisplayName").is_some());
    host.kill().unwrap();
}

fn damaged_programs() {
    let pc = Pc::new("damaged");
    for remove in [false, true] {
        assert_eq!(pc.install(OLD, &[]), 0);
        match remove {
            true => fs::remove_file(pc.file("hushwisp.exe")).unwrap(),
            false => fs::write(pc.file("hushwisp.exe"), "x").unwrap(),
        }
        assert_eq!(pc.install(OLD, &[]), 0, "installing repairs it");
        assert_eq!(pc.whole(), OLD);
        fs::write(pc.file("hushwisp.exe"), "x").unwrap();
        assert_eq!(pc.uninstall("", &[]), 0);
        assert!(!pc.programs().exists());
    }
}

fn unreadable_journal() {
    let pc = Pc::new("unreadable");
    assert_eq!(pc.install(OLD, &[]), 0);
    for text in ["", "hushwisp-journal 2\nend\n"] {
        fs::write(pc.journal(), text).unwrap();
        assert_eq!(run(pc.installed("--recover --quiet", &[])), 1);
        assert_eq!(
            fs::read_to_string(pc.journal()).unwrap(),
            text,
            "nothing is deleted"
        );
        assert_eq!(pc.whole(), OLD);
        assert_eq!(pc.install(NEW, &[]), 0);
        pc.tidy();
        assert_eq!(pc.whole(), NEW);
        assert_eq!(pc.uninstall("", &[]), 0);
        assert_eq!(pc.install(OLD, &[]), 0);
    }
    // Neither version is whole.
    assert_eq!(pc.install(NEW, &[&stop_at("moved README.txt")]), 99);
    fs::write(pc.file(r"new\hushwisp.exe"), "x").unwrap();
    fs::write(pc.file(r"old\README.txt"), "x").unwrap();
    let before = names(&pc.programs());
    assert_eq!(run(pc.installed("--recover --quiet", &[])), 1);
    assert_eq!(names(&pc.programs()), before);
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(pc.whole(), NEW);
    pc.tidy();
}

// ---- uninstalling ----

fn uninstall_killed() {
    let pc = Pc::new("half");
    let all = "--delete-data";
    for step in ["closed", "removed", "data"] {
        assert_eq!(pc.install(OLD, &[]), 0);
        make(&pc.data(), &DATA);
        assert_eq!(pc.uninstall(all, &[&stop_at(step)]), 99);
        assert!(pc.entry("QuietUninstallString").is_some());
        assert_eq!(pc.uninstall(all, &[]), 0, "it can be done again");
        assert!(!pc.programs().exists() && pc.entry("DisplayName").is_none());
        assert!(!pc.data().exists());
    }
    // Nothing can be done again from here on, so the data must be gone already.
    assert_eq!(pc.install(OLD, &[]), 0);
    make(&pc.data(), &DATA);
    assert_eq!(pc.uninstall(all, &[&stop_at("moved")]), 99);
    assert!(!pc.data().exists());
    assert!(names(&pc.programs()).is_empty());
    // An update that was cut off is not finished first.
    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(pc.install(NEW, &[&stop_at("moved README.txt")]), 99);
    assert_eq!(pc.uninstall("", &[]), 0);
    assert!(!pc.programs().exists());
}

fn make(folder: &Path, files: &[&str]) {
    for file in files {
        let path = folder.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
}

const DATA: [&str; 19] = [
    "session.bin",
    "session.tmp",
    "risk.bin",
    "settings.bin",
    "update.bin",
    "play.bin",
    "play.tmp",
    "play.bad",
    r"covers\0123456789abcdef.jpg",
    r"covers\0123456789abcdef.404",
    r"covers.old\0123456789abcdef.part",
    r"logs\host.log",
    r"logs\host.log.1",
    r"logs\web.log",
    r"web\EBWebView\Default\Cookies",
    r"web-kept\EBWebView\a\b",
    r"web-kept\x",
    r"update\result",
    r"update\0.6.0\hushwisp-0.6.0-setup.exe",
];

fn data_go_only_on_request() {
    let pc = Pc::new("data");
    assert_eq!(pc.install(OLD, &[]), 0);
    make(&pc.data(), &DATA);
    assert_eq!(pc.uninstall("", &[]), 0);
    for name in DATA {
        assert!(pc.data().join(name).exists(), "{name}");
    }
    // The environment names another folder. Then we cannot know whose data these are.
    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(
        pc.uninstall("--delete-data", &[r"ELSEWHERE=C:\elsewhere"]),
        0
    );
    for name in DATA {
        assert!(pc.data().join(name).exists(), "{name}");
    }
    assert!(!pc.programs().exists());

    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(pc.uninstall("--delete-data", &[]), 0);
    assert!(!pc.data().exists(), "left: {:?}", names(&pc.data()));
}

fn foreign_data_stay() {
    let pc = Pc::new("foreign-data");
    assert_eq!(pc.install(OLD, &[]), 0);
    let other = pc.pc().join("other");
    make(&other, &["0123456789abcdef.jpg", r"EBWebView\x"]);
    make(&pc.data(), &DATA);
    fs::remove_dir_all(pc.data().join("covers")).unwrap();
    junction(&pc.data().join("covers"), &other);
    fs::remove_dir_all(pc.data().join("web")).unwrap();
    junction(&pc.data().join("web"), &other);
    junction(&pc.data().join(r"web-kept\EBWebView\link"), &other);
    let mine = [
        r"logs\mine.log",
        r"update\0.6.0\mine.exe",
        r"update\mine\x",
        r"mock-x\y",
        "mine.txt",
    ];
    make(&pc.data(), &mine);
    assert_eq!(pc.uninstall("--delete-data", &[]), 0);
    for name in mine {
        assert!(pc.data().join(name).exists(), "{name}");
    }
    assert_eq!(names(&other), ["0123456789abcdef.jpg", "EBWebView"]);
    assert_eq!(names(&other.join("EBWebView")), ["x"]);
    for name in [
        "session.bin",
        "web-kept",
        r"logs\host.log",
        r"update\result",
    ] {
        assert!(!pc.data().join(name).exists(), "{name}");
    }

    // A folder with the name of the browser's one, but without its mark.
    fs::create_dir(pc.data().join("web-kept")).unwrap();
    make(&pc.data(), &[r"web-kept\y"]);
    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(pc.uninstall("--delete-data", &[]), 0);
    assert!(pc.data().join(r"web-kept\y").exists());
}

fn other_entries_stay() {
    let pc = Pc::new("others");
    // The Start menu entry and the start value of another copy.
    let elsewhere = Pc::new("others-2");
    assert_eq!(elsewhere.install(OLD, &[]), 0);
    assert_eq!(pc.install(OLD, &[]), 0);
    fs::copy(elsewhere.link(), pc.link()).unwrap();
    let theirs = fs::read(pc.link()).unwrap();
    let line = format!("\"{}\" --tray", elsewhere.file("hushwisp.exe").display());
    pc.set_autostart(&line);
    assert_eq!(pc.install(NEW, &[]), 0);
    assert_eq!(pc.uninstall("--delete-data", &[]), 0);
    assert_eq!(pc.autostart(), Some(line));
    assert_eq!(fs::read(pc.link()).unwrap(), theirs);
    assert!(!pc.programs().exists());
}

fn rights() {
    let pc = Pc::new("rights");
    assert_eq!(pc.install(OLD, &["RIGHTS=other-user"]), 9);
    assert_eq!(names(&pc.pc()), ["Temp"], "nothing may be written");
    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(pc.uninstall("", &["RIGHTS=other-user"]), 9);
    assert_eq!(pc.whole(), OLD);

    // Admin rights that cannot be given up: it works, but starts nothing that stays.
    pc.start("--tray");
    pc.wait_for_host();
    pc.trace();
    assert_eq!(pc.install(NEW, &["RIGHTS=only-these"]), 0);
    assert_eq!(pc.whole(), NEW);
    assert_eq!(pc.trace(), ["0.5.0 --quit-for-setup"]);
    assert!(pc.state().is_none());
}

// ---- found by the review ----

/// Opens a file and lets others do with it what `share` says: 0 nothing, 1 read.
fn hold(path: &Path, share: u32) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true).share_mode(share).open(path)
}

fn newer_version_stays_after_a_kill() {
    let pc = Pc::new("newer-kill");
    for step in ["moved README.txt", "entry"] {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        pc.start("--tray");
        pc.wait_for_host();
        assert_eq!(pc.install(NEW, &[&stop_at(step)]), 99);
        assert_eq!(pc.install(OLD, &[]), 5, "{step}");
        assert_eq!(start_again(&pc, step), NEW);
    }
    // The newer one is known to be bad. Then the older one is the repair.
    pc.wipe();
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    assert_eq!(pc.install(CRASHING, &[&stop_at("one back")]), 99);
    assert_eq!(pc.install(OLD, &[]), 0);
    assert_eq!(pc.whole(), OLD);
}

fn settling_meets_a_locked_file() {
    let pc = Pc::new("settle-locked");
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    assert_eq!(pc.install(NEW, &[&stop_at("entry")]), 99);
    pc.wait_for_host();
    let held = hold(&pc.file("hushwisp-web.exe"), 1).unwrap();
    assert_eq!(pc.install(NEW, &["LIMIT_MS=3000"]), 1);
    // The hushwisp that it started again waits for the file as long once more.
    drop(held);
    wait("a repaired hushwisp", || {
        pc.state().is_some() && !pc.journal().exists()
    });
    assert_eq!(pc.whole(), OLD, "the only one known to start");
}

fn bad_first_version_after_a_kill() {
    let pc = Pc::new("bad-first-kill");
    let args = "--update --quiet --then=tray";
    for step in ["moved README.txt", "trying", "back", "one back"] {
        pc.wipe();
        assert_eq!(run(pc.setup(CRASHING, args, &[&stop_at(step)])), 99);
        assert_eq!(run(pc.setup(CRASHING, args, &[])), 1, "{step}");
        assert!(!pc.programs().exists(), "{step}: nothing of it stays");
        assert_eq!(pc.entry("DisplayName"), None, "{step}");
        assert!(!pc.link().exists(), "{step}");
    }
}

/// It runs already, so a next setup that does not work must not take it away.
fn good_first_version_after_a_kill() {
    let pc = Pc::new("good-first-kill");
    let args = "--update --quiet --then=tray";
    assert_eq!(run(pc.setup(OLD, args, &[&stop_at("answered")])), 99);
    pc.wait_for_host();
    assert_eq!(pc.install((0, 6, DOES_NOT_RUN), &[]), 7);
    assert_eq!(pc.whole(), OLD);
    assert!(pc.entry("DisplayName").is_some());
}

/// It has each new program to itself for a second.
fn scanner() {
    for name in ["hushwisp-ui.exe", "hushwisp.exe"] {
        let pc = Pc::new(&format!("scan-{}", name.len()));
        assert_eq!(pc.install(OLD, &[]), 0);
        let path = pc.file("new").join(name);
        let setup = pc.setup(NEW, "--quiet", &[]).spawn().unwrap();
        let start = std::time::Instant::now();
        let held = loop {
            if let Ok(file) = hold(&path, 0) {
                break file;
            }
            assert!(start.elapsed().as_secs() < 60, "never saw {name}");
        };
        std::thread::sleep(Duration::from_secs(1));
        drop(held);
        assert_eq!(finish(setup), 0, "{name}");
        assert_eq!(pc.whole(), NEW);
    }
}

fn read_only_file() {
    let pc = Pc::new("read-only");
    assert_eq!(pc.install(OLD, &[]), 0);
    let mut rights = fs::metadata(pc.file("README.txt")).unwrap().permissions();
    rights.set_readonly(true);
    fs::set_permissions(pc.file("README.txt"), rights).unwrap();
    assert_eq!(pc.install(NEW, &["LIMIT_MS=1000"]), 0);
    assert_eq!(pc.whole(), NEW);
}

/// As on a full disk: files can be moved, but the journal cannot be written.
fn recovering_without_writing() {
    let pc = Pc::new("no-writing");
    for step in ["moved README.txt", "trying"] {
        pc.wipe();
        assert_eq!(pc.install(OLD, &[]), 0);
        assert_eq!(pc.install(NEW, &[&stop_at(step)]), 99);
        fs::create_dir(pc.file("update.state.new")).unwrap();
        let code = run(pc.installed("--recover --quiet --then=tray", &[]));
        // The last phase could not be written, so it went back.
        assert_eq!(code, 1, "{step}");
        pc.wait_for_host();
        assert_eq!(pc.whole(), OLD, "{step}");
        assert!(!pc.journal().exists());
    }
}

fn linked_data_folders() {
    let pc = Pc::new("linked");
    assert_eq!(pc.install(OLD, &[]), 0);
    let other = pc.pc().join("other");
    let foreign = ["result", "result.new", "setup.log"];
    make(&other, &foreign);
    for name in ["update", "logs"] {
        let _ = fs::remove_dir_all(pc.data().join(name));
        junction(&pc.data().join(name), &other);
    }
    assert_eq!(pc.install(NEW, &[]), 0);
    for name in foreign {
        assert_eq!(fs::read(other.join(name)).unwrap(), b"x", "{name}");
    }
    assert_eq!(names(&other), foreign);
}

fn uninstall_locked() {
    let pc = Pc::new("un-locked");
    assert_eq!(run(pc.setup(OLD, "--quiet --autostart", &[])), 0);
    // As if it ran in another session of the user.
    let held = hold(&pc.file("hushwisp.exe"), 1).unwrap();
    assert_eq!(pc.uninstall("", &["LIMIT_MS=1000"]), 1);
    drop(held);
    assert_eq!(pc.whole(), OLD);
    assert!(pc.link().exists() && pc.autostart().is_some());

    let held = hold(&pc.file("hushwisp-web.exe"), 1).unwrap();
    assert_eq!(pc.uninstall("", &["LIMIT_MS=1000"]), 1);
    drop(held);
    assert!(pc.entry("QuietUninstallString").is_some());
    assert_eq!(pc.uninstall("", &[]), 0);
    assert!(!pc.programs().exists() && pc.entry("DisplayName").is_none());
}

/// Stands for programs on another drive than the two usual places.
fn uninstall_with_the_other_places_taken() {
    let pc = Pc::new("places");
    let places = [pc.pc().join("Temp"), pc.pc(), pc.pc().join("Programs")];
    for (taken, code) in [(3, 1), (2, 0)] {
        assert_eq!(pc.install(OLD, &[]), 0);
        let mut setup = pc.installed("--uninstall --quiet", &["PAUSE=closed"]);
        let setup = setup.spawn().unwrap();
        let name = format!("hushwisp-setup-{}.old", setup.id());
        for place in &places[..taken] {
            fs::create_dir(place.join(&name)).unwrap();
        }
        assert_eq!(finish(setup), code);
        if code == 0 {
            assert!(!pc.programs().exists() && pc.entry("DisplayName").is_none());
        } else {
            assert_eq!(pc.whole(), OLD, "nothing was deleted");
            pc.tidy();
            assert!(pc.link().exists());
        }
    }
}

fn uninstall_with_widened_rights() {
    let pc = Pc::new("widened");
    assert_eq!(pc.install(OLD, &[]), 0);
    let done = std::process::Command::new("icacls")
        .arg(pc.programs())
        .args(["/grant", "*S-1-5-32-545:(OI)(CI)M"])
        .output()
        .unwrap();
    assert!(done.status.success());
    assert_eq!(pc.install(NEW, &[]), 1);
    assert_eq!(pc.uninstall("", &[]), 0);
    assert!(!pc.programs().exists());
}

fn locked_data() {
    let pc = Pc::new("locked-data");
    let cookies = pc.data().join(r"web\EBWebView\Default\Cookies");
    let beside = pc.data().join(r"web-kept\x");
    // The browser is just ending.
    assert_eq!(pc.install(OLD, &[]), 0);
    make(&pc.data(), &DATA);
    let held = hold(&cookies, 3).unwrap();
    let mut setup = pc.installed("--uninstall --quiet --delete-data", &[]);
    let setup = setup.spawn().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    drop(held);
    assert_eq!(finish(setup), 0);
    assert!(!pc.data().exists());

    // It never does. All the rest goes, and it can be done again.
    for path in [&cookies, &beside] {
        assert_eq!(pc.install(OLD, &[]), 0);
        make(&pc.data(), &DATA);
        let held = hold(path, 3).unwrap();
        assert_eq!(pc.uninstall("--delete-data", &["LIMIT_MS=1000"]), 1);
        drop(held);
        for name in DATA.iter().filter(|name| !name.starts_with("logs")) {
            let file = pc.data().join(name);
            assert_eq!(file.exists(), file == *path, "{name}");
        }
        let log = fs::read_to_string(pc.data().join(r"logs\setup.log")).unwrap();
        assert!(log.contains("setup.data_left"));
        assert!(pc.entry("QuietUninstallString").is_some());
        assert_eq!(pc.uninstall("--delete-data", &[]), 0);
        assert!(!pc.data().exists() && !pc.programs().exists());
    }
}
