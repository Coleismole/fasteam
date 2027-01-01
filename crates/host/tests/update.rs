//! Updates, the first page and the arguments for the setup, with a mock core. This program plays the
//! window, the web program and the setup. No request leaves this PC: the mock reads files.

mod common;
#[path = "../../update/tests/testing/mod.rs"]
#[allow(dead_code)]
mod testing;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::web::EXE_NAME;
use common::window::{self, *};
use common::{close_window, folder, wait_for, wide, Mock, Proc, EXE, LONG, MENU_QUIT, MENU_RESUME};
use hushwisp_core::mock_app_id as app;
use hushwisp_ipc::{
    Act, CoreState, Denial, HostMsg, Link, Page, ParkReason, Pc, Release, Stage, Step, UiMsg,
    Update, UpdateAct, UpdateChoice, UpdateState, UpdateWhy, WebState, WELCOME,
};
use hushwisp_update::Hasher;
use testing::{Key, Parts};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    OpenThread, ResumeThread, SuspendThread, THREAD_SUSPEND_RESUME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};

const NEW: Release = [9, 0, 0];
const NEWER: Release = [9, 1, 0];
/// Looks as soon as it may.
const AT_ONCE: &str = ",update_after_ms=0,tick_ms=50";
/// Each step of an update takes long enough to do something meanwhile.
const SLOWLY: &str = ",update_ms=150";

fn text(version: Release) -> String {
    let [a, b, c] = version;
    format!("{a}.{b}.{c}")
}

fn setup_name(version: Release) -> String {
    format!("hushwisp-{}-setup.exe", text(version))
}

// --- The setup ---

/// Runs as the setup: writes down how it was started and does what `<instance>.setup` says.
fn play_setup() -> bool {
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().to_string_lossy().into_owned();
    if !name.ends_with("setup.exe") {
        return false;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let id = args.iter().find_map(|arg| arg.strip_prefix("--mock="));
    let id = id.expect("a mock").to_owned();
    let file = |end: &str| wire().join(format!("mock-{id}.{end}"));
    let at = std::env::current_dir().unwrap();
    let line = format!("{} in {}", args.join(" "), at.display());
    let kind = fs::read_to_string(file("setup")).unwrap_or_default();
    fs::write(file("started"), line).unwrap();
    match kind.as_str() {
        "sleep" => std::thread::sleep(6 * LONG),
        // As the real one: through the program that is installed.
        "quit" => {
            let host = fs::read_to_string(file("host")).unwrap();
            let quit = std::process::Command::new(host)
                .args(["--quit-for-setup".to_owned(), format!("--mock=id={id}")])
                .status()
                .unwrap();
            fs::write(file("quit"), quit.code().unwrap().to_string()).unwrap();
        }
        code => std::process::exit(code.parse().unwrap_or(0)),
    }
    true
}

/// A mock with a folder of its own, a key, and a place that offers versions.
struct Rig {
    mock: Mock,
    key: Key,
    dir: PathBuf,
}

impl Rig {
    fn new(extra: &str) -> Self {
        let mock = Mock::new("");
        let dir = folder().join(format!("copy-{}", mock.id));
        let site = dir.join("site");
        fs::create_dir_all(&site).unwrap();
        fs::create_dir_all(folder().join("wire")).unwrap();
        let own = std::env::current_exe().unwrap();
        let exe = dir.join("hushwisp.exe");
        fs::copy(EXE, &exe).unwrap();
        for name in ["hushwisp-ui.exe", EXE_NAME, "hushwisp-setup.exe"] {
            fs::copy(&own, dir.join(name)).unwrap();
        }
        fs::write(
            wire().join(format!("mock-{}.host", mock.id)),
            exe.to_str().unwrap(),
        )
        .unwrap();
        let key = Key::new();
        let hex: String = key.public().0.iter().map(|b| format!("{b:02x}")).collect();
        let mut mock = mock.with_exe(exe);
        let site = site.to_str().unwrap();
        mock.set(&format!(",update={site},update_key={hex}{extra}"));
        Self { mock, key, dir }
    }

    fn installed(extra: &str) -> Self {
        let rig = Self::new(extra);
        let key = format!(r"{}\Uninstall\hushwisp", rig.pc_key());
        write_text(&key, "InstallLocation", rig.dir.to_str().unwrap());
        rig
    }

    fn pc_key(&self) -> String {
        format!(r"Software\hushwisp-mock\{}\pc", self.mock.id)
    }

    fn site(&self) -> PathBuf {
        self.dir.join("site")
    }

    fn publish(&self, version: Release) {
        let setup = self.site().join(setup_name(version));
        fs::copy(std::env::current_exe().unwrap(), &setup).unwrap();
        self.sign(version);
    }

    fn sign(&self, version: Release) {
        let setup = fs::read(self.site().join(setup_name(version))).unwrap();
        let mut hasher = Hasher::new().unwrap();
        hasher.update(&setup).unwrap();
        let hash = hasher.finish().unwrap();
        let sha: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        let (name, version) = (setup_name(version), text(version));
        let text = format!(
            "hushwisp-update 1\nversion {version}\ndate 2027-02-01\ncommit {}\nfile {name}\n\
             size {}\nsha256 {sha}\nend\n",
            "0".repeat(40),
            setup.len()
        );
        let signature = Parts::new(&self.key, text.as_bytes()).file();
        fs::write(self.site().join("update.txt.sig"), signature).unwrap();
        fs::write(self.site().join("update.txt"), text).unwrap();
    }

    fn wire(&self, end: &str) -> PathBuf {
        wire().join(format!("mock-{}.{end}", self.mock.id))
    }

    /// What the next setup does: an exit code, `quit` or `sleep`.
    fn set_setup(&self, kind: &str) {
        fs::write(self.wire("setup"), kind).unwrap();
    }

    #[track_caller]
    fn wait_setup(&self) -> String {
        wait_for("setup", LONG, || {
            fs::read_to_string(self.wire("started"))
                .ok()
                .filter(|line| line.contains(" in "))
        })
    }

    /// Where setups are loaded to.
    fn updates(&self) -> PathBuf {
        self.mock.data().join("pc").join("hushwisp").join("update")
    }

    fn is_clean(&self) -> bool {
        fs::read_dir(self.updates()).map_or(true, |mut all| all.next().is_none())
    }

    /// Only in `Starting` a setup was started. It needs a moment to leave its mark.
    #[track_caller]
    fn check_started(&self, state: UpdateState) {
        match state {
            UpdateState::Starting => {
                wait_for("the setup", LONG, || {
                    self.wire("started").exists().then_some(())
                });
            }
            _ => assert!(!self.wire("started").exists(), "{}", state.code()),
        }
    }

    #[track_caller]
    fn wait_clean(&self) {
        wait_for("an empty folder", LONG, || self.is_clean().then_some(()));
    }

    fn choose(&self, choice: UpdateChoice) {
        let bytes = [b"FSE1\x02\x00\x01\x00\x01", &[choice as u8][..]].concat();
        fs::create_dir_all(self.mock.data()).unwrap();
        fs::write(self.mock.data().join("settings.bin"), bytes).unwrap();
    }

    fn write_journal(&self, phase: &str) {
        let text = format!("hushwisp-journal 1\nphase {phase}\nfrom -\n");
        fs::write(self.dir.join("update.state"), text).unwrap();
    }

    /// As a setup that works.
    fn hold_lock(&self) -> File {
        wait_for("lock", LONG, || {
            let mut options = OpenOptions::new();
            let options = options.write(true).create(true).share_mode(0);
            options.open(self.dir.join("setup.lock")).ok()
        })
    }

    fn looks(&self) -> usize {
        count(&self.mock, " update.look ")
    }

    /// With a window, and a version that was found by a click.
    #[track_caller]
    fn found(&self) -> (Proc, Window) {
        self.publish(NEW);
        let (host, window) = start(&self.mock);
        act(&window, UpdateAct::Look);
        let update = wait_update(&window, UpdateState::Found, UpdateWhy::None);
        assert_eq!((update.version, &update.date), (NEW, b"2027-02-01"));
        (host, window)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(host) = self.mock.host() {
            host.kill();
        }
    }
}

fn act(window: &Window, act: UpdateAct) {
    window.send(&UiMsg::Update(act));
}

fn update(window: &Window) -> Option<Update> {
    window
        .messages()
        .into_iter()
        .rev()
        .find_map(|msg| match msg {
            HostMsg::Update(update) => Some(update),
            _ => None,
        })
}

#[track_caller]
fn wait_update(window: &Window, state: UpdateState, why: UpdateWhy) -> Update {
    let what = format!("{} {}", state.code(), why.code());
    wait_for(&what, LONG, || {
        update(window).filter(|update| (update.state, update.why) == (state, why))
    })
}

fn pc(window: &Window) -> Option<Pc> {
    window
        .messages()
        .into_iter()
        .rev()
        .find_map(|msg| match msg {
            HostMsg::Pc(pc) => Some(pc),
            _ => None,
        })
}

fn write_text(key: &str, name: &str, text: &str) {
    let text = wide(text);
    let size = (text.len() * 2) as u32;
    let (key, name) = (wide(key), wide(name));
    let status = unsafe {
        let data = text.as_ptr().cast();
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            data,
            size,
        )
    };
    assert_eq!(status, 0);
}

