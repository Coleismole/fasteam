//! A web program that is played by the test, as in `window`. It makes the folder of a real one and
//! can leave a process behind, but never opens a page.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::Duration;

use hushwisp_ipc::{
    read_to_web, write_from_web, FromWeb, Page, Show, ToWeb, WebState, WebWhy, BUILD_ID, PROTO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};

use super::window::wire;
use super::{close_window, wait_for, Mock, Proc, LONG};

pub const EXE_NAME: &str = "hushwisp-web.exe";

pub fn is_web_program() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.ends_with(EXE_NAME))
}

fn file(instance: &str, end: &str) -> PathBuf {
    wire().join(format!("{instance}.web-{end}"))
}

/// Runs in the web process. `set_web_kind` says how it behaves.
#[allow(clippy::zombie_processes)] // it has to outlive this process
pub fn play(instance: &str) {
    let kind = fs::read_to_string(file(instance, "kind")).unwrap_or_default();
    let has = |what: &str| kind.split(' ').any(|word| word == what);
    let own = std::process::id();
    let bad: Vec<_> = std::env::vars()
        .filter(|(name, _)| name.to_uppercase().starts_with("WEBVIEW2_"))
        .collect();
    let all: String = std::env::vars()
        .map(|(k, v)| format!("{k}={v}\n"))
        .collect();
    fs::write(file(instance, "env"), all).unwrap();
    assert!(bad.is_empty());
    if has("child") {
        let child = Command::new(std::env::current_exe().unwrap())
            .env("HUSHWISP_TEST_FAKE_STEAM", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        fs::write(file(instance, "child"), child.id().to_string()).unwrap();
    }
    fs::write(file(instance, "pid"), own.to_string()).unwrap();
    if has("silent") {
        std::thread::sleep(6 * LONG);
    }
    let out = Mutex::new(io::stdout());
    let send = |msg: &FromWeb| write_from_web(&mut *out.lock().unwrap(), msg).unwrap();
    let build = if has("wrong") { 1 } else { BUILD_ID };
    send(&FromWeb::Hello {
        proto: PROTO,
        build,
    });

    std::thread::scope(|scope| {
        scope.spawn(|| loop {
            // What the test wants it to do.
            let order = fs::read_to_string(file(instance, "do")).unwrap_or_default();
            if !order.is_empty() {
                let _ = fs::remove_file(file(instance, "do"));
            }
            match order.as_str() {
                "crash" => std::process::exit(9),
                "close" => std::process::exit(0),
                "friends" => send(&FromWeb::Page(Show::Friends)),
                "game" => send(&FromWeb::Page(Show::Game(10))),
                "store" => send(&state(WebState::Open)),
                "fail" => send(&FromWeb::State {
                    state: WebState::Failed,
                    why: WebWhy::NoRuntime,
                }),
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        let mut stdin = io::stdin().lock();
        let mut seen = String::new();
        let data = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let data = data.join("hushwisp").join(instance);
        while let Ok(Some(msg)) = read_to_web(&mut stdin) {
            match msg {
                ToWeb::Hello { keep, mock, .. } => {
                    assert!(mock);
                    let folder = data.join(if keep { "web-kept" } else { "web" });
                    let deep = folder.join("EBWebView");
                    fs::create_dir_all(&deep).unwrap();
                    fs::write(deep.join("Cookies"), "1").unwrap();
                    seen.push_str(if keep { "kept " } else { "private " });
                }
                ToWeb::Open { page, id } => {
                    seen.push_str(&format!("open:{}:{id} ", page as u8));
                    send(&state(match page {
                        Page::Cart => WebState::Payment,
                        _ => WebState::Open,
                    }));
                }
                ToWeb::Licence(page) => {
                    seen.push_str(&format!("licence:{}:{} ", page.app, page.id));
                    send(&state(WebState::Open));
                    if !has("no-licence") {
                        send(&FromWeb::Licence(page.app));
                    }
                }
                ToWeb::Focus => seen.push_str("focus "),
                ToWeb::Bye => break,
            }
            fs::write(file(instance, "seen"), &seen).unwrap();
        }
        if has("stubborn") {
            std::thread::sleep(6 * LONG);
        }
        std::process::exit(0);
    });
}

fn state(state: WebState) -> FromWeb {
    FromWeb::State {
        state,
        why: WebWhy::None,
    }
}

/// The test's view of one web program.
pub struct Web {
    pub proc: Proc,
    instance: String,
}

impl Web {
    /// Starts something that a user would do in its window, or an accident.
    pub fn order(&self, what: &str) {
        fs::write(file(&self.instance, "do"), what).unwrap();
        wait_for("web program to act", LONG, || {
            (!file(&self.instance, "do").exists()).then_some(())
        });
    }

    #[track_caller]
    pub fn wait_seen(&self, text: &str) {
        wait_for(text, LONG, || self.seen().contains(text).then_some(()));
    }

    pub fn seen(&self) -> String {
        fs::read_to_string(file(&self.instance, "seen")).unwrap_or_default()
    }

    /// The process that it has left behind.
    pub fn child(&self) -> Option<Proc> {
        let pid = fs::read_to_string(file(&self.instance, "child")).ok()?;
        Proc::open(pid.parse().ok()?)
    }

    pub fn environment(&self) -> String {
        fs::read_to_string(file(&self.instance, "env")).unwrap()
    }
}

/// Before the web program starts.
pub fn set_web_kind(mock: &Mock, kind: &str) {
    fs::write(file(&mock.instance(), "kind"), kind).unwrap();
}

/// The web program that is started next. Call `forget_web` before the click.
#[track_caller]
pub fn wait_web(mock: &Mock) -> Web {
    let instance = mock.instance();
    let proc = wait_for("web program", LONG, || {
        let pid = fs::read_to_string(file(&instance, "pid")).ok()?;
        Proc::open(pid.parse().ok()?)
    });
    Web { proc, instance }
}

pub fn forget_web(mock: &Mock) {
    for end in ["pid", "seen", "child", "do"] {
        let _ = fs::remove_file(file(&mock.instance(), end));
    }
}

/// Closes the window of the real program, as the user does it.
#[track_caller]
pub fn close_real_view(mock: &Mock) {
    let class: Vec<u16> = "hushwisp.web\0".encode_utf16().collect();
    let end = format!("--instance={}", mock.instance());
    let mut hwnd = null_mut();
    loop {
        hwnd = unsafe { FindWindowExW(null_mut(), hwnd, class.as_ptr(), null()) };
        assert!(!hwnd.is_null(), "no window of the web program");
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // Other tests may run at the same time.
        if Proc::open(pid).is_some_and(|proc| proc.command_line().contains(&end)) {
            return close_window(hwnd);
        }
    }
}

pub fn web_folder(mock: &Mock) -> PathBuf {
    mock.data().join("web")
}

pub fn kept_folder(mock: &Mock) -> PathBuf {
    mock.data().join("web-kept")
}
