//! Runs `fasteam.exe` with a mock core, away from everything the user sees or owns.
//!
//! - All windows are on a hidden desktop, so nothing pops up or takes the focus.
//! - Logs go to the target folder, the registry key is below `Software\fasteam-mock`.
//! - A job object ends every process we started, even if a test panics.
#![allow(dead_code)] // each test program uses a part of this
#![allow(clippy::print_stderr)] // logs of a failed test

pub mod web;
pub mod window;

use std::ffi::OsStr;
use std::fs;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use fasteam_ipc::{control, CoreState, ParkReason, Snapshot};
use windows_sys::core::BOOL;
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HWND, INVALID_HANDLE_VALUE, LPARAM, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ErrorReporting::WerGetFlags;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_PRIVATE, PAGE_GUARD, PAGE_NOACCESS,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop, HDESK};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, GetProcessHandleCount, GetProcessTimes, OpenProcess,
    ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROCESS_VM_READ, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, RegisterWindowMessageW, SendMessageTimeoutW, SMTO_NORMAL, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_KEYDOWN, WM_KEYUP,
};

pub const EXE: &str = env!("CARGO_BIN_EXE_fasteam");
pub const LONG: Duration = Duration::from_secs(20);

/// Menu commands of the tray icon.
pub const MENU_RESUME: usize = 2;
pub const MENU_QUIT: usize = 3;

const GENERIC_ALL: u32 = 0x1000_0000;
/// Everybody, also the parts of a browser that have given up their rights. Without it a test that
/// runs as administrator, as on GitHub, makes a desktop on which no browser can start.
const DESKTOP_RIGHTS: &str = "D:(A;;GA;;;WD)(A;;GA;;;RC)(A;;GA;;;AC)S:(ML;;NW;;;LW)";

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

struct Env {
    desktop_name: String,
    desktop: isize,
    job: OwnedHandle,
    folder: PathBuf,
}

/// Once per test program. Also moves the calling thread to the hidden desktop.
fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    let env = ENV.get_or_init(|| unsafe {
        let pid = std::process::id();
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("host-{pid}"));
        fs::create_dir_all(&folder).unwrap();
        // Inherited by every process below, for the logs.
        std::env::set_var("LOCALAPPDATA", &folder);

        let desktop_name = format!("fasteam-test-{pid}");
        let mut rights = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..zeroed()
        };
        let read = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(DESKTOP_RIGHTS).as_ptr(),
            SDDL_REVISION_1,
            &mut rights.lpSecurityDescriptor,
            null_mut(),
        );
        assert!(read != 0, "{}", std::io::Error::last_os_error());
        let desktop = CreateDesktopW(
            wide(&desktop_name).as_ptr(),
            null(),
            null(),
            0,
            GENERIC_ALL,
            &rights,
        );
        assert!(!desktop.is_null(), "{}", std::io::Error::last_os_error());

        let job = CreateJobObjectW(null(), null());
        assert!(!job.is_null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        assert!(set != 0);
        Env {
            desktop_name,
            desktop: desktop as isize,
            job: OwnedHandle::from_raw_handle(job),
            folder,
        }
    });
    let moved = unsafe { SetThreadDesktop(env.desktop as HDESK) };
    assert!(moved != 0, "{}", std::io::Error::last_os_error());
    env
}

pub fn folder() -> &'static Path {
    &env().folder
}

pub fn holds(data: &[u8], text: &[u8]) -> bool {
    data.windows(text.len()).any(|part| part == text)
}