fn read_text(key: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 600];
    let mut size = size_of_val(&text) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let end = text.iter().position(|c| *c == 0)?;
    (status == 0).then(|| String::from_utf16(&text[..end]).unwrap())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

// --- Looking ---

fn no_request_without_a_choice() {
    for choice in [UpdateChoice::Unset, UpdateChoice::Off] {
        let rig = Rig::new(AT_ONCE);
        rig.publish(NEW);
        rig.choose(choice);
        let (_host, window) = start(&rig.mock);
        std::thread::sleep(2 * SECOND);
        assert_eq!(rig.looks(), 0);
        assert!(!rig.mock.data().join("update.bin").exists());
        let first = update(&window).unwrap();
        assert_eq!(
            (first.state, first.choice, first.last_look),
            (UpdateState::Idle, choice, 0)
        );

        // A click always works. This copy is not installed, so it can only open the page.
        act(&window, UpdateAct::Look);
        let found = wait_update(&window, UpdateState::Found, UpdateWhy::NotInstalled);
        assert!(found.version == NEW && now() - found.last_look < 60);
        act(&window, UpdateAct::OpenPage);
        wait_for("page", LONG, || {
            rig.mock
                .host_log_has("host.open what=open-page")
                .then_some(())
        });
        act(&window, UpdateAct::Install(NEW));
        wait_for("refusal", LONG, || {
            rig.mock
                .host_log_has("update.refused why=not-installed")
                .then_some(())
        });
        assert!(rig.looks() == 1 && rig.is_clean());

        // The choice counts at once, but the last look was just now.
        window.send(&UiMsg::SetUpdates(UpdateChoice::Daily));
        wait_for("choice", LONG, || {
            update(&window).filter(|update| update.choice == UpdateChoice::Daily)
        });
        std::thread::sleep(SECOND);
        assert_eq!(rig.looks(), 1);
        rig.mock.quit();
        rig.mock.assert_logs_clean();
    }
}

fn off_ends_a_look_that_came_by_itself() {
    let rig = Rig::new(",update_after_ms=0,tick_ms=50,update_ms=1500");
    rig.publish(NEW);
    // So that a second pair would be needed.
    fs::write(rig.site().join("update.txt.1"), "x").unwrap();
    rig.choose(UpdateChoice::Daily);
    let (_host, window) = start(&rig.mock);
    wait_update(&window, UpdateState::Looking, UpdateWhy::None);
    window.send(&UiMsg::SetUpdates(UpdateChoice::Off));
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    std::thread::sleep(4 * SECOND);
    assert!(!rig.mock.host_log_has("update.seen"));
    assert_eq!(update(&window).unwrap().state, UpdateState::Idle);

    // His own look has nothing to do with the choice.
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Looking, UpdateWhy::None);
    window.send(&UiMsg::SetUpdates(UpdateChoice::Off));
    wait_update(&window, UpdateState::Found, UpdateWhy::NotInstalled);
    rig.mock.quit();
}

