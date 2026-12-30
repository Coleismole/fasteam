//! Sign-in and library with a mock core and a mock sign-in service. A copy of this program takes
//! the place of `fasteam-ui.exe`: it passes on what the test writes and keeps what the host sends.

#![allow(clippy::print_stdout)] // reports like the usual test program

mod common;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::{
    fake_steam_with_registry, folder, holds, publish_steam, wait_for, FakeSteam, Mock, Proc, EXE,
    LONG, MENU_QUIT, MENU_RESUME,
};
use fasteam_auth::MockService;
use fasteam_ipc::{
    control, read_host, rows, write_host, write_ui, AuthView, ByeReason, CodeKind, CoreState,
    Denial, HostMsg, LibGap, Logon, Note, ParkReason, Secret, Stage, UiMsg, BUILD_ID, PROTO,
    WAY_APP_CODE, WAY_EMAIL_CODE, WAY_PHONE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_ENDSESSION;

const SECOND: Duration = Duration::from_secs(1);
/// From the start of stock Steam to the end of our old process.
const TAKEOVER: Duration = Duration::from_secs(7);

// --- The window process ---

/// Folder for the files between the test and its windows. Outside the data of the product, because
/// one test searches that for a password.
fn wire() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").unwrap();
    PathBuf::from(base).join("wire")
}

/// Runs in the window process. `<name>.kind` says how it behaves.
fn play_window(instance: &str) {
    let own = Proc::open(std::process::id()).unwrap();
    let name = format!("{instance}.{}", own.unique_name());
    let kind = fs::read_to_string(wire().join(format!("{instance}.kind"))).unwrap_or_default();
    let (slow, stubborn) = (kind.contains("slow"), kind.contains("stubborn"));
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
            _ => {}
        }
    }
}

/// The test's view of one window process.
struct Window {
    proc: Proc,
    name: String,
    /// How many windows this host has started up to this one.
    number: usize,
}

impl Window {
    fn path(&self, end: &str) -> PathBuf {
        wire().join(format!("{}.{end}", self.name))
    }

    /// Everything the host has sent so far.
    fn messages(&self) -> Vec<HostMsg> {
        let bytes = fs::read(self.path("out")).unwrap_or_default();
        let mut rest = bytes.as_slice();
        let mut messages = Vec::new();
        while let Ok(Some(msg)) = read_host(&mut rest) {
            messages.push(msg);
        }
        messages
    }

    fn send(&self, msg: &UiMsg) {
        let mut file = wait_for("window", LONG, || {
            OpenOptions::new().append(true).open(self.path("in")).ok()
        });
        write_ui(&mut file, msg).unwrap();
    }

    #[track_caller]
    fn wait(&self, what: &str, check: impl Fn(&HostMsg) -> bool) {
        wait_for(what, LONG, || {
            self.messages().iter().any(&check).then_some(())
        });
    }

    /// What the window shows now.
    fn view(&self) -> Option<AuthView> {
        self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::Auth(view) => Some(view),
            _ => None,
        })
    }

    #[track_caller]
    fn wait_view(&self, what: &str, check: impl Fn(&AuthView) -> bool) -> AuthView {
        wait_for(what, LONG, || self.view().filter(&check))
    }

    #[track_caller]
    fn wait_stage(&self, stage: Stage) -> AuthView {
        self.wait_view(stage.code(), |view| view.stage == stage)
    }

    /// The stage in which the sign-in ended, with its reason.
    #[track_caller]
    fn wait_note(&self, stage: Stage, note: Note) -> AuthView {
        self.wait_view(note.code(), |view| (view.stage, view.note) == (stage, note))
    }

    /// Number of rows and of apps without details, once per complete load.
    fn loads(&self) -> Vec<(u32, u32)> {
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
    fn wait_load(&self) -> (u32, u32) {
        wait_for("library", LONG, || self.loads().pop())
    }

    fn has_library_data(&self) -> bool {
        self.messages()
            .iter()
            .any(|msg| matches!(msg, HostMsg::LibStart | HostMsg::Rows(_)))
    }

    fn denials(&self, denial: Denial) -> usize {
        let is = |msg: &&HostMsg| **msg == HostMsg::Denied(denial);
        self.messages().iter().filter(is).count()
    }

    /// The user closes the window.
    fn close(&self) {
        File::create(self.path("close")).unwrap();
        assert_eq!(self.proc.exit_code(LONG), Some(0));
    }

    fn start_password(&self, account: &str, password: &str) {
        self.send(&UiMsg::StartPassword {
            account: account.to_owned(),
            password: secret(password),
        });
    }

    fn send_code(&self, view: &AuthView, kind: CodeKind, code: &str) {
        self.send(&UiMsg::GuardCode {
            attempt: view.attempt,
            kind,
            code: secret(code),
        });
    }
}

fn secret(text: &str) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

/// A mock product with a scripted window.
fn product(extra: &str) -> Mock {
    static EXE_COPY: OnceLock<PathBuf> = OnceLock::new();
    let exe = EXE_COPY.get_or_init(|| {
        fs::create_dir_all(folder().join("wire")).unwrap();
        let dir = folder().join("scripted-ui");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("fasteam.exe");
        fs::copy(EXE, &exe).unwrap();
        fs::copy(std::env::current_exe().unwrap(), dir.join("fasteam-ui.exe")).unwrap();
        exe
    });
    Mock::new(extra).with_exe(exe.clone())
}

/// Before the window starts.
fn set_kind(mock: &Mock, kind: &str) {
    fs::write(wire().join(format!("{}.kind", mock.instance())), kind).unwrap();
}

