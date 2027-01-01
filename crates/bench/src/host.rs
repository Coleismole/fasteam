//! Starts hushwisp in a job object and talks to it through the names in `hushwisp_ipc::control`.
//!
//! Only processes started here are ever ended, and only through the job or by `--quit`.

use std::ffi::OsStr;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use hushwisp_ipc::{control, CoreState, ParkReason, Snapshot};
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, POINT, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, GetProcessId, OpenProcess, ProcessPowerThrottling,
    ResumeThread, SetProcessInformation, TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClientRect, GetWindowLongW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, RegisterWindowMessageW, SendMessageTimeoutW, ShowWindowAsync,
    GWL_EXSTYLE, SMTO_ABORTIFHUNG, SW_SHOWMINNOACTIVE, WHEEL_DELTA, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WS_EX_TOOLWINDOW,
};

use crate::sample::Reading;

pub const HOST_EXE: &str = "hushwisp.exe";
pub const UI_EXE: &str = "hushwisp-ui.exe";
pub const WEB_EXE: &str = "hushwisp-web.exe";
pub const SETUP_EXE: &str = "hushwisp-setup.exe";

/// `hushwisp.exe` refuses to be tested in this state.
const EXIT_NOT_TESTED: u32 = 4;
pub const FIRST_PAGE: &str =
    "hushwisp still waits on its first page, or an update is not finished. \
     Start it once without this program, answer the first page, quit it, and measure then";

const START_LIMIT: Duration = Duration::from_secs(15);
/// Longer than the 15 s that `--quit` itself waits.
const QUIT_LIMIT: Duration = Duration::from_secs(20);
const UI_CLOSE_LIMIT: Duration = Duration::from_secs(3);

/// Heights of a row in the two lists, and how far the window library scrolls per line of the wheel.
/// All in logical pixels.
pub const GAME_ROW: u32 = 96;
pub const FRIEND_ROW: u32 = 48;
const LINE_HEIGHT: u32 = 60;
/// Less than the list shows at once, so that no row is jumped over.
const LINES_PER_TURN: u32 = 5;
/// Virtual key, scan code and the bits for a key that is not in the main block.
#[derive(Clone, Copy)]
pub struct Key(usize, isize, isize);

const EXTENDED: isize = 1 << 24;
const CTRL: Key = Key(0x11, 0x1D, 0);
pub const ENTER: Key = Key(0x0D, 0x1C, 0);
pub const TAB: Key = Key(0x09, 0x0F, 0);
pub const HOME: Key = Key(0x24, 0x47, EXTENDED);
pub const DOWN: Key = Key(0x28, 0x50, EXTENDED);

/// The tabs with their shortcuts, Ctrl and a digit.
#[derive(Clone, Copy)]
pub enum Tab {
    Friends = 2,
    Downloads = 3,
    Store = 4,
    About = 6,
    Settings = 7,
}

impl Tab {
    fn key(self) -> Key {
        let digit = self as u8;
        Key(0x30 + usize::from(digit), 0x01 + isize::from(digit), 0)
    }
}