fn a_dead_setup_does_not_stop_the_looks() {
    let rig = Rig::new(AT_ONCE);
    rig.publish(NEW);
    rig.choose(UpdateChoice::Daily);
    rig.write_journal("trying");
    let lock = rig.hold_lock();
    rig.mock.start_ready(&["--tray"]);
    std::thread::sleep(3 * SECOND);
    assert_eq!(rig.looks(), 0, "the setup works");
    drop(lock);
    wait_for("a look", LONG, || (rig.looks() == 1).then_some(()));
    assert!(rig.dir.join("update.state").exists());
    rig.mock.quit();
}

fn a_build_without_keys_never_looks() {
    let mock = product(AT_ONCE);
    let (_host, window) = start(&mock);
    let update = wait_for("update", LONG, || update(&window));
    assert_eq!((update.state, update.version), (UpdateState::Off, [0; 3]));
    window.send(&UiMsg::SetUpdates(UpdateChoice::Daily));
    act(&window, UpdateAct::Look);
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    std::thread::sleep(SECOND);
    assert_eq!(count(&mock, " update.look "), 0);
    mock.quit();
}

fn one_look_a_day_over_20_restarts() {
    let rig = Rig::new(AT_ONCE);
    rig.publish(NEW);
    rig.choose(UpdateChoice::Daily);
    for n in 0..20 {
        let host = rig.mock.start_ready(&["--tray"]);
        if n == 0 {
            wait_for("the first look", LONG, || {
                rig.mock
                    .host_log_has("update.seen version=9.0.0 newer=true")
                    .then_some(())
            });
        } else {
            std::thread::sleep(SECOND / 5);
        }
        rig.mock.quit();
        assert_eq!(host.exit_code(LONG), Some(0));
    }
    assert_eq!(rig.looks(), 1);

    // Yesterday, and a clock that was set back since. Each of them counts once.
    let file = rig.mock.data().join("update.bin");
    for last in [now() - 25 * 3600, now() + 3600] {
        let before = rig.looks();
        let mut bytes = fs::read(&file).unwrap();
        bytes[4..12].copy_from_slice(&last.to_le_bytes());
        fs::write(&file, bytes).unwrap();
        for _ in 0..2 {
            rig.mock.start_ready(&["--tray"]);
            std::thread::sleep(SECOND);
            rig.mock.quit();
        }
        assert_eq!(rig.looks(), before + 1);
    }
}

fn a_parked_host_looks_only_after_a_click() {
    let rig = Rig::new(AT_ONCE);
    rig.publish(NEW);
    rig.choose(UpdateChoice::Daily);
    let _host = rig.mock.start(&["--parked=stock-steam"]);
    let window = wait_window(&rig.mock, None);
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    std::thread::sleep(2 * SECOND);
    assert_eq!(rig.looks(), 0);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::NotInstalled);
    rig.mock.quit();
}

fn what_is_not_ours_is_not_offered() {
    let rig = Rig::installed("");
    rig.publish(NEW);
    let (_host, window) = start(&rig.mock);
    let look = |why| {
        act(&window, UpdateAct::Look);
        let update = wait_update(&window, UpdateState::Failed, why);
        assert_eq!(update.version, [0; 3]);
        act(&window, UpdateAct::Install(NEW));
    };
    let text = fs::read(rig.site().join("update.txt")).unwrap();
    let mut wrong = text.clone();
    wrong[30] ^= 1;
    fs::write(rig.site().join("update.txt"), wrong).unwrap();
    look(UpdateWhy::Signature);
    let other = Parts::new(&Key::new(), &text).file();
    fs::write(rig.site().join("update.txt"), &text).unwrap();
    fs::write(rig.site().join("update.txt.sig"), other).unwrap();
    look(UpdateWhy::Key);
    fs::remove_file(rig.site().join("update.txt.sig")).unwrap();
    look(UpdateWhy::NoText);

    // A good one, and then an older one that was really signed.
    rig.publish(NEWER);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    rig.sign(NEW);
    act(&window, UpdateAct::Look);
    let update = wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    assert_eq!(update.version, [0; 3]);
    assert!(rig.is_clean());
    rig.mock.quit();
    rig.mock.assert_logs_clean();
}

fn a_skipped_version_is_offered_only_after_a_click() {
    let rig = Rig::installed(AT_ONCE);
    let (_host, window) = rig.found();
    act(&window, UpdateAct::Skip(NEWER));
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    act(&window, UpdateAct::Skip(NEW));
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    rig.mock.quit();

    let file = rig.mock.data().join("update.bin");
    let mut bytes = fs::read(&file).unwrap();
    bytes[4..12].fill(0);
    fs::write(&file, bytes).unwrap();
    rig.choose(UpdateChoice::Daily);
    let (_host, window) = start(&rig.mock);
    wait_for("a look by itself", LONG, || {
        rig.mock
            .host_log_has("update.look by_user=false")
            .then_some(())
    });
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    std::thread::sleep(SECOND / 2);
    assert_eq!(update(&window).unwrap().state, UpdateState::Idle);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    rig.mock.quit();
}

// --- Installing ---

fn a_whole_update() {
    let rig = Rig::installed("");
    let (host, window) = rig.found();
    act(&window, UpdateAct::Install(NEWER));
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    rig.set_setup("quit");
    act(&window, UpdateAct::Install(NEW));
    let line = rig.wait_setup();
    let wanted = format!("--update --then=window --mock={} in ", rig.mock.id);
    assert!(line.starts_with(&wanted), "{line}");
    assert!(
        line.to_lowercase().ends_with(r"\windows\system32"),
        "{line}"
    );
    assert_eq!(host.exit_code(LONG), Some(0));
    wait_for("exit code", LONG, || {
        fs::read_to_string(rig.wire("quit"))
            .ok()
            .filter(|code| code == "0")
    });
    let messages = window.messages();
    let has = |state| {
        messages
            .iter()
            .any(|msg| matches!(msg, HostMsg::Update(update) if update.state == state))
    };
    assert!(has(UpdateState::Loading) && has(UpdateState::Starting));
    assert!(rig.mock.window().is_none() && !rig.mock.host_log_has("host.relaunched"));

    // The next start deletes the setup.
    assert!(!rig.is_clean());
    rig.mock.start_ready(&["--tray"]);
    rig.wait_clean();
    rig.mock.quit();
    rig.mock.assert_logs_clean();
}