/// The window that was started last, if it is newer than `old`.
#[track_caller]
fn wait_window(mock: &Mock, old: Option<&Window>) -> Window {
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
fn start(mock: &Mock) -> (Proc, Window) {
    let host = mock.start_ready(&[]);
    let window = wait_window(mock, None);
    window.wait_view("first state", |view| view.stage != Stage::Unknown);
    (host, window)
}

fn count(mock: &Mock, event: &str) -> usize {
    mock.log("host.log").matches(event).count()
}

fn session_file(mock: &Mock) -> PathBuf {
    mock.data().join("session.bin")
}

fn risk_file(mock: &Mock) -> PathBuf {
    mock.data().join("risk.bin")
}

fn library_sent(mock: &Mock) -> bool {
    mock.send(common::message(control::MSG_QUERY), control::QUERY_LIBRARY) == Some(1)
}

// --- Tests ---

fn saved_sign_in_and_library() {
    let mock = product(",signed_in=1,apps=200");
    let host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    std::thread::sleep(SECOND);
    assert_eq!(
        count(&mock, "lib.read"),
        0,
        "nothing is read without a window"
    );
    assert!(!risk_file(&mock).exists());

    mock.show();
    let window = wait_window(&mock, None);
    let (listed, unknown) = window.wait_load();
    assert!(
        listed > 0 && unknown > 0 && listed + unknown <= 200,
        "{listed} {unknown}"
    );
    let view = window.wait_stage(Stage::In);
    assert_eq!(view.account, MockService::session().account_text());
    // Made for 200 days, some seconds ago.
    assert_eq!(view.expires_days, 199);
    let messages = window.messages();
    let at = |wanted: &HostMsg| messages.iter().position(|msg| msg == wanted);
    assert!(at(&HostMsg::LibNone(LibGap::Reading)) < at(&HostMsg::LibStart));
    assert!(library_sent(&mock) && !risk_file(&mock).exists());

    // Entries without details are looked up once more, ten seconds later, and only once.
    wait_for("second reading", LONG, || {
        (window.loads().len() == 2).then_some(())
    });
    std::thread::sleep(12 * SECOND);
    assert_eq!(window.loads().len(), 2);

    window.close();
    wait_for("cleanup", LONG, || (!library_sent(&mock)).then_some(()));
    mock.show();
    let next = wait_window(&mock, Some(&window));
    assert_eq!(next.wait_load(), (listed, unknown));

    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert_eq!(next.messages().last(), Some(&HostMsg::Bye(ByeReason::Quit)));
    assert!(session_file(&mock).exists() && !risk_file(&mock).exists());
    mock.assert_logs_clean();
}

fn empty_library() {
    let mock = product(",signed_in=1,apps=0");
    let (_host, window) = start(&mock);
    let asked = Instant::now();
    assert_eq!(window.wait_load(), (0, 0));
    assert!(asked.elapsed() > 12 * SECOND, "believed too early");
}

/// More data than the pipe holds, and a window that takes its time. That is not a hang.
fn slow_window_gets_everything() {
    let mock = product(",signed_in=1,apps=2000");
    set_kind(&mock, "slow");
    let (_host, window) = start(&mock);
    let start = Instant::now();
    let (listed, unknown) = window.wait_load();
    assert!(listed > 1000 && listed + unknown <= 2000);
    assert!(start.elapsed() > 2 * SECOND, "the window was not slow");
    assert!(window.proc.alive() && !mock.host_log_has("ui.hangs"));
    mock.quit();
}

fn unreadable_library() {
    let mock = product(",signed_in=1,apps=50,lib=fail");
    let (_host, window) = start(&mock);
    let gap = |gap| move |msg: &HostMsg| *msg == HostMsg::LibNone(gap);
    window.wait("unavailable", gap(LibGap::Unavailable));
    window.wait_stage(Stage::In);
    assert!(!library_sent(&mock) && !window.has_library_data());
    assert!(!risk_file(&mock).exists());
    mock.quit();
}

/// A crash while reading switches the library off for the next run, and only for that one. The
/// host is stuck in its first question about the library, so the mark must be there already.
fn killed_while_reading() {
    let mut mock = product(",signed_in=1,hang=library");
    let (host, _window) = start(&mock);
    wait_for("reading", LONG, || {
        let risk = fs::read(risk_file(&mock)).ok()?;
        (risk == [2]).then_some(())
    });
    host.kill();
    mock.set(",hang=none,apps=50");

    let next = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    mock.show();
    let window = wait_window(&mock, Some(&_window));
    window.wait("unavailable", |msg| {
        *msg == HostMsg::LibNone(LibGap::Unavailable)
    });
    assert!(!window.has_library_data());
    mock.quit();
    assert_eq!(next.exit_code(LONG), Some(0));

    let _host = mock.start_ready(&["--tray"]);
    mock.show();
    let window = wait_window(&mock, Some(&window));
    window.wait_load();
}

/// Another PC uses the account. We must not throw it out again.
fn kicked_out_stays_out() {
    let mock = product(",signed_in=1,kick=6,apps=10");
    let (_host, window) = start(&mock);
    let view = window.wait_note(Stage::Held, Note::UsedElsewhere);
    assert_eq!(view.code, 6);
    assert!(session_file(&mock).exists());
    mock.wait_state("logged off", |s| s.logon == Logon::Out);
    std::thread::sleep(60 * SECOND);
    assert_eq!(count(&mock, "core.log_on"), 1);
    assert_eq!(count(&mock, "core.verdict"), 1);

    // The user may.
    window.send(&UiMsg::UseSaved);
    wait_for("second logon", LONG, || {
        (count(&mock, "core.log_on") == 2).then_some(())
    });
    mock.quit();
}

/// A lost connection is ours to repair: after a minute, not at once.
fn lost_connection_comes_back() {
    let mock = product(",signed_in=1,kick=3,apps=10");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    wait_for("disconnect", LONG, || {
        mock.host_log_has("core.verdict note=retry").then_some(())
    });
    mock.wait_state("out", |s| s.logon == Logon::Out);
    let lost = Instant::now();
    let waits =
        |view: &AuthView| (view.stage, view.note, view.code) == (Stage::In, Note::NoNetwork, 3);
    window.wait_view("reason", waits);
    wait_for("second logon", 80 * SECOND, || {
        (count(&mock, "core.log_on") == 2).then_some(())
    });
    assert!(lost.elapsed() > 55 * SECOND);
    mock.wait_state("in again", |s| s.logon == Logon::In);
    // Until then the window keeps its list.
    window.wait_note(Stage::In, Note::None);
    assert!(views(&window).iter().all(|view| view.stage != Stage::Out));
    assert!(session_file(&mock).exists());

    // It is lost again. The user need not wait for a minute.
    window.wait_view("reason", waits);
    let asked = Instant::now();
    window.send(&UiMsg::UseSaved);
    wait_for("third logon", LONG, || {
        (count(&mock, "core.log_on") == 3).then_some(())
    });
    assert!(asked.elapsed() < 10 * SECOND);
    window.wait_note(Stage::In, Note::None);
    assert_eq!(window.denials(Denial::NotNow), 0);
}

/// Started without a network: the window says so, and the user can try again at once.
fn no_connection_at_the_start() {
    for (result, note) in [(3, Note::NoNetwork), (20, Note::ServiceDown)] {
        let mock = product(&format!(",signed_in=1,logon={result}"));
        let (_host, window) = start(&mock);
        for tries in 1..=2 {
            assert_eq!(window.wait_note(Stage::Connecting, note).code, result);
            assert_eq!(count(&mock, "core.log_on"), tries);
            window.send(&UiMsg::UseSaved);
            wait_for("next logon", LONG, || {
                (count(&mock, "core.log_on") == tries + 1).then_some(())
            });
        }
        assert!(session_file(&mock).exists());
        assert_eq!(window.denials(Denial::NotNow), 0);
        // Nothing to try while the core is at it, and signing out is possible all the time.
        window.wait_note(Stage::Connecting, note);
        window.send(&UiMsg::SignOut);
        window.wait_note(Stage::Out, Note::None);
        assert!(!session_file(&mock).exists());
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn refused_sign_ins() {
    for (result, stage, note, kept) in [
        (5, Stage::Held, Note::Rejected, true),
        (27, Stage::Out, Note::SavedInvalid, false),
        (34, Stage::Held, Note::UsedElsewhere, true),
        (43, Stage::Held, Note::Disabled, true),
        (84, Stage::Held, Note::Limited, true),
        (63, Stage::Held, Note::Other, true),
    ] {
        let mock = product(&format!(",signed_in=1,logon={result}"));
        let (_host, window) = start(&mock);
        let view = window.wait_note(stage, note);
        assert_eq!((view.attempt, view.code), (0, result));
        assert_eq!(session_file(&mock).exists(), kept, "{result}");
        assert!(!risk_file(&mock).exists());
        if note == Note::Limited {
            // The core was told to wait, so the sign-in service is not asked either.
            window.send(&UiMsg::StartQr);
            std::thread::sleep(SECOND);
            assert!(!mock.host_log_has("auth.begin"));
        }
        std::thread::sleep(2 * SECOND);
        assert_eq!(count(&mock, "core.log_on"), 1);
        mock.quit();
        mock.assert_logs_clean();
    }
}

/// Until the count of its waits stands still: the core thread is stuck in a call.
#[track_caller]
fn wait_stuck(mock: &Mock) {
    wait_for("hanging core", LONG, || {
        let before = mock.core_wakes();
        std::thread::sleep(SECOND / 2);
        (mock.core_wakes() == before).then_some(())
    });
}

/// The core never comes back from the call that gets the token, so the mark must be there before.
fn killed_during_logon() {
    let mut mock = product(",signed_in=1,hang=log-on,tick_ms=50");
    let (host, old) = start(&mock);
    wait_stuck(&mock);
    assert_eq!(fs::read(risk_file(&mock)).unwrap(), [1]);
    host.kill();
    mock.set(",hang=none");

    let (host, window) = {
        let host = mock.start_ready(&[]);
        let window = wait_window(&mock, Some(&old));
        window.wait_note(Stage::Held, Note::Interrupted);
        (host, window)
    };
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "core.log_on"), 0, "no automatic sign-in");
    window.send(&UiMsg::UseSaved);
    window.wait_stage(Stage::In);
    assert!(!risk_file(&mock).exists());
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));

    // Only once: the next start signs in by itself.
    let _host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
}

