//! Plays `hushwisp.exe` and the two other programs: a copy of the test program under their names. It
//! does what the setup needs of the host (see `docs/phase6/SPEC.md`, 5.3, 5.4 and 6) and nothing else.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::ptr::null;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hushwisp_ipc::{control, CoreState, Logon, ParkReason, Snapshot, Trust};
use windows_sys::Win32::Foundation::{
    HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, MSG, WNDCLASSW,
};

use super::{ask, id_from, wide};

/// The last number of the version says how a stand-in behaves.
pub const GOOD: u16 = 0;
pub const CRASHES: u16 = 1;
pub const HANGS: u16 = 2;
pub const DOES_NOT_RUN: u16 = 3;

/// Set for a host that has a "game" running: it does not let itself be closed.
pub const GAME: &str = "STAND_IN_GAME";
/// A file that gets one line for each start.
pub const TRACE: &str = "STAND_IN_TRACE";

static STATE: OnceLock<Snapshot> = OnceLock::new();

pub fn main(own: &Path) -> i32 {
    let version = super::version_of(own).expect("a stamped copy");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|arg| arg == name);
    if has("--version") {
        return i32::from(version.2 == DOES_NOT_RUN);
    }
    trace(version, &args);
    let mock = args.iter().find_map(|arg| arg.strip_prefix("--mock=id="));
    // Never without: the real names belong to the hushwisp of whoever runs this.
    let Some(id) = mock else { return 2 };
    let instance = format!("mock-{id}");
    if has("--repair") {
        return 0;
    }
    if has("--quit-for-setup") {
        return quit(&instance);
    }
    if let Some(code) = interrupted(own, id, &args) {
        return code;
    }
    match version.2 {
        CRASHES => return 5,
        HANGS => std::thread::sleep(Duration::from_secs(600)),
        _ => {}
    }
    host(&instance, &args)
}

fn trace(version: (u16, u16, u16), args: &[String]) {
    if let Some(path) = std::env::var_os(TRACE) {
        let (a, b, c) = version;
        let line = format!("{a}.{b}.{c} {}\n", args.join(" "));
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        file.write_all(line.as_bytes()).unwrap();
    }
}

/// Section 5.4: what an unfinished update means for a start. `None`: go on.
fn interrupted(own: &Path, id: &str, args: &[String]) -> Option<i32> {
    let folder = own.parent().unwrap();
    let journal = std::fs::read_to_string(folder.join("update.state")).ok()?;
    let lock = OpenOptions::new()
        .read(true)
        .open(folder.join("setup.lock"));
    let setup_runs = lock.is_err_and(|e| e.raw_os_error() == Some(32));
    if setup_runs {
        return (!journal.contains("\nphase trying\n")).then_some(0);
    }
    let then = if args.iter().any(|arg| arg == "--tray") {
        "tray"
    } else {
        "window"
    };
    let setup = Command::new(folder.join("hushwisp-setup.exe"))
        .args(["--recover", "--quiet"])
        .arg(format!("--then={then}"))
        .arg(format!("--mock={id}"))
        .env_remove("HUSHWISP_SETUP_TEST_PAYLOAD")
        .spawn();
    Some(i32::from(setup.is_err()))
}

fn mutex(instance: &str, limit: Duration) -> bool {
    let name = wide(control::host_mutex(Some(instance)));
    let wait = unsafe {
        // Kept until the process ends.
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        WaitForSingleObject(handle, limit.as_millis() as u32)
    };
    wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED
}

fn quit(instance: &str) -> i32 {
    let start = Instant::now();
    while !mutex(instance, Duration::from_millis(50)) {
        if ask(instance).is_some_and(|state| state.games > 0) || start.elapsed().as_secs() > 10 {
            return 3;
        }
        let class = wide(control::window_class(Some(instance)));
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), null());
            if !hwnd.is_null() {
                let quit = RegisterWindowMessageW(wide(control::MSG_QUIT).as_ptr());
                PostMessageW(hwnd, quit, 0, 0);
            }
        }
    }
    0
}

fn host(instance: &str, args: &[String]) -> i32 {
    let start = Instant::now();
    while !mutex(instance, Duration::from_millis(50)) {
        if ask(instance).is_some() {
            return 0; // another one runs
        }
        // 15 s in the real one, which is also less than the setup waits for a locked file.
        if start.elapsed() > Duration::from_secs(3) {
            return 1;
        }
    }
    let parked = args.iter().find_map(|arg| arg.strip_prefix("--parked="));
    let (reason, detail) = parked.map_or(("none", "0"), |p| p.split_once(':').unwrap_or((p, "0")));
    let _ = STATE.set(Snapshot {
        state: if parked.is_some() {
            CoreState::Parked
        } else {
            CoreState::Ready
        },
        park: ParkReason::from_code(reason).unwrap(),
        detail: detail.parse().unwrap(),
        trust: Trust::Unknown,
        logon: Logon::Out,
        games: std::env::var_os(GAME).is_some().into(),
    });
    let class = wide(control::window_class(Some(instance)));
    unsafe {
        let info = WNDCLASSW {
            lpfnWndProc: Some(window),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&info);
        let none = std::ptr::null_mut();
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            none,
            none,
            none,
            null(),
        );
        assert!(!hwnd.is_null());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, none, 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
    0
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    static IDS: OnceLock<[u32; 2]> = OnceLock::new();
    let [query, quit] =
        *IDS.get_or_init(|| [id_from(control::MSG_QUERY), id_from(control::MSG_QUIT)]);
    if msg == query && w == control::QUERY_SNAPSHOT {
        return u64::from_le_bytes(STATE.get().unwrap().to_bytes()) as LRESULT;
    }
    if msg == quit {
        PostQuitMessage(0);
        return 0;
    }
    DefWindowProcW(hwnd, msg, w, l)
}