fn it_comes_back_as_it_was() {
    // Without its window.
    let rig = Rig::installed(SLOWLY);
    let (_host, window) = rig.found();
    act(&window, UpdateAct::Install(NEW));
    wait_update(&window, UpdateState::Loading, UpdateWhy::None);
    window.close();
    assert!(rig.wait_setup().starts_with("--update --then=tray "));
    rig.mock.quit();
    // Parked: only the user may open the core again.
    let rig = Rig::installed("");
    rig.publish(NEW);
    let _host = rig.mock.start(&["--parked=stock-steam"]);
    let window = wait_window(&rig.mock, None);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    act(&window, UpdateAct::Install(NEW));
    assert!(rig.wait_setup().starts_with("--update --then=parked "));
    rig.mock.quit();
}

fn the_setup_gives_up() {
    let rig = Rig::installed("");
    let (host, window) = rig.found();
    for (code, why) in [
        ("3", UpdateWhy::NotClosed),
        ("4", UpdateWhy::Busy),
        ("7", UpdateWhy::Blocked),
        ("9", UpdateWhy::Rights),
        ("1", UpdateWhy::Disk),
    ] {
        rig.set_setup(code);
        act(&window, UpdateAct::Install(NEW));
        let update = wait_update(&window, UpdateState::Failed, why);
        assert_eq!(update.version, NEW, "it can be tried again");
    }
    // At the latest with the next tick.
    rig.wait_clean();
    assert!(host.alive());
    // Not a program at all.
    fs::write(rig.site().join(setup_name(NEW)), "no program").unwrap();
    rig.sign(NEW);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    act(&window, UpdateAct::Install(NEW));
    wait_update(&window, UpdateState::Failed, UpdateWhy::Blocked);
    rig.wait_clean();
    rig.mock.quit();
}

fn another_version_appears_after_the_question() {
    let rig = Rig::installed("");
    let (_host, window) = rig.found();
    rig.publish(NEWER);
    act(&window, UpdateAct::Install(NEW));
    wait_for("the new question", LONG, || {
        update(&window).filter(|u| u.state == UpdateState::Found && u.version == NEWER)
    });
    assert!(!rig.wire("started").exists() && rig.is_clean());
    act(&window, UpdateAct::Install(NEWER));
    rig.wait_setup();
    rig.mock.quit();
}

fn a_setup_that_was_changed_is_not_started() {
    let rig = Rig::installed("");
    let (_host, window) = rig.found();
    let file = rig.site().join(setup_name(NEW));
    let mut setup = fs::read(&file).unwrap();
    setup.push(0);
    fs::write(&file, &setup).unwrap();
    act(&window, UpdateAct::Install(NEW));
    wait_update(&window, UpdateState::Failed, UpdateWhy::Size);
    setup.pop();
    setup[5000] ^= 1;
    fs::write(&file, &setup).unwrap();
    act(&window, UpdateAct::Install(NEW));
    wait_update(&window, UpdateState::Failed, UpdateWhy::Signature);
    assert!(!rig.wire("started").exists() && rig.is_clean());
    rig.mock.quit();
}

#[track_caller]
fn refused(window: &Window, why: UpdateWhy) {
    act(window, UpdateAct::Install(NEW));
    let update = wait_update(window, UpdateState::Found, why);
    assert_eq!(update.version, NEW);
}

fn set_games(rig: &Rig, games: u32) {
    fs::write(rig.mock.data().join("games"), games.to_string()).unwrap();
}

fn refusals_before_the_loading() {
    let rig = Rig::installed(",signed_in=1,apps=20,uninstall_ms=6000,size_mb=300,dl_mbps=200");
    let (_host, window) = rig.found();
    window.wait_stage(Stage::In);
    set_games(&rig, 1);
    refused(&window, UpdateWhy::GameRuns);
    set_games(&rig, 0);

    window.send(&UiMsg::Web {
        page: Page::Cart,
        id: 0,
    });
    wait_for("payment", LONG, || {
        let is_open =
            |msg: &HostMsg| matches!(msg, HostMsg::Social(s) if s.web == WebState::Payment);
        window.messages().iter().any(is_open).then_some(())
    });
    refused(&window, UpdateWhy::Payment);
    let web = common::web::wait_web(&rig.mock);
    web.order("close");
    wait_for("the end of the payment", LONG, || {
        (!web.proc.alive()).then_some(())
    });
    std::thread::sleep(SECOND / 2);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);

    for order in [Act::Verify, Act::Uninstall] {
        window.look_at(app(0));
        window.ask(order, app(0), 0);
        window.wait_job(app(0), Step::Running);
        refused(&window, UpdateWhy::Busy);
        window.wait_job(app(0), Step::Finished);
        act(&window, UpdateAct::Look);
        wait_update(&window, UpdateState::Found, UpdateWhy::None);
    }
    assert!(!rig.wire("started").exists() && rig.is_clean());
    rig.mock.quit();
}

fn no_update_during_a_sign_in() {
    let rig = Rig::installed(",signin=qr-rotate");
    let (_host, window) = rig.found();
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::Qr);
    refused(&window, UpdateWhy::Busy);
    rig.mock.quit();
}