/// After ten seconds without a crash the sign-in is no longer under suspicion.
fn slow_logon_is_no_crash() {
    let mock = product(",signed_in=1,logon_ms=60000");
    let _host = mock.start_ready(&["--tray"]);
    wait_for("risk", LONG, || risk_file(&mock).exists().then_some(()));
    let start = Instant::now();
    wait_for("end of the risk", LONG, || {
        (!risk_file(&mock).exists()).then_some(())
    });
    assert!(start.elapsed() > 8 * SECOND);
    assert_eq!(mock.snapshot().map(|s| s.logon), Some(Logon::Connecting));
    mock.quit();
}

fn signing_out() {
    let mut mock = product(",signed_in=1,apps=20");
    let (_host, window) = start(&mock);
    window.wait_load();
    window.send(&UiMsg::SignOut);
    window.send(&UiMsg::SignOut);
    window.wait_view("signed out", |view| {
        (view.stage, view.note) == (Stage::Out, Note::None)
    });
    window.wait("no library", |msg| {
        *msg == HostMsg::LibNone(LibGap::SignedOut)
    });
    let leaving = |msg: &HostMsg| matches!(msg, HostMsg::Auth(v) if v.stage == Stage::Leaving);
    assert!(window.messages().iter().any(leaving));
    assert!(!session_file(&mock).exists() && !library_sent(&mock));
    mock.wait_state("core stays", |s| {
        (s.state, s.logon) == (CoreState::Ready, Logon::Out)
    });
    // Nothing is left to sign out of, or to try again.
    let denied = window.denials(Denial::NotNow);
    window.send(&UiMsg::SignOut);
    window.send(&UiMsg::UseSaved);
    wait_for("denials", LONG, || {
        (window.denials(Denial::NotNow) == denied + 2).then_some(())
    });
    mock.quit();

    mock.set(",signed_in=0");
    let _host = mock.start_ready(&["--tray"]);
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "core.log_on"), 1, "still signed out");
    mock.assert_logs_clean();
}

fn a_running_game_blocks_the_sign_out() {
    let mock = product(",signed_in=1,games=1");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.send(&UiMsg::SignOut);
    window.wait("denial", |msg| {
        *msg == HostMsg::Denied(Denial::GamesRunning)
    });
    assert_eq!(window.view().map(|view| view.stage), Some(Stage::In));
    assert!(session_file(&mock).exists());
    assert_eq!(mock.snapshot().map(|s| s.logon), Some(Logon::In));
}

/// The file is gone before the core is told anything, so a crash cannot sign the user in again.
fn killed_during_sign_out() {
    let mut mock = product(",signed_in=1,hang=log-off,tick_ms=50");
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.send(&UiMsg::SignOut);
    window.wait_stage(Stage::Leaving);
    wait_stuck(&mock);
    assert!(!session_file(&mock).exists());
    host.kill();
    mock.set(",signed_in=0,hang=none");
    let _host = mock.start_ready(&[]);
    let window = wait_window(&mock, Some(&window));
    window.wait_note(Stage::Out, Note::None);
    std::thread::sleep(SECOND);
    assert_eq!(count(&mock, "core.log_on"), 1);
}

/// Another program has the file open, as a backup or a virus scanner does.
fn a_session_that_cannot_be_deleted() {
    const SHARE_READ_AND_WRITE: u32 = 3;
    let open = |mock: &Mock| {
        let mut options = OpenOptions::new();
        options.read(true).share_mode(SHARE_READ_AND_WRITE);
        options.open(session_file(mock)).unwrap()
    };
    let mut mock = product(",signed_in=1");
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    let reader = open(&mock);
    window.send(&UiMsg::SignOut);
    assert_eq!(window.wait_note(Stage::Held, Note::NotRemoved).code, 32);
    assert_eq!(fs::read(risk_file(&mock)).unwrap(), [3]);
    // It is not used any more, but the user can sign out again.
    window.send(&UiMsg::UseSaved);
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    let shown = views(&window).len();
    window.send(&UiMsg::SignOut);
    wait_for("second try", LONG, || {
        let views = views(&window);
        let last = views.last().map(|view| (view.stage, view.note));
        (views.len() > shown && last == Some((Stage::Held, Note::NotRemoved))).then_some(())
    });
    assert_eq!(window.denials(Denial::NotNow), 1);

    // Nor does the next start use it.
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    mock.set(",signed_in=0");
    let host = mock.start_ready(&[]);
    let window = wait_window(&mock, Some(&window));
    window.wait_note(Stage::Held, Note::NotRemoved);
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "core.log_on"), 1);
    assert!(session_file(&mock).exists());
    // One try per sign-out and start in the log, not one per tick.
    assert!(count(&mock, "vault.failed") <= 6);

    // As soon as the other program is done, the file goes by itself.
    drop(reader);
    window.wait_note(Stage::Out, Note::None);
    assert!(!session_file(&mock).exists() && !risk_file(&mock).exists());

    // A new sign-in replaces one that could not be deleted, and is used at the next start.
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    let _host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    mock.assert_logs_clean();
}

/// The core says goodbye to the old sign-in when the new one has already begun.
fn a_slow_log_off_does_not_end_the_next_sign_in() {
    let mock = product(",signed_in=1,log_off_ms=13000");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    assert!(!mock.host_log_has("core.disconnected"), "came too early");
    wait_for("late goodbye", LONG, || {
        mock.host_log_has("core.disconnected result=1")
            .then_some(())
    });
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "core.verdict"), 0);
    assert_eq!(window.view().map(|view| view.stage), Some(Stage::In));
}

