//! `fasteam.exe`: tray icon, core thread, and the link to the window process.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod account;
mod app;
mod args;
mod content;
mod core_thread;
mod desk;
mod library;
// These two are not joined to the core thread yet: that waits for the merge of Phase 4.
#[allow(dead_code)]
mod play;
#[cfg(feature = "attended")]
mod probe;
mod queue;
#[allow(dead_code)]
mod run_note;
mod settings;
mod sign_in;
mod social;
mod spawn;
mod tray;
mod ui_link;
mod web_link;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::ptr::null;
use std::time::{Duration, Instant};

use fasteam_ipc::{control, CoreState, Snapshot};
use fasteam_log::{log, Proc};
use windows_sys::Win32::Foundation::{HWND, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, OpenProcess, ReleaseMutex, SetThreadDescription,
    WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
    RegisterWindowMessageW, SendMessageTimeoutW, SMTO_NORMAL,
};

use args::Args;
use spawn::{wide, SuccessorMark};

/// Product name, also used in all tray text.
pub const PRODUCT: &str = "fasteam";

const EXIT_FAILED: u8 = 1;
const EXIT_BAD_ARGS: u8 = 2;
const EXIT_STILL_RUNNING: u8 = 3;
/// Another fasteam runs, so the live test was not begun.
#[cfg(feature = "attended")]
const EXIT_NOT_TESTED: u8 = 4;

/// Longer than the slowest end of an old host: its watchdog of 10 s plus its window process.
const START_LIMIT: Duration = Duration::from_secs(15);
const QUIT_LIMIT: Duration = Duration::from_secs(15);
/// A host that is starting or ending does not answer for a moment. We ask again then.
const QUERY_LIMIT_MS: u32 = 500;

fn main() -> ExitCode {
    fasteam_net::keep_heap_out_of_crash_reports();
    // Before the core is loaded. Such a variable can give a browser other arguments.
    let environment = spawn::Environment::without("WEBVIEW2_");
    let Ok(args) = Args::parse(std::env::args_os().skip(1)) else {
        return EXIT_BAD_ARGS.into();
    };
    if args.version {
        return ExitCode::SUCCESS;
    }
    let instance = args.mode().instance();
    fasteam_log::init(Proc::Host, instance.as_deref());
    unsafe { SetThreadDescription(GetCurrentThread(), wide("fs-main").as_ptr()) };

    let mutex = match become_host(&args, instance.as_deref()) {
        Ok(mutex) => mutex,
        #[cfg(feature = "attended")]
        Err(_) if (args.content_test.is_some() || args.social_test.is_some()) && !args.quit => {
            let why = fasteam_log::Code("already-running");
            match args.content_test {
                Some(_) => log!(Warn, "probe.content.stopped", why = why),
                None => log!(Warn, "probe.social.stopped", why = why),
            }
            return EXIT_NOT_TESTED.into();
        }
        Err(code) => return code.into(),
    };
    if args.quit {
        return ExitCode::SUCCESS; // nothing was running
    }
    log!(
        Info,
        "host.start",
        mock = args.mock.is_some(),
        parked = args.parked.is_some()
    );
    match app::run(args, instance, mutex, environment) {
        Ok(()) => {
            log!(Info, "host.end");
            ExitCode::SUCCESS
        }
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Error, "host.start_failed", code = fasteam_log::Os(code));
            EXIT_FAILED.into()
        }
    }
}

/// Owned for as long as this process is the host.
pub struct HostMutex(OwnedHandle);

impl Drop for HostMutex {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

/// Takes the host mutex, or passes the request on to the running host and returns the exit code.
fn become_host(args: &Args, instance: Option<&str>) -> Result<HostMutex, u8> {
    let handle = unsafe { CreateMutexW(null(), 0, wide(control::host_mutex(instance)).as_ptr()) };
    if handle.is_null() {
        return Err(EXIT_FAILED);
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let (limit, timeout_code) = if args.quit {
        (QUIT_LIMIT, EXIT_STILL_RUNNING)
    } else {
        (START_LIMIT, EXIT_FAILED)
    };

    let start = Instant::now();
    let mut wait_ms = 0;
    loop {
        let wait = unsafe { WaitForSingleObject(handle.as_raw_handle(), wait_ms) };
        // Abandoned means that the last host was killed. The mutex is ours then, too.
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            if !(args.quit && SuccessorMark::exists(instance)) {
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
            let code = if args.quit {
                ask_to_quit(hwnd, instance, limit.saturating_sub(start.elapsed()))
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
    let mut answer = 0;
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            RegisterWindowMessageW(wide(control::MSG_QUERY).as_ptr()),
            control::QUERY_SNAPSHOT,
            0,
            SMTO_NORMAL,
            QUERY_LIMIT_MS,
            &mut answer,
        )
    };
    if answered == 0 {
        return None;
    }
    Snapshot::from_bytes((answer as u64).to_le_bytes())
}

/// False if the window is gone or does not take messages from us.
fn post(hwnd: HWND, name: &str) -> bool {
    unsafe { PostMessageW(hwnd, RegisterWindowMessageW(wide(name).as_ptr()), 0, 0) != 0 }
}

/// Waits for the end of the process and returns our exit code. `None` means look again: it was not
/// asked, or it left a successor behind.
fn ask_to_quit(hwnd: HWND, instance: Option<&str>, limit: Duration) -> Option<u8> {
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process_of(hwnd)) };
    if process.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    // Without the request its end proves nothing: it may be leaving a parked successor behind.
    if !post(hwnd, control::MSG_QUIT) {
        return None;
    }
    let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), limit.as_millis() as u32) };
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