#[track_caller]
pub fn wait_for<T>(what: &str, limit: Duration, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(start.elapsed() < limit, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A process that this test started, directly or not.
pub struct Proc {
    handle: OwnedHandle,
    pub pid: u32,
}

impl Proc {
    pub fn open(pid: u32) -> Option<Self> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then(|| Self {
            handle: unsafe { OwnedHandle::from_raw_handle(handle) },
            pid,
        })
    }

    pub fn start(exe: &Path, args: &[&str]) -> Self {
        let env = env();
        let line = args.iter().fold("test".to_owned(), |mut line, arg| {
            assert!(!arg.contains([' ', '"']));
            line.push(' ');
            line.push_str(arg);
            line
        });
        let mut line = wide(line);
        let mut desktop = wide(&env.desktop_name);
        unsafe {
            let mut info: STARTUPINFOW = zeroed();
            info.cb = size_of::<STARTUPINFOW>() as u32;
            info.lpDesktop = desktop.as_mut_ptr();
            let mut out: PROCESS_INFORMATION = zeroed();
            let ok = CreateProcessW(
                wide(exe).as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_SUSPENDED,
                null(),
                null(),
                &info,
                &mut out,
            );
            assert!(ok != 0, "{}", std::io::Error::last_os_error());
            // Before it runs, so that its children are in the job as well.
            let assigned = AssignProcessToJobObject(env.job.as_raw_handle(), out.hProcess);
            if assigned == 0 {
                TerminateProcess(out.hProcess, 1);
                panic!("job: {}", std::io::Error::last_os_error());
            }
            ResumeThread(out.hThread);
            CloseHandle(out.hThread);
            Self {
                handle: OwnedHandle::from_raw_handle(out.hProcess),
                pid: out.dwProcessId,
            }
        }
    }

    pub fn exit_code(&self, limit: Duration) -> Option<u32> {
        unsafe {
            let handle = self.handle.as_raw_handle();
            let mut code = 0;
            let ended = WaitForSingleObject(handle, limit.as_millis() as u32) == 0;
            (ended && GetExitCodeProcess(handle, &mut code) != 0).then_some(code)
        }
    }

    pub fn alive(&self) -> bool {
        self.exit_code(Duration::ZERO).is_none()
    }

    pub fn kill(&self) {
        unsafe { TerminateProcess(self.handle.as_raw_handle(), 77) };
        assert!(self.exit_code(LONG).is_some());
    }

    /// Whether the memory that belongs to this process alone holds one of the texts.
    pub fn memory_holds(&self, texts: &[&[u8]]) -> bool {
        unsafe {
            let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
            let process = OpenProcess(access, 0, self.pid);
            assert!(!process.is_null());
            let process = OwnedHandle::from_raw_handle(process);
            let handle = process.as_raw_handle();
            let mut at = 0usize;
            let mut seen = 0;
            let mut info: MEMORY_BASIC_INFORMATION = zeroed();
            let size = size_of::<MEMORY_BASIC_INFORMATION>();
            while VirtualQueryEx(handle, at as _, &mut info, size) == size {
                let readable = info.State == MEM_COMMIT
                    && info.Type == MEM_PRIVATE
                    && info.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0;
                if readable {
                    let mut data = vec![0u8; info.RegionSize];
                    let mut got = 0;
                    ReadProcessMemory(
                        handle,
                        info.BaseAddress,
                        data.as_mut_ptr().cast(),
                        data.len(),
                        &mut got,
                    );
                    data.truncate(got);
                    seen += got;
                    if texts.iter().any(|text| holds(&data, text)) {
                        return true;
                    }
                }
                at = info.BaseAddress as usize + info.RegionSize;
            }
            assert!(seen > 100_000, "nothing was read");
            false
        }
    }

    /// What it told Windows about its crash reports.
    pub fn crash_report_flags(&self) -> Option<u32> {
        let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
        let mut flags = 0;
        unsafe {
            let process = OpenProcess(access, 0, self.pid);
            assert!(!process.is_null());
            let process = OwnedHandle::from_raw_handle(process);
            (WerGetFlags(process.as_raw_handle(), &mut flags) == 0).then_some(flags)
        }
    }

    /// Pid and start time. Windows gives a pid of an ended process to the next one soon.
    pub fn unique_name(&self) -> String {
        unsafe {
            let mut times: [FILETIME; 4] = zeroed();
            let [created, exited, kernel, user] = &mut times;
            let handle = self.handle.as_raw_handle();
            assert!(GetProcessTimes(handle, created, exited, kernel, user) != 0);
            let start = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
            format!("{}-{start}", self.pid)
        }
    }

    pub fn command_line(&self) -> String {
        let mut buffer = vec![0u64; 4096];
        unsafe {
            let status = NtQueryInformationProcess(
                self.handle.as_raw_handle(),
                ProcessCommandLineInformation,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
                null_mut(),
            );
            assert_eq!(status, 0);
            let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
            let units = std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2);
            String::from_utf16_lossy(units)
        }
    }

    pub fn handles(&self) -> u32 {
        let mut count = 0;
        unsafe { GetProcessHandleCount(self.handle.as_raw_handle(), &mut count) };
        count
    }

    pub fn threads(&self) -> u32 {
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            assert!(list != INVALID_HANDLE_VALUE);
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut threads = 0;
            let mut more = Process32FirstW(list, &mut entry);
            while more != 0 {
                if entry.th32ProcessID == self.pid {
                    threads = entry.cntThreads;
                }
                more = Process32NextW(list, &mut entry);
            }
            CloseHandle(list);
            threads
        }
    }
}

