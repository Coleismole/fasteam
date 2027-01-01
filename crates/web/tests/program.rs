//! The real program with a small host made of two pipes. It uses a made-up instance name and a
//! data folder of its own, and it never opens a page of Steam.

#![allow(clippy::print_stderr)]

use std::fs;
use std::io::Write;
use std::mem::size_of;
use std::net::TcpListener;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    read_from_web, write_to_web, FromWeb, Page, ToWeb, WebState, WebWhy, BUILD_ID, PROTO,
};
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

/// Holds the program and its browser, and ends all of them with the test.
struct Job(HANDLE);

impl Job {
    fn of(child: &Child) -> Self {
        // SAFETY: the structure outlives the call, and both handles are open.
        unsafe {
            let job = Job(CreateJobObjectW(None, None).unwrap());
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let class = JobObjectExtendedLimitInformation;
            SetInformationJobObject(job.0, class, (&raw const info).cast(), size).unwrap();
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).unwrap();
            job
        }
    }

    fn end(&self) {
        // SAFETY: our own job, which holds only what this test has started.
        unsafe { TerminateJobObject(self.0, 1) }.unwrap();
    }

    fn processes(&self) -> u32 {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let size = size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32;
        let class = JobObjectBasicAccountingInformation;
        // SAFETY: the structure outlives the call and its size is passed.
        let result = unsafe {
            QueryInformationJobObject(Some(self.0), class, (&raw mut info).cast(), size, None)
        };
        result.unwrap();
        info.ActiveProcesses
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Web {
    child: Child,
    to: Option<ChildStdin>,
    from: ChildStdout,
    job: Job,
    /// In place of the folder of Windows for local data.
    base: PathBuf,
    instance: String,
}

impl Web {
    /// Before the greeting, on which the program waits.
    fn start(name: &str, more: &[&str]) -> Self {
        let instance = format!("mock-web{}{name}", std::process::id());
        let base = std::env::temp_dir().join(format!("hushwisp-{instance}"));
        fs::create_dir_all(&base).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_hushwisp-web"))
            .args(["--link", &format!("--instance={instance}")])
            .args(more)
            .env("LOCALAPPDATA", &base)
            // The program must throw this away. The browser would not start with it.
            .env("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", r"C:\nowhere")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Web {
            job: Job::of(&child),
            to: child.stdin.take(),
            from: child.stdout.take().unwrap(),
            child,
            base,
            instance,
        }
    }

    fn greeted(name: &str, more: &[&str], keep: bool) -> Self {
        let mut web = Self::start(name, more);
        web.greet(BUILD_ID, keep);
        web
    }

    fn greet(&mut self, build: u64, keep: bool) {
        self.send(&ToWeb::Hello {
            proto: PROTO,
            build,
            mock: true,
            keep,
        });
        let hello = FromWeb::Hello {
            proto: PROTO,
            build: BUILD_ID,
        };
        assert!(self.receive() == Some(hello));
    }

    fn send(&mut self, msg: &ToWeb) {
        write_to_web(self.to.as_mut().unwrap(), msg).unwrap();
    }

    fn open(&mut self, page: Page, id: u32) {
        self.send(&ToWeb::Open { page, id });
    }

    /// `None` at the end of the pipe.
    fn receive(&mut self) -> Option<FromWeb> {
        read_from_web(&mut self.from).unwrap()
    }

    fn state(&mut self) -> (WebState, WebWhy) {
        match self.receive() {
            Some(FromWeb::State { state, why }) => (state, why),
            other => panic!("expected a state, got {other:?}"),
        }
    }

    fn exit(&mut self, limit: Duration) -> i32 {
        let end = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap();
            }
            assert!(Instant::now() < end, "still running\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn data(&self, name: &str) -> PathBuf {
        self.base.join("hushwisp").join(&self.instance).join(name)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.data("logs").join("web.log")).unwrap_or_default()
    }

    /// The visible window of the program.
    fn window(&self) -> Option<HWND> {
        windows_of(self.child.id()).into_iter().next()
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        wait("the job is empty", 10, || self.job.processes() == 0);
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// Without a panic, because it also runs while one is on its way.
fn wait(what: &str, seconds: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        if Instant::now() > end {
            eprintln!("not in time: {what}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn windows_of(process: u32) -> Vec<HWND> {
    struct Search(u32, Vec<HWND>);
    unsafe extern "system" fn one(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` outlives EnumWindows, and the window comes from Windows.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == search.0 && IsWindowVisible(window).as_bool() {
                search.1.push(window);
            }
        }
        true.into()
    }
    let mut search = Search(process, Vec::new());
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumWindows(Some(one), LPARAM(&raw mut search as isize)) };
    search.1
}

fn title(window: HWND) -> String {
    let mut text = [0; 200];
    // SAFETY: the buffer outlives the call.
    let len = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..len as usize])
}

fn close(window: HWND) {
    // SAFETY: the message carries no pointer.
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
}

const OPEN: (WebState, WebWhy) = (WebState::Open, WebWhy::None);
const PAYMENT: (WebState, WebWhy) = (WebState::Payment, WebWhy::None);

#[test]
fn native_window() {
    let mut web = Web::greeted("native", &[], false);
    assert!(web.window().is_none(), "nothing to show yet");
    web.open(Page::Store, 0);
    assert!(web.state() == OPEN);
    let window = web.window().unwrap();
    assert_eq!(title(window), "hushwisp - Steam pages");
    // Another page with the same state is not news.
    web.open(Page::Profile, 10);
    web.open(Page::Cart, 0);
    assert!(web.state() == PAYMENT);
    web.open(Page::StoreApp, 10);
    assert!(web.state() == OPEN);
    web.send(&ToWeb::Focus);
    assert_eq!(web.job.processes(), 1);
    assert!(web.data("web").is_dir() && !web.data("web-kept").exists());
    close(window);
    assert_eq!(web.exit(Duration::from_secs(5)), 0);
    assert!(web.receive().is_none());
    assert_eq!(web.job.processes(), 0);
}

#[test]
fn ends_with_the_host() {
    for (name, bye) in [("bye", true), ("gone", false)] {
        let mut web = Web::greeted(name, &[], true);
        web.open(Page::Store, 0);
        assert!(web.state() == OPEN);
        assert!(web.data("web-kept").is_dir() && !web.data("web").exists());
        match bye {
            true => web.send(&ToWeb::Bye),
            false => drop(web.to.take()),
        }
        assert_eq!(web.exit(Duration::from_secs(5)), 0);
    }
    // Also before anything was opened, and after something malformed.
    let mut web = Web::greeted("early", &[], false);
    web.send(&ToWeb::Bye);
    assert_eq!(web.exit(Duration::from_secs(5)), 0);
    let mut web = Web::greeted("malformed", &[], false);
    web.to
        .as_mut()
        .unwrap()
        .write_all(&[0, 0, 0x55, 0])
        .unwrap();
    assert_eq!(web.exit(Duration::from_secs(5)), 0);
}

#[test]
fn greeting() {
    let mut web = Web::start("other", &[]);
    web.greet(BUILD_ID ^ 1, false);
    assert_eq!(web.exit(Duration::from_secs(5)), 4);
    // The first message must be the greeting.
    let mut web = Web::start("focus", &[]);
    web.send(&ToWeb::Focus);
    assert!(web.receive().is_none());
    assert_eq!(web.exit(Duration::from_secs(5)), 4);
}

/// Without `--link` nothing starts, whatever else is asked for.
#[test]
fn the_version_ends_at_once() {
    let status = Command::new(env!("CARGO_BIN_EXE_hushwisp-web"))
        .arg("--version")
        .status();
    assert!(status.unwrap().success());
}

#[test]
fn wrong_arguments() {
    for args in [
        &[][..],
        &["--instance=mock-a1"],
        &["--link", "--selftest"],
        &["--link", "https://example.com/"],
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_hushwisp-web"))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status();
        assert_eq!(status.unwrap().code(), Some(2), "{args:?}");
    }
}

/// Counts who comes to a port of this PC, on both kinds of address.
fn listen(port: u16) -> Arc<AtomicU32> {
    let count = Arc::new(AtomicU32::new(0));
    for address in ["127.0.0.1", "::1"] {
        let listener = TcpListener::bind((address, port)).unwrap();
        let count = count.clone();
        std::thread::spawn(move || {
            for guest in listener.incoming() {
                drop(guest);
                count.fetch_add(1, SeqCst);
            }
        });
    }
    count
}

/// The real browser part with the page that is built in, in both kinds of folder. One test,
/// because its ports are fixed.
#[test]
fn selftest() {
    let [direct, redirect, socket] = [47060, 47061, 47062].map(listen);
    for keep in [false, true] {
        let name = if keep { "kept" } else { "private" };
        let mut web = Web::greeted(name, &["--selftest"], keep);
        web.open(Page::Store, 0);
        let state = web.state();
        if state == (WebState::Failed, WebWhy::NoRuntime) {
            return not_measured();
        }
        assert!(state == OPEN, "{}", web.log());
        for step in [
            "loaded",
            "messages",
            "frame",
            "nested",
            "plain",
            "stopped",
            "location",
            "notices",
            "scheme",
            "elsewhere",
            "host",
            "done",
            // Windows looks at the file first, which can take a while.
            "download",
        ] {
            let line = format!("step={step} ok=true");
            let seen = wait(step, 30, || web.log().contains(&line));
            assert!(seen, "{}", web.log());
        }
        assert!(!web.log().contains("ok=false"), "{}", web.log());
        assert_eq!(direct.load(SeqCst), 0, "a page has reached this PC");
        let counts = (redirect.load(SeqCst), socket.load(SeqCst));
        eprintln!("redirects and sockets that reached this PC: {counts:?}");

        // Only our own window, with our own title.
        let windows = windows_of(web.child.id());
        let titles: Vec<String> = windows.iter().map(|&w| title(w)).collect();
        assert_eq!(titles, ["hushwisp - Steam pages"]);
        assert!(web.job.processes() > 1);

        web.open(Page::Cart, 0);
        assert!(web.state() == PAYMENT);
        let start = Instant::now();
        match keep {
            true => web.send(&ToWeb::Bye),
            false => close(windows[0]),
        }
        assert_eq!(web.exit(Duration::from_secs(5)), 0);
        // A browser that was closed right after its start can need some seconds more. The host
        // gives it 5 and then ends the job, so the same must work here.
        let by_itself = wait("the browser has ended", 5, || web.job.processes() == 0);
        web.job.end();
        assert!(wait("no process is left", 2, || web.job.processes() == 0));
        let ms = start.elapsed().as_millis();
        eprintln!("ended after {ms} ms, by itself: {by_itself}");
        let folder = web.data(if keep { "web-kept" } else { "web" });
        assert!(folder.is_dir());
        assert!(wait("the folder is gone", 5, || {
            fs::remove_dir_all(&folder).is_ok()
        }));
    }
}

/// It must not look like a success.
fn not_measured() {
    let text = "NOT MEASURED: this PC has no WebView2 runtime, so the self-test of the web view did not run.";
    eprintln!("{text}");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let file = fs::OpenOptions::new().append(true).open(summary);
        writeln!(file.unwrap(), "{text}").unwrap();
    }
}
