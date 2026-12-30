//! `fasteam.exe`: tray icon, core thread, and the link to the window process.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod args;
mod core_thread;
mod spawn;
mod tray;
mod ui_link;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::ptr::null;
use std::time::{Duration, Instant};

use fasteam_ipc::control;
use fasteam_log::{log, Proc};
use windows_sys::Win32::Foundation::{HWND, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, OpenProcess, ReleaseMutex, SetThreadDescription,
    WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
    RegisterWindowMessageW,
};

use args::Args;
use spawn::wide;

/// Product name, also used in all tray text.
pub const PRODUCT: &str = "fasteam";

const EXIT_FAILED: u8 = 1;
const EXIT_BAD_ARGS: u8 = 2;
const EXIT_STILL_RUNNING: u8 = 3;

const START_LIMIT: Duration = Duration::from_secs(10);
const QUIT_LIMIT: Duration = Duration::from_secs(15);

fn main() -> ExitCode {
    let Ok(args) = Args::parse(std::env::args_os().skip(1)) else {
        return EXIT_BAD_ARGS.into();
    };
    if args.version {
        return ExitCode::SUCCESS;
    }
    let instance = args.mode().instance();
    fasteam_log::init(Proc::Host, instance.as_deref());
    unsafe {
        // Heap memory in a crash report could hold account data.
        WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
        SetThreadDescription(GetCurrentThread(), wide("fs-main").as_ptr());
    }

    let mutex = match become_host(&args, instance.as_deref()) {
        Ok(mutex) => mutex,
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
    match app::run(args, instance, mutex) {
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
            return Ok(HostMutex(handle));
        }
        // The other process may just be starting, or ending, and have no window at the moment.
        if let Some(hwnd) = find_host(instance) {
            if args.quit {
                return Err(ask_to_quit(hwnd, limit.saturating_sub(start.elapsed())));
            }
            if !args.tray {
                ask_to_show(hwnd);
            }
            return Err(0);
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

fn ask_to_show(hwnd: HWND) {
    unsafe {
        // The user started us, so we may bring a window to the front. Pass that right on.
        AllowSetForegroundWindow(process_of(hwnd));
        PostMessageW(
            hwnd,
            RegisterWindowMessageW(wide(control::MSG_SHOW).as_ptr()),
            0,
            0,
        );
    }
}

/// Waits for the end of the process and returns our exit code.
fn ask_to_quit(hwnd: HWND, limit: Duration) -> u8 {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, process_of(hwnd));
        if process.is_null() {
            return 0; // ended just now
        }
        let process = OwnedHandle::from_raw_handle(process);
        PostMessageW(
            hwnd,
            RegisterWindowMessageW(wide(control::MSG_QUIT).as_ptr()),
            0,
            0,
        );
        match WaitForSingleObject(process.as_raw_handle(), limit.as_millis() as u32) {
            WAIT_OBJECT_0 => 0,
            _ => EXIT_STILL_RUNNING,
        }
    }
}

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}