/// One mock product with its own window, mutexes, registry key and logs.
pub struct Mock {
    pub id: String,
    stock: String,
    exe: PathBuf,
    arg: String,
}

impl Mock {
    /// `extra` is appended to the mock spec, for example `,games=1`.
    pub fn new(extra: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        env();
        let id = format!("h{}n{}", std::process::id(), NEXT.fetch_add(1, SeqCst));
        let stock = format!("fasteam-fake-{id}.exe");
        Self {
            arg: format!("--mock=id={id},open_ms=0,stock={stock}{extra}"),
            id,
            stock,
            exe: EXE.into(),
        }
    }

    pub fn with_exe(mut self, exe: PathBuf) -> Self {
        self.exe = exe;
        self
    }

    pub fn instance(&self) -> String {
        format!("mock-{}", self.id)
    }

    /// Changes the mock for the next start.
    pub fn set(&mut self, extra: &str) {
        self.arg.push_str(extra);
    }

    /// Where this mock keeps its data.
    pub fn data(&self) -> PathBuf {
        folder().join("fasteam").join(self.instance())
    }

    pub fn start(&self, args: &[&str]) -> Proc {
        let mut all = vec![self.arg.as_str()];
        all.extend(args);
        Proc::start(&self.exe, &all)
    }

    /// Starts and waits until the core runs.
    pub fn start_ready(&self, args: &[&str]) -> Proc {
        let host = self.start(args);
        self.wait_state("ready", |s| s.state == CoreState::Ready);
        host
    }

    pub fn window(&self) -> Option<HWND> {
        env();
        let class = wide(control::window_class(Some(&self.instance())));
        let hwnd = unsafe { FindWindowW(class.as_ptr(), null()) };
        (!hwnd.is_null()).then_some(hwnd)
    }