fn damaged_file_is_removed() {
    let mock = product("");
    fs::create_dir_all(mock.data()).unwrap();
    fs::write(session_file(&mock), b"nothing useful").unwrap();
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Out, Note::SavedInvalid);
    assert!(!session_file(&mock).exists());
    assert!(mock.host_log_has("vault.failed op=damaged"));
}

fn qr_scenarios() {
    for scenario in ["ok", "qr-rotate"] {
        let mock = product(&format!(",signin={scenario},apps=20"));
        let (_host, window) = start(&mock);
        assert_eq!(window.view().map(|view| view.stage), Some(Stage::Out));
        assert!(!mock.host_log_has("auth."), "nothing before the click");
        window.send(&UiMsg::StartQr);
        window.wait_load();
        assert!(session_file(&mock).exists() && !risk_file(&mock).exists());

        let mut views = views(&window);
        // A window can be faster than the first step of the core.
        views.retain(|view| view.stage != Stage::Unknown);
        let mut stages: Vec<_> = views.iter().map(|view| view.stage).collect();
        stages.dedup();
        let expected = [
            Stage::Out,
            Stage::Working,
            Stage::Qr,
            Stage::Connecting,
            Stage::In,
        ];
        assert_eq!(stages, expected);
        let mut urls: Vec<_> = views.iter().map(|view| &view.url).collect();
        urls.retain(|url| !url.is_empty());
        urls.dedup();
        assert_eq!(urls.len(), if scenario == "ok" { 1 } else { 3 });
        for view in &views {
            let numbered = matches!(view.stage, Stage::Working | Stage::Qr);
            assert_eq!(view.attempt, u32::from(numbered));
            assert_eq!(!view.url.is_empty(), view.stage == Stage::Qr);
            assert_eq!(!view.account.is_empty(), view.stage == Stage::In);
        }
        assert!(views.iter().any(|view| view.seen));
        // A QR code tells this window no secret, so it stays.
        assert!(window.proc.alive());
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn views(window: &Window) -> Vec<AuthView> {
    let view = |msg| match msg {
        HostMsg::Auth(view) => Some(view),
        _ => None,
    };
    window.messages().into_iter().filter_map(view).collect()
}

fn failing_scenarios() {
    for (scenario, by_qr, by_password) in [
        ("declined", Some((Note::Declined, 9)), (Note::Declined, 9)),
        ("expired", Some((Note::Expired, 27)), (Note::Expired, 27)),
        ("bad-password", None, (Note::BadPassword, 5)),
        (
            "agreement",
            Some((Note::Agreement, 0)),
            (Note::Agreement, 0),
        ),
        ("garbage", Some((Note::BadAnswer, 0)), (Note::BadAnswer, 0)),
        (
            "offline",
            Some((Note::NoNetwork, 12007)),
            (Note::NoNetwork, 12007),
        ),
    ] {
        let mock = product(&format!(",signin={scenario}"));
        let (_host, window) = start(&mock);
        if let Some((note, code)) = by_qr {
            window.send(&UiMsg::StartQr);
            let view = window.wait_note(Stage::Out, note);
            assert_eq!((view.code, view.attempt), (code, 0), "{scenario}");
        }
        let (note, code) = by_password;
        window.start_password("someone", "wrong horse");
        window.wait_view("second attempt", |view| {
            view.attempt > u32::from(by_qr.is_some()) || view.attempt == 0
        });
        let ended = 1 + usize::from(by_qr.is_some());
        wait_for("end", LONG, || {
            (count(&mock, "auth.end") == ended).then_some(())
        });
        let view = window.wait_note(Stage::Out, note);
        assert_eq!((view.code, view.attempt), (code, 0), "{scenario}");
        assert!(!session_file(&mock).exists() && !mock.host_log_has("core.log_on"));
        assert!(window.proc.alive(), "only a success replaces the window");
        mock.quit();
        mock.assert_logs_clean();
    }
}

/// Valve said "too many attempts". For five minutes we answer that ourselves.
fn limited_sends_no_more_requests() {
    let mock = product(",signin=limited");
    let (_host, window) = start(&mock);
    window.send(&UiMsg::StartQr);
    assert_eq!(window.wait_note(Stage::Out, Note::Limited).code, 84);
    let shown = views(&window).len();
    let calls = count(&mock, "auth.call");
    window.send(&UiMsg::StartQr);
    window.start_password("someone", "secret");
    wait_for("answers", LONG, || {
        (views(&window).len() == shown + 2).then_some(())
    });
    let last = window.view().unwrap();
    assert_eq!(
        (last.stage, last.note, last.code),
        (Stage::Out, Note::Limited, 84)
    );
    std::thread::sleep(SECOND);
    assert_eq!(count(&mock, "auth.call"), calls);
    assert_eq!(count(&mock, "auth.begin"), 1);
}

/// A window that knew a password is replaced before it learns anything else.
fn password_ends_in_a_new_window() {
    for (scenario, kind) in [("ok", ""), ("email", ""), ("ok", "stubborn")] {
        let mock = product(&format!(",signin={scenario},apps=20"));
        set_kind(&mock, kind);
        let (host, old) = start(&mock);
        old.start_password("someone", "correct horse");
        if scenario == "email" {
            let view = old.wait_stage(Stage::Guard);
            assert_eq!(
                (view.ways, view.hint.as_str()),
                (WAY_EMAIL_CODE, "example.com")
            );
            old.send_code(&view, CodeKind::Email, "AB12C");
        }
        let new = wait_window(&mock, Some(&old));
        let code = old.proc.exit_code(LONG);
        assert_eq!(code, Some(if kind.is_empty() { 0 } else { 1 }));
        assert_eq!(new.wait_stage(Stage::In).account, "someone");
        new.wait_load();

        assert_eq!(
            old.messages().last(),
            Some(&HostMsg::Bye(ByeReason::Refresh))
        );
        assert!(!old.has_library_data());
        assert!(views(&old).iter().all(|view| view.account.is_empty()));
        assert!(host.alive() && library_sent(&mock));
        std::thread::sleep(SECOND);
        assert_eq!(count(&mock, "ui.started"), 2, "one new window is enough");
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn codes() {
    let mock = product(",signin=wrong-once");
    let (_host, window) = start(&mock);
    window.start_password("someone", "secret");
    let view = window.wait_stage(Stage::Guard);
    assert_eq!((view.ways, view.note), (WAY_APP_CODE, Note::None));

    // For another attempt: ignored, and so is its cancel.
    let other = AuthView {
        attempt: view.attempt + 1,
        ..view.clone()
    };
    window.send_code(&other, CodeKind::App, "AAAAA");
    window.send(&UiMsg::CancelSignIn {
        attempt: other.attempt,
    });
    std::thread::sleep(SECOND);
    assert_eq!(count(&mock, "method=code"), 0);
    assert_eq!(window.view(), Some(view.clone()));

    window.send_code(&view, CodeKind::App, "AAAAA");
    let again = window.wait_note(Stage::Guard, Note::BadCode);
    assert_eq!((again.attempt, again.code), (view.attempt, 88));
    window.send_code(&view, CodeKind::App, "AB12C");
    let new = wait_window(&mock, Some(&window));
    new.wait_stage(Stage::In);
}

/// A second start replaces the first one, and a cancel leaves the page as it was.
fn cancel_and_replace() {
    let mock = product(",signin=app-and-phone");
    let (_host, window) = start(&mock);
    window.send(&UiMsg::StartQr);
    let first = window.wait_stage(Stage::Qr);
    window.start_password("someone", "secret");
    let second = window.wait_stage(Stage::Guard);
    assert_eq!(second.ways, WAY_APP_CODE | WAY_PHONE);
    assert!(second.attempt > first.attempt);
    window.send(&UiMsg::CancelSignIn {
        attempt: first.attempt,
    });
    std::thread::sleep(SECOND);
    assert_eq!(window.view().map(|view| view.stage), Some(Stage::Guard));
    window.send(&UiMsg::CancelSignIn {
        attempt: second.attempt,
    });
    window.wait_note(Stage::Out, Note::None);
    wait_for("both ends", LONG, || {
        (count(&mock, "auth.end note=cancelled") == 2).then_some(())
    });
    let polls = count(&mock, "auth.call");
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "auth.call"), polls, "polls after a cancel");
}

/// Closing the window at any stage of an attempt ends it.
fn a_closed_window_cancels() {
    let mock = product(",signin=app-and-phone");
    let host = mock.start_ready(&["--tray"]);
    let mut old = None;
    let next = |old: Option<&Window>| {
        mock.show();
        let window = wait_window(&mock, old);
        window.wait_stage(Stage::Out);
        window
    };
    let stages = [Stage::Working, Stage::Qr, Stage::Guard];
    for (done, stage) in stages.into_iter().enumerate() {
        let window = next(old.as_ref());
        match stage {
            Stage::Guard => window.start_password("someone", "secret"),
            _ => window.send(&UiMsg::StartQr),
        }
        window.wait(
            "stage",
            |msg| matches!(msg, HostMsg::Auth(v) if v.stage == stage),
        );
        window.close();
        wait_for("cancel", LONG, || {
            (count(&mock, "auth.end note=cancelled") == done + 1).then_some(())
        });
        old = Some(window);
    }
    let window = next(old.as_ref());
    assert_eq!(window.view().map(|view| view.note), Some(Note::None));
    assert!(!session_file(&mock).exists() && host.alive());
}

/// Many windows, each with an attempt or a library.
fn windows_leak_nothing() {
    for extra in [",signin=email", ",signed_in=1,apps=300"] {
        let mock = product(extra);
        let host = mock.start_ready(&["--tray"]);
        let signed_in = extra.contains("signed_in");
        if signed_in {
            mock.wait_state("signed in", |s| s.logon == Logon::In);
        }
        let mut old: Option<Window> = None;
        let mut cycle = || {
            mock.show();
            let window = wait_window(&mock, old.as_ref());
            if signed_in {
                window.wait_load();
            } else {
                window.wait_stage(Stage::Out);
                window.send(&UiMsg::StartQr);
                window.wait_stage(Stage::Qr);
            }
            window.close();
            wait_for("cleanup", LONG, || {
                let done = count(&mock, "ui.exited") == count(&mock, "ui.started")
                    && count(&mock, "auth.end") == count(&mock, "auth.begin");
                done.then_some(())
            });
            old = Some(window);
        };
        (0..3).for_each(|_| cycle());
        std::thread::sleep(SECOND);
        let before = (host.handles(), host.threads());
        (0..50).for_each(|_| cycle());
        let mut now = before;
        wait_for("leak check", LONG, || {
            now = (host.handles(), host.threads());
            let near = |a: u32, b: u32| a.abs_diff(b) <= 5;
            (near(before.0, now.0) && near(before.1, now.1)).then_some(())
        });
    }
}

/// No session may be used that would be lost at the next restart.
fn a_sign_in_that_cannot_be_stored() {
    let mock = product("");
    // A folder where the vault wants to write its new file.
    fs::create_dir_all(mock.data().join("session.tmp")).unwrap();
    let (_host, window) = start(&mock);
    window.send(&UiMsg::StartQr);
    let view = window.wait_note(Stage::Out, Note::NotStored);
    assert_ne!(view.code, 0);
    std::thread::sleep(SECOND);
    assert!(!mock.host_log_has("core.log_on"));
    // It is no dead end.
    fs::remove_dir(mock.data().join("session.tmp")).unwrap();
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
}

/// The same with an older sign-in in the vault. The user is not signed out then.
fn an_older_sign_in_stays_if_the_new_one_cannot_be_stored() {
    let mock = product(",signed_in=1,kick=15");
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Held, Note::Rejected);
    let blocker = mock.data().join("session.tmp");
    fs::create_dir_all(&blocker).unwrap();
    window.send(&UiMsg::StartQr);
    assert_ne!(window.wait_note(Stage::Held, Note::OldKept).code, 0);
    assert_eq!(count(&mock, "core.log_on"), 1);
    assert!(session_file(&mock).exists());
    fs::remove_dir(&blocker).unwrap();
    window.send(&UiMsg::UseSaved);
    window.wait_stage(Stage::In);
    window.wait_note(Stage::Held, Note::Rejected);
    fs::create_dir_all(&blocker).unwrap();
    window.send(&UiMsg::StartQr);
    window.wait_note(Stage::Held, Note::OldKept);
    fs::remove_dir(&blocker).unwrap();
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    assert!(!session_file(&mock).exists());
}

/// The next window knows nothing of the attempt, so it shows why the old sign-in is held.
fn a_failed_attempt_is_forgotten_with_its_window() {
    let mock = product(",signed_in=1,kick=6,signin=bad-password");
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Held, Note::UsedElsewhere);
    window.start_password("someone", "wrong horse");
    window.wait_note(Stage::Held, Note::BadPassword);
    window.close();
    mock.show();
    let next = wait_window(&mock, Some(&window));
    next.wait_note(Stage::Held, Note::UsedElsewhere);
    assert!(views(&next)
        .iter()
        .all(|view| view.note != Note::BadPassword));
}

