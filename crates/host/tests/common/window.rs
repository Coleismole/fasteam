//! A window that is played by the test: a copy of the test program takes the place of
//! `hushwisp-ui.exe`. It passes on what the test writes and keeps what the host sends.
//!
//! The test program needs its own `main` that calls `play_part` first and `run_all` after it.
#![allow(clippy::print_stdout)] // reports like the usual test program

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    control, read_host, rows, write_host, write_ui, Act, AppInfo, AuthView, ByeReason, CodeKind,
    Denial, Downloads, Entry, HostMsg, Logon, Note, ParkReason, Run, Secret, Stage, Step, UiMsg,
    Watch, Why, BUILD_ID, PROTO,
};

use super::{folder, publish_steam, wait_for, FakeSteam, Mock, Proc, EXE, LONG};

pub const SECOND: Duration = Duration::from_secs(1);
/// From the start of stock Steam to the end of our old process.
pub const TAKEOVER: Duration = Duration::from_secs(7);

// --- The window process ---

/// Folder for the files between the test and its windows. Outside the data of the product, because
/// one test searches that for a password.
pub fn wire() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").unwrap();
    PathBuf::from(base).join("wire")
}

/// Runs in the window process. `<name>.kind` says how it behaves.
pub fn play_window(instance: &str) {
    let own = Proc::open(std::process::id()).unwrap();
    let name = format!("{instance}.{}", own.unique_name());
    let kind = fs::read_to_string(wire().join(format!("{instance}.kind"))).unwrap_or_default();
    let (slow, stubborn) = (kind.contains("slow"), kind.contains("stubborn"));
    let sleepy = kind.contains("sleepy");
    let mut out = File::create(wire().join(format!("{name}.out"))).unwrap();
    let hello = UiMsg::Hello {
        proto: PROTO,
        build: BUILD_ID,
    };
    write_ui(&mut io::stdout(), &hello).unwrap();

    let commands = wire().join(format!("{name}.in"));
    File::create(&commands).unwrap();
    let close = wire().join(format!("{name}.close"));
    std::thread::spawn(move || {
        let mut done = 0;
        loop {
            let mut bytes = Vec::new();
            let mut file = File::open(&commands).unwrap();
            file.seek(SeekFrom::Start(done)).unwrap();
            file.read_to_end(&mut bytes).unwrap();
            done += bytes.len() as u64;
            let mut stdout = io::stdout().lock();
            if stdout
                .write_all(&bytes)
                .and_then(|()| stdout.flush())
                .is_err()
                || close.exists()
            {
                std::process::exit(0);
            }
            drop(stdout);
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let mut stdin = io::stdin().lock();
    while let Ok(Some(msg)) = read_host(&mut stdin) {
        write_host(&mut out, &msg).unwrap();
        match msg {
            HostMsg::Bye(ByeReason::Refresh) if stubborn => std::thread::sleep(LONG),
            HostMsg::Bye(_) => return,
            HostMsg::Rows(_) if slow => std::thread::sleep(Duration::from_millis(150)),
            _ if sleepy => std::thread::sleep(Duration::from_millis(1500)),
            _ => {}
        }
    }
}

/// The test's view of one window process.
pub struct Window {
    pub proc: Proc,
    name: String,
    /// How many windows this host has started up to this one.
    number: usize,
}

impl Window {
    pub fn path(&self, end: &str) -> PathBuf {
        wire().join(format!("{}.{end}", self.name))
    }

    /// Everything the host has sent so far.
    pub fn messages(&self) -> Vec<HostMsg> {
        let bytes = fs::read(self.path("out")).unwrap_or_default();
        let mut rest = bytes.as_slice();
        let mut messages = Vec::new();
        while let Ok(Some(msg)) = read_host(&mut rest) {
            messages.push(msg);
        }
        messages
    }

    pub fn send(&self, msg: &UiMsg) {
        let mut file = wait_for("window", LONG, || {
            OpenOptions::new().append(true).open(self.path("in")).ok()
        });
        write_ui(&mut file, msg).unwrap();
    }

    #[track_caller]
    pub fn wait(&self, what: &str, check: impl Fn(&HostMsg) -> bool) {
        wait_for(what, LONG, || {
            self.messages().iter().any(&check).then_some(())
        });
    }

    /// What the window shows now.
    pub fn view(&self) -> Option<AuthView> {
        self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::Auth(view) => Some(view),
            _ => None,
        })
    }

    #[track_caller]
    pub fn wait_view(&self, what: &str, check: impl Fn(&AuthView) -> bool) -> AuthView {
        wait_for(what, LONG, || self.view().filter(&check))
    }

    #[track_caller]
    pub fn wait_stage(&self, stage: Stage) -> AuthView {
        self.wait_view(stage.code(), |view| view.stage == stage)
    }

    /// The stage in which the sign-in ended, with its reason.
    #[track_caller]
    pub fn wait_note(&self, stage: Stage, note: Note) -> AuthView {
        self.wait_view(note.code(), |view| (view.stage, view.note) == (stage, note))
    }

    /// Number of rows and of apps without details, once per complete load.
    pub fn loads(&self) -> Vec<(u32, u32)> {
        let mut found = Vec::new();
        let mut open = None;
        for msg in self.messages() {
            match msg {
                HostMsg::LibStart => open = Some(0),
                HostMsg::Rows(body) => {
                    *open.as_mut().expect("rows after a start") += rows(&body).unwrap().count();
                }
                HostMsg::LibEnd { count, unknown, .. } => {
                    assert_eq!(open.take(), Some(count as usize));
                    found.push((count, unknown));
                }
                _ => {}
            }
        }
        found
    }

    #[track_caller]
    pub fn wait_load(&self) -> (u32, u32) {
        wait_for("library", LONG, || self.loads().pop())
    }

    pub fn has_library_data(&self) -> bool {
        self.messages()
            .iter()
            .any(|msg| matches!(msg, HostMsg::LibStart | HostMsg::Rows(_)))
    }

    pub fn denials(&self, denial: Denial) -> usize {
        let is = |msg: &&HostMsg| **msg == HostMsg::Denied(denial);
        self.messages().iter().filter(is).count()
    }

    /// A click. Returns the number of the request.
    pub fn change(&self, act: Act, app: u32, arg: u32) -> u32 {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let request = LAST.fetch_add(1, SeqCst) + 1;
        self.send(&UiMsg::Change {
            request,
            act,
            app,
            arg,
        });
        request
    }

    #[track_caller]
    pub fn wait_answer(&self, wanted: u32) -> Why {
        wait_for("answer", LONG, || {
            self.messages().into_iter().find_map(|msg| match msg {
                HostMsg::Done { request, why, .. } if request == wanted => Some(why),
                _ => None,
            })
        })
    }

    /// A click and its answer.
    #[track_caller]
    pub fn ask(&self, act: Act, app: u32, arg: u32) -> Why {
        self.wait_answer(self.change(act, app, arg))
    }

    /// The last picture of the downloads.
    pub fn downloads(&self) -> Option<Downloads> {
        self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::Downloads(downloads) => Some(downloads),
            _ => None,
        })
    }

    pub fn job(&self, app: u32) -> Option<Entry> {
        self.downloads()?.entries.into_iter().find(|e| e.id == app)
    }

    #[track_caller]
    pub fn wait_job(&self, app: u32, step: Step) -> Entry {
        wait_for(step.code(), 5 * LONG, || {
            self.job(app).filter(|job| job.step == step)
        })
    }

    #[track_caller]
    pub fn wait_run(&self, run: Run) {
        wait_for(run.code(), LONG, || {
            self.downloads().filter(|d| d.run == run).map(drop)
        });
    }

    /// The last description of this app.
    pub fn app(&self, id: u32) -> Option<AppInfo> {
        self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::App(app) if app.id == id => Some(app),
            _ => None,
        })
    }

    /// Opens the page of an app and waits for its description.
    #[track_caller]
    pub fn look_at(&self, id: u32) -> AppInfo {
        self.send(&UiMsg::Watch(Watch::App(id)));
        wait_for("app", LONG, || self.app(id))
    }

    /// The user closes the window.
    pub fn close(&self) {
        File::create(self.path("close")).unwrap();
        assert_eq!(self.proc.exit_code(LONG), Some(0));
    }

    pub fn start_password(&self, account: &str, password: &str) {
        self.send(&UiMsg::StartPassword {
            account: account.to_owned(),
            password: secret(password),
        });
    }

    pub fn send_code(&self, view: &AuthView, kind: CodeKind, code: &str) {
        self.send(&UiMsg::GuardCode {
            attempt: view.attempt,
            kind,
            code: secret(code),
        });
    }
}