    pub fn host(&self) -> Option<Proc> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(self.window()?, &mut pid) };
        Proc::open(pid)
    }

    pub fn post(&self, msg: u32, w: usize) {
        let hwnd = self.window().expect("host window");
        assert!(unsafe { PostMessageW(hwnd, msg, w, 0) } != 0);
    }

    pub fn menu(&self, command: usize) {
        self.post(WM_COMMAND, command);
    }

    /// What the shell sends for a right click on the tray icon.
    pub fn open_menu(&self) {
        let hwnd = self.window().expect("host window");
        unsafe { PostMessageW(hwnd, WM_APP + 3, 0, WM_CONTEXTMENU as LPARAM) };
        // "#32768" is the class of every menu.
        wait_for("menu", LONG, || unsafe {
            let menu = FindWindowW(wide("#32768").as_ptr(), null());
            (!menu.is_null() && IsWindowVisible(menu) != 0).then_some(())
        });
    }

    pub fn show(&self) {
        self.post(message(control::MSG_SHOW), 0);
    }

    pub fn send(&self, msg: u32, w: usize) -> Option<u64> {
        let mut answer = 0;
        let hwnd = self.window()?;
        let ok = unsafe { SendMessageTimeoutW(hwnd, msg, w, 0, SMTO_NORMAL, 6000, &mut answer) };
        (ok != 0).then_some(answer as u64)
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        let answer = self.send(message(control::MSG_QUERY), control::QUERY_SNAPSHOT)?;
        Snapshot::from_bytes(answer.to_le_bytes())
    }

    /// Returns of the waits of `fs-core`.
    pub fn core_wakes(&self) -> u32 {
        self.wakes().1
    }

    /// The same of `fs-main` and `fs-core`.
    pub fn wakes(&self) -> (u32, u32) {
        let both = self
            .send(message(control::MSG_QUERY), control::QUERY_WAKES)
            .expect("answer");
        ((both >> 32) as u32, both as u32)
    }

    #[track_caller]
    pub fn wait_state(&self, what: &str, check: impl Fn(&Snapshot) -> bool) -> Snapshot {
        wait_for(what, LONG, || self.snapshot().filter(&check))
    }

    /// Waits for a parked host in a process other than `old`.
    #[track_caller]
    pub fn wait_parked(&self, old: &Proc, reason: ParkReason, limit: Duration) -> Proc {
        wait_for("parked successor", limit, || {
            let host = self.host().filter(|host| host.pid != old.pid)?;
            let snapshot = self.snapshot()?;
            ((snapshot.state, snapshot.park) == (CoreState::Parked, reason)).then_some(host)
        })
    }

    // --- Registry ---

    fn key(&self) -> String {
        format!("Software\\fasteam-mock\\{}", self.id)
    }

    pub fn value(&self, name: &str) -> Option<u32> {
        let key = wide(format!("{}\\ActiveProcess", self.key()));
        let (mut value, mut size) = (0u32, 4u32);
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        (status == 0).then_some(value)
    }

    pub fn set_value(&self, name: &str, value: u32) {
        let key = wide(format!("{}\\ActiveProcess", self.key()));
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide(name).as_ptr(),
                REG_DWORD,
                (&raw const value).cast(),
                4,
            )
        };
        assert_eq!(status, 0);
    }

    // --- Fake Steam ---

    /// A copy of this test program under the name that this mock takes for stock Steam.
    /// The program must have a test called `fake_steam_child`.
    pub fn start_fake_steam(&self) -> FakeSteam {
        let env = env();
        let exe = env.folder.join(&self.stock);
        if !exe.exists() {
            fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        }
        let child = Command::new(exe)
            .args(["fake_steam_child", "--exact"])
            .env("FASTEAM_TEST_FAKE_STEAM", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        unsafe { AssignProcessToJobObject(env.job.as_raw_handle(), child.as_raw_handle()) };
        FakeSteam(Proc::open(child.id()).unwrap())
    }

    // --- Logs and window ---

    fn log_folder(&self) -> PathBuf {
        self.data().join("logs")
    }

    pub fn log(&self, name: &str) -> String {
        fs::read_to_string(self.log_folder().join(name)).unwrap_or_default()
    }

    pub fn host_log_has(&self, text: &str) -> bool {
        self.log("host.log").contains(text)
    }

    /// Pid of the window process that was started last.
    pub fn last_ui_pid(&self) -> Option<u32> {
        let log = self.log("host.log");
        let line = log.lines().rfind(|line| line.contains(" ui.started "))?;
        line.split("pid=").nth(1)?.parse().ok()
    }

    /// The visible window and its process.
    pub fn ui(&self) -> Option<(HWND, Proc)> {
        let pid = self.last_ui_pid()?;
        let hwnd = visible_window(pid)?;
        Some((hwnd, Proc::open(pid)?))
    }

    #[track_caller]
    pub fn wait_ui(&self) -> (HWND, Proc) {
        wait_for("window", LONG, || self.ui())
    }

    #[track_caller]
    pub fn quit(&self) {
        let quit = self.start(&["--quit"]);
        assert_eq!(quit.exit_code(LONG), Some(0));
        assert!(self.window().is_none());
    }

    /// No log line may carry anything that identifies the user.
    #[track_caller]
    pub fn assert_logs_clean(&self) {
        let user = std::env::var("USERNAME").unwrap_or_default().to_lowercase();
        let mut files = 0;
        for entry in fs::read_dir(self.log_folder()).unwrap() {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            for bad in ["7656119", "eyA", "eyJ", ":\\Users\\"] {
                assert!(!text.contains(bad), "{bad}");
            }
            assert!(user.is_empty() || !text.to_lowercase().contains(&user));
            assert!(!text.contains(" panic "), "{text}");
            files += 1;
        }
        assert!(files > 0);
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        // Of a failed test only. The id is ours alone, so this cannot hit anything else.
        for _ in 0..3 {
            if let Some(host) = self.host() {
                host.kill();
            }
        }
        if let Some(ui) = self.last_ui_pid().and_then(visible_window) {
            unsafe { PostMessageW(ui, WM_CLOSE, 0, 0) };
        }
        if std::thread::panicking() {
            eprintln!("--- host.log\n{}", self.log("host.log"));
            eprintln!("--- ui.log\n{}", self.log("ui.log"));
            eprintln!("--- web.log\n{}", self.log("web.log"));
        }
        let _ = fs::remove_dir_all(self.data());
        let _ = fs::remove_file(folder().join(&self.stock));
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(self.key()).as_ptr()) };
    }
}

