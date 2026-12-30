//! The `fs-main` thread: hidden window, message loop and everything that happens on it.

use std::cell::RefCell;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::Duration;

use fasteam_core::{KeyWatch, Site};
use fasteam_ipc::{
    control, ByeReason, CoreState, Denial, HostMsg, ParkReason, Snapshot, UiMsg, BUILD_ID, PROTO,
};
use fasteam_log::{log, Code, Count, Os};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, TerminateProcess, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Shell::{NINF_KEY, NIN_SELECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EndMenu, EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, KillTimer, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, ShowWindowAsync, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SW_RESTORE, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU,
    WM_ENDSESSION, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::args::Args;
use crate::core_thread::{self, End, Shared, SiteResult};
use crate::spawn::{self, wide, SuccessorMark};
use crate::tray::{self, Tray};
use crate::ui_link::{Incoming, UiLink, WM_UI};
use crate::{HostMutex, PRODUCT};

const TIMER_WATCHDOG: usize = 1;
const TIMER_HELLO: usize = 2;
const TIMER_QUIT_ANSWER: usize = 3;

const TAKEOVER_LIMIT_MS: u32 = 5_000;
const QUIT_LIMIT_MS: u32 = 10_000;
/// For the core to deny a Quit or to begin to stop.
const QUIT_ANSWER_LIMIT_MS: u32 = 10_000;
const HELLO_LIMIT_MS: u32 = 10_000;
const SESSION_END_LIMIT_MS: u32 = 4_000;
const UI_BYE_LIMIT: Duration = Duration::from_secs(2);

/// Exit code of the window process for a different protocol or build.
const UI_EXIT_MISMATCH: u32 = 4;

const TEXT_GAME_RUNNING: &str = "A game is running. Close it first, then quit.";
const TEXT_NOT_RESPONDING: &str =
    "The Steam core is not responding. Choose Quit again to force it. \
     A running game may stop working.";
const TEXT_MISMATCH: &str = "Program files do not match. Unpack all files of one version again.";
const TEXT_NO_WINDOW: &str = "The window could not be opened.";

/// Times the wait of `fs-main` returned.
static WAKES: AtomicU32 = AtomicU32::new(0);
static SHARED: OnceLock<Shared> = OnceLock::new();
static IDS: OnceLock<MessageIds> = OnceLock::new();

thread_local! {
    /// Borrowed while a message is handled. The window procedure can be entered again meanwhile.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct MessageIds {
    show: u32,
    quit: u32,
    query: u32,
    taskbar_created: u32,
}

struct App {
    hwnd: HWND,
    args: Args,
    instance: Option<String>,
    shared: &'static Shared,
    /// Last state shown in the tray and sent to the window.
    snapshot: Snapshot,
    tray: Tray,
    key_watch: Option<KeyWatch>,
    link: Option<UiLink>,
    watchdog: bool,
    quit_wanted: bool,
    /// The clock for the answer to a Quit runs.
    quit_pending: bool,
    /// The user was told that the core does not answer, so the next Quit may force the end.
    quit_unanswered: bool,
    finished: bool,
}

/// Returns after a normal end. A parked successor has been started by then if one is needed.
pub fn run(args: Args, instance: Option<String>, mutex: HostMutex) -> io::Result<()> {
    let id = |name| unsafe { RegisterWindowMessageW(wide(name).as_ptr()) };
    IDS.get_or_init(|| MessageIds {
        show: id(control::MSG_SHOW),
        quit: id(control::MSG_QUIT),
        query: id(control::MSG_QUERY),
        taskbar_created: id("TaskbarCreated"),
    });
    let shared = Shared::new()?;
    let shared = SHARED.get_or_init(|| shared);
    let hwnd = create_window(instance.as_deref())?;

    let mode = args.mode();
    let site = Site::new(&mode);
    // Watch before the core opens, so that no start of stock Steam falls in between.
    let key_watch = match args.parked {
        None => watch_key(&site),
        Some(_) => None,
    };
    core_thread::start(shared, hwnd, mode, site, args.parked)?;

    let snapshot = shared.snapshot();
    let mut app = App {
        hwnd,
        tray: Tray::new(hwnd, args.mock.is_some(), &snapshot),
        instance,
        shared,
        snapshot,
        key_watch,
        link: None,
        watchdog: false,
        quit_wanted: false,
        quit_pending: false,
        quit_unanswered: false,
        finished: false,
        args,
    };
    if !app.args.tray {
        app.show_ui();
    }
    // The first state may have been posted before there was an app to handle it.
    app.core_changed();
    APP.set(Some(app));

    message_loop();

    if let Some(app) = APP.take() {
        app.tear_down(mutex);
    }
    Ok(())
}

/// Top-level but never shown. A message-only window would miss the TaskbarCreated broadcast.
fn create_window(instance: Option<&str>) -> io::Result<HWND> {
    let class = wide(control::window_class(instance));
    unsafe {
        let module = GetModuleHandleW(null());
        let mut info: WNDCLASSEXW = zeroed();
        info.cbSize = size_of::<WNDCLASSEXW>() as u32;
        info.lpfnWndProc = Some(window_proc);
        info.hInstance = module;
        info.lpszClassName = class.as_ptr();
        if RegisterClassExW(&info) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide(PRODUCT).as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(hwnd)
    }
}

fn watch_key(site: &SiteResult) -> Option<KeyWatch> {
    match KeyWatch::new(site.as_ref().ok()?) {
        Ok(watch) => Some(watch),
        Err(e) => {
            // The process check of the core thread still finds stock Steam.
            log!(Warn, "key_watch.failed", detail = Count(e.detail().into()));
            None
        }
    }
}

fn message_loop() {
    loop {
        let (handles, count, ui) = with_app(|app| app.wait_handles());
        let woke = unsafe {
            MsgWaitForMultipleObjectsEx(
                count,
                handles.as_ptr(),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        WAKES.fetch_add(1, SeqCst);
        if woke < count {
            // WAIT_OBJECT_0 is 0, so this is the index of the handle.
            with_app(|app| {
                if ui && woke == 0 {
                    app.ui_exited();
                } else {
                    app.key_changed();
                }
            });
        }
        let mut msg: MSG = unsafe { zeroed() };
        while unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe { DispatchMessageW(&msg) };
            if with_app(|app| app.finished) {
                return;
            }
        }
    }
}

/// Only for the message loop, where nothing else can hold the borrow.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|app| f(app.as_mut().expect("app is set while the loop runs")))
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(ids) = IDS.get() else {
        return DefWindowProcW(hwnd, msg, w, l);
    };
    // Answered without the app state: the sender waits, possibly while we are busy.
    if msg == ids.query {
        return query(w);
    }
    let handled = [
        WM_CLOSE,
        WM_COMMAND,
        WM_ENDSESSION,
        WM_TIMER,
        WM_UI,
        core_thread::WM_CORE,
        tray::WM_TRAY,
        ids.show,
        ids.quit,
        ids.taskbar_created,
    ]
    .contains(&msg);
    if !handled {
        return DefWindowProcW(hwnd, msg, w, l);
    }

    // The menu runs its own message loop, so it must open without a borrow.
    if msg == tray::WM_TRAY && low_word(l) == WM_CONTEXTMENU {
        let parked = SHARED.get().is_some_and(is_parked);
        let at = POINT {
            x: i32::from(w as u16 as i16),
            y: i32::from((w >> 16) as u16 as i16),
        };
        tray::show_menu(hwnd, at, parked);
        return 0;
    }

    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => {
            if let Some(app) = app.as_mut() {
                app.on_message(ids, msg, w, l);
            }
        }
        // We are inside a call to the shell that lets sent messages in. Handle it right after.
        Err(_) => {
            PostMessageW(hwnd, msg, w, l);
        }
    });
    0
}

