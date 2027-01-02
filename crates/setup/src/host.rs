//! Asking a running hushwisp to end, keeping others from starting, and starting the new one.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;
use std::time::{Duration, Instant};

use hushwisp_ipc::{control, CoreState, ParkReason, Snapshot};
use hushwisp_log::{log, Count, Os};
use windows_sys::Win32::Foundation::{HWND, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateProcessW, GetExitCodeProcess, OpenEventW, OpenMutexW, OpenProcess,
    QueryFullProcessImageNameW, ReleaseMutex, TerminateProcess, WaitForSingleObject,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    STARTUPINFOW, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, RegisterWindowMessageW, SendMessageTimeoutW, SMTO_NORMAL,
};

use crate::args::Then;
use crate::files;
use crate::hook;
use crate::place::Place;
use crate::wide::wide;
use crate::End;

const VERSION_LIMIT: Duration = Duration::from_secs(20);
/// hushwisp itself gives up after 15 s.
const QUIT_LIMIT: Duration = Duration::from_secs(60);
const REPAIR_LIMIT: Duration = Duration::from_secs(20);
pub const MUTEX_LIMIT: Duration = Duration::from_secs(15);
const ANSWER_LIMIT: Duration = Duration::from_secs(20);

pub struct Process(OwnedHandle);

impl Process {
    /// Starts a program with an absolute path. It inherits no handle and works in our folder, which
    /// is System32.
    pub fn start(program: &Path, args: &[String]) -> io::Result<Process> {
        let mut line = std::ffi::OsString::from("\"");
        line.push(program);
        line.push("\"");
        for arg in args {
            // All arguments are ours and need no quotes.
            line.push(" ");
            line.push(arg);
        }
        let mut line = wide(line);
        files::when_unlocked(|| unsafe {
            let mut info: STARTUPINFOW = zeroed();
            info.cb = size_of::<STARTUPINFOW>() as u32;
            let mut out: PROCESS_INFORMATION = zeroed();
            let ok = CreateProcessW(
                wide(program).as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                0,
                null(),
                null(),
                &info,
                &mut out,
            );
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            drop(OwnedHandle::from_raw_handle(out.hThread));
            Ok(Process(OwnedHandle::from_raw_handle(out.hProcess)))
        })
    }

    /// The exit code, or `None` if it still runs.
    pub fn wait(&self, limit: Duration) -> Option<u32> {
        let handle = self.0.as_raw_handle();
        unsafe {
            if WaitForSingleObject(handle, limit.as_millis() as u32) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 1;
            GetExitCodeProcess(handle, &mut code);
            Some(code)
        }
    }

    fn end(&self) {
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
        self.wait(Duration::from_secs(5));
    }
}

/// Whether Windows lets this program run, and it is whole enough to say so.
pub fn runs(program: &Path) -> bool {
    match Process::start(program, &["--version".into()]) {
        Ok(process) => {
            let code = process.wait(hook::limit("LIMIT_MS", VERSION_LIMIT));
            if code.is_none() {
                process.end();
            }
            if code != Some(0) {
                log!(Warn, "setup.version_failed", code = Os(code.unwrap_or(0)));
            }
            code == Some(0)
        }
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Warn, "setup.start_refused", code = Os(code));
            false
        }
    }
}

/// What ran before we closed it.
pub struct Was {
    /// The value of `--parked` that brings it back like that.
    parked: Option<String>,
}

fn find(place: &Place) -> Option<HWND> {
    let class = wide(control::window_class(place.instance.as_deref()));
    let hwnd = unsafe { FindWindowW(class.as_ptr(), null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

fn ask(place: &Place) -> Option<Snapshot> {
    let hwnd = find(place)?;
    let mut answer = 0;
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            RegisterWindowMessageW(wide(control::MSG_QUERY).as_ptr()),
            control::QUERY_SNAPSHOT,
            0,
            SMTO_NORMAL,
            500,
            &mut answer,
        )
    };
    if answered == 0 {
        return None;
    }
    Snapshot::from_bytes((answer as u64).to_le_bytes())
}

pub fn answers(place: &Place) -> bool {
    ask(place).is_some()
}

fn look(place: &Place) -> Option<Was> {
    if let Some(state) = ask(place) {
        let parked = state.state == CoreState::Parked && state.park != ParkReason::None;
        return Some(Was {
            parked: parked.then(|| format!("{}:{}", state.park.code(), state.detail)),
        });
    }
    // One that is starting or ending has no window for a moment, but its mutex exists.
    let name = wide(control::host_mutex(place.instance.as_deref()));
    let mutex = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if mutex.is_null() {
        return None;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(mutex) });
    Some(Was { parked: None })
}

fn successor_starts(place: &Place) -> bool {
    let name = wide(control::successor_event(place.instance.as_deref()));
    let event = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if event.is_null() {
        return false;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(event) });
    true
}

/// The mutex of a running host. While we hold it no hushwisp opens a core. It belongs to the thread
/// that took it.
pub struct Held(OwnedHandle);