/// Sign-in again from the page of a rejected one, without leaving the process.
fn a_new_sign_in_replaces_a_held_one() {
    let mock = product(",signed_in=1,kick=15");
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Held, Note::Rejected);
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    assert_eq!(count(&mock, "core.log_on"), 2);
    window.wait_note(Stage::Held, Note::Rejected);
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    assert!(!session_file(&mock).exists());
}

// --- Takeover ---

/// Stock Steam starts now, and publishes its values as soon as we have closed our core. We leave
/// the key empty, are gone in time, and our successor does not touch what Steam wrote.
fn take_over(mock: &Mock, old: &Proc, what: &str) -> (FakeSteam, Proc) {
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

/// Steam has published its user before we log off, and our core wipes it. We write it back.
fn takeover_gives_the_user_back() {
    // With this tick only the registry can tell in time.
    let mock = product(",signed_in=1,tick_ms=60000");
    let old = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    std::thread::sleep(SECOND);
    let steam = fake_steam_with_registry(&mock);
    assert_eq!(old.exit_code(TAKEOVER), Some(0));
    mock.wait_parked(&old, ParkReason::StockSteam, LONG);
    assert!(mock.host_log_has("core.takeover by_registry=true"));
    assert!(mock.host_log_has("user_restored=true"));
    assert_eq!(mock.value("pid"), Some(steam.0.pid));
    assert_eq!(mock.value("ActiveUser"), Some(42));
    assert!(session_file(&mock).exists());
    mock.quit();
}

/// The click and the start of Steam reach the core in the same tick. The sign-out must not be lost.
fn sign_out_in_the_tick_of_a_takeover() {
    // With this tick, only the click makes the core look for Steam.
    let mock = product(",signed_in=1,tick_ms=60000");
    let (old, window) = start(&mock);
    window.wait_stage(Stage::In);
    std::thread::sleep(SECOND);
    let _steam = mock.start_fake_steam();
    std::thread::sleep(SECOND);
    assert!(!mock.host_log_has("core.takeover"), "seen too early");
    window.send(&UiMsg::SignOut);
    assert_eq!(old.exit_code(TAKEOVER), Some(0));
    mock.wait_parked(&old, ParkReason::StockSteam, LONG);
    assert!(mock.host_log_has("core.takeover by_registry=false"));
    assert!(!session_file(&mock).exists() && !risk_file(&mock).exists());
    // The window must know before it ends, or the covers would stay.
    let last = views(&window).pop().map(|view| view.stage);
    assert!(last == Some(Stage::Out));
    assert!(window.messages().pop() == Some(HostMsg::Bye(ByeReason::Restarting)));
    mock.quit();
    mock.assert_logs_clean();
}

fn takeover_at_every_stage() {
    let attempt = |window: &Window, stage| {
        match stage {
            Stage::Qr => window.send(&UiMsg::StartQr),
            _ => window.start_password("someone", "secret"),
        }
        window.wait_stage(stage);
    };
    type Prepare<'a> = &'a dyn Fn(&Mock, &Window);
    let cases: [(&str, &str, bool, Prepare); 5] = [
        ("qr", ",signin=email", false, &|_, w| attempt(w, Stage::Qr)),
        ("code", ",signin=email", false, &|_, w| {
            attempt(w, Stage::Guard)
        }),
        ("logon", ",signed_in=1,logon_ms=60000", true, &|mock, _| {
            mock.wait_state("connecting", |s| s.logon == Logon::Connecting);
        }),
        (
            "reading",
            ",signed_in=1,apps=2000,lib=slow",
            true,
            &|_, w| {
                w.wait("reading", |msg| *msg == HostMsg::LibNone(LibGap::Reading));
                std::thread::sleep(SECOND / 5);
                assert!(!w.has_library_data());
            },
        ),
        ("sign-out", ",signed_in=1", false, &|_, w| {
            w.wait_stage(Stage::In);
            w.send(&UiMsg::SignOut);
        }),
    ];
    for (what, extra, stored, prepare) in cases {
        let mock = product(extra);
        let (old, window) = start(&mock);
        prepare(&mock, &window);
        let (steam, parked) = take_over(&mock, &old, what);
        let bye = window.messages().pop();
        assert_eq!(bye, Some(HostMsg::Bye(ByeReason::Restarting)), "{what}");
        assert_eq!(session_file(&mock).exists(), stored, "{what}");
        assert!(!risk_file(&mock).exists(), "{what}");

        if stored {
            // With Steam gone, one click brings everything back.
            drop(steam);
            mock.menu(MENU_RESUME);
            mock.wait_state("ready", |s| s.state == CoreState::Ready);
            assert_eq!(mock.host().map(|host| host.pid), Some(parked.pid));
            wait_for("sign-in", LONG, || {
                (count(&mock, "core.log_on") == 2).then_some(())
            });
        }
        mock.quit();
        mock.assert_logs_clean();
    }
}

/// Also between the end of an attempt, the save and the logon, which nobody can hit on purpose.
fn takeover_at_any_moment_of_a_sign_in() {
    for step in 0..12u64 {
        let mock = product(",logon_ms=100,apps=2000");
        let (old, window) = start(&mock);
        window.send(&UiMsg::StartQr);
        std::thread::sleep(Duration::from_millis(400 + step * 60));
        let (_steam, _parked) = take_over(&mock, &old, &format!("step {step}"));
        assert!(!risk_file(&mock).exists() && !mock.data().join("session.tmp").exists());
        // Whatever the core was given is stored, too.
        assert!(session_file(&mock).exists() || !mock.host_log_has("core.log_on"));
        mock.quit();
    }
}

/// Milliseconds that the log-off took, and whether the core was out by then.
fn log_off(mock: &Mock) -> (u32, bool) {
    let log = mock.log("host.log");
    let line = log.lines().rfind(|line| line.contains(" core.log_off "));
    let (_, rest) = line.expect("no log-off").split_once("ms=").unwrap();
    let (ms, done) = rest.split_once(" done=").unwrap();
    (ms.parse().unwrap(), done == "true")
}

/// Two signed-in cores must not share one install for longer than a second.
fn takeover_does_not_wait_for_a_slow_log_off() {
    let mock = product(",signed_in=1,log_off_ms=60000");
    let (old, window) = start(&mock);
    window.wait_stage(Stage::In);
    let (_steam, _parked) = take_over(&mock, &old, "slow log-off");
    let (ms, done) = log_off(&mock);
    assert!((900..1500).contains(&ms) && !done, "{ms} {done}");
}

/// The same if the user has chosen Quit just before, which allows five seconds.
fn steam_starts_during_a_slow_quit() {
    let mock = product(",signed_in=1,log_off_ms=60000");
    let old = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    mock.menu(MENU_QUIT);
    mock.wait_state("stopping", |s| s.state == CoreState::Stopping);
    let _steam = mock.start_fake_steam();
    let begin = Instant::now();
    wait_for("core to close", TAKEOVER, || {
        mock.host_log_has("core.closed").then_some(())
    });
    assert!(begin.elapsed() < 2 * SECOND, "{:?}", begin.elapsed());
    let (ms, done) = log_off(&mock);
    assert!(ms < 4000 && !done, "{ms} {done}");
    assert_eq!(old.exit_code(TAKEOVER), Some(0));
    std::thread::sleep(SECOND);
    assert!(mock.window().is_none(), "a quit leaves no successor");
}

// --- Downloads that nobody asked for ---

/// The mock starts one 2 s after the sign-in, or in the step after that.
const FOREIGN_RUNS: Duration = Duration::from_millis(4_600);
/// So long that the core still downloads when it is closed.
const NEVER_STOPS: &str = ",signed_in=1,foreign=1,stop_ms=600000";

fn signed_in_tray(mock: &Mock) -> Proc {
    let host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    host
}

/// Milliseconds that the last stop took, and whether nothing ran any more by then.
fn dl_stop(mock: &Mock) -> (u32, bool) {
    let log = mock.log("host.log");
    let line = log.lines().rfind(|line| line.contains(" dl.stop "));
    let (_, rest) = line.expect("no stop").split_once("ms=").unwrap();
    let (ms, done) = rest.split_once(" done=").unwrap();
    (ms.parse().unwrap(), done == "true")
}

/// Cut off as often as it comes, on a build that we know and on one that we do not. Nothing else
/// changes.
fn foreign_downloads_are_cut_off() {
    for (reach, foreign) in [("change", 1), ("hold", 3)] {
        let mock = product(&format!(
            ",signed_in=1,apps=20,reach={reach},foreign={foreign}"
        ));
        let (host, window) = start(&mock);
        window.wait_load();
        wait_for("brake", LONG, || {
            (count(&mock, " dl.held ms=") == foreign).then_some(())
        });
        std::thread::sleep(4 * SECOND);
        assert_eq!(count(&mock, " dl.held "), foreign);
        assert_eq!(count(&mock, &format!(" dl.reach reach={reach}")), 1);
        assert_eq!(count(&mock, " dl."), foreign + 1);
        let stages: Vec<_> = views(&window).iter().map(|view| view.stage).collect();
        assert_eq!(stages.last(), Some(&Stage::In));
        assert_eq!(count(&mock, "core.logon state=in"), 1);
        assert_eq!(count(&mock, "core.log_on"), 1);
        assert!(session_file(&mock).exists() && !risk_file(&mock).exists());
        mock.quit();
        assert_eq!(host.exit_code(LONG), Some(0));
        assert!(!mock.host_log_has("dl.stop"), "nothing to wait for");
        mock.assert_logs_clean();
    }
}

/// There is no brake, so nothing is asked, told or waited for.
fn without_reach_there_is_no_brake() {
    let mock = product(",signed_in=1,reach=none,foreign=1");
    let host = signed_in_tray(&mock);
    std::thread::sleep(FOREIGN_RUNS);
    assert!(!risk_file(&mock).exists());
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert_eq!(count(&mock, " dl.reach reach=none"), 1);
    assert_eq!(count(&mock, " dl."), 1);
}

/// The brake lives on the tick that is there anyway.
fn the_brake_wakes_nobody() {
    for extra in [",signed_in=1", ",signed_in=1,foreign=1000"] {
        let mock = product(extra);
        let _host = signed_in_tray(&mock);
        std::thread::sleep(SECOND);
        let before = mock.core_wakes();
        std::thread::sleep(11 * SECOND);
        let wakes = mock.core_wakes() - before;
        assert!((8..=11).contains(&wakes), "{wakes} in 11 s");
        mock.quit();
    }
}

/// The core crashes in the first `hold` or right after it. The next run has no brake but is signed
/// in, and the one after is as always.
fn killed_after_the_first_hold() {
    // Step 1 logs on, step 2 is signed in, and step 3 never ends.
    let mut mock = product(",signed_in=1,logon_ms=0,foreign=1,step_hang_after=3");
    let host = signed_in_tray(&mock);
    wait_stuck(&mock);
    assert_eq!(fs::read(risk_file(&mock)).unwrap(), [4]);
    host.kill();
    mock.set(",step_hang_after=1000000");

    let host = signed_in_tray(&mock);
    std::thread::sleep(FOREIGN_RUNS);
    assert_eq!(count(&mock, " dl.blocked"), 1);
    assert_eq!(count(&mock, " dl.reach reach=none"), 1);
    assert_eq!(count(&mock, " dl.held "), 0);
    assert!(!risk_file(&mock).exists());
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert!(!mock.host_log_has("dl.stop"));

    let _host = signed_in_tray(&mock);
    wait_for("brake", LONG, || {
        mock.host_log_has(" dl.held ").then_some(())
    });
    assert_eq!(count(&mock, " dl.blocked"), 1);
    mock.quit();
    mock.assert_logs_clean();
}

fn quit_waits_for_a_foreign_download() {
    for (stop_ms, stops) in [(4_000, true), (600_000, false)] {
        let mock = product(&format!(",signed_in=1,foreign=1,stop_ms={stop_ms}"));
        let host = signed_in_tray(&mock);
        std::thread::sleep(FOREIGN_RUNS);
        mock.quit();
        assert_eq!(host.exit_code(LONG), Some(0));
        let (ms, done) = dl_stop(&mock);
        assert_eq!(done, stops, "{ms}");
        assert!(if stops { ms < 3_000 } else { ms < 3_500 }, "{ms}");
        assert!(stops || ms >= 3_000, "{ms}");
        assert_eq!(count(&mock, " dl.stop "), 1);
        let log = mock.log("host.log");
        assert!(log.find(" dl.stop ") < log.find(" core.log_off "));
        assert!(log_off(&mock).1 && !mock.host_log_has("host.watchdog"));
        assert!(session_file(&mock).exists() && !risk_file(&mock).exists());
        mock.assert_logs_clean();
    }
}

/// Two cores in one folder: we wait, but not for long. Also with a slow log-off after it.
fn takeover_during_a_foreign_download() {
    for extra in ["", ",log_off_ms=60000"] {
        let mock = product(&format!("{NEVER_STOPS}{extra}"));
        let (old, window) = start(&mock);
        window.wait_stage(Stage::In);
        std::thread::sleep(FOREIGN_RUNS);
        let begin = Instant::now();
        let (_steam, _parked) = take_over(&mock, &old, "download");
        // The window process says goodbye within this time as well.
        assert!(begin.elapsed() < 6 * SECOND, "{:?}", begin.elapsed());
        let (ms, done) = dl_stop(&mock);
        assert!((1_500..2_000).contains(&ms) && !done, "{ms} {done}");
        assert_eq!(log_off(&mock).1, extra.is_empty());
        assert!(!mock.host_log_has("host.watchdog"));
        assert!(session_file(&mock).exists() && !risk_file(&mock).exists());
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn steam_starts_while_a_quit_waits_for_the_stop() {
    let mock = product(&format!("{NEVER_STOPS},log_off_ms=60000"));
    let old = signed_in_tray(&mock);
    std::thread::sleep(FOREIGN_RUNS);
    mock.menu(MENU_QUIT);
    mock.wait_state("stopping", |s| s.state == CoreState::Stopping);
    let _steam = mock.start_fake_steam();
    wait_for("core to close", TAKEOVER, || {
        mock.host_log_has("core.closed").then_some(())
    });
    let (ms, done) = dl_stop(&mock);
    assert!((1_500..2_800).contains(&ms) && !done, "{ms} {done}");
    let (ms, done) = log_off(&mock);
    assert!((900..1_500).contains(&ms) && !done, "{ms} {done}");
    assert_eq!(old.exit_code(TAKEOVER), Some(0));
}

/// The sign-out waits for the stop, but not in a loop: Quit and takeover still get through.
fn sign_out_during_a_foreign_download() {
    for then in ["nothing", "quit", "takeover"] {
        let mock = product(NEVER_STOPS);
        let (host, window) = start(&mock);
        window.wait_stage(Stage::In);
        std::thread::sleep(FOREIGN_RUNS);
        window.send(&UiMsg::SignOut);
        window.wait_stage(Stage::Leaving);
        wait_for("session to go", LONG, || {
            (!session_file(&mock).exists()).then_some(())
        });
        std::thread::sleep(SECOND / 2);
        assert_eq!(mock.snapshot().map(|s| s.logon), Some(Logon::In), "{then}");
        match then {
            "nothing" => {
                window.wait_note(Stage::Out, Note::None);
                let (ms, done) = dl_stop(&mock);
                assert!((3_000..3_500).contains(&ms) && !done, "{ms} {done}");
                assert!(host.alive());
                mock.quit();
            }
            "quit" => {
                mock.quit();
                assert_eq!(host.exit_code(LONG), Some(0));
            }
            _ => {
                let (_steam, _parked) = take_over(&mock, &host, then);
                mock.quit();
            }
        }
        assert!(log_off(&mock).1, "{then}");
        assert!(!mock.host_log_has("host.watchdog"));
        assert!(!session_file(&mock).exists() && !risk_file(&mock).exists());
        mock.assert_logs_clean();
    }
}

fn end_of_session_during_a_foreign_download() {
    let mock = product(NEVER_STOPS);
    let host = signed_in_tray(&mock);
    std::thread::sleep(FOREIGN_RUNS);
    assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0));
    assert!(mock.host_log_has("host.session_end closed=true"));
    let (ms, done) = dl_stop(&mock);
    assert!((1_000..1_500).contains(&ms) && !done, "{ms} {done}");
    assert_eq!(host.exit_code(LONG), Some(0));
}

// --- Attended build ---

/// Live test L-10 against the mock: revoke, keep the file, and use it at the next start only.
#[cfg(feature = "attended")]
fn revoke_only_keeps_the_file() {
    let mock = product(",signed_in=1");
    let host = mock.start_ready(&["--tray", "--revoke-only"]);
    wait_for("revoke", LONG, || {
        mock.host_log_has("auth.revoked result=1").then_some(())
    });
    std::thread::sleep(2 * SECOND);
    assert_eq!(count(&mock, "method=revoke"), 1);
    assert!(session_file(&mock).exists() && !mock.host_log_has("core.log_on"));
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));

    let _host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    assert_eq!(count(&mock, "method=revoke"), 1);
    // What L-1 and L-4 have to record.
    wait_for("expiry", LONG, || {
        mock.host_log_has("probe.expiry days=199").then_some(())
    });
    assert!(mock.host_log_has("probe.modules ok=true ms="));
    mock.quit();
    mock.assert_logs_clean();
}

