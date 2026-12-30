//! Starts fasteam in a job object and talks to it through the names in `fasteam_ipc::control`.
//!
//! Only processes started here are ever ended, and only through the job or by `--quit`.

use std::ffi::OsStr;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use fasteam_ipc::{control, CoreState, Snapshot};
use windows_sys::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, OpenProcess, ResumeThread, TerminateProcess,
    WaitForSingleObject, CREATE_SUSPENDED, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, RegisterWindowMessageW, SendMessageTimeoutW, GWL_EXSTYLE, SMTO_ABORTIFHUNG,
    WM_CLOSE, WS_EX_TOOLWINDOW,
};

use crate::sample::Reading;

pub const HOST_EXE: &str = "fasteam.exe";
pub const UI_EXE: &str = "fasteam-ui.exe";

const START_LIMIT: Duration = Duration::from_secs(15);
/// Longer than the 15 s that `--quit` itself waits.
const QUIT_LIMIT: Duration = Duration::from_secs(20);
const UI_CLOSE_LIMIT: Duration = Duration::from_secs(3);

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Polls every 50 ms. `None` when the time is over.
pub fn wait_for<T>(limit: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + limit;
    loop {
        if let Some(found) = probe() {
            return Some(found);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_exit(process: &OwnedHandle, limit: Duration) -> Option<u32> {
    // SAFETY: the handle is open and owned by the caller.
    unsafe {
        let ms = limit.as_millis() as u32;
        if WaitForSingleObject(process.as_raw_handle(), ms) != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0;
        (GetExitCodeProcess(process.as_raw_handle(), &mut code) != 0).then_some(code)
    }
}

struct Job(OwnedHandle);

impl Job {
    fn new(kill_on_close: bool) -> Result<Job, String> {
        // SAFETY: a new unnamed job; the limit structure is plain data with its size passed.
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            if handle.is_null() {
                return Err("cannot create a job object".into());
            }
            let job = Job(OwnedHandle::from_raw_handle(handle));
            if kill_on_close {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
                let class = JobObjectExtendedLimitInformation;
                if SetInformationJobObject(handle, class, (&raw const info).cast(), size) == 0 {
                    return Err("cannot set the job limits".into());
                }
            }
            Ok(job)
        }
    }

    /// Starts the program suspended, so that its first instruction already runs inside the job.
    fn start(&self, exe: &Path, args: &[String]) -> Result<OwnedHandle, String> {
        let mut line = format!("\"{}\"", exe.display());
        for arg in args {
            line.push(' ');
            line.push_str(arg);
        }
        let mut line = wide(line);
        let app = wide(exe);
        // SAFETY: all pointers outlive the calls; both returned handles are owned right away.
        unsafe {
            let mut startup: STARTUPINFOW = zeroed();
            startup.cb = size_of::<STARTUPINFOW>() as u32;
            let mut info = zeroed();
            let ok = CreateProcessW(
                app.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_SUSPENDED,
                null(),
                null(),
                &startup,
                &mut info,
            );
            if ok == 0 {
                let e = std::io::Error::last_os_error().raw_os_error();
                return Err(format!("cannot start {HOST_EXE}: error {e:?}"));
            }
            let process = OwnedHandle::from_raw_handle(info.hProcess);
            let thread = OwnedHandle::from_raw_handle(info.hThread);
            if AssignProcessToJobObject(self.0.as_raw_handle(), info.hProcess) == 0
                || ResumeThread(thread.as_raw_handle()) == u32::MAX
            {
                TerminateProcess(info.hProcess, 1);
                return Err("cannot put the process into the job".into());
            }
            Ok(process)
        }
    }

    fn pids(&self) -> Result<Vec<u32>, String> {
        // JOBOBJECT_BASIC_PROCESS_ID_LIST: two u32 counts, then pointer-sized ids.
        let mut list = [0usize; 513];
        // SAFETY: the buffer is writable, aligned and its size is passed.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size_of_val(&list) as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err("cannot list the job".into());
        }
        let count = list[0] >> 32;
        Ok(list[1..=count].iter().map(|&pid| pid as u32).collect())
    }
}

pub struct Setup<'a> {
    pub dir: &'a Path,
    /// `None` starts the real product.
    pub mock_spec: Option<String>,
    /// Must be false for the real core: a hard stop could leave Steam's registry values wrong.
    pub kill_on_close: bool,
}