impl Held {
    pub fn take(place: &Place, limit: Duration) -> Option<Held> {
        let name = wide(control::host_mutex(place.instance.as_deref()));
        unsafe {
            let handle = CreateMutexW(null(), 0, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            let handle = OwnedHandle::from_raw_handle(handle);
            // Abandoned: the last host was killed. It is ours then, too.
            match WaitForSingleObject(handle.as_raw_handle(), limit.as_millis() as u32) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Held(handle)),
                _ => None,
            }
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn with_mock(place: &Place, args: &[&str]) -> Vec<String> {
    let mock = place.mock_arg().map(|id| format!("--mock=id={id}"));
    args.iter().map(|arg| arg.to_string()).chain(mock).collect()
}

/// Asks a running hushwisp to end, through the first of these programs that works, and keeps the next
/// one from starting. `repair`: also let it tidy up after an earlier crash.
pub fn quit(place: &Place, programs: &[&Path], repair: bool) -> Result<(Option<Was>, Held), End> {
    let was = look(place);
    let mut limit = Duration::from_secs(1);
    if let Some(program) = programs.iter().find(|program| runs(program)) {
        let args = with_mock(place, &["--quit-for-setup"]);
        let process = Process::start(program, &args).map_err(|_| End::Failed)?;
        // It must not be ended: a game may be running.
        let code = process.wait(hook::limit("LIMIT_MS", QUIT_LIMIT));
        if code != Some(0) {
            log!(Warn, "setup.quit_denied", code = Os(code.unwrap_or(0)));
            return Err(End::NotClosed);
        }
        if repair {
            let args = with_mock(place, &["--repair"]);
            let code = Process::start(program, &args).map(|p| p.wait(REPAIR_LIMIT));
            log!(Info, "setup.repair", ok = matches!(code, Ok(Some(0))));
        }
        limit = MUTEX_LIMIT;
    }
    let held = Held::take(place, limit).ok_or(End::NotClosed)?;
    Ok((was, held))
}

/// Arguments of hushwisp. `then`: an order. Without one, what ran before comes back without a window.
pub fn arguments(place: &Place, then: Option<Then>, was: Option<&Was>) -> Option<Vec<String>> {
    let parked = was.and_then(|was| was.parked.clone());
    let then = match (then, was) {
        (Some(then), _) => then,
        (None, Some(_)) => Then::Tray,
        (None, None) => return None,
    };
    let parked = match then {
        // If it cannot be seen any more, any reason will do: only Resume opens the core.
        Then::Parked => Some(parked.unwrap_or_else(|| ParkReason::Busy.code().to_owned())),
        _ => parked,
    };
    let parked = parked.map(|reason| format!("--parked={reason}"));
    let mut args = Vec::new();
    if then != Then::Window {
        args.push("--tray");
    }
    args.extend(parked.as_deref());
    Some(with_mock(place, &args))
}

/// Starts the new version and waits until it answers.
pub fn start_and_wait(place: &Place, args: &[String]) -> bool {
    let process = match Process::start(&place.host(), args) {
        Ok(process) => process,
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Error, "setup.start_refused", code = Os(code));
            return false;
        }
    };
    let start = Instant::now();
    let mut good = false;
    while !good && start.elapsed() < hook::limit("LIMIT_MS", ANSWER_LIMIT) {
        // The answer counts, not the process: it may have given way to Steam and left a successor.
        good = ask(place).is_some();
        if !good && process.wait(Duration::from_millis(50)).is_some() {
            good = ask(place).is_some();
            if !good && !successor_starts(place) && look(place).is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if !good {
        process.end();
        end_successors(place);
    }
    log!(
        Info,
        "setup.answer",
        ok = good,
        ms = hushwisp_log::Ms(start.elapsed().as_millis() as u32)
    );
    good
}

/// Ends what the new version left behind: programs of this session that run from our folder. Nothing
/// ran from there when we started it, as we held the mutex.
fn end_successors(place: &Place) {
    let Ok(folder) = place.programs.canonicalize() else {
        return;
    };
    let session = |pid| {
        let mut session = 0;
        let ok = unsafe { ProcessIdToSessionId(pid, &mut session) };
        (ok != 0).then_some(session)
    };
    let ours = session(std::process::id());
    let mut ended = 0;
    for pid in processes() {
        if pid == std::process::id() || session(pid) != ours {
            continue;
        }
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            continue;
        }
        let process = Process(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut path = vec![0u16; 1024];
        let mut len = path.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) };
        if ok == 0 {
            continue;
        }
        let path = unsafe { crate::wide::from_wide_ptr(path.as_ptr()) };
        let inside = Path::new(&path).canonicalize();
        if inside.is_ok_and(|path| path.parent() == Some(&folder)) {
            process.end();
            ended += 1;
        }
    }
    log!(Info, "setup.ended", count = Count(ended));
}

fn processes() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return pids;
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while more != 0 {
            pids.push(entry.th32ProcessID);
            more = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
    }
    pids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_back() {
        let place = Place::new(Some("x")).unwrap();
        let args = |then, was: Option<Option<&str>>| {
            let was = was.map(|parked| Was {
                parked: parked.map(str::to_owned),
            });
            arguments(&place, then, was.as_ref()).map(|args| args.join(" "))
        };
        let steam = Some(Some("stock-steam:0"));
        assert_eq!(args(None, None), None);
        for (then, was, expected) in [
            (None, Some(None), "--tray --mock=id=x"),
            (None, steam, "--tray --parked=stock-steam:0 --mock=id=x"),
            (Some(Then::Window), None, "--mock=id=x"),
            (
                Some(Then::Window),
                steam,
                "--parked=stock-steam:0 --mock=id=x",
            ),
            (Some(Then::Tray), None, "--tray --mock=id=x"),
            (
                Some(Then::Parked),
                steam,
                "--tray --parked=stock-steam:0 --mock=id=x",
            ),
            (Some(Then::Parked), None, "--tray --parked=busy --mock=id=x"),
        ] {
            assert_eq!(args(then, was).as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_program_that_cannot_run_is_found() {
        assert!(!runs(Path::new(r"C:\no\such.exe")));
        assert!(!runs(Path::new(file!())));
    }
}