fn mark_failed(e: &io::Error) {
    let code = e.raw_os_error().unwrap_or(0) as u32;
    log!(Warn, "host.mark_failed", code = Os(code));
}

fn asks_to_quit(ids: &MessageIds, msg: u32, w: WPARAM) -> bool {
    msg == WM_CLOSE || msg == ids.quit || (msg == WM_COMMAND && w & 0xffff == tray::QUIT)
}

fn low_word(value: LPARAM) -> u32 {
    value as u32 & 0xffff
}

fn query(what: WPARAM) -> LRESULT {
    let Some(shared) = SHARED.get() else {
        return 0;
    };
    let answer = match what {
        control::QUERY_WAKES => {
            u64::from(WAKES.load(SeqCst)) << 32 | u64::from(shared.wakes.load(SeqCst))
        }
        control::QUERY_SNAPSHOT => u64::from_le_bytes(shared.snapshot().to_bytes()),
        _ => 0,
    };
    answer as LRESULT
}

fn is_parked(shared: &Shared) -> bool {
    shared.snapshot().state == CoreState::Parked
}

impl App {
    fn wait_handles(&self) -> ([HANDLE; 2], u32, bool) {
        let ui = self.link.as_ref().map(UiLink::process);
        let key = self.key_watch.as_ref().map(KeyWatch::handle);
        let mut handles = [null_mut(); 2];
        let mut count = 0;
        for handle in ui.into_iter().chain(key) {
            handles[count] = handle;
            count += 1;
        }
        (handles, count as u32, ui.is_some())
    }

