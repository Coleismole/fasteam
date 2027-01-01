//! The web program: its process, its job object and its folder.
//!
//! Pages run in many processes that Microsoft's runtime starts. All of them are born inside a job
//! of ours, which ends them with us, whatever happens to either side. The folder with cookies and
//! pages is deleted after every view, unless the user wants to stay signed in there.

use std::fs;
use std::io::{self, PipeReader, PipeWriter};
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    read_from_web, write_to_web, FromWeb, LicencePage, Page, ReadError, Show, ToWeb, WebState,
    WebWhy, BUILD_ID, PROTO,
};
use hushwisp_log::{log, Code, Ms, Os};
use windows_sys::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW, WM_APP};

use crate::spawn::{self, Confined, Environment};
use crate::ui_link;

/// Posted to the main window. WPARAM is one of the two below.
pub const WM_WEB: u32 = WM_APP + 5;
/// `messages` has something.
pub const MESSAGE: usize = 0;
/// The thread that ends a view is done.
pub const CLEANED: usize = 1;

/// Deleted after every view.
const FOLDER: &str = "web";
/// Stays while the user wants that.
const KEPT_FOLDER: &str = "web-kept";

/// For the program to close its window and its browser.
const BYE_LIMIT: Duration = Duration::from_secs(2);
/// Until the job is empty.
const JOB_LIMIT: Duration = Duration::from_secs(5);
/// Until the folder can be deleted. After a takeover the last processes can still be ending.
const DELETE_LIMIT: Duration = Duration::from_secs(5);
/// The same at a Quit, where the user waits.
const LAST_DELETE_LIMIT: Duration = Duration::from_secs(2);
const SHOW_PAUSE: Duration = Duration::from_secs(2);
const QUEUE: usize = 16;

struct Job(OwnedHandle);

impl Job {
    /// Everything in it ends when its last handle is closed, and this is the only one.
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn terminate(&self) {
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }

    fn is_empty(&self) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        ok != 0 && info.ActiveProcesses == 0
    }

    fn empty_within(&self, limit: Duration) -> bool {
        repeat_within(limit, Duration::from_millis(10), || self.is_empty())
    }
}

fn repeat_within(limit: Duration, pause: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(pause);
    }
}

/// What the program has to open.
#[derive(Clone, PartialEq)]
enum Wanted {
    Page(Page, u32),
    Licence(LicencePage),
}

impl Wanted {
    fn order(&self) -> ToWeb {
        match self {
            Wanted::Page(page, id) => ToWeb::Open {
                page: *page,
                id: *id,
            },
            Wanted::Licence(page) => ToWeb::Licence(page.clone()),
        }
    }
}

enum Incoming {
    Msg(FromWeb),
    /// The program sent something malformed.
    Broken,
}

struct View {
    process: OwnedHandle,
    pid: u32,
    job: Arc<Job>,
    /// The program has said hello.
    greeted: bool,
    /// What it has to open then, or has opened last.
    page: Wanted,
    /// That is a licence, and the program says that its page is there.
    licence_open: bool,
    to_web: Option<SyncSender<ToWeb>>,
    from_web: Option<Receiver<Incoming>>,
    threads: Vec<JoinHandle<()>>,
    started: Instant,
}

impl View {
    fn send(&self, msg: ToWeb) -> bool {
        self.to_web
            .as_ref()
            .is_some_and(|tx| tx.try_send(msg).is_ok())
    }

    fn exited_within(&self, limit: Duration) -> bool {
        let ms = limit.as_millis() as u32;
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), ms) == WAIT_OBJECT_0 }
    }

    fn exit_code(&self) -> u32 {
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) };
        code
    }

    /// The pipe closes behind it, which means the same.
    fn say_bye(&mut self) {
        self.send(ToWeb::Bye);
        self.to_web = None;
    }

    /// Waits for the program, then for everything that it has started. `patience`: until the
    /// program must have ended by itself.
    fn end(self, patience: Duration, for_job: Duration) {
        let since = Instant::now();
        let ended = self.exited_within(patience);
        // The browser of a program that hangs has nobody to wait for.
        if !ended || !self.job.empty_within(for_job) {
            self.job.terminate();
            self.job.empty_within(Duration::from_secs(1));
        }
        self.exited_within(Duration::from_secs(1));
        log!(
            Info,
            "web.ended",
            code = Os(self.exit_code()),
            ms = ms_since(since)
        );
    }
}

