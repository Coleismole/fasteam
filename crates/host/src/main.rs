//! `hushwisp.exe`: tray icon, core thread, and the link to the window process.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod account;
mod app;
mod args;
mod content;
mod core_thread;
mod desk;
mod hand_over;
mod journal;
mod library;
mod pc;
mod play;
#[cfg(feature = "attended")]
mod probe;
mod queue;
mod run_note;
mod settings;
mod sign_in;
mod social;
mod spawn;
mod tray;
mod ui_link;
mod update;
mod web_link;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use hushwisp_core::{Mode, Site};
use hushwisp_ipc::{brand, control, CoreState, Snapshot, WELCOME};
use hushwisp_log::{log, Proc};
use windows_sys::Win32::Foundation::{HWND, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, OpenProcess, ReleaseMutex, SetThreadDescription,
    WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, MessageBoxW, PostMessageW,
    RegisterWindowMessageW, SendMessageTimeoutW, MB_ICONERROR, SMTO_NORMAL,
};

use args::Args;
use journal::Next;
use settings::Keeper;
use spawn::{wide, SuccessorMark};

/// Product name, also used in all tray text.
pub const PRODUCT: &str = brand::PRODUCT;

const EXIT_FAILED: u8 = 1;
const EXIT_BAD_ARGS: u8 = 2;
const EXIT_STILL_RUNNING: u8 = 3;
/// The live test was not begun: another hushwisp runs, the first page was not accepted yet, or an
/// update is not finished.
const EXIT_NOT_TESTED: u8 = 4;

/// Longer than the slowest end of an old host: its watchdog of 10 s plus its window process.
const START_LIMIT: Duration = Duration::from_secs(15);
const QUIT_LIMIT: Duration = Duration::from_secs(15);
/// The setup waits 60 s. A host needs up to 10 s to answer, and as long again to end.
const SETUP_QUIT_LIMIT: Duration = Duration::from_secs(45);
/// How often the setup's request looks whether it was denied.
const SETUP_LOOK: Duration = Duration::from_millis(100);
/// A host that is starting or ending does not answer for a moment. We ask again then.
const QUERY_LIMIT_MS: u32 = 500;

fn main() -> ExitCode {
    hushwisp_net::keep_heap_out_of_crash_reports();
    // Before the core is loaded. Such a variable can give a browser other arguments.
    let environment = spawn::Environment::without("WEBVIEW2_");
    let Ok(args) = Args::parse(std::env::args_os().skip(1)) else {
        return EXIT_BAD_ARGS.into();
    };
    if args.version {
        return ExitCode::SUCCESS;
    }
    let instance = args.mode().instance();
    hushwisp_log::init(Proc::Host, instance.as_deref());
    unsafe { SetThreadDescription(GetCurrentThread(), wide("fs-main").as_ptr()) };
    if args.repair {
        // A host that runs needs its entry.
        let mutex = host_mutex(instance.as_deref()).filter(|mutex| takes(mutex, 0));
        let free = mutex.map(HostMutex);
        let repaired =
            free.is_some() && Site::new(&args.mode()).is_ok_and(|site| site.repair_stale());
        log!(
            Info,
            "host.repair",
            repaired = repaired,
            free = free.is_some()
        );
        return ExitCode::SUCCESS;
    }
    let folder = spawn::own_folder().ok();
    let quits = args.quit || args.quit_for_setup;
    if let Some(folder) = folder.as_deref().filter(|_| !quits) {
        // Before the mutex: the setup holds it while it needs our file.
        match journal::look(folder) {
            Next::Start => {}
            // The setup would start us without the arguments of the test.
            _ if args.is_live_test() => {
                log!(Warn, "host.stopped", why = hushwisp_log::Code("update"));
                return EXIT_NOT_TESTED.into();
            }
            Next::Leave => {
                log!(Info, "host.setup_works");
                return ExitCode::SUCCESS;
            }
            Next::Recover => return recover(&args, instance.as_deref(), folder),
        }
    }

    let mutex = match become_host(&args, instance.as_deref()) {
        Ok(mutex) => mutex,
        #[cfg(feature = "attended")]
        Err(_) if (args.has_script() || args.social_test.is_some()) && !quits => {
            let why = hushwisp_log::Code("already-running");
            if args.content_test.is_some() {
                log!(Warn, "probe.content.stopped", why = why);
            } else if args.play_test.is_some() {
                log!(Warn, "probe.play.stopped", why = why);
            } else {
                log!(Warn, "probe.social.stopped", why = why);
            }
            return EXIT_NOT_TESTED.into();
        }
        Err(code) => return code.into(),
    };
    if quits {
        return ExitCode::SUCCESS; // nothing was running
    }
    log!(
        Info,
        "host.start",
        mock = args.mock.is_some(),
        parked = args.parked.is_some()
    );
    let journal = folder.as_deref().map(journal::path);
    let keeper = Keeper::new(hushwisp_log::data_dir(instance.as_deref()), journal);
    let counts = match args.mode() {
        Mode::Real => true,
        Mode::Mock(spec) => spec.welcome,
    };
    let welcome = counts && keeper.now().welcome < WELCOME;
    if welcome && args.is_live_test() {
        // Only the user can accept the first page, in a normal start.
        log!(Warn, "host.stopped", why = hushwisp_log::Code("welcome"));
        return EXIT_NOT_TESTED.into();
    }
    if args.mock.is_none() {
        hushwisp_log::set_app_id(brand::APP_ID);
    }
    match app::run(args, instance, mutex, environment, keeper, welcome) {
        Ok(()) => {
            log!(Info, "host.end");
            ExitCode::SUCCESS
        }
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Error, "host.start_failed", code = hushwisp_log::Os(code));
            EXIT_FAILED.into()
        }
    }
}

