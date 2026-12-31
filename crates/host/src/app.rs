//! The `fs-main` thread: hidden window, message loop and everything that happens on it.

use std::cell::RefCell;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use fasteam_auth::{Input, Start, Step, Vault};
use fasteam_core::{KeyWatch, Site};
use fasteam_ipc::{
    control, ByeReason, CoreState, Denial, HostMsg, LibGap, Note, ParkReason, Snapshot, UiMsg,
    BUILD_ID, PROTO,
};
use fasteam_log::{data_dir, log, Code, Count, Os};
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

use crate::account::{Account, CoreAuth};
use crate::args::{self, Args};
use crate::core_thread::{self, End, Setup, Shared, SiteResult};
use crate::desk::Change;
use crate::library::LoadResult;
use crate::sign_in::{self, SignIn};
use crate::spawn::{self, wide, SuccessorMark};
use crate::tray::{self, Tray};
use crate::ui_link::{Incoming, Outgoing, UiLink, WM_UI};
use crate::{HostMutex, PRODUCT};

const TIMER_WATCHDOG: usize = 1;
const TIMER_HELLO: usize = 2;
const TIMER_QUIT_ANSWER: usize = 3;
const TIMER_REFRESH: usize = 4;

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
const TEXT_UNINSTALLING: &str = "A game is being uninstalled. Quit when it has finished.";
const TEXT_NOT_RESPONDING: &str =
    "The Steam core is not responding. Choose Quit again to force it. \
     A running game may stop working.";
const TEXT_MISMATCH: &str = "Program files do not match. Unpack all files of one version again.";
const TEXT_NO_WINDOW: &str = "The window could not be opened.";

/// Times the wait of `fs-main` returned.
static WAKES: AtomicU32 = AtomicU32::new(0);
/// The current window was given a complete library.
static LIBRARY_SENT: AtomicBool = AtomicBool::new(false);
static SHARED: OnceLock<Shared> = OnceLock::new();
static IDS: OnceLock<MessageIds> = OnceLock::new();