/// Ends both threads. The job ends the processes.
impl Drop for View {
    fn drop(&mut self) {
        self.to_web = None;
        self.from_web = None;
        ui_link::end_threads(&mut self.threads);
    }
}

fn ms_since(since: Instant) -> Ms {
    Ms(since.elapsed().as_millis().try_into().unwrap_or(u32::MAX))
}

/// The thread `fs-web`: ends a view, then deletes.
struct Ending {
    thread: JoinHandle<bool>,
    job: Option<Arc<Job>>,
}

pub struct WebLink {
    hwnd: HWND,
    instance: Option<String>,
    selftest: bool,
    environment: Environment,
    /// `None` if this user has no folder for our data.
    data: Option<PathBuf>,
    view: Option<View>,
    ending: Option<Ending>,
    /// A click that waits for the end of the last view.
    next: Option<Wanted>,
    state: (WebState, WebWhy),
    /// A folder that should be gone is still there.
    leftover: bool,
    shown: Option<Instant>,
}

impl WebLink {
    pub fn new(
        hwnd: HWND,
        instance: Option<String>,
        selftest: bool,
        environment: Environment,
        data: Option<PathBuf>,
    ) -> Self {
        Self {
            hwnd,
            instance,
            selftest,
            environment,
            data,
            view: None,
            ending: None,
            next: None,
            state: (WebState::Closed, WebWhy::None),
            leftover: false,
            shown: None,
        }
    }

    pub fn state(&self) -> (WebState, WebWhy) {
        self.state
    }

    pub fn is_payment(&self) -> bool {
        self.view.is_some() && self.state.0 == WebState::Payment
    }

    /// Bit 2 of `QUERY_SOCIAL`.
    pub fn is_there(&self) -> bool {
        self.view.is_some() || self.ending.is_some() || self.leftover
    }

    pub fn process(&self) -> Option<HANDLE> {
        self.view.as_ref().map(|view| view.process.as_raw_handle())
    }

    /// The program runs, but has not said hello.
    pub fn is_silent(&self) -> bool {
        self.view.as_ref().is_some_and(|view| !view.greeted)
    }

    /// A click waits.
    pub fn is_waiting(&self) -> bool {
        self.next.is_some()
    }