// --- Privacy ---

fn nothing_private_leaves_the_vault() {
    // Different every time, and never in one piece in this file.
    let nanos = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_nanos();
    let random = format!("{nanos:x}");
    let marker = |name: &str| format!("zq{name}{random}");
    let (account, password) = (marker("acc"), marker("pwd"));
    let code = "ZQ7K3XW9";
    let mock = product(",signin=email,apps=300");
    let (host, old) = start(&mock);
    old.start_password(&account, &password);
    let view = old.wait_stage(Stage::Guard);
    old.send_code(&view, CodeKind::Email, code);
    let window = wait_window(&mock, Some(&old));
    window.wait_load();
    assert_eq!(window.wait_stage(Stage::In).account, account);

    let session = MockService::session();
    let token = session.token.as_bytes();
    // The last part of a mock token is always the same.
    let token = token
        .strip_suffix(b"\0")
        .unwrap()
        .rsplit(|b| *b == b'.')
        .next()
        .unwrap();
    assert!(token.len() > 20);
    let steam_id = session.steam_id.to_string();
    let game = game_name(&window);

    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let wide_password = utf16(&password);
    // The search itself works: the host does know the account.
    assert!(host.memory_holds(&[account.as_bytes()]));
    assert!(
        !host.memory_holds(&[password.as_bytes(), &wide_password]),
        "password in the host"
    );
    assert!(
        !window.proc.memory_holds(&[token, password.as_bytes()]),
        "secret in the window"
    );

    let lines = host.command_line() + &window.proc.command_line();
    assert!(lines.contains("--link"));
    window.close();
    mock.quit();

    let secrets = [
        account.as_bytes(),
        password.as_bytes(),
        code.as_bytes(),
        token,
        steam_id.as_bytes(),
        game.as_bytes(),
    ];
    let mut files = 0;
    let mut folders = vec![mock.data()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let data = fs::read(&path).unwrap();
            for (i, secret) in secrets.iter().enumerate() {
                let found =
                    holds(&data, secret) || holds(&data, &utf16(&String::from_utf8_lossy(secret)));
                // The vault must hide them as well.
                assert!(!found, "text {i} in {:?}", path.file_name());
            }
            files += 1;
        }
    }
    assert!(files >= 2);
    for (i, secret) in secrets.iter().enumerate() {
        assert!(
            !holds(lines.as_bytes(), secret),
            "text {i} in a command line"
        );
    }
    mock.assert_logs_clean();
}