fn a_core_that_does_not_answer() {
    let rig = Rig::installed(",step_hang_after=20,tick_ms=50");
    let (host, window) = rig.found();
    wait_stuck(&rig.mock);
    let begin = Instant::now();
    act(&window, UpdateAct::Install(NEW));
    wait_update(&window, UpdateState::Found, UpdateWhy::CoreStuck);
    assert!((9..13).contains(&begin.elapsed().as_secs()));
    // The same at once while a Quit has no answer.
    rig.mock.menu(MENU_QUIT);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    let begin = Instant::now();
    refused(&window, UpdateWhy::CoreStuck);
    assert!(begin.elapsed() < 5 * SECOND && host.alive());
}

fn a_game_that_starts_while_loading() {
    let rig = Rig::installed(SLOWLY);
    let (host, window) = rig.found();
    act(&window, UpdateAct::Install(NEW));
    wait_for("a part of it", LONG, || {
        update(&window).filter(|u| u.state == UpdateState::Loading && u.percent > 0)
    });
    set_games(&rig, 1);
    let update = wait_update(&window, UpdateState::Found, UpdateWhy::GameRuns);
    assert_eq!(update.version, NEW);
    assert!(!rig.wire("started").exists() && host.alive());
    rig.wait_clean();
    set_games(&rig, 0);
    rig.mock.quit();
}

fn a_cancelled_loading() {
    let rig = Rig::installed(SLOWLY);
    let (_host, window) = rig.found();
    act(&window, UpdateAct::Install(NEW));
    wait_for("a part of it", LONG, || {
        update(&window).filter(|u| u.state == UpdateState::Loading && u.percent > 0)
    });
    act(&window, UpdateAct::Cancel);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    rig.wait_clean();
    std::thread::sleep(SECOND);
    assert!(!rig.wire("started").exists());
    act(&window, UpdateAct::Install(NEW));
    rig.wait_setup();
    rig.mock.quit();
}

/// Brings a product into this state. The second value is the step that it is in.
fn in_state(state: UpdateState) -> (Rig, Proc, Window) {
    let slow = format!(",signed_in=1{SLOWLY}");
    let rig = Rig::installed(&slow);
    rig.set_setup("sleep");
    let (host, window) = match state {
        UpdateState::Idle | UpdateState::Looking => {
            rig.publish(NEW);
            start(&rig.mock)
        }
        UpdateState::Failed => {
            let started = start(&rig.mock);
            act(&started.1, UpdateAct::Look);
            started
        }
        _ => rig.found(),
    };
    window.wait_stage(Stage::In);
    match state {
        UpdateState::Looking => act(&window, UpdateAct::Look),
        UpdateState::Loading | UpdateState::Starting => act(&window, UpdateAct::Install(NEW)),
        _ => {}
    }
    wait_for(state.code(), LONG, || {
        update(&window).filter(|update| update.state == state)
    });
    (rig, host, window)
}

const STATES: [UpdateState; 6] = [
    UpdateState::Idle,
    UpdateState::Looking,
    UpdateState::Found,
    UpdateState::Loading,
    UpdateState::Starting,
    UpdateState::Failed,
];

fn quit_in_every_state() {
    for state in STATES {
        let (rig, host, _window) = in_state(state);
        rig.mock.quit();
        assert_eq!(host.exit_code(LONG), Some(0), "{}", state.code());
        // A setup that was started runs from there.
        assert!(state == UpdateState::Starting || rig.is_clean());
        rig.check_started(state);
    }
}

fn takeover_in_every_state() {
    for state in STATES {
        let (rig, host, _window) = in_state(state);
        let (steam, _parked) = take_over(&rig.mock, &host, state.code());
        assert!(state == UpdateState::Starting || rig.is_clean());
        rig.check_started(state);
        drop(steam);
        rig.mock.quit();
    }
}

fn sign_out_and_a_lost_window_in_every_state() {
    for state in STATES {
        let (rig, host, window) = in_state(state);
        window.send(&UiMsg::SignOut);
        window.wait_stage(Stage::Out);
        window.proc.kill();
        rig.mock.show();
        let next = wait_window(&rig.mock, Some(&window));
        // Nothing of it belonged to the window or to the account.
        wait_for("update", LONG, || update(&next));
        assert!(host.alive());
        rig.mock.quit();
    }
}

fn the_result_is_shown_once() {
    let rig = Rig::installed("");
    rig.publish(NEW);
    let result = |code: u8| {
        fs::create_dir_all(rig.updates().join("9.0.0")).unwrap();
        fs::write(rig.updates().join("9.0.0").join(setup_name(NEW)), "x").unwrap();
        let text = format!("hushwisp-result 1\ncode {code}\nfrom 0.1.0\nto 9.0.0\nend\n");
        fs::write(rig.updates().join("result"), text).unwrap();
    };
    // A file that was in use says nothing about the version, so it is offered again.
    result(1);
    let (_host, window) = start(&rig.mock);
    let update = wait_update(&window, UpdateState::Failed, UpdateWhy::Disk);
    assert_eq!((update.version, update.size), (NEW, 0));
    act(&window, UpdateAct::Look);
    let update = wait_update(&window, UpdateState::Found, UpdateWhy::None);
    assert_eq!(update.version, NEW);
    rig.mock.quit();

    result(10);
    let (_host, window) = start(&rig.mock);
    let update = wait_update(&window, UpdateState::Failed, UpdateWhy::WentBack);
    assert_eq!(update.version, NEW);
    assert!(rig.is_clean(), "result and setup are gone");
    // It is not offered again, not even after a click.
    act(&window, UpdateAct::Look);
    let update = wait_update(&window, UpdateState::Idle, UpdateWhy::WentBack);
    assert_eq!(update.version, NEW);
    act(&window, UpdateAct::Install(NEW));
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    rig.mock.quit();

    let (_host, window) = start(&rig.mock);
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    rig.publish(NEWER);
    act(&window, UpdateAct::Look);
    wait_update(&window, UpdateState::Found, UpdateWhy::None);
    rig.mock.quit();
    result(0);
    let (_host, window) = start(&rig.mock);
    wait_update(&window, UpdateState::Idle, UpdateWhy::None);
    assert!(rig.is_clean() && rig.mock.host_log_has("update.result good=true"));
    rig.mock.quit();
}