    /// The folders that should not be there while nothing runs.
    fn stale(&self, keep: bool) -> Vec<PathBuf> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        let mut folders = vec![data.join(FOLDER)];
        if !keep {
            folders.push(data.join(KEPT_FOLDER));
        }
        folders.retain(|folder| exists(folder));
        folders
    }

    /// Whether a kept sign-in is still there. Asked while none should be.
    pub fn has_kept(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| exists(&d.join(KEPT_FOLDER)))
    }

    /// Deletes what should not be there, if nothing runs. Otherwise the end of the view does.
    /// `keep`: the user wants to stay signed in.
    pub fn clean(&mut self, keep: bool) {
        if self.view.is_none() && self.ending.is_none() && !self.stale(keep).is_empty() {
            self.finish_in_background(None, Duration::ZERO, keep);
        }
    }

    /// The licence that the user can read now.
    pub fn licence(&self) -> Option<LicencePage> {
        let view = self.view.as_ref().filter(|view| view.licence_open)?;
        match &view.page {
            Wanted::Licence(page) => Some(page.clone()),
            Wanted::Page(..) => None,
        }
    }

    /// Whether the program was given this page, or was started for it. A payment page is never
    /// replaced: then the window only comes to the front.
    pub fn open(&mut self, page: Page, id: u32, keep: bool) -> bool {
        self.open_wanted(Wanted::Page(page, id), keep)
    }

    /// As `open`. `licence` says when the page is there.
    pub fn open_licence(&mut self, page: LicencePage, keep: bool) -> bool {
        self.open_wanted(Wanted::Licence(page), keep)
    }

    fn open_wanted(&mut self, wanted: Wanted, keep: bool) -> bool {
        if self.is_payment() {
            self.bring_front(keep);
            return false;
        }
        if let Some(view) = &mut self.view {
            view.page = wanted;
            view.licence_open = false;
            if !view.greeted {
                return true;
            }
            let sent = view.send(view.page.order());
            self.bring_front(keep);
            return sent;
        }
        self.clean(keep);
        if self.ending.is_some() {
            self.next = Some(wanted);
            self.state = (WebState::Starting, WebWhy::None);
            return false;
        }
        match self.start(wanted, keep) {
            Ok(view) => {
                self.view = Some(view);
                self.state = (WebState::Starting, WebWhy::None);
                true
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0) as u32;
                log!(Error, "web.start_failed", code = Os(code));
                self.set_failed(WebWhy::Create);
                false
            }
        }
    }

    /// Loads nothing. Without a window that has said hello there is nothing to do.
    pub fn bring_front(&mut self, keep: bool) {
        let Some(view) = self.view.as_ref().filter(|view| view.greeted) else {
            return;
        };
        unsafe { AllowSetForegroundWindow(view.pid) };
        if !view.send(ToWeb::Focus) {
            // It takes nothing any more.
            self.fail(WebWhy::Crashed, keep);
        }
    }

    fn start(&self, page: Wanted, keep: bool) -> io::Result<View> {
        let job = Arc::new(Job::new()?);
        let (web_stdin, to_web_pipe) = io::pipe()?;
        let (from_web_pipe, web_stdout) = io::pipe()?;
        let mut args = vec!["--link".to_owned()];
        args.extend((self.instance.as_ref()).map(|name| format!("--instance={name}")));
        if self.selftest {
            args.push("--selftest".to_owned());
        }
        let confined = Confined {
            environment: &self.environment,
            job: job.0.as_handle(),
        };
        let started = Instant::now();
        let name = "hushwisp-web.exe";
        let child = spawn::start_linked(name, &args, web_stdin, web_stdout, Some(confined))?;
        let (to_web, outgoing) = sync_channel(QUEUE);
        let (incoming, from_web) = sync_channel(QUEUE);
        let mut view = View {
            process: child.process,
            pid: child.pid,
            job,
            greeted: false,
            page,
            licence_open: false,
            to_web: Some(to_web),
            from_web: Some(from_web),
            threads: Vec::new(),
            started,
        };
        let hwnd = self.hwnd as isize;
        // If a thread cannot start, dropping `view` also closes the job.
        let spawn = |name: &str, run: Box<dyn FnOnce() + Send>| {
            thread::Builder::new().name(name.to_owned()).spawn(run)
        };
        let write = move || write_loop(to_web_pipe, outgoing);
        view.threads.push(spawn("fs-web-tx", Box::new(write))?);
        let read = move || read_loop(from_web_pipe, incoming, hwnd);
        view.threads.push(spawn("fs-web-rx", Box::new(read))?);
        view.send(ToWeb::Hello {
            proto: PROTO,
            build: BUILD_ID,
            mock: self.instance.is_some(),
            keep,
        });
        unsafe { AllowSetForegroundWindow(view.pid) };
        Ok(view)
    }

    /// Handles what the program has sent. Returns what our own window should open.
    pub fn messages(&mut self, keep: bool) -> Option<Show> {
        let mut show = None;
        loop {
            let from = self.view.as_ref().and_then(|view| view.from_web.as_ref());
            let Some(incoming) = from.and_then(|rx| rx.try_recv().ok()) else {
                return show;
            };
            let Some(view) = &mut self.view else {
                return show;
            };
            match incoming {
                Incoming::Msg(FromWeb::Hello { proto, build })
                    if !view.greeted && (proto, build) == (PROTO, BUILD_ID) =>
                {
                    view.greeted = true;
                    log!(Info, "web.started", ms = ms_since(view.started));
                    view.send(view.page.order());
                }
                Incoming::Msg(FromWeb::State { state, why }) if view.greeted => match state {
                    WebState::Failed => {
                        let why = if why == WebWhy::None {
                            WebWhy::Create
                        } else {
                            why
                        };
                        self.fail(why, keep);
                    }
                    state => self.state = (state, WebWhy::None),
                },
                // A late word about one that the user does not want any more changes nothing.
                Incoming::Msg(FromWeb::Licence(app)) if view.greeted => {
                    let is_it = matches!(&view.page, Wanted::Licence(page) if page.app == app);
                    view.licence_open |= is_it;
                }
                Incoming::Msg(FromWeb::Page(page)) if view.greeted => {
                    if self.shown.is_none_or(|at| at.elapsed() >= SHOW_PAUSE) {
                        self.shown = Some(Instant::now());
                        show = Some(page);
                    }
                }
                _ => {
                    view.job.terminate();
                    self.fail(WebWhy::Protocol, keep);
                }
            }
        }
    }

    /// The program did not say hello in time.
    pub fn hello_expired(&mut self, keep: bool) {
        if let Some(view) = self.view.as_ref().filter(|view| !view.greeted) {
            view.job.terminate();
            self.fail(WebWhy::Protocol, keep);
        }
    }

    /// The end of the last view takes too long for the click that waits for it.
    pub fn wait_expired(&mut self) {
        if self.next.take().is_some() {
            self.set_failed(WebWhy::Disk);
        }
    }

    fn set_failed(&mut self, why: WebWhy) {
        log!(Warn, "web.failed", why = Code(why.code()));
        self.state = (WebState::Failed, why);
    }

    fn fail(&mut self, why: WebWhy, keep: bool) {
        self.set_failed(why);
        self.end_view(keep);
    }

    /// Our decision. The state stays if it says why.
    pub fn end_view(&mut self, keep: bool) {
        self.next = None;
        if let Some(mut view) = self.view.take() {
            view.say_bye();
            self.finish_in_background(Some(view), BYE_LIMIT, keep);
        }
        if self.state.0 != WebState::Failed {
            self.state = (WebState::Closed, WebWhy::None);
        }
    }

    /// The process handle reports its end.
    pub fn exited(&mut self, keep: bool) -> Option<Show> {
        // Its last words may still be in the queue.
        let show = self.messages(keep);
        if let Some(view) = self.view.take_if(|view| view.exited_within(Duration::ZERO)) {
            match (view.greeted, view.exit_code()) {
                (true, 0) => self.state = (WebState::Closed, WebWhy::None),
                (true, _) => self.set_failed(WebWhy::Crashed),
                (false, _) => self.set_failed(WebWhy::Protocol),
            }
            self.finish_in_background(Some(view), Duration::ZERO, keep);
        }
        show
    }

    fn finish_in_background(&mut self, view: Option<View>, patience: Duration, keep: bool) {
        let job = view.as_ref().map(|view| view.job.clone());
        let web = self.data.as_ref().map(|data| data.join(FOLDER));
        let mut folders: Vec<_> = web.into_iter().collect();
        if !keep {
            folders.extend(self.data.as_ref().map(|data| data.join(KEPT_FOLDER)));
        }
        let hwnd = self.hwnd as isize;
        let run = move || {
            if let Some(view) = view {
                view.end(patience, JOB_LIMIT);
            }
            let gone = wipe(&folders, DELETE_LIMIT);
            unsafe { PostMessageW(hwnd as HWND, WM_WEB, CLEANED, 0) };
            gone
        };
        match thread::Builder::new().name("fs-web".to_owned()).spawn(run) {
            Ok(thread) => self.ending = Some(Ending { thread, job }),
            // The view was dropped with the closure, and so its job is closed.
            Err(_) => self.leftover = !self.stale(keep).is_empty(),
        }
    }

    /// After `CLEANED`. Returns the page of a click that has waited for it, if it was opened.
    pub fn cleaned(&mut self, keep: bool) -> Option<Page> {
        let ending = self.ending.take()?;
        // Posting the message was the last thing it did.
        self.leftover = !ending.thread.join().unwrap_or(false);
        drop(ending.job);
        if self.leftover {
            self.next = None;
            self.set_failed(WebWhy::Disk);
            return None;
        }
        // The user may have changed his mind about the kept folder meanwhile.
        self.clean(keep);
        if self.ending.is_some() {
            return None;
        }
        let wanted = self.next.take()?;
        let page = match &wanted {
            Wanted::Page(page, _) => Some(*page),
            Wanted::Licence(_) => None,
        };
        let opened = self.open_wanted(wanted, keep);
        page.filter(|_| opened)
    }

    // --- The end of this process ---

    /// First of all, so that window and web program need their time together.
    pub fn say_bye(&mut self) {
        if let Some(view) = &mut self.view {
            view.say_bye();
        }
    }

    /// Everything that a view has started is gone afterwards.
    pub fn finish(&mut self, deadline: Instant) {
        let left = || deadline.saturating_duration_since(Instant::now());
        if let Some(view) = self.view.take() {
            // The program has waited for its browser itself.
            view.end(left(), Duration::from_millis(200));
        } else if let Some(ending) = &self.ending {
            repeat_within(left(), Duration::from_millis(10), || {
                ending.thread.is_finished()
            });
            if let Some(job) = &ending.job {
                job.terminate();
            }
        }
    }

    /// After `finish`, if no other process comes after this one.
    pub fn delete_last(&mut self, keep: bool) {
        if let Some(ending) = self.ending.take() {
            repeat_within(LAST_DELETE_LIMIT, Duration::from_millis(10), || {
                ending.thread.is_finished()
            });
        }
        wipe(&self.stale(keep), LAST_DELETE_LIMIT);
    }

    /// For the live tests: whether everything that the program has started is in the job, and the
    /// most memory that all of it had committed, in MB.
    #[cfg(feature = "attended")]
    pub fn measure(&self) -> Option<(bool, u32)> {
        let view = self.view.as_ref()?;
        let job = view.job.0.as_raw_handle();
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        unsafe {
            QueryInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        let all_in = descendants(view.pid)
            .into_iter()
            .all(|pid| is_in_job(pid, job));
        Some((all_in, (info.PeakJobMemoryUsed / (1024 * 1024)) as u32))
    }
}