/// A name long enough not to turn up by accident.
fn game_name(window: &Window) -> String {
    let long = |msg: &HostMsg| match msg {
        HostMsg::Rows(body) => rows(body)?
            .map(|row| row.name.to_owned())
            .find(|name| name.len() >= 12),
        _ => None,
    };
    window
        .messages()
        .iter()
        .find_map(long)
        .expect("a long name")
}

// --- Main ---

type Case = (&'static str, fn());

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--link") {
        let instance = args.iter().find_map(|arg| arg.strip_prefix("--instance="));
        return play_window(instance.unwrap_or_default());
    }
    if std::env::var_os("FASTEAM_TEST_FAKE_STEAM").is_some() {
        return std::thread::sleep(Duration::from_secs(120));
    }
    macro_rules! cases {
        ($($name:ident),* $(,)?) => { [$((stringify!($name), $name as fn())),*] };
    }
    // The longest ones first, so that they do not have to be waited for alone.
    #[cfg(feature = "attended")]
    let attended = cases![revoke_only_keeps_the_file];
    #[cfg(not(feature = "attended"))]
    let attended: [Case; 0] = [];
    let cases = cases![
        kicked_out_stays_out,
        lost_connection_comes_back,
        saved_sign_in_and_library,
        killed_while_reading,
        slow_window_gets_everything,
        empty_library,
        refused_sign_ins,
        killed_during_logon,
        slow_logon_is_no_crash,
        signing_out,
        a_running_game_blocks_the_sign_out,
        killed_during_sign_out,
        damaged_file_is_removed,
        unreadable_library,
        takeover_at_any_moment_of_a_sign_in,
        sign_out_in_the_tick_of_a_takeover,
        takeover_at_every_stage,
        takeover_gives_the_user_back,
        windows_leak_nothing,
        nothing_private_leaves_the_vault,
        password_ends_in_a_new_window,
        failing_scenarios,
        qr_scenarios,
        limited_sends_no_more_requests,
        codes,
        cancel_and_replace,
        a_closed_window_cancels,
        a_sign_in_that_cannot_be_stored,
        a_new_sign_in_replaces_a_held_one,
        no_connection_at_the_start,
        a_session_that_cannot_be_deleted,
        a_slow_log_off_does_not_end_the_next_sign_in,
        an_older_sign_in_stays_if_the_new_one_cannot_be_stored,
        a_failed_attempt_is_forgotten_with_its_window,
        takeover_does_not_wait_for_a_slow_log_off,
        steam_starts_during_a_slow_quit,
        foreign_downloads_are_cut_off,
        without_reach_there_is_no_brake,
        the_brake_wakes_nobody,
        killed_after_the_first_hold,
        quit_waits_for_a_foreign_download,
        takeover_during_a_foreign_download,
        steam_starts_while_a_quit_waits_for_the_stop,
        sign_out_during_a_foreign_download,
        end_of_session_during_a_foreign_download,
    ];
    let cases = cases.into_iter().chain(attended);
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
fn run(cases: &[Case]) -> Vec<&'static str> {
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