// --- Arguments for the setup ---

fn quit_for_setup_says_what_happened() {
    let rig = Rig::new("");
    let quit = || rig.mock.start(&["--quit-for-setup"]).exit_code(LONG);
    assert_eq!(quit(), Some(0), "nothing runs");
    let host = rig.mock.start_ready(&["--tray"]);
    assert_eq!(quit(), Some(0));
    assert_eq!(host.exit_code(LONG), Some(0));
    let host = rig.mock.start(&["--tray", "--parked=busy"]);
    rig.mock
        .wait_state("parked", |s| s.state == CoreState::Parked);
    assert_eq!(quit(), Some(0));
    assert_eq!(host.exit_code(LONG), Some(0));

    let (host, window) = start(&rig.mock);
    window.send(&UiMsg::Web {
        page: Page::Cart,
        id: 0,
    });
    let web = common::web::wait_web(&rig.mock);
    web.wait_seen("open:");
    std::thread::sleep(SECOND / 2);
    let begin = Instant::now();
    for _ in 0..2 {
        assert_eq!(quit(), Some(3), "a payment page is open");
    }
    // It hears the answer and does not have to wait for its own limit.
    assert!(begin.elapsed() < 5 * SECOND && host.alive());
    // The user was told nothing.
    assert_eq!(window.denials(Denial::Payment), 0);
}

fn quit_for_setup_never_ends_a_core_by_force() {
    let rig = Rig::new(",step_hang_after=3,games=1,tick_ms=50");
    let host = rig.mock.start_ready(&["--tray"]);
    wait_stuck(&rig.mock);
    for _ in 0..2 {
        let quit = rig.mock.start(&["--quit-for-setup"]);
        assert_eq!(quit.exit_code(LONG), Some(3));
        assert!(host.alive());
    }
    assert!(!rig.mock.host_log_has("host.quit_unanswered"));
    // For the user this is still the first Quit. Only after his own one the next may force it.
    rig.mock.menu(MENU_QUIT);
    wait_for("balloon", LONG, || {
        rig.mock.host_log_has("host.quit_unanswered").then_some(())
    });
    let quit = rig.mock.start(&["--quit-for-setup"]);
    assert_eq!(quit.exit_code(LONG), Some(3));
    assert!(host.alive() && !rig.mock.host_log_has("host.quit_forced"));
    rig.mock.menu(MENU_QUIT);
    assert_eq!(host.exit_code(LONG), Some(1));
}

fn quit_for_setup_waits_for_a_game() {
    let rig = Rig::new(",games=1");
    let host = rig.mock.start_ready(&["--tray"]);
    for _ in 0..2 {
        let quit = rig.mock.start(&["--quit-for-setup"]);
        assert_eq!(quit.exit_code(5 * SECOND), Some(3));
    }
    assert!(host.alive());
    // A later takeover leaves a parked successor, as if nobody had asked.
    set_games(&rig, 0);
    let _steam = rig.mock.start_fake_steam();
    rig.mock.wait_parked(&host, ParkReason::StockSteam, LONG);
    rig.mock.quit();
}

fn quit_for_setup_knows_an_old_no() {
    let rig = Rig::new(",games=1,tick_ms=50");
    let host = rig.mock.start_ready(&["--tray"]);
    let quit = rig.mock.start(&["--quit-for-setup"]);
    assert_eq!(quit.exit_code(LONG), Some(3));
    set_games(&rig, 0);
    rig.mock.wait_state("no game", |s| s.games == 0);

    // `fs-main` answers nothing for longer than the limit of one question.
    let hwnd = rig.mock.window().unwrap();
    let thread = unsafe {
        let id = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        OpenThread(THREAD_SUSPEND_RESUME, 0, id)
    };
    assert_eq!(unsafe { SuspendThread(thread) }, 0);
    let quit = rig.mock.start(&["--quit-for-setup"]);
    std::thread::sleep(Duration::from_millis(900));
    unsafe { ResumeThread(thread) };
    assert_eq!(quit.exit_code(LONG), Some(0));
    assert_eq!(host.exit_code(LONG), Some(0));
}

fn repair_leaves_a_running_host_alone() {
    let rig = Rig::new("");
    let host = rig.mock.start_ready(&["--tray"]);
    assert_eq!(rig.mock.start(&["--repair"]).exit_code(LONG), Some(0));
    assert!(host.alive() && rig.mock.host_log_has("free=false"));
    assert_eq!(rig.mock.value("pid"), Some(host.pid));
    rig.mock.quit();
}

fn repair_opens_no_core() {
    let rig = Rig::new("");
    let host = rig.mock.start_ready(&["--tray"]);
    host.kill();
    assert_eq!(rig.mock.value("pid"), Some(host.pid));
    let ready = count(&rig.mock, "core.state state=ready");
    assert_eq!(rig.mock.start(&["--repair"]).exit_code(LONG), Some(0));
    assert_eq!(rig.mock.value("pid"), Some(0));
    assert_eq!(count(&rig.mock, "core.state state=ready"), ready);
    assert!(rig.mock.window().is_none());
}