/// For the live tests.
#[cfg(feature = "attended")]
pub fn wakes() -> u32 {
    WAKES.load(SeqCst)
}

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
    account: Account,
    sign_in: SignIn,
    /// The core thread was asked to read the library for the current window.
    library_on: bool,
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
    let sign_in = SignIn::new(hwnd, &mode);
    let setup = Setup {
        mode,
        site,
        parked: args.parked,
        vault: data_dir(instance.as_deref()).map(Vault::new),
        no_library: args.no_library,
        revoke_only: args.revoke_only,
        content_test: args.content_test,
    };
    core_thread::start(shared, hwnd, setup)?;

    let snapshot = shared.snapshot();
    let mut app = App {
        hwnd,
        tray: Tray::new(hwnd, args.mock.is_some(), &snapshot),
        instance,
        shared,
        snapshot,
        key_watch,
        link: None,
        account: Account::new(),
        sign_in,
        library_on: false,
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
    app.auth_changed();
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
        sign_in::WM_AUTH,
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

/// The LPARAM of the two messages that something was denied.
fn denial(value: LPARAM) -> Denial {
    Denial::from_u8(value as u8).unwrap_or(Denial::GamesRunning)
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
        control::QUERY_LIBRARY => LIBRARY_SENT.load(SeqCst).into(),
        control::QUERY_DOWNLOADS => shared.downloads.load(SeqCst).into(),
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
                TIMER_REFRESH => self.refresh_expired(),
                _ => {}
            },
            WM_UI => self.ui_messages(),
            core_thread::WM_CORE => match w {
                core_thread::CHANGED => self.core_changed(),
                core_thread::DENIED => self.quit_denied(denial(l)),
                core_thread::AUTH_CHANGED => self.auth_changed(),
                core_thread::LIBRARY_READY => self.library_ready(),
                core_thread::SIGN_OUT_DENIED => {
                    self.send_ui(HostMsg::Denied(denial(l)));
                }
                core_thread::CONTENT_CHANGED => self.content_changed(),
                core_thread::FINISHED => {
                    self.finished = true;
                    // An open menu would keep us in its own message loop.
                    unsafe { EndMenu() };
                }
                _ => {}
            },
            sign_in::WM_AUTH => match w {
                sign_in::STEP => self.attempt_steps(),
                sign_in::ENDED => {
                    if let Err(e) = self.sign_in.thread_ended() {
                        self.attempt_not_started(&e);
                    }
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
        if snapshot.state != CoreState::Ready {
            self.cancel_attempt();
        }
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
        self.show_tip();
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

    fn quit_denied(&mut self, why: Denial) {
        log!(Info, "host.quit_denied", why = Code(why.code()));
        self.quit_answered();
        self.quit_wanted = false;
        let text = match why {
            Denial::Busy => TEXT_UNINSTALLING,
            _ => TEXT_GAME_RUNNING,
        };
        self.tray.balloon(text, false);
        self.send_ui(HostMsg::Denied(why));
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

    // --- Sign-in ---

    fn show_tip(&mut self) {
        let signed_in = self.account.core().is_in();
        let downloads = self.shared.downloads.load(SeqCst);
        self.tray.update(&self.snapshot, signed_in, downloads);
    }

    fn auth_changed(&mut self) {
        self.account.set_core(self.shared.auth(), Instant::now());
        // Only filled if a sign-out leaves something to tell Valve.
        let over = |auth: &CoreAuth| {
            matches!(
                auth,
                CoreAuth::Out(..) | CoreAuth::Held(Note::NotRemoved, _)
            )
        };
        if over(self.account.core()) {
            if let Some(session) = self.shared.take_session() {
                self.sign_in.revoke(session);
            }
        }
        self.show_tip();
        if !self.account.core().is_in() {
            self.stop_library();
        }
        self.show_account();
    }

    /// Tells a greeted window everything about the sign-in and the library.
    fn show_account(&mut self) {
        let listens = |link: &UiLink| link.greeted && !link.refreshing;
        if !self.link.as_ref().is_some_and(listens) {
            return;
        }
        match self.account.core() {
            CoreAuth::In { .. } => {
                if self.link.as_ref().is_some_and(|link| link.knows_password) {
                    return self.refresh_window();
                }
                self.send_auth();
                if !self.library_on {
                    self.library_on = true;
                    self.send_ui(HostMsg::LibNone(LibGap::Reading));
                    self.shared.send(core_thread::LIB_ON);
                }
            }
            CoreAuth::Out(..) => {
                self.send_auth();
                self.send_ui(HostMsg::LibNone(LibGap::SignedOut));
            }
            _ => self.send_auth(),
        }
    }

    fn send_auth(&mut self) {
        self.send_ui(HostMsg::Auth(self.account.view()));
    }

    /// Whether the sign-in service may be used now. This checks the state of the core thread, not
    /// only what the last message said about it.
    fn may_start(&self) -> bool {
        self.shared.snapshot().state == CoreState::Ready && self.shared.auth().may_start()
    }

    fn start_attempt(&mut self, start: Start) {
        if !self.may_start() {
            return self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        self.sign_in.cancel();
        if !self.account.refuse_limited(Instant::now()) {
            match self.sign_in.start(start) {
                Ok(number) => self.account.attempt_started(number),
                Err(e) => return self.attempt_not_started(&e),
            }
        }
        self.send_auth();
    }

    fn attempt_not_started(&mut self, e: &io::Error) {
        let code = e.raw_os_error().unwrap_or(0);
        log!(Error, "auth.start_failed", code = Os(code as u32));
        self.sign_in.cancel();
        self.account
            .attempt_failed(Note::Other, code, Instant::now());
        self.send_auth();
    }

    fn attempt_steps(&mut self) {
        // The number is asked for every time, because the last step ends the attempt.
        while let Some((number, step)) = self.sign_in.number().zip(self.sign_in.receive()) {
            match step {
                Step::View(view) => self.account.attempt_moved(number, view),
                Step::Failed { note, code } => {
                    self.sign_in.cancel();
                    self.account.attempt_failed(note, code, Instant::now());
                }
                Step::Done(session) => {
                    self.sign_in.cancel();
                    self.account.clear_attempt();
                    let ready = self.shared.snapshot().state == CoreState::Ready;
                    if ready && self.shared.log_on(session) {
                        self.account.set_core(self.shared.auth(), Instant::now());
                    }
                }
            }
            self.send_auth();
        }
    }

    /// Without a request to Valve: the attempt just stops.
    fn cancel_attempt(&mut self) {
        if self.sign_in.number().is_some() {
            self.sign_in.cancel();
            self.account.clear_attempt();
            self.send_auth();
        }
    }

    fn use_saved(&mut self) {
        let ready = self.shared.snapshot().state == CoreState::Ready;
        if !ready || !self.shared.use_saved() {
            return self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        self.sign_in.cancel();
        self.account.clear_attempt();
        self.account.set_core(self.shared.auth(), Instant::now());
        self.send_auth();
    }

    fn sign_out(&mut self) {
        let ready = self.shared.snapshot().state == CoreState::Ready;
        if !ready || !self.shared.auth().may_sign_out() {
            return self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        self.sign_in.cancel();
        self.account.clear_attempt();
        self.shared.send(core_thread::SIGN_OUT);
        self.send_auth();
    }

    fn library_ready(&mut self) {
        let load = self.shared.take_load();
        // A reading for an earlier window or an earlier sign-in is of no use.
        if !self.library_on {
            return;
        }
        match load {
            Some(LoadResult::Ready(load)) => {
                self.send(Outgoing::Load(load));
                LIBRARY_SENT.store(self.link.is_some(), SeqCst);
            }
            Some(LoadResult::Unavailable) => {
                LIBRARY_SENT.store(false, SeqCst);
                self.send_ui(HostMsg::LibNone(LibGap::Unavailable));
            }
            None => {}
        }
    }

    fn stop_library(&mut self) {
        LIBRARY_SENT.store(false, SeqCst);
        if std::mem::take(&mut self.library_on) {
            self.shared.send(core_thread::LIB_OFF);
            drop(self.shared.take_load());
        }
    }

    // --- Downloads ---

    fn content_changed(&mut self) {
        self.show_tip();
        if self.shared.announce() {
            self.send(Outgoing::Content);
        }
    }

    fn change(&mut self, change: Change) {
        // The core thread does all other checks. On an error the answer lies on the desk already.
        if let Err(why) = self.shared.change(change) {
            log!(
                Warn,
                "dl.refused",
                act = Code(change.act.code()),
                why = Code(why.code())
            );
            self.content_changed();
        }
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
        self.drop_link();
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
        // In a window the owner could remove the job of the script.
        if self.args.content_test.is_some() {
            return;
        }
        if let Some(link) = &self.link {
            if link.refreshing {
                return; // the new window is on its way
            }
            if link.exit_code().is_none() {
                bring_to_front(link.pid);
                self.send_ui(HostMsg::Focus);
                return;
            }
            self.ui_exited();
        }
        match UiLink::open(self.hwnd, self.instance.as_deref(), self.shared) {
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
        if let Some(link) = self.drop_link() {
            if link.exit_code() == Some(UI_EXIT_MISMATCH) && !link.greeted {
                self.mismatch();
            }
            if link.refreshing {
                drop(link);
                self.show_ui();
            }
        }
    }

    /// The window is gone or has to go. Whatever was going on for it ends as well.
    fn drop_link(&mut self) -> Option<UiLink> {
        self.stop_hello_timer();
        unsafe { KillTimer(self.hwnd, TIMER_REFRESH) };
        let link = self.link.take();
        self.stop_library();
        self.shared.close_window();
        self.cancel_attempt();
        // The next window must not name the error of an attempt that it knows nothing about.
        self.account.clear_attempt();
        link
    }

    /// Replaces a window that has seen a password by a new process, as its memory cannot be wiped.
    fn refresh_window(&mut self) {
        self.shared.close_window();
        self.send_ui(HostMsg::Bye(ByeReason::Refresh));
        if let Some(link) = &mut self.link {
            log!(Info, "ui.refresh");
            link.refreshing = true;
            let limit = UI_BYE_LIMIT.as_millis() as u32;
            unsafe { SetTimer(self.hwnd, TIMER_REFRESH, limit, None) };
        }
    }

    fn refresh_expired(&mut self) {
        unsafe { KillTimer(self.hwnd, TIMER_REFRESH) };
        // `ui_exited` opens the new window as soon as this one is gone.
        if let Some(link) = self.link.as_ref().filter(|link| link.refreshing) {
            link.terminate();
        }
    }

    fn ui_messages(&mut self) {
        while let Some(incoming) = self.link.as_ref().and_then(UiLink::receive) {
            let greeted = self.link.as_ref().is_some_and(|link| link.greeted);
            match incoming {
                Incoming::Msg(UiMsg::Hello { proto, build }) if !greeted => {
                    if (proto, build) != (PROTO, BUILD_ID) {
                        self.drop_link();
                        self.mismatch();
                        return;
                    }
                    self.stop_hello_timer();
                    if let Some(link) = &mut self.link {
                        link.greeted = true;
                    }
                    self.send_state();
                    self.show_account();
                    self.shared.open_window();
                }
                Incoming::Msg(msg) if greeted => self.request(msg),
                Incoming::Msg(_) | Incoming::Broken => self.protocol_error(),
            }
        }
    }

    fn request(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::Hello { .. } => self.protocol_error(),
            UiMsg::Resume => self.resume(),
            UiMsg::Quit => self.quit(),
            UiMsg::StartQr => self.start_attempt(Start::Qr),
            UiMsg::StartPassword { account, password } => {
                if let Some(link) = &mut self.link {
                    link.knows_password = true;
                }
                self.start_attempt(Start::Password { account, password });
            }
            UiMsg::GuardCode {
                attempt,
                kind,
                code,
            } => {
                if self.sign_in.number() == Some(attempt) {
                    self.sign_in.input(Input::Code { kind, code });
                }
            }
            UiMsg::CancelSignIn { attempt } => {
                if self.sign_in.number() == Some(attempt) {
                    self.cancel_attempt();
                }
            }
            UiMsg::SignOut => self.sign_out(),
            UiMsg::UseSaved => self.use_saved(),
            UiMsg::Watch(what) => self.shared.watch(what),
            UiMsg::Change {
                request,
                act,
                app,
                arg,
            } => self.change(Change {
                request,
                act,
                app,
                arg,
            }),
            UiMsg::Look(_)
            | UiMsg::Own(_)
            | UiMsg::Say { .. }
            | UiMsg::Seen { .. }
            | UiMsg::Older { .. }
            | UiMsg::Web { .. } => {}
        }
    }

    fn protocol_error(&mut self) {
        log!(Error, "ui.protocol_error");
        self.drop_link();
    }

    fn hello_expired(&mut self) {
        self.stop_hello_timer();
        if self.link.as_ref().is_some_and(|link| !link.greeted) {
            self.drop_link();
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
        self.send(Outgoing::Msg(msg));
    }

    fn send(&mut self, item: Outgoing) {
        let Some(link) = &self.link else {
            return;
        };
        // After its goodbye the window reads nothing more, and that is no hang.
        if !link.refreshing && !link.send(item) {
            log!(Error, "ui.hangs");
            self.drop_link();
        }
    }

    // --- End ---

    fn tear_down(mut self, mutex: HostMutex) {
        self.key_watch = None;
        let mut had_ui = false;
        if let Some(link) = self.link.take() {
            had_ui = link.refreshing || link.exit_code().is_none();
            link.send(Outgoing::Msg(HostMsg::Bye(match self.end() {
                End::Quit => ByeReason::Quit,
                End::Park(..) => ByeReason::Restarting,
            })));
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
        if self.args.no_library {
            args.push(args::NO_LIBRARY.to_owned());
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