pub fn secret(text: &str) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

/// A mock product with a scripted window.
pub fn product(extra: &str) -> Mock {
    static EXE_COPY: OnceLock<PathBuf> = OnceLock::new();
    let exe = EXE_COPY.get_or_init(|| {
        fs::create_dir_all(folder().join("wire")).unwrap();
        let dir = folder().join("scripted-ui");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("hushwisp.exe");
        fs::copy(EXE, &exe).unwrap();
        for name in ["hushwisp-ui.exe", super::web::EXE_NAME] {
            fs::copy(std::env::current_exe().unwrap(), dir.join(name)).unwrap();
        }
        exe
    });
    Mock::new(extra).with_exe(exe.clone())
}

/// The same with the real web program, which has to be built before. With `--instance` it opens a
/// window of its own but no browser, unless the mock says `web=selftest`.
pub fn product_with_real_web(extra: &str) -> Mock {
    static EXE_COPY: OnceLock<PathBuf> = OnceLock::new();
    let exe = EXE_COPY.get_or_init(|| {
        let web = PathBuf::from(EXE).with_file_name(super::web::EXE_NAME);
        fs::create_dir_all(folder().join("wire")).unwrap();
        let dir = folder().join("real-web");
        fs::create_dir_all(&dir).unwrap();
        fs::copy(EXE, dir.join("hushwisp.exe")).unwrap();
        fs::copy(
            std::env::current_exe().unwrap(),
            dir.join("hushwisp-ui.exe"),
        )
        .unwrap();
        fs::copy(web, dir.join(super::web::EXE_NAME)).expect("hushwisp-web.exe is not built");
        dir.join("hushwisp.exe")
    });
    Mock::new(extra).with_exe(exe.clone())
}