fn an_interrupted_update_goes_to_the_setup() {
    let rig = Rig::new("");
    let journal = rig.dir.join("update.state");
    let phase = |name: &str| rig.write_journal(name);
    for (args, then) in [
        (&[][..], "window"),
        (&["--tray"], "tray"),
        (&["--tray", "--parked=stock-steam"], "parked"),
    ] {
        phase("trying");
        let _ = fs::remove_file(rig.wire("started"));
        assert_eq!(rig.mock.start(args).exit_code(LONG), Some(0));
        let line = rig.wait_setup();
        let wanted = format!("--recover --then={then} --mock={} in ", rig.mock.id);
        assert!(line.starts_with(&wanted), "{line}");
        assert!(rig.mock.window().is_none());
    }
    // These four skip it.
    fs::remove_file(rig.wire("started")).unwrap();
    for arg in ["--version", "--quit", "--quit-for-setup", "--repair"] {
        assert_eq!(rig.mock.start(&[arg]).exit_code(LONG), Some(0));
    }
    assert!(!rig.wire("started").exists());

    // While the setup works.
    let lock = rig.hold_lock();
    for name in ["replacing", "back"] {
        phase(name);
        assert_eq!(rig.mock.start(&["--tray"]).exit_code(LONG), Some(0));
        assert!(rig.mock.window().is_none());
    }
    phase("trying");
    let host = rig.mock.start_ready(&["--tray"]);
    assert!(host.alive() && !rig.wire("started").exists());
    // The files that this update has left are deleted as soon as the setup is done.
    fs::create_dir_all(rig.updates().join("9.0.0")).unwrap();
    fs::write(rig.updates().join("9.0.0").join(setup_name(NEW)), "x").unwrap();
    std::thread::sleep(3 * SECOND);
    assert!(!rig.is_clean());
    fs::remove_file(&journal).unwrap();
    drop(lock);
    rig.wait_clean();
    rig.mock.quit();

    // Nobody can repair it.
    phase("back");
    fs::remove_file(rig.dir.join("hushwisp-setup.exe")).unwrap();
    let host = rig.mock.start(&[]);
    let title = wide("hushwisp");
    let text = wait_for("message", LONG, || {
        let hwnd = unsafe { FindWindowW(wide("#32770").as_ptr(), title.as_ptr()) };
        (!hwnd.is_null()).then_some(hwnd)
    });
    assert!(host.alive());
    close_window(text);
    assert_eq!(host.exit_code(LONG), Some(1));
}

// --- First page ---

fn opened_nothing(rig: &Rig) -> bool {
    !rig.mock.host_log_has("core.state state=ready")
        && !rig.mock.host_log_has("core.open_failed")
        && rig.mock.value("pid").unwrap_or(0) == 0
}

fn nothing_of_steam_before_the_consent() {
    for args in [
        &[][..],
        &["--tray"],
        &["--parked=stock-steam"],
        &["--tray", "--parked=welcome"],
    ] {
        let rig = Rig::new(",welcome=1");
        let host = rig.mock.start(args);
        // In every one of them the page has to be seen.
        let window = wait_window(&rig.mock, None);
        let state = rig
            .mock
            .wait_state("parked", |s| s.state == CoreState::Parked);
        assert_eq!(state.park, ParkReason::Welcome);
        window.wait("this PC", |msg| matches!(msg, HostMsg::Pc(pc) if pc.steam));

        window.send(&UiMsg::Resume);
        window.send(&UiMsg::Web {
            page: Page::News,
            id: 0,
        });
        rig.mock.menu(MENU_RESUME);
        assert_eq!(rig.mock.start(&[]).exit_code(LONG), Some(0));
        // Another text than ours, and no choice about updates.
        window.send(&UiMsg::Accept { text: WELCOME + 1 });
        window.send(&UiMsg::Accept { text: WELCOME });
        wait_for("denials", LONG, || {
            (window.denials(Denial::NotNow) == 5).then_some(())
        });
        std::thread::sleep(SECOND / 2);
        assert!(opened_nothing(&rig) && host.alive());
        assert!(!rig.mock.host_log_has("web.started"));
        window.send(&UiMsg::FindSteam);
        window.send(&UiMsg::Open(Link::GetSteam));
        wait_for("page", LONG, || {
            rig.mock
                .host_log_has("host.open what=get-steam")
                .then_some(())
        });

        // The setup and a user can end it as always, and it asks again.
        let quit = rig.mock.start(&["--quit-for-setup"]);
        assert_eq!(quit.exit_code(LONG), Some(0));
        assert_eq!(host.exit_code(LONG), Some(0));
        let _host = rig.mock.start(args);
        let window = wait_window(&rig.mock, Some(&window));
        window.wait("this PC", |msg| matches!(msg, HostMsg::Pc(_)));
        assert!(opened_nothing(&rig));

        window.send(&UiMsg::SetUpdates(UpdateChoice::Off));
        window.send(&UiMsg::Accept { text: WELCOME });
        rig.mock
            .wait_state("ready", |s| s.state == CoreState::Ready);
        rig.mock.quit();
        let file = fs::read(rig.mock.data().join("settings.bin")).unwrap();
        assert_eq!(file, b"FSE1\x02\x00\x01\x00\x01\x01");
        // It asks once only.
        rig.mock.start_ready(&["--tray", "--parked=welcome"]);
        rig.mock.quit();
    }
}

/// The setup would start us again as a normal hushwisp, which shows the user to his friends.
fn a_live_test_does_not_become_a_normal_start() {
    let rig = Rig::new("");
    let refused = |n: usize| {
        let test = rig.mock.start(&["--tray", "--no-announce"]);
        assert_eq!(test.exit_code(LONG), Some(4));
        assert_eq!(count(&rig.mock, "host.stopped why=update"), n);
    };
    rig.write_journal("trying");
    refused(1);
    rig.write_journal("replacing");
    let _lock = rig.hold_lock();
    refused(2);
    assert!(!rig.wire("started").exists() && opened_nothing(&rig));
}

fn a_live_test_does_not_pass_the_first_page() {
    let rig = Rig::new(",welcome=1");
    let args: &[&[&str]] = match cfg!(feature = "attended") {
        true => &[
            &["--no-announce"],
            &["--tray", "--no-announce"],
            &["--social-test=link"],
            &["--social-test=web"],
            &["--social-test=chat"],
            &["--content-test=read"],
        ],
        false => &[&["--no-announce"], &["--tray", "--no-announce"]],
    };
    for (n, args) in args.iter().enumerate() {
        assert_eq!(rig.mock.start(args).exit_code(LONG), Some(4), "{args:?}");
        assert_eq!(count(&rig.mock, "host.stopped why=welcome"), n + 1);
    }
    assert!(opened_nothing(&rig) && rig.mock.last_ui_pid().is_none());
    rig.choose(UpdateChoice::Off);
    rig.mock.start_ready(&["--tray", "--no-announce"]);
    rig.mock.quit();
}

// --- Start with Windows ---

