//! `init` changes the whole process, so each case runs in a child: this test program again,
//! limited to `child`, with `LOCALAPPDATA` pointing at a test folder.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, thread};

use hushwisp_log::{data_dir, init, log, log_dir, Code, Count, Ms, Proc};

const ROLE: &str = "HUSHWISP_LOG_TEST_ROLE";
const LIMIT: u64 = 512 * 1024;

fn run(role: &str, local_app_data: &Path) -> Output {
    Command::new(env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture"])
        .env(ROLE, role)
        .env("LOCALAPPDATA", local_app_data)
        .output()
        .unwrap()
}

fn assert_ok(output: &Output) {
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn fresh_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The child side. Does nothing in a normal test run.
#[test]
fn child() {
    let Ok(role) = env::var(ROLE) else { return };
    match role.as_str() {
        "write" => {
            log!(Info, "before.init");
            assert!(init(Proc::Host, None));
            log!(Info, "core.ready", ms = Ms(312), trust = Code("tested"));
            log!(Warn, "tray.failed", retry = true);
            assert!(init(Proc::Ui, Some("mock-a1")));
            log!(Error, "link.lost");
            assert!(init(Proc::Web, Some("mock-a1")));
            log!(Info, "web.end");
        }
        "unwritable" => {
            assert!(!init(Proc::Host, None));
            log!(Info, "goes.nowhere", n = Count(1));
        }
        "bad-instance" => {
            for bad in ["", "..", "a\\b", "a/b", "C:", "Mock-A"] {
                assert_eq!(data_dir(Some(bad)), None, "{bad}");
                assert_eq!(log_dir(Some(bad)), None, "{bad}");
                assert!(!init(Proc::Ui, Some(bad)), "{bad}");
            }
        }
        "folders" => {
            let base = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap()).join("hushwisp");
            let test = base.join("mock-a1");
            assert_eq!(data_dir(None).as_ref(), Some(&base));
            assert_eq!(data_dir(Some("mock-a1")).as_ref(), Some(&test));
            assert_eq!(log_dir(None), Some(base.join("logs")));
            assert_eq!(log_dir(Some("mock-a1")), Some(test.join("logs")));
        }
        "rotate" => {
            assert!(init(Proc::Host, None));
            for n in 0..30_000 {
                log!(Info, "test.line", n = Count(n));
            }
        }
        "threads" => {
            assert!(init(Proc::Host, None));
            thread::scope(|s| {
                for t in 0..8 {
                    s.spawn(move || {
                        for n in 0..200 {
                            log!(Info, "test.line", t = Count(t), n = Count(n));
                        }
                    });
                }
            });
        }
        "panic" => {
            assert!(init(Proc::Host, None));
            let secret = format!("secret-{}", "text");
            panic!("{secret}");
        }
        other => panic!("unknown role {other}"),
    }
}

/// Splits off the time after checking its shape.
fn without_time(line: &str) -> &str {
    let (time, rest) = line.split_once(' ').unwrap();
    let shape: String = time
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    assert_eq!(shape, "0000-00-00T00:00:00.000Z");
    rest
}

#[test]
fn writes_to_the_right_files() {
    let dir = fresh_dir("write");
    assert_ok(&run("write", &dir));

    let host = fs::read_to_string(dir.join(r"hushwisp\logs\host.log")).unwrap();
    assert!(host.ends_with('\n') && !host.contains('\r'));
    let lines: Vec<_> = host.lines().map(without_time).collect();
    assert_eq!(
        lines,
        [
            "INFO core.ready ms=312 trust=tested",
            "WARN tray.failed retry=true"
        ]
    );

    let ui = fs::read_to_string(dir.join(r"hushwisp\mock-a1\logs\ui.log")).unwrap();
    let lines: Vec<_> = ui.lines().map(without_time).collect();
    assert_eq!(lines, ["ERROR link.lost"]);

    let web = fs::read_to_string(dir.join(r"hushwisp\mock-a1\logs\web.log")).unwrap();
    let lines: Vec<_> = web.lines().map(without_time).collect();
    assert_eq!(lines, ["INFO web.end"]);
}

#[test]
fn an_unwritable_folder_turns_logging_off() {
    // A file where the folder should be fails for every user, even an administrator.
    let dir = fresh_dir("unwritable");
    let file = dir.join("file");
    fs::write(&file, "").unwrap();
    assert_ok(&run("unwritable", &file));
    assert_ok(&run("unwritable", Path::new("")));
    assert_ok(&run("unwritable", Path::new("relative")));
    assert_eq!(fs::metadata(&file).unwrap().len(), 0);
}

#[test]
fn an_instance_name_cannot_leave_the_folder() {
    let dir = fresh_dir("bad-instance");
    assert_ok(&run("bad-instance", &dir));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn the_data_folder_is_not_created_by_asking() {
    let dir = fresh_dir("folders");
    assert_ok(&run("folders", &dir));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn rotation_keeps_the_newest_lines_within_the_limit() {
    let dir = fresh_dir("rotate");
    assert_ok(&run("rotate", &dir));

    let logs = dir.join(r"hushwisp\logs");
    assert_eq!(fs::read_dir(&logs).unwrap().count(), 2);
    let old = fs::read_to_string(logs.join("host.log.1")).unwrap();
    let new = fs::read_to_string(logs.join("host.log")).unwrap();
    assert!(new.len() as u64 <= LIMIT);
    // The old file is full: not one more line would have fitted.
    let line = old.lines().last().unwrap().len() as u64 + 1;
    assert!((LIMIT - line + 1..=LIMIT).contains(&(old.len() as u64)));

    let numbers: Vec<u32> = (old + &new)
        .lines()
        .map(|l| l.rsplit_once("n=").unwrap().1.parse().unwrap())
        .collect();
    let first = 30_000 - numbers.len() as u32;
    assert!(first > 0);
    assert!(numbers.iter().copied().eq(first..30_000));
}

#[test]
fn threads_do_not_mix_their_lines() {
    let dir = fresh_dir("threads");
    assert_ok(&run("threads", &dir));

    let text = fs::read_to_string(dir.join(r"hushwisp\logs\host.log")).unwrap();
    let mut lines: Vec<_> = text.lines().map(without_time).collect();
    let mut expected: Vec<_> = (0..8)
        .flat_map(|t| (0..200).map(move |n| format!("INFO test.line t={t} n={n}")))
        .collect();
    lines.sort_unstable();
    expected.sort_unstable();
    assert_eq!(lines, expected);

    let times: Vec<_> = text.lines().map(|l| &l[..24]).collect();
    assert!(times.is_sorted());
}

#[test]
fn a_panic_logs_only_the_file_name_and_line() {
    let dir = fresh_dir("panic");
    let output = run("panic", &dir);
    assert!(!output.status.success());

    let text = fs::read_to_string(dir.join(r"hushwisp\logs\host.log")).unwrap();
    let lines: Vec<_> = text.lines().map(without_time).collect();
    assert_eq!(lines.len(), 1);
    let number = lines[0]
        .strip_prefix("ERROR panic file=process.rs line=")
        .unwrap();
    assert!(number.parse::<u32>().unwrap() > 0);

    // The default hook, which prints the message, must be gone as well.
    assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
}