/// Before the window starts.
pub fn set_kind(mock: &Mock, kind: &str) {
    fs::write(wire().join(format!("{}.kind", mock.instance())), kind).unwrap();
}

/// The window that was started last, if it is newer than `old`.
#[track_caller]
pub fn wait_window(mock: &Mock, old: Option<&Window>) -> Window {
    let old = old.map_or(0, |old| old.number);
    let number = wait_for("window", LONG, || {
        Some(count(mock, " ui.started ")).filter(|number| *number > old)
    });
    let proc = mock.last_ui_pid().and_then(Proc::open);
    let proc = proc.expect("window process");
    Window {
        name: format!("{}.{}", mock.instance(), proc.unique_name()),
        proc,
        number,
    }
}

/// Starts the host with its window and waits until the core has looked for a saved sign-in.
#[track_caller]
pub fn start(mock: &Mock) -> (Proc, Window) {
    let host = mock.start_ready(&[]);
    let window = wait_window(mock, None);
    window.wait_view("first state", |view| view.stage != Stage::Unknown);
    (host, window)
}

pub fn count(mock: &Mock, event: &str) -> usize {
    mock.log("host.log").matches(event).count()
}

pub fn session_file(mock: &Mock) -> PathBuf {
    mock.data().join("session.bin")
}

pub fn risk_file(mock: &Mock) -> PathBuf {
    mock.data().join("risk.bin")
}

/// Whether a mark stays, other than the one for friends and chat, which is set for 10 s after every
/// sign-in. Reading the library sets one of its own for a moment.
pub fn has_mark(mock: &Mock) -> bool {
    let begin = Instant::now();
    while fs::read(risk_file(mock)).is_ok_and(|mark| mark != [5]) {
        if begin.elapsed() > 3 * SECOND {
            return true;
        }
        std::thread::sleep(SECOND / 50);
    }
    false
}

pub fn library_sent(mock: &Mock) -> bool {
    mock.send(super::message(control::MSG_QUERY), control::QUERY_LIBRARY) == Some(1)
}

/// Until the count of its waits stands still: the core thread is stuck in a call.
#[track_caller]
pub fn wait_stuck(mock: &Mock) {
    wait_for("hanging core", LONG, || {
        let before = mock.core_wakes();
        std::thread::sleep(SECOND / 2);
        (mock.core_wakes() == before).then_some(())
    });
}