    fn on_message(&mut self, ids: &MessageIds, msg: u32, w: WPARAM, l: LPARAM) {
        if self.finished {
            // Too late for anything but the choice between an end and a parked successor.
            self.quit_wanted |= asks_to_quit(ids, msg, w);
            return;
        }
        match msg {
            _ if asks_to_quit(ids, msg, w) => self.quit(),
            WM_COMMAND => match w & 0xffff {
                tray::OPEN => self.show_ui(),
                tray::RESUME => self.resume(),
                _ => {}
            },
            WM_ENDSESSION if w != 0 => self.session_ends(),
            WM_TIMER => match w {
                TIMER_WATCHDOG => self.watchdog_expired(),
                TIMER_HELLO => self.hello_expired(),
                TIMER_QUIT_ANSWER => self.quit_answer_expired(),
                _ => {}
            },
            WM_UI => self.ui_messages(),
            core_thread::WM_CORE => match w {
                core_thread::CHANGED => self.core_changed(),
                core_thread::DENIED => self.quit_denied(),
                core_thread::FINISHED => {
                    self.finished = true;
                    // An open menu would keep us in its own message loop.
                    unsafe { EndMenu() };
                }
                _ => {}
            },
            tray::WM_TRAY if matches!(low_word(l), NIN_SELECT | NIN_KEYSELECT) => self.show_ui(),
            _ if msg == ids.show => self.show_ui(),
            _ if msg == ids.taskbar_created => self.tray.add(),
            _ => {}
        }
    }

    // --- Core ---

    fn core_changed(&mut self) {
        let snapshot = self.shared.snapshot();
        if snapshot == self.snapshot {
            return;
        }
        self.snapshot = snapshot;
        match snapshot.state {
            CoreState::Starting | CoreState::Ready => {}
            CoreState::Parked => {
                self.key_watch = None;
                self.stop_watchdog();
            }
            CoreState::Stopping => {
                self.key_watch = None;
                if snapshot.games > 0 {
                    self.stop_watchdog();
                } else {
                    // The watchdog takes over from here.
                    self.quit_answered();
                    self.start_watchdog(match self.shared.end() {
                        Some(End::Quit) => QUIT_LIMIT_MS,
                        _ => TAKEOVER_LIMIT_MS,
                    });
                }
            }
        }
        self.show_state();
    }

    fn show_state(&mut self) {
        self.tray.update(&self.snapshot);
        self.send_state();
    }

    fn key_changed(&mut self) {
        let foreign = self.key_watch.as_mut().is_some_and(KeyWatch::check);
        if foreign && matches!(self.snapshot.state, CoreState::Starting | CoreState::Ready) {
            log!(Info, "host.foreign_steam");
            self.shared.send(core_thread::TAKEOVER);
            // The core thread may hang, so do not wait for its answer to start the clock.
            self.start_watchdog(TAKEOVER_LIMIT_MS);
        }
    }

    fn quit(&mut self) {
        self.quit_wanted = true;
        if self.quit_unanswered {
            log!(Error, "host.quit_forced");
            self.cut_off();
        }
        self.shared.send(core_thread::QUIT);
        // A repeated request does not extend the clock.
        if !self.quit_pending {
            self.quit_pending = true;
            unsafe { SetTimer(self.hwnd, TIMER_QUIT_ANSWER, QUIT_ANSWER_LIMIT_MS, None) };
        }
    }

    fn quit_answered(&mut self) {
        self.quit_pending = false;
        self.quit_unanswered = false;
        unsafe { KillTimer(self.hwnd, TIMER_QUIT_ANSWER) };
    }

    /// The core hangs, but a game may depend on it. Only the user can decide to end it.
    fn quit_answer_expired(&mut self) {
        let pending = self.quit_pending;
        self.quit_answered();
        if pending {
            log!(Error, "host.quit_unanswered");
            self.quit_unanswered = true;
            self.tray.balloon(TEXT_NOT_RESPONDING, true);
        }
    }