#[cfg(feature = "attended")]
fn descendants(root: u32) -> Vec<u32> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut all = Vec::new();
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let list = OwnedHandle::from_raw_handle(list);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(list.as_raw_handle(), &mut entry);
        while more != 0 {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(list.as_raw_handle(), &mut entry);
        }
    }
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for &(pid, of) in &all {
            if of == parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
    }
    found
}

/// Yes for one that has ended meanwhile.
#[cfg(feature = "attended")]
fn is_in_job(pid: u32, job: HANDLE) -> bool {
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return true;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut is_in = 0;
    unsafe { IsProcessInJob(process.as_raw_handle(), job, &mut is_in) != 0 && is_in != 0 }
}

/// Does not follow a link.
fn exists(folder: &Path) -> bool {
    fs::symlink_metadata(folder).is_ok()
}

/// Deletes the folders, but nothing that a link in or instead of them points to. True if they are
/// gone.
fn wipe(folders: &[PathBuf], limit: Duration) -> bool {
    if !folders.iter().any(|folder| exists(folder)) {
        return true;
    }
    let since = Instant::now();
    let gone = repeat_within(limit, Duration::from_millis(100), || {
        for folder in folders {
            let _ = match fs::symlink_metadata(folder) {
                // Only the link itself.
                Ok(found) if found.is_symlink() => fs::remove_dir(folder),
                Ok(found) if found.is_dir() => fs::remove_dir_all(folder),
                Ok(_) => fs::remove_file(folder),
                Err(_) => continue,
            };
        }
        !folders.iter().any(|folder| exists(folder))
    });
    log!(Info, "web.wiped", ok = gone, ms = ms_since(since));
    gone
}