fn start_with_windows() {
    let rig = Rig::new("");
    let key = format!(r"{}\Run", rig.pc_key());
    let (_host, window) = start(&rig.mock);
    let wait_pc = |installed, autostart| {
        wait_for("this PC", LONG, || {
            let wanted = Pc {
                steam: true,
                installed,
                autostart,
            };
            pc(&window).filter(|pc| *pc == wanted)
        });
    };
    wait_pc(false, false);
    window.send(&UiMsg::SetAutostart(true));
    wait_for("denial", LONG, || {
        (window.denials(Denial::NotNow) == 1).then_some(())
    });
    assert_eq!(read_text(&key, "hushwisp"), None);

    let entry = format!(r"{}\Uninstall\hushwisp", rig.pc_key());
    write_text(&entry, "InstallLocation", rig.dir.to_str().unwrap());
    window.send(&UiMsg::SetAutostart(true));
    wait_pc(true, true);
    let exe = rig.dir.join("hushwisp.exe");
    let line = format!("\"{}\" --tray --mock=id={}", exe.display(), rig.mock.id);
    assert_eq!(read_text(&key, "hushwisp"), Some(line));
    window.send(&UiMsg::SetAutostart(false));
    wait_pc(true, false);
    assert_eq!(read_text(&key, "hushwisp"), None);

    // A line that starts something else is not ours.
    write_text(&key, "hushwisp", r"C:\other\hushwisp.exe --tray");
    window.send(&UiMsg::SetAutostart(false));
    wait_for("log", LONG, || {
        (count(&rig.mock, "host.autostart on=false code=0") == 2).then_some(())
    });
    let line = read_text(&key, "hushwisp");
    assert_eq!(line.as_deref(), Some(r"C:\other\hushwisp.exe --tray"));
    rig.mock.quit();
}

// --- With the real setup ---

/// Only if this names a setup with a payload that was built from the same code. It is not built here,
/// because that takes minutes.
const REAL_SETUP: &str = "HUSHWISP_TEST_SETUP";

fn the_real_setup() {
    let mock = Mock::new("");
    let setup = PathBuf::from(std::env::var_os(REAL_SETUP).unwrap());
    let id = format!("--mock={}", mock.id);
    let run = |args: &[&str]| {
        let args = [args, &[&id]].concat();
        Proc::start(&setup, &args).exit_code(6 * LONG)
    };
    let programs = mock.data().join("pc").join("Programs").join("hushwisp");
    let mock = mock.with_exe(programs.join("hushwisp.exe"));
    assert_eq!(run(&["--quiet"]), Some(0));
    assert!(mock.window().is_none(), "nothing ran before");

    let back_after = |old: &Proc, args: &[&str]| {
        assert_eq!(run(args), Some(0), "{args:?}");
        assert_eq!(old.exit_code(LONG), Some(0));
        assert!(!programs.join("update.state").exists());
        let host = mock.host().expect("it is back");
        assert_ne!(host.pid, old.pid);
        // The result was read, and it was a good one.
        assert!(mock.host_log_has("update.result good=true"));
        let result = mock
            .data()
            .join("pc")
            .join("hushwisp")
            .join("update")
            .join("result");
        assert!(!result.exists());
        host
    };
    let host = mock.start_ready(&["--tray"]);
    let host = back_after(&host, &["--update", "--then=tray"]);
    mock.wait_state("ready again", |s| s.state == CoreState::Ready);
    fs::write(mock.data().join("games"), "1").unwrap();
    assert_eq!(run(&["--quiet"]), Some(3), "a game runs");
    assert!(host.alive());
    fs::remove_file(mock.data().join("games")).unwrap();
    mock.quit();

    let host = mock.start(&["--tray", "--parked=stock-steam"]);
    mock.wait_state("parked", |s| s.park == ParkReason::StockSteam);
    back_after(&host, &["--quiet"]);
    mock.wait_state("parked again", |s| s.park == ParkReason::StockSteam);

    // The one without payload, from the folder of the programs.
    let own = programs.join("hushwisp-setup.exe");
    let remove = Proc::start(&own, &["--uninstall", "--quiet", &id]);
    assert_eq!(remove.exit_code(6 * LONG), Some(0));
    assert!(mock.window().is_none() && !programs.exists());
}

macro_rules! cases {
    ($($name:ident),+ $(,)?) => { vec![$((stringify!($name), $name as fn())),+] };
}

fn main() {
    if play_setup() || window::play_part() {
        return;
    }
    // The longest ones first, so that they do not have to be waited for alone.
    let mut all = cases![
        quit_for_setup_never_ends_a_core_by_force,
        takeover_in_every_state,
        sign_out_and_a_lost_window_in_every_state,
        quit_in_every_state,
        one_look_a_day_over_20_restarts,
        refusals_before_the_loading,
        nothing_of_steam_before_the_consent,
        an_interrupted_update_goes_to_the_setup,
        a_core_that_does_not_answer,
        no_request_without_a_choice,
        off_ends_a_look_that_came_by_itself,
        a_dead_setup_does_not_stop_the_looks,
        a_build_without_keys_never_looks,
        a_parked_host_looks_only_after_a_click,
        what_is_not_ours_is_not_offered,
        a_skipped_version_is_offered_only_after_a_click,
        a_whole_update,
        it_comes_back_as_it_was,
        the_setup_gives_up,
        another_version_appears_after_the_question,
        a_setup_that_was_changed_is_not_started,
        no_update_during_a_sign_in,
        a_game_that_starts_while_loading,
        a_cancelled_loading,
        the_result_is_shown_once,
        quit_for_setup_says_what_happened,
        quit_for_setup_waits_for_a_game,
        quit_for_setup_knows_an_old_no,
        repair_leaves_a_running_host_alone,
        repair_opens_no_core,
        a_live_test_does_not_become_a_normal_start,
        a_live_test_does_not_pass_the_first_page,
        start_with_windows,
    ];
    if std::env::var_os(REAL_SETUP).is_some() {
        all.extend(cases![the_real_setup]);
    }
    window::run_all(all);
}