/// Time to load the few covers that one turn brings into view.
const TURN_PAUSE: Duration = Duration::from_millis(40);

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
            // A mock can hold a path. No argument has a quote or ends with a backslash.
            line.push_str(" \"");
            line.push_str(arg);
            line.push('"');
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
    /// The real product may show its user to others, if he has chosen that. Otherwise it must not:
    /// a measurement would bring him online.
    pub announce: bool,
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
    /// Starts `hushwisp.exe --tray` and waits for its window.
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
            return Err("hushwisp is already running".into());
        }

        let job = Job::new(setup.kill_on_close)?;
        let mut args = vec!["--tray".to_owned()];
        args.extend(setup.mock_spec.iter().map(|s| format!("--mock={s}")));
        if setup.mock_spec.is_none() && !setup.announce {
            args.push("--no-announce".to_owned());
        }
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
            Some(_) => {
                return Err(match wait_exit(&host.process, Duration::ZERO) {
                    Some(EXIT_NOT_TESTED) => FIRST_PAGE.into(),
                    Some(code) => format!("the host ended during start with code {code}"),
                    None => "the host ended during start".into(),
                })
            }
            None => return Err("the host window did not appear".into()),
        }
        let mut pid = 0;
        // SAFETY: the window handle may be stale, which only makes the call fail.
        unsafe { GetWindowThreadProcessId(host.window, &mut pid) };
        if !host.pids()?.contains(&pid) {
            return Err("another hushwisp owns the host window".into());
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

    /// 0 no download job, 1 paused or waiting, 2 running.
    pub fn downloads(&self) -> Result<u64, String> {
        self.ask(control::QUERY_DOWNLOADS)
    }

    /// The `SOCIAL_` bits.
    pub fn social(&self) -> Result<usize, String> {
        Ok(self.ask(control::QUERY_SOCIAL)? as usize)
    }

    /// Waits until all of these bits are set, or none of them.
    pub fn wait_social(&self, bits: usize, set: bool, limit: Duration) -> Result<bool, String> {
        let expected = if set { bits } else { 0 };
        let seen = wait_for(limit, || match self.social() {
            Ok(found) => (found & bits == expected).then_some(Ok(())),
            Err(e) => Some(Err(e)),
        });
        seen.transpose().map(|seen| seen.is_some())
    }

    pub fn pid(&self) -> u32 {
        // SAFETY: the handle is open and owned by us.
        unsafe { GetProcessId(self.process.as_raw_handle()) }
    }

    /// Waits until the current window was given the whole library.
    pub fn wait_library(&self, limit: Duration) -> Result<(), String> {
        let sent = wait_for(limit, || match self.ask(control::QUERY_LIBRARY) {
            Ok(0) => None,
            other => Some(other),
        });
        sent.ok_or("the library did not arrive in time")?.map(drop)
    }

    pub fn wait_ready(&self, limit: Duration) -> Result<Snapshot, String> {
        let last = wait_for(limit, || match self.snapshot() {
            Ok(s) if s.state == CoreState::Starting => None,
            other => Some(other),
        });
        match last {
            Some(Ok(s)) if s.state == CoreState::Ready => Ok(s),
            Some(Ok(s)) if s.park == ParkReason::Welcome => Err(FIRST_PAGE.into()),
            Some(Ok(s)) => Err(format!("the core is not ready: {}", describe(&s))),
            Some(Err(e)) => Err(e),
            None => Err("the core did not become ready in time".into()),
        }
    }

    /// Runs `hushwisp.exe` again with the same mock and returns its exit code.
    fn run_again(&self, flag: Option<&str>, limit: Duration) -> Result<u32, String> {
        let mut args: Vec<String> = flag.map(str::to_owned).into_iter().collect();
        args.extend(self.mock_spec.iter().map(|s| format!("--mock={s}")));
        let process = self.job.start(&self.exe, &args)?;
        wait_exit(&process, limit).ok_or_else(|| "a second start did not end".to_owned())
    }

    /// Pid and window of one of our programs, once the window is visible.
    fn window_of(&self, exe: &str) -> Result<Option<(u32, HWND)>, String> {
        let pids = self.pids()?;
        let reading = Reading::take()?;
        let is_it = |pid: u32| {
            pids.contains(&pid)
                && reading
                    .by_pid(pid)
                    .is_some_and(|p| p.name.eq_ignore_ascii_case(exe))
        };
        Ok(visible_windows().into_iter().find(|&(pid, _)| is_it(pid)))
    }

    fn ui_window(&self) -> Result<Option<(u32, HWND)>, String> {
        self.window_of(UI_EXE)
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

    /// Id of the UI process that owns the window.
    pub fn ui_pid(&self) -> Result<u32, String> {
        Ok(self.ui_window()?.ok_or("there is no window")?.0)
    }

    /// Turns the mouse wheel over the list until `rows` rows have passed. The real mouse stays
    /// where it is.
    pub fn scroll_list(&self, rows: u32, height: u32) -> Result<(), String> {
        let (_, window) = self.ui_window()?.ok_or("there is no window to scroll")?;
        let turns = (rows * height).div_ceil(LINES_PER_TURN * LINE_HEIGHT);
        let point = |x: i32, y: i32| ((y as u16 as u32) << 16 | x as u16 as u32) as LPARAM;
        for _ in 0..turns {
            // SAFETY: the messages carry no pointers, the structures outlive their calls, and a
            // stale window only makes the calls fail.
            let alive = unsafe {
                let mut area: RECT = zeroed();
                GetClientRect(window, &mut area);
                let (x, y) = (area.right / 2, area.bottom * 3 / 4);
                let mut on_screen = POINT { x, y };
                ClientToScreen(window, &mut on_screen);
                PostMessageW(window, WM_MOUSEMOVE, 0, point(x, y));
                let down = -(LINES_PER_TURN as i32 * WHEEL_DELTA as i32);
                let wheel = (down as u16 as usize) << 16;
                PostMessageW(
                    window,
                    WM_MOUSEWHEEL,
                    wheel,
                    point(on_screen.x, on_screen.y),
                );
                // Does not return before the window has time for us, so no messages pile up.
                let mut answer = 0;
                SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 5000, &mut answer)
            };
            if alive == 0 {
                return Err("the window does not answer".into());
            }
            std::thread::sleep(TURN_PAUSE);
        }
        Ok(())
    }

    /// With its shortcut. The real keyboard stays as it is.
    pub fn open_tab(&self, tab: Tab) -> Result<(), String> {
        self.press(&[CTRL, tab.key()])
    }

    /// All keys go down one after the other and up again in the other order.
    pub fn press(&self, keys: &[Key]) -> Result<(), String> {
        let (_, window) = self.ui_window()?.ok_or("there is no window for the keys")?;
        press(window, keys)
    }

    /// Waits for the window with Steam's pages.
    pub fn wait_web(&self) -> Result<(), String> {
        wait_for(START_LIMIT, || self.window_of(WEB_EXE).transpose())
            .ok_or("the web window did not appear")?
            .map(drop)
    }

    /// Closes that window as a user would, and waits for the program to end.
    pub fn close_web(&self) -> Result<(), String> {
        let window = self.window_of(WEB_EXE)?;
        close(window.ok_or("there is no web window to close")?, "web")
    }

    /// Everything that belongs to us beside the host and its window.
    pub fn strangers(&self) -> Result<usize, String> {
        let pids = self.pids()?;
        let known = |name: &str| {
            [HOST_EXE, UI_EXE]
                .iter()
                .any(|k| name.eq_ignore_ascii_case(k))
        };
        let reading = Reading::take()?;
        let group = reading.only(&pids);
        Ok(group.iter().filter(|p| !known(&p.name)).count())
    }

    pub fn minimise_ui(&self) -> Result<(), String> {
        let (_, window) = self.ui_window()?.ok_or("there is no window to minimise")?;
        minimise(window)
    }

    /// Tells Windows not to give the host the faster timer that another part of it asks for.
    pub fn ignore_timer_resolution(&self) -> Result<(), String> {
        ignore_timer_resolution(self.process.as_raw_handle())
    }

    /// Closes the window as a user would and waits for the UI process to end.
    pub fn close_ui(&self) -> Result<(), String> {
        close(
            self.ui_window()?.ok_or("there is no window to close")?,
            "UI",
        )
    }

    /// `hushwisp.exe --quit` must return 0 and the host must be gone.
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

fn close((pid, window): (u32, HWND), name: &str) -> Result<(), String> {
    // SAFETY: the handle is checked and owned; the message has no pointers.
    let process = unsafe {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let handle = OpenProcess(access, 0, pid);
        if handle.is_null() {
            return Err(format!("cannot open the {name} process"));
        }
        PostMessageW(window, WM_CLOSE, 0, 0);
        OwnedHandle::from_raw_handle(handle)
    };
    match wait_exit(&process, UI_CLOSE_LIMIT) {
        Some(_) => Ok(()),
        None => Err(format!("the {name} process did not end within 3 s")),
    }
}

fn press(window: HWND, keys: &[Key]) -> Result<(), String> {
    // Bits 30 and 31 say that the key was down and goes up.
    const UP: isize = 0xC000_0000;
    let down = keys.iter().map(|key| (WM_KEYDOWN, key, 0));
    let up = keys.iter().rev().map(|key| (WM_KEYUP, key, UP));
    for (message, &Key(key, scan, extended), bits) in down.chain(up) {
        // SAFETY: the message carries no pointer; a stale window only makes the call fail.
        if unsafe { PostMessageW(window, message, key, 1 | scan << 16 | extended | bits) } == 0 {
            return Err("the window takes no keys".into());
        }
    }
    Ok(())
}

fn minimise(window: HWND) -> Result<(), String> {
    // SAFETY: plain calls; a stale window only makes them fail.
    unsafe {
        ShowWindowAsync(window, SW_SHOWMINNOACTIVE);
        wait_for(Duration::from_secs(5), || {
            (IsIconic(window) != 0).then_some(())
        })
        .ok_or("the window did not minimise".into())
    }
}

fn ignore_timer_resolution(process: HANDLE) -> Result<(), String> {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    };
    // SAFETY: the structure outlives the call and its size is passed.
    let ok = unsafe {
        SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
    match ok {
        0 => Err("cannot set the timer flag of the host".into()),
        _ => Ok(()),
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
    fn a_window_of_another_thread_is_minimised() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let (send, receive) = std::sync::mpsc::channel();
        let owner = std::thread::spawn(move || {
            let class = wide("STATIC");
            // SAFETY: a system class; strings and structures outlive the calls that use them.
            unsafe {
                let window = CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    null(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    0,
                    0,
                    200,
                    100,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                send.send(window as usize).unwrap();
                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 && msg.message != WM_APP {
                    DispatchMessageW(&msg);
                }
                DestroyWindow(window);
            }
        });
        let window = receive.recv().unwrap() as HWND;
        // SAFETY: plain calls on a window that still exists.
        let before = unsafe { IsIconic(window) };
        let done = minimise(window);
        unsafe { PostMessageW(window, WM_APP, 0, 0) };
        owner.join().unwrap();
        assert_eq!((before, done), (0, Ok(())));
    }

    #[test]
    fn the_timer_flag_reaches_another_process() {
        use windows_sys::Win32::System::Threading::GetProcessInformation;
        let mut shell = std::process::Command::new("cmd.exe")
            .arg("/q")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let done = ignore_timer_resolution(shell.as_raw_handle());
        // SAFETY: the structure is plain data and its size is passed.
        let mask = unsafe {
            let mut state: PROCESS_POWER_THROTTLING_STATE = zeroed();
            state.Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION;
            GetProcessInformation(
                shell.as_raw_handle(),
                ProcessPowerThrottling,
                (&raw mut state).cast(),
                size_of_val(&state) as u32,
            );
            state.StateMask
        };
        drop(shell.stdin.take()); // end of input ends the shell
        shell.wait().unwrap();
        assert_eq!(done, Ok(()));
        assert_eq!(mask, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION);
    }

    #[test]
    fn instance_follows_the_id() {
        assert_eq!(instance_of("id=a1,games=1").unwrap(), "mock-a1");
        assert!(instance_of("games=1").is_err());
    }
}