fn write_loop(mut pipe: PipeWriter, messages: Receiver<ToWeb>) {
    for msg in messages {
        if write_to_web(&mut pipe, &msg).is_err() {
            return;
        }
    }
}

fn read_loop(mut pipe: PipeReader, messages: SyncSender<Incoming>, hwnd: isize) {
    loop {
        let item = match read_from_web(&mut pipe) {
            Ok(Some(msg)) => Incoming::Msg(msg),
            Err(ReadError::Protocol) => Incoming::Broken,
            // The process handle reports what this means.
            Ok(None) | Err(ReadError::Io(_)) => return,
        };
        let last = matches!(item, Incoming::Broken);
        if messages.send(item).is_err() {
            return;
        }
        unsafe { PostMessageW(hwnd as HWND, WM_WEB, MESSAGE, 0) };
        if last {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn a_link_loses_nothing_but_itself() {
        let base = std::env::temp_dir().join(format!("hushwisp-web-{}", std::process::id()));
        let (web, kept) = (base.join(FOLDER), base.join(KEPT_FOLDER));
        let other = base.join("other");
        fs::create_dir_all(web.join("deep")).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("file"), "1").unwrap();
        let read_only = web.join("deep").join("read-only");
        fs::write(&read_only, "1").unwrap();
        let mut rights = fs::metadata(&read_only).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(&read_only, rights).unwrap();
        for link in [web.join("deep").join("link"), kept.clone()] {
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([&link, &other])
                .output()
                .unwrap();
            assert!(made.status.success());
        }
        assert!(wipe(&[web.clone(), kept.clone()], Duration::ZERO));
        assert!(!exists(&web) && !exists(&kept));
        assert!(other.join("file").exists());
        assert!(wipe(&[web], Duration::ZERO), "nothing to do");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_folder_in_use_stays() {
        let base = std::env::temp_dir().join(format!("hushwisp-use-{}", std::process::id()));
        let web = base.join(FOLDER);
        fs::create_dir_all(&web).unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = fs::OpenOptions::new();
        let options = options.write(true).create(true).share_mode(0);
        let file = options.open(web.join("file")).unwrap();
        assert!(!wipe(std::slice::from_ref(&web), Duration::from_millis(50)));
        drop(file);
        assert!(wipe(&[web], Duration::from_secs(5)));
        fs::remove_dir_all(base).unwrap();
    }
}