    fn quit_denied(&mut self) {
        log!(Info, "host.quit_denied");
        self.quit_answered();
        self.quit_wanted = false;
        self.tray.balloon(TEXT_GAME_RUNNING, false);
        self.send_ui(HostMsg::Denied(Denial::GamesRunning));
    }

    fn resume(&mut self) {
        if !is_parked(self.shared) {
            self.send_ui(HostMsg::Denied(Denial::NotNow));
            return;
        }
        let site = Site::new(&self.args.mode());
        self.key_watch = watch_key(&site);
        self.shared.resume(site);
        self.snapshot = Snapshot::START;
        self.show_state();
        // The core thread may have changed the state again already.
        self.core_changed();
    }

    /// Windows ends this process soon after this returns.
    fn session_ends(&mut self) {
        self.quit_wanted = true;
        self.shared.send(core_thread::FORCE_QUIT);
        let event = self.shared.finished_event();
        let result = unsafe { WaitForSingleObject(event, SESSION_END_LIMIT_MS) };
        log!(Info, "host.session_end", closed = result == 0);
    }

    // --- Watchdog ---

    /// Does not extend a running clock.
    fn start_watchdog(&mut self, limit_ms: u32) {
        if !self.watchdog {
            self.watchdog = true;
            unsafe { SetTimer(self.hwnd, TIMER_WATCHDOG, limit_ms, None) };
        }
    }

    fn stop_watchdog(&mut self) {
        self.watchdog = false;
        unsafe { KillTimer(self.hwnd, TIMER_WATCHDOG) };
    }

    /// The core thread hangs while it should close the core.
    fn watchdog_expired(&mut self) {
        let armed = self.watchdog;
        self.stop_watchdog();
        // Never cut off a core that a game depends on.
        if !armed || self.shared.snapshot().games > 0 {
            return;
        }
        log!(Error, "host.watchdog");
        self.cut_off();
    }

    /// Ends this process although the core thread still runs. The next start repairs the registry.
    fn cut_off(&mut self) -> ! {
        let end = self.end();
        let had_ui = self.link.is_some();
        // Without us this window would only report that the core has stopped.
        self.link = None;
        self.tray.remove();
        if let End::Park(reason, detail) = end {
            // The successor must not find this window and hand over to a dying process.
            unsafe { DestroyWindow(self.hwnd) };
            let mark = self.mark_successor();
            self.relaunch(reason, detail, had_ui, mark);
        }
        unsafe { TerminateProcess(GetCurrentProcess(), 1) };
        // Not reached: a process that terminates itself does not return from that call.
        std::process::abort()
    }

    /// A user who asked to quit does not want a parked successor.
    fn end(&self) -> End {
        if self.quit_wanted {
            return End::Quit;
        }
        // Still empty if the thread hung before it noticed the takeover.
        self.shared
            .end()
            .unwrap_or(End::Park(ParkReason::StockSteam, 0))
    }

    // --- Window process ---