pub struct FakeSteam(pub Proc);

impl Drop for FakeSteam {
    fn drop(&mut self) {
        unsafe { TerminateProcess(self.0.handle.as_raw_handle(), 0) };
        self.0.exit_code(LONG);
    }
}

/// Like stock Steam: a process, and its pid and user in the registry.
///
/// Only for a host that does not look for processes at that time (`tick_ms`, or a hang). Any other
/// one may be closing its core between the lines below, and then nobody can tell whose values win.
pub fn fake_steam_with_registry(mock: &Mock) -> FakeSteam {
    let steam = mock.start_fake_steam();
    publish_steam(mock, &steam);
    steam
}

pub fn publish_steam(mock: &Mock, steam: &FakeSteam) {
    mock.set_value("ActiveUser", 42);
    mock.set_value("pid", steam.0.pid);
}

pub fn message(name: &str) -> u32 {
    unsafe { RegisterWindowMessageW(wide(name).as_ptr()) }
}

pub fn close_window(hwnd: HWND) {
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
}

/// Presses the focused button.
pub fn press_enter(hwnd: HWND) {
    const ENTER: usize = 0x0d;
    const SCAN: isize = 0x1c << 16;
    unsafe {
        PostMessageW(hwnd, WM_KEYDOWN, ENTER, SCAN | 1);
        PostMessageW(hwnd, WM_KEYUP, ENTER, SCAN | 1 | 0xC000_0000);
    }
}

fn visible_window(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn visit(hwnd: HWND, search: LPARAM) -> BOOL {
        let search = &mut *(search as *mut Search);
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner);
        // The event loop has a helper window that counts as visible, but it has no title.
        let real = IsWindowVisible(hwnd) != 0 && GetWindowTextLengthW(hwnd) > 0;
        if owner == search.pid && real {
            search.found = hwnd;
            return 0;
        }
        1
    }
    let mut search = Search {
        pid,
        found: null_mut(),
    };
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}