/// Leaves an interrupted update to the setup, which starts us again.
fn recover(args: &Args, instance: Option<&str>, folder: &std::path::Path) -> ExitCode {
    let then = match args.parked {
        Some(_) => "parked",
        None if args.tray => "tray",
        None => "window",
    };
    let line = setup_args("--recover", then, instance);
    let started = spawn::start_setup(&folder.join(journal::SETUP), &line);
    let code = started.as_ref().err().and_then(|e| e.raw_os_error());
    log!(
        Warn,
        "host.recover",
        started = started.is_ok(),
        code = hushwisp_log::Os(code.unwrap_or(0) as u32)
    );
    if started.is_ok() {
        return ExitCode::SUCCESS;
    }
    let text = format!(
        "{PRODUCT} is damaged. Please install {PRODUCT} again. You find it at {}",
        brand::RELEASES
    );
    unsafe {
        let (text, title) = (wide(text), wide(PRODUCT));
        MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR);
    }
    EXIT_FAILED.into()
}

/// `then`: how the setup starts us again.
pub fn setup_args(order: &str, then: &str, instance: Option<&str>) -> Vec<String> {
    let mut line = vec![order.to_owned(), format!("--then={then}")];
    let id = instance.and_then(|name| name.strip_prefix("mock-"));
    line.extend(id.map(|id| format!("--mock={id}")));
    line
}

/// Owned for as long as this process is the host.
pub struct HostMutex(OwnedHandle);