pub fn views(window: &Window) -> Vec<AuthView> {
    let view = |msg| match msg {
        HostMsg::Auth(view) => Some(view),
        _ => None,
    };
    window.messages().into_iter().filter_map(view).collect()
}

/// Stock Steam starts now, and publishes its values as soon as we have closed our core. We leave
/// the key empty, are gone in time, and our successor does not touch what Steam wrote.
pub fn take_over(mock: &Mock, old: &Proc, what: &str) -> (FakeSteam, Proc) {
    let begin = Instant::now();
    let steam = mock.start_fake_steam();
    wait_for("core to close", TAKEOVER, || {
        mock.host_log_has("core.closed").then_some(())
    });
    let key = || (mock.value("pid"), mock.value("ActiveUser"));
    assert_eq!(key(), (Some(0), Some(0)), "{what}");
    publish_steam(mock, &steam);
    let code = old.exit_code(TAKEOVER.saturating_sub(begin.elapsed()));
    let took = begin.elapsed();
    assert_eq!(code, Some(0), "{what}: not gone after {took:?}");
    let parked = mock.wait_parked(old, ParkReason::StockSteam, LONG);
    assert_eq!(key(), (Some(steam.0.pid), Some(42)), "{what}");
    (steam, parked)
}

/// Milliseconds that the log-off took, and whether the core was out by then.
pub fn log_off(mock: &Mock) -> (u32, bool) {
    let log = mock.log("host.log");
    let line = log.lines().rfind(|line| line.contains(" core.log_off "));
    let (_, rest) = line.expect("no log-off").split_once("ms=").unwrap();
    let (ms, done) = rest.split_once(" done=").unwrap();
    (ms.parse().unwrap(), done == "true")
}

pub fn signed_in_tray(mock: &Mock) -> Proc {
    let host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    host
}

/// Milliseconds that the last stop took, and whether nothing ran any more by then.
pub fn dl_stop(mock: &Mock) -> (u32, bool) {
    let log = mock.log("host.log");
    let line = log.lines().rfind(|line| line.contains(" dl.stop "));
    let (_, rest) = line.expect("no stop").split_once("ms=").unwrap();
    let (ms, done) = rest.split_once(" done=").unwrap();
    (ms.parse().unwrap(), done == "true")
}

// --- Main ---

pub type Case = (&'static str, fn());

/// True if this process is not the test program but plays the window or stock Steam.
pub fn play_part() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--link") {
        let instance = args.iter().find_map(|arg| arg.strip_prefix("--instance="));
        let instance = instance.unwrap_or_default();
        match super::web::is_web_program() {
            true => super::web::play(instance),
            false => play_window(instance),
        }
        return true;
    }
    if std::env::var_os("HUSHWISP_TEST_FAKE_STEAM").is_some() {
        std::thread::sleep(Duration::from_secs(120));
        return true;
    }
    false
}

/// The arguments are those of a usual test program, as far as they are needed.
pub fn run_all(cases: Vec<Case>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cases = cases.into_iter();
    if args.iter().any(|arg| arg == "--list") {
        cases.for_each(|(name, _)| println!("{name}: test"));
        return;
    }
    let filters: Vec<_> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    let chosen: Vec<Case> = cases
        .filter(|(name, _)| filters.is_empty() || filters.iter().any(|f| name.contains(*f)))
        .collect();
    let failed = run(&chosen);
    println!(
        "{} passed, {} failed",
        chosen.len() - failed.len(),
        failed.len()
    );
    if !failed.is_empty() {
        println!("failed: {failed:?}");
        std::process::exit(1);
    }
    let _ = fs::remove_dir_all(folder());
}

/// Most of the time is spent waiting, so a few cases run side by side.
pub fn run(cases: &[Case]) -> Vec<&'static str> {
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                while let Some((name, case)) = cases.get(next.fetch_add(1, SeqCst)) {
                    let start = Instant::now();
                    let ok = catch_unwind(AssertUnwindSafe(case)).is_ok();
                    let result = if ok { "ok" } else { "FAILED" };
                    println!("test {name} ... {result} ({} s)", start.elapsed().as_secs());
                    if !ok {
                        failed.lock().unwrap().push(*name);
                    }
                }
            });
        }
    });
    failed.into_inner().unwrap()
}