    fn show_ui(&mut self) {
        if let Some(link) = &self.link {
            if link.exit_code().is_none() {
                bring_to_front(link.pid);
                self.send_ui(HostMsg::Focus);
                return;
            }
            self.ui_exited();
        }
        match UiLink::open(self.hwnd, self.instance.as_deref()) {
            Ok(link) => {
                unsafe {
                    AllowSetForegroundWindow(link.pid);
                    SetTimer(self.hwnd, TIMER_HELLO, HELLO_LIMIT_MS, None);
                }
                self.link = Some(link);
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0) as u32;
                log!(Error, "ui.start_failed", code = Os(code));
                self.tray.balloon(TEXT_NO_WINDOW, true);
            }
        }
    }

    fn ui_exited(&mut self) {
        // Its last words may still be in the queue.
        self.ui_messages();
        if let Some(link) = self.link.take() {
            if link.exit_code() == Some(UI_EXIT_MISMATCH) && !link.greeted {
                self.mismatch();
            }
        }
        self.stop_hello_timer();
    }

    fn ui_messages(&mut self) {
        while let Some(incoming) = self.link.as_ref().and_then(UiLink::receive) {
            let greeted = self.link.as_ref().is_some_and(|link| link.greeted);
            match incoming {
                Incoming::Msg(UiMsg::Hello { proto, build }) if !greeted => {
                    if (proto, build) != (PROTO, BUILD_ID) {
                        self.link = None;
                        self.mismatch();
                        return;
                    }
                    self.stop_hello_timer();
                    if let Some(link) = &mut self.link {
                        link.greeted = true;
                    }
                    self.send_state();
                }
                Incoming::Msg(UiMsg::Resume) if greeted => self.resume(),
                Incoming::Msg(UiMsg::Quit) if greeted => self.quit(),
                Incoming::Msg(_) | Incoming::Broken => {
                    log!(Error, "ui.protocol_error");
                    self.link = None;
                }
            }
        }
    }

    fn hello_expired(&mut self) {
        self.stop_hello_timer();
        if self.link.as_ref().is_some_and(|link| !link.greeted) {
            self.link = None;
            self.mismatch();
        }
    }

    fn stop_hello_timer(&self) {
        unsafe { KillTimer(self.hwnd, TIMER_HELLO) };
    }

    fn mismatch(&self) {
        log!(Error, "ui.mismatch");
        self.tray.balloon(TEXT_MISMATCH, true);
    }

    fn send_state(&mut self) {
        // Before the hello of the window we do not know that it understands us.
        if self.link.as_ref().is_some_and(|link| link.greeted) {
            self.send_ui(HostMsg::State(self.snapshot));
        }
    }

    fn send_ui(&mut self, msg: HostMsg) {
        if self.link.as_ref().is_some_and(|link| !link.send(msg)) {
            log!(Error, "ui.hangs");
            self.link = None;
        }
    }

    // --- End ---

    fn tear_down(mut self, mutex: HostMutex) {
        self.key_watch = None;
        let mut had_ui = false;
        if let Some(link) = self.link.take() {
            had_ui = link.exit_code().is_none();
            link.send(HostMsg::Bye(match self.end() {
                End::Quit => ByeReason::Quit,
                End::Park(..) => ByeReason::Restarting,
            }));
            link.exited_within(UI_BYE_LIMIT);
        }
        self.tray.remove();
        // Nobody read the queue while we waited for the window. After DestroyWindow a sender
        // learns that we are gone, but a Quit from before must still count.
        self.take_late_quit();
        let end = self.end();
        // Before the mutex is free, so that `--quit` never finds a moment in which nothing seems to run.
        let mark = match end {
            End::Park(..) => self.mark_successor(),
            End::Quit => None,
        };
        unsafe { DestroyWindow(self.hwnd) };
        drop(mutex);
        if let End::Park(reason, detail) = end {
            self.relaunch(reason, detail, had_ui, mark);
        }
    }

    fn take_late_quit(&mut self) {
        let Some(ids) = IDS.get() else {
            return;
        };
        let mut msg: MSG = unsafe { zeroed() };
        while unsafe { PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) } != 0 {
            self.quit_wanted |= asks_to_quit(ids, msg.message, msg.wParam);
        }
    }

    /// Without the mark everything still works, except that a Quit in the next moment can be lost.
    fn mark_successor(&self) -> Option<SuccessorMark> {
        SuccessorMark::new(self.instance.as_deref())
            .inspect_err(mark_failed)
            .ok()
    }

    /// Starts a fresh process that does not load the core until the user resumes.
    fn relaunch(
        &self,
        reason: ParkReason,
        detail: u16,
        with_ui: bool,
        mark: Option<SuccessorMark>,
    ) {
        let mut args = vec![format!("--parked={}:{detail}", reason.code())];
        if let Some(mock) = &self.args.mock {
            args.push(format!("--mock={}", mock.text));
        }
        if !with_ui {
            args.push("--tray".to_owned());
        }
        match spawn::start_self(&args) {
            Ok(child) => {
                log!(Info, "host.relaunched", park = Code(reason.code()));
                if let Some(Err(e)) = mark.map(|mark| mark.give_to(&child)) {
                    mark_failed(&e);
                }
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0) as u32;
                log!(Error, "host.relaunch_failed", code = Os(code));
            }
        }
    }
}

/// What the shell sends when the icon is chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// The process that the user just clicked is this one, so only we may move the focus.
fn bring_to_front(pid: u32) {
    unsafe extern "system" fn visit(hwnd: HWND, pid: LPARAM) -> BOOL {
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner);
        // The event loop has a helper window that counts as visible, but it has no title.
        if owner != pid as u32 || IsWindowVisible(hwnd) == 0 || GetWindowTextLengthW(hwnd) == 0 {
            return 1;
        }
        if IsIconic(hwnd) != 0 {
            // Asynchronous, because the window may hang.
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        0
    }
    unsafe {
        AllowSetForegroundWindow(pid);
        EnumWindows(Some(visit), pid as LPARAM);
    }
}