pub struct Host {
    exe: PathBuf,
    mock_spec: Option<String>,
    kill_on_close: bool,
    job: Job,
    process: OwnedHandle,
    window: HWND,
    query: u32,
    stopped: bool,
}

/// The two wait counters of the host: fs-main and fs-core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wakes {
    pub main: u32,
    pub core: u32,
}

impl Wakes {
    /// Wakes since `before`, without the one that this second query caused itself.
    pub fn since(self, before: Wakes) -> u32 {
        self.main
            .wrapping_sub(before.main)
            .saturating_sub(1)
            .saturating_add(self.core.wrapping_sub(before.core))
    }
}

impl Host {
    /// Starts `fasteam.exe --tray` and waits for its window.
    pub fn start(setup: Setup) -> Result<Host, String> {
        let exe = std::path::absolute(setup.dir.join(HOST_EXE)).map_err(|e| e.to_string())?;
        if !exe.is_file() {
            return Err(format!("{HOST_EXE} is not in the given folder"));
        }
        let instance = setup.mock_spec.as_deref().map(instance_of).transpose()?;
        let class = wide(control::window_class(instance.as_deref()));
        // SAFETY: the class name is a terminated string.
        let find = || unsafe { FindWindowW(class.as_ptr(), null()) };
        if !find().is_null() {
            return Err("fasteam is already running".into());
        }

        let job = Job::new(setup.kill_on_close)?;
        let mut args = vec!["--tray".to_owned()];
        args.extend(setup.mock_spec.iter().map(|s| format!("--mock={s}")));
        let process = job.start(&exe, &args)?;
        let name = wide(control::MSG_QUERY);
        let mut host = Host {
            exe,
            mock_spec: setup.mock_spec,
            kill_on_close: setup.kill_on_close,
            job,
            process,
            window: null_mut(),
            // SAFETY: a terminated string.
            query: unsafe { RegisterWindowMessageW(name.as_ptr()) },
            stopped: false,
        };
        let window = wait_for(START_LIMIT, || {
            let w = find();
            (!w.is_null() || wait_exit(&host.process, Duration::ZERO).is_some()).then_some(w)
        });
        match window {
            Some(w) if !w.is_null() => host.window = w,
            Some(_) => return Err("the host ended during start".into()),
            None => return Err("the host window did not appear".into()),
        }
        let mut pid = 0;
        // SAFETY: the window handle may be stale, which only makes the call fail.
        unsafe { GetWindowThreadProcessId(host.window, &mut pid) };
        if !host.pids()?.contains(&pid) {
            return Err("another fasteam owns the host window".into());
        }
        Ok(host)
    }

    pub fn pids(&self) -> Result<Vec<u32>, String> {
        self.job.pids()
    }