impl Drop for HostMutex {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn host_mutex(instance: Option<&str>) -> Option<OwnedHandle> {
    unsafe {
        let handle = CreateMutexW(null(), 0, wide(control::host_mutex(instance)).as_ptr());
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

/// Whether the mutex is ours now.
fn takes(mutex: &OwnedHandle, wait_ms: u32) -> bool {
    let wait = unsafe { WaitForSingleObject(mutex.as_raw_handle(), wait_ms) };
    // Abandoned means that the last host was killed. The mutex is ours then, too.
    wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED
}

/// Takes the host mutex, or passes the request on to the running host and returns the exit code.
fn become_host(args: &Args, instance: Option<&str>) -> Result<HostMutex, u8> {
    let handle = host_mutex(instance).ok_or(EXIT_FAILED)?;
    let quits = args.quit || args.quit_for_setup;
    let (limit, timeout_code) = match quits {
        true if args.quit_for_setup => (SETUP_QUIT_LIMIT, EXIT_STILL_RUNNING),
        true => (QUIT_LIMIT, EXIT_STILL_RUNNING),
        false => (START_LIMIT, EXIT_FAILED),
    };

    let start = Instant::now();
    let mut wait_ms = 0;
    loop {
        if takes(&handle, wait_ms) {
            if !(quits && SuccessorMark::exists(instance)) {
                return Ok(HostMutex(handle));
            }
            // A parked successor is starting. Leave the mutex to it, then ask it to quit.
            unsafe { ReleaseMutex(handle.as_raw_handle()) };
            std::thread::sleep(Duration::from_millis(20));
        }
        // The other process may just be starting, or ending, and have no window at the moment.
        if let Some(hwnd) = find_host(instance) {
            // None: that host is ending or has just gone. Its successor or the free mutex shows up
            // in a later round.
            let left = limit.saturating_sub(start.elapsed());
            let code = if quits {
                ask_to_quit(hwnd, instance, args.quit_for_setup, left)
            } else {
                hand_over(hwnd, !args.tray)
            };
            if let Some(code) = code {
                return Err(code);
            }
        }
        if start.elapsed() >= limit {
            return Err(timeout_code);
        }
        wait_ms = 50;
    }
}

fn find_host(instance: Option<&str>) -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(control::window_class(instance)).as_ptr(), null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Leaves the work to the running host and returns our exit code, or `None` if it is ending.
fn hand_over(hwnd: HWND, show: bool) -> Option<u8> {
    let state = query_state(hwnd)?;
    if state.state == CoreState::Stopping && state.games == 0 {
        return None;
    }
    if show {
        // The user started us, so we may bring a window to the front. Pass that right on.
        unsafe { AllowSetForegroundWindow(process_of(hwnd)) };
        if !post(hwnd, control::MSG_SHOW) {
            return None;
        }
    }
    Some(0)
}

fn query_state(hwnd: HWND) -> Option<Snapshot> {
    Snapshot::from_bytes(query(hwnd, control::QUERY_SNAPSHOT)?.to_le_bytes())
}

fn query(hwnd: HWND, what: usize) -> Option<u64> {
    let mut answer = 0;
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            RegisterWindowMessageW(wide(control::MSG_QUERY).as_ptr()),
            what,
            0,
            SMTO_NORMAL,
            QUERY_LIMIT_MS,
            &mut answer,
        )
    };
    (answered != 0).then_some(answer as u64)
}

/// False if the window is gone or does not take messages from us.
fn post(hwnd: HWND, name: &str) -> bool {
    unsafe { PostMessageW(hwnd, RegisterWindowMessageW(wide(name).as_ptr()), 0, 0) != 0 }
}

/// Waits for the end of the process and returns our exit code. `None` means look again: it was not
/// asked, or it left a successor behind.
fn ask_to_quit(hwnd: HWND, instance: Option<&str>, for_setup: bool, limit: Duration) -> Option<u8> {
    let start = Instant::now();
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process_of(hwnd)) };
    if process.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    // Without this answer an earlier no would look like one to our request. So we do not ask yet.
    let before = match for_setup {
        true => query(hwnd, control::QUERY_SETUP_QUIT)?,
        false => 0,
    };
    let name = match for_setup {
        true => control::MSG_QUIT_FOR_SETUP,
        false => control::MSG_QUIT,
    };
    // Without the request its end proves nothing: it may be leaving a parked successor behind.
    if !post(hwnd, name) {
        return None;
    }
    let wait = loop {
        let left = limit.saturating_sub(start.elapsed());
        let step = if for_setup {
            left.min(SETUP_LOOK)
        } else {
            left
        };
        let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), step.as_millis() as u32) };
        if wait == WAIT_OBJECT_0 || step == left {
            break wait;
        }
        // A no to this request, not to an earlier one.
        let denied = |answer: &u64| answer & 1 != 0;
        let now = query(hwnd, control::QUERY_SETUP_QUIT);
        if now.is_some_and(|now| denied(&now) && now != before) {
            return Some(EXIT_STILL_RUNNING);
        }
    };
    match wait {
        // It had already decided on a successor when we asked. Ask that one, too.
        WAIT_OBJECT_0 if SuccessorMark::exists(instance) => None,
        WAIT_OBJECT_0 => Some(0),
        _ => Some(EXIT_STILL_RUNNING),
    }
}

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}