    fn ask(&self, what: usize) -> Result<u64, String> {
        let mut answer = 0;
        // SAFETY: the answer pointer is valid; a stale window only makes the call fail.
        let ok = unsafe {
            SendMessageTimeoutW(
                self.window,
                self.query,
                what,
                0,
                SMTO_ABORTIFHUNG,
                2000,
                &mut answer,
            )
        };
        if ok == 0 {
            return Err("the host does not answer".into());
        }
        Ok(answer as u64)
    }

    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let raw = self.ask(control::QUERY_SNAPSHOT)?;
        Snapshot::from_bytes(raw.to_le_bytes()).ok_or("the host sent a bad snapshot".into())
    }

    pub fn wakes(&self) -> Result<Wakes, String> {
        let raw = self.ask(control::QUERY_WAKES)?;
        Ok(Wakes {
            main: (raw >> 32) as u32,
            core: raw as u32,
        })
    }

    pub fn wait_ready(&self, limit: Duration) -> Result<Snapshot, String> {
        let last = wait_for(limit, || match self.snapshot() {
            Ok(s) if s.state == CoreState::Starting => None,
            other => Some(other),
        });
        match last {
            Some(Ok(s)) if s.state == CoreState::Ready => Ok(s),
            Some(Ok(s)) => Err(format!("the core is not ready: {}", describe(&s))),
            Some(Err(e)) => Err(e),
            None => Err("the core did not become ready in time".into()),
        }
    }

    /// Runs `fasteam.exe` again with the same mock and returns its exit code.
    fn run_again(&self, flag: Option<&str>, limit: Duration) -> Result<u32, String> {
        let mut args: Vec<String> = flag.map(str::to_owned).into_iter().collect();
        args.extend(self.mock_spec.iter().map(|s| format!("--mock={s}")));
        let process = self.job.start(&self.exe, &args)?;
        wait_exit(&process, limit).ok_or_else(|| "a second start did not end".to_owned())
    }

    /// Pid and window of the UI process, once the window is visible.
    fn ui_window(&self) -> Result<Option<(u32, HWND)>, String> {
        let pids = self.pids()?;
        let reading = Reading::take()?;
        let is_ui = |pid: u32| {
            pids.contains(&pid)
                && reading
                    .by_pid(pid)
                    .is_some_and(|p| p.name.eq_ignore_ascii_case(UI_EXE))
        };
        Ok(visible_windows().into_iter().find(|&(pid, _)| is_ui(pid)))
    }

    pub fn open_ui(&self) -> Result<(), String> {
        match self.run_again(None, START_LIMIT)? {
            0 => {}
            code => return Err(format!("the second start ended with code {code}")),
        }
        wait_for(START_LIMIT, || self.ui_window().transpose())
            .ok_or("the window did not appear")?
            .map(|_| ())
    }

    /// Closes the window as a user would and waits for the UI process to end.
    pub fn close_ui(&self) -> Result<(), String> {
        let (pid, window) = self.ui_window()?.ok_or("there is no window to close")?;
        // SAFETY: the handle is checked and owned; the message has no pointers.
        let process = unsafe {
            let handle = OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if handle.is_null() {
                return Err("cannot open the UI process".into());
            }
            PostMessageW(window, WM_CLOSE, 0, 0);
            OwnedHandle::from_raw_handle(handle)
        };
        wait_exit(&process, UI_CLOSE_LIMIT)
            .map(|_| ())
            .ok_or("the UI process did not end within 3 s".into())
    }

    /// `fasteam.exe --quit` must return 0 and the host must be gone.
    pub fn quit(&mut self) -> Result<(), String> {
        self.stopped = true; // asked once, whatever comes out of it
        let code = self.run_again(Some("--quit"), QUIT_LIMIT)?;
        if code != 0 {
            return Err(format!("--quit ended with code {code}"));
        }
        match wait_exit(&self.process, Duration::from_secs(5)) {
            Some(0) => Ok(()),
            Some(code) => Err(format!("the host ended with code {code}")),
            None => Err("the host still runs after --quit".into()),
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // The job of a real run does not kill, so a failed run must still ask the host to leave.
        if !self.stopped && !self.kill_on_close {
            if let Err(e) = self.quit() {
                eprintln!("cleanup: {e}");
            }
        }
    }
}

pub fn describe(s: &Snapshot) -> String {
    format!("{}/{} ({})", s.state.code(), s.park.code(), s.detail)
}

/// "id=x,games=1" gives "mock-x", as the host does.
fn instance_of(spec: &str) -> Result<String, String> {
    spec.split(',')
        .find_map(|part| part.strip_prefix("id="))
        .map(|id| format!("mock-{id}"))
        .ok_or("the mock needs an id".into())
}

/// Windows with a place on the taskbar. The window library also keeps a "visible" helper window that
/// nobody sees, which is marked as a tool window.
fn visible_windows() -> Vec<(u32, HWND)> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the vector below, which outlives EnumWindows.
        let list = unsafe { &mut *(list as *mut Vec<(u32, HWND)>) };
        let mut pid = 0;
        // SAFETY: `window` comes from the system.
        unsafe {
            let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if IsWindowVisible(window) != 0 && style & WS_EX_TOOLWINDOW == 0 {
                GetWindowThreadProcessId(window, &mut pid);
                list.push((pid, window));
            }
        }
        1
    }
    let mut list: Vec<(u32, HWND)> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe { EnumWindows(Some(collect), &raw mut list as LPARAM) };
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_difference_ignores_the_query_and_wraps() {
        let w = |main, core| Wakes { main, core };
        assert_eq!(w(6, 30).since(w(5, 10)), 20);
        assert_eq!(w(8, 30).since(w(5, 10)), 22);
        assert_eq!(w(0, 4).since(w(u32::MAX, u32::MAX - 5)), 10);
    }

    #[test]
    fn instance_follows_the_id() {
        assert_eq!(instance_of("id=a1,games=1").unwrap(), "mock-a1");
        assert!(instance_of("games=1").is_err());
    }
}
