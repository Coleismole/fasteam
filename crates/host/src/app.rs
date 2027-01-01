//! The `fs-main` thread: hidden window, message loop and everything that happens on it.

use std::cell::RefCell;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::OwnedHandle;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hushwisp_auth::{Input, Start, Step, Vault};
use hushwisp_core::{KeyWatch, Site};
use hushwisp_ipc::{
    control, ByeReason, CoreState, Denial, HostMsg, LibGap, Note, Notify, Own, Page, ParkReason,
    PlayOrder, PlayWhy, RunAct, RunStep, Show, Snapshot, UiMsg, BUILD_ID, PROTO,
};
use hushwisp_log::{data_dir, log, Code, Count, Os};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, SetProcessShutdownParameters, TerminateProcess, WaitForSingleObject,
    INFINITE,
};
use windows_sys::Win32::UI::Shell::{NINF_KEY, NIN_BALLOONUSERCLICK, NIN_SELECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EndMenu, EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, KillTimer, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, ShowWindowAsync, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SW_RESTORE, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU,
    WM_ENDSESSION, WM_QUERYENDSESSION, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::account::{Account, CoreAuth};
use crate::args::{self, Args};
#[cfg(feature = "attended")]
use crate::core_thread::social_test::{WebScript, WebStep};
use crate::core_thread::{self, End, RunClock, RunState, Setup, Shared, SiteResult};
use crate::desk::Change;
use crate::library::LoadResult;
use crate::settings::Keeper;
use crate::sign_in::{self, SignIn};
use crate::social::{Order, Target};
use crate::spawn::{self, wide, Environment, SuccessorMark};
use crate::tray::{self, Tray};
use crate::ui_link::{Incoming, Outgoing, UiLink, WM_UI};
use crate::update::{self, Updates};
use crate::web_link::{self, WebLink};
use crate::{pc, HostMutex, PRODUCT};

#[path = "app_update.rs"]
mod updates;

use updates::Asked;

const TIMER_WATCHDOG: usize = 1;
const TIMER_HELLO: usize = 2;
const TIMER_QUIT_ANSWER: usize = 3;
const TIMER_REFRESH: usize = 4;
const TIMER_WEB_HELLO: usize = 5;
const TIMER_WEB_WAIT: usize = 6;
const TIMER_UPDATE_ANSWER: usize = 8;
#[cfg(feature = "attended")]
const TIMER_WEB_TEST: usize = 7;

const TAKEOVER_LIMIT_MS: u32 = 5_000;
/// The same while a run of a game is open, until the core thread says how far it is.
const RUN_LIMIT_MS: u32 = 35_000;
const QUIT_LIMIT_MS: u32 = 10_000;
/// For the core to deny a Quit or to begin to stop.
const QUIT_ANSWER_LIMIT_MS: u32 = 10_000;
const HELLO_LIMIT_MS: u32 = 10_000;
/// How long a click waits for the end of the last web view.
const WEB_WAIT_LIMIT_MS: u32 = 10_000;
const SESSION_END_LIMIT_MS: u32 = 4_000;
const UI_BYE_LIMIT: Duration = Duration::from_secs(2);

/// Exit code of the window process for a different protocol or build.
const UI_EXIT_MISMATCH: u32 = 4;

const TEXT_GAME_RUNNING: &str = "A game is running. Close it first, then quit.";
const TEXT_UNINSTALLING: &str = "A game is being uninstalled. Quit when it has finished.";
const TEXT_STOPPING: &str = "The start is being stopped. Quit again in a moment.";
const TEXT_SAVING: &str = "Your save is being copied to the Steam cloud.";
/// For a game whose cloud is off.
const TEXT_STAYS: &str = "hushwisp is looking after the save of a game. Quit again in a moment.";
const TEXT_SLOW_SAVE: &str = "Quit again to stop. This save then stays on this PC only.";
const TEXT_NOT_SAVED: &str = "A save is not in the cloud yet.";
const TEXT_PAYMENT: &str = "A payment page is open. Finish or close it first.";
const TEXT_NOT_RESPONDING: &str =
    "The Steam core is not responding. Choose Quit again to force it. \
     A running game may stop working.";
const TEXT_MISMATCH: &str = "Program files do not match. Unpack all files of one version again.";
const TEXT_NO_WINDOW: &str = "The window could not be opened.";

/// Times the wait of `fs-main` returned.
static WAKES: AtomicU32 = AtomicU32::new(0);
/// The answer to `QUERY_SETUP_QUIT`.
static SETUP_QUIT: AtomicU32 = AtomicU32::new(0);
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
    quit_for_setup: u32,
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
    web: WebLink,
    /// What the next window has to open.
    show: Option<Show>,
    /// What a click on the last balloon opens.
    target: Target,
    account: Account,
    sign_in: SignIn,
    /// The clocks for the web program that run.
    web_silent: bool,
    web_waiting: bool,
    /// The core thread was asked to read the library for the current window.
    library_on: bool,
    #[cfg(feature = "attended")]
    web_script: Option<WebScript>,
    watchdog: bool,
    /// It has the long limit of a run.
    watches_run: bool,
    /// Windows shows a reason if somebody ends the session now.
    blocks_end: bool,
    quit_wanted: bool,
    /// The clock for the answer to a Quit runs.
    quit_pending: bool,
    /// The user was told that the core does not answer, so the next Quit may force the end.
    quit_unanswered: bool,
    /// Our setup has asked us to quit, and nobody has answered yet. The user knows nothing of it.
    setup_asks: bool,
    /// The user has not accepted the first page. The core must not be opened.
    welcome: bool,
    updates: Updates,
    asked: Option<Asked>,
    /// The setup that we have started.
    setup: Option<OwnedHandle>,
    /// This copy can be replaced, but not if it has admin rights.
    installed: bool,
    admin: bool,
    /// How often we still try to delete an old setup.
    tidy_left: u32,
    finished: bool,
}

/// Returns after a normal end. A parked successor has been started by then if one is needed.
///
/// `welcome`: the first page is due, so the core stays closed.
pub fn run(
    mut args: Args,
    instance: Option<String>,
    mutex: HostMutex,
    environment: Environment,
    keeper: Keeper,
    welcome: bool,
) -> io::Result<()> {
    let id = |name| unsafe { RegisterWindowMessageW(wide(name).as_ptr()) };
    IDS.get_or_init(|| MessageIds {
        show: id(control::MSG_SHOW),
        quit: id(control::MSG_QUIT),
        quit_for_setup: id(control::MSG_QUIT_FOR_SETUP),
        query: id(control::MSG_QUERY),
        taskbar_created: id("TaskbarCreated"),
    });
    let shared = Shared::new()?;
    let shared = SHARED.get_or_init(|| shared);
    let hwnd = create_window(instance.as_deref())?;

    args.parked = match welcome {
        true => Some((ParkReason::Welcome, 0)),
        // The page was accepted since.
        false => args.parked.filter(|(why, _)| *why != ParkReason::Welcome),
    };
    let mode = args.mode();
    let site = Site::new(&mode);
    // Watch before the core opens, so that no start of stock Steam falls in between.
    let key_watch = match args.parked {
        None => watch_key(&site),
        Some(_) => None,
    };
    let sign_in = SignIn::new(hwnd, &mode);
    let data = data_dir(instance.as_deref());
    let mock = args.mock.as_ref().map(|mock| &mock.spec);
    let own = mock.and_then(|spec| spec.presence);
    shared.load_settings(keeper, own);
    let selftest = mock.is_some_and(|spec| spec.web_selftest);
    let web = WebLink::new(
        hwnd,
        instance.clone(),
        selftest,
        environment.clone(),
        data.clone(),
    );
    let folder = pc::update_folder(instance.as_deref());
    let updates = Updates::new(&mode, hwnd, data.clone(), folder, &shared.clock);
    let setup = Setup {
        mode,
        site,
        parked: args.parked,
        vault: data.clone().map(Vault::new),
        no_library: args.no_library,
        revoke_only: args.revoke_only,
        content_test: args.content_test,
        no_announce: args.no_announce,
        social_test: args.social_test,
        play_test: args.play_test,
        data,
        environment,
    };
    // A game is asked to end before us, or its save would come too late.
    unsafe { SetProcessShutdownParameters(0x200, 0) };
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
        web,
        show: None,
        target: Target::None,
        account: Account::new(),
        sign_in,
        web_silent: false,
        web_waiting: false,
        library_on: false,
        #[cfg(feature = "attended")]
        web_script: None,
        watchdog: false,
        watches_run: false,
        blocks_end: false,
        quit_wanted: false,
        quit_pending: false,
        quit_unanswered: false,
        setup_asks: false,
        welcome,
        updates,
        asked: None,
        setup: None,
        installed: false,
        admin: pc::has_admin_rights(),
        tidy_left: 0,
        finished: false,
        args,
    };
    app.web.clean(shared.settings().keep_web);
    app.web_changed();
    // The page has to be seen, however we were started.
    if !app.args.tray || welcome {
        app.show_ui();
    }
    app.begin_updates();
    #[cfg(feature = "attended")]
    app.begin_web_test();
    // The first state may have been posted before there was an app to handle it.
    app.core_changed();
    app.auth_changed();
    if app.args.not_saved {
        app.save_not_safe();
    }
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
        let (handles, count) = with_app(|app| app.wait_handles());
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
            let handle = handles[woke as usize];
            with_app(|app| {
                if app.link.as_ref().map(UiLink::process) == Some(handle) {
                    app.ui_exited();
                } else if app.web.process() == Some(handle) {
                    app.web_exited();
                } else if app.setup_handle() == Some(handle) {
                    app.setup_exited();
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
    if msg == WM_QUERYENDSESSION {
        let blocks = SHARED.get().is_some_and(|shared| shared.run().blocks_end);
        return (!blocks).into();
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
        update::WM_UPDATE,
        web_link::WM_WEB,
        ids.show,
        ids.quit,
        ids.quit_for_setup,
        ids.taskbar_created,
    ]
    .contains(&msg);
    if !handled {
        return DefWindowProcW(hwnd, msg, w, l);
    }

    // The menu runs its own message loop, so it must open without a borrow.
    if msg == tray::WM_TRAY && low_word(l) == WM_CONTEXTMENU {
        let resume = SHARED.get().is_some_and(may_resume);
        let at = POINT {
            x: i32::from(w as u16 as i16),
            y: i32::from((w >> 16) as u16 as i16),
        };
        tray::show_menu(hwnd, at, resume);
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
    msg == WM_CLOSE
        || msg == ids.quit
        || msg == ids.quit_for_setup
        || (msg == WM_COMMAND && w & 0xffff == tray::QUIT)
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
        control::QUERY_SOCIAL => {
            let web = match shared.web.load(SeqCst) {
                true => control::SOCIAL_WEB,
                false => 0,
            };
            (shared.social(|desk| desk.query()) | web) as u64
        }
        control::QUERY_PLAY => shared.play.load(SeqCst).into(),
        control::QUERY_SETUP_QUIT => SETUP_QUIT.load(SeqCst).into(),
        _ => 0,
    };
    answer as LRESULT
}

fn is_parked(shared: &Shared) -> bool {
    shared.snapshot().state == CoreState::Parked
}

/// From the menu, where nobody can accept the first page.
fn may_resume(shared: &Shared) -> bool {
    is_parked(shared) && shared.snapshot().park != ParkReason::Welcome
}

impl App {
    fn wait_handles(&self) -> ([HANDLE; 4], u32) {
        let ui = self.link.as_ref().map(UiLink::process);
        let key = self.key_watch.as_ref().map(KeyWatch::handle);
        let mut handles = [null_mut(); 4];
        let mut count = 0;
        let others = self.web.process().into_iter().chain(self.setup_handle());
        for handle in ui.into_iter().chain(key).chain(others) {
            handles[count] = handle;
            count += 1;
        }
        (handles, count as u32)
    }

    fn on_message(&mut self, ids: &MessageIds, msg: u32, w: WPARAM, l: LPARAM) {
        if self.finished {
            // Too late for anything but the choice between an end and a parked successor.
            self.quit_wanted |= asks_to_quit(ids, msg, w);
            return;
        }
        match msg {
            _ if msg == ids.quit_for_setup => self.quit_for_setup(),
            _ if asks_to_quit(ids, msg, w) => self.quit(),
            WM_COMMAND => match w & 0xffff {
                tray::OPEN => self.show_ui(),
                tray::RESUME => self.resume(),
                tray::GAMES => self.show_at(Show::Games),
                tray::FRIENDS => self.show_at(Show::Friends),
                tray::DOWNLOADS => self.show_at(Show::Downloads),
                tray::STORE => self.open_web(Page::Store, 0),
                _ => {}
            },
            WM_ENDSESSION if w != 0 => self.session_ends(),
            WM_TIMER => match w {
                TIMER_WATCHDOG => self.watchdog_expired(),
                TIMER_HELLO => self.hello_expired(),
                TIMER_QUIT_ANSWER => self.quit_answer_expired(),
                TIMER_REFRESH => self.refresh_expired(),
                TIMER_WEB_HELLO => self.web_hello_expired(),
                TIMER_WEB_WAIT => self.web_wait_expired(),
                TIMER_UPDATE_ANSWER => self.update_unanswered(),
                #[cfg(feature = "attended")]
                TIMER_WEB_TEST => self.follow_web_test(),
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
                core_thread::SOCIAL_CHANGED => self.social_changed(),
                core_thread::SOCIAL_NOTICE => self.give_notice(),
                core_thread::SOCIAL_ENDED => {
                    self.target = Target::None;
                    self.social_changed();
                }
                core_thread::SIGNED_OUT => {
                    self.web.end_view(self.keep_web());
                    self.clean_web();
                }
                core_thread::OTHER_ACCOUNT => self.clean_web(),
                core_thread::RUN_CHANGED => self.run_changed(),
                core_thread::SAVE_IS_SLOW => self.balloon(TEXT_SLOW_SAVE, false),
                core_thread::SAVE_NOT_SAFE => self.save_not_safe(),
                core_thread::OPEN_LICENCE => self.open_licence(),
                core_thread::MAY_UPDATE_ANSWER => self.update_answered(l),
                core_thread::LOOK_DUE => self.look_due(),
                core_thread::TIDY_DUE => self.tidy(),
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
            web_link::WM_WEB => match w {
                web_link::MESSAGE => self.web_messages(),
                web_link::CLEANED => {
                    let opened = self.web.cleaned(self.keep_web());
                    self.web_opened(opened);
                }
                _ => {}
            },
            update::WM_UPDATE => self.update_news(),
            tray::WM_TRAY => match low_word(l) {
                NIN_SELECT | NIN_KEYSELECT => self.show_ui(),
                NIN_BALLOONUSERCLICK => self.balloon_clicked(),
                _ => {}
            },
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
                self.stop_updates();
                let run = self.shared.run();
                if run.clock != RunClock::NoRun {
                    self.follow_run_clock(run);
                } else if snapshot.games > 0 {
                    self.stop_watchdog();
                } else {
                    // The watchdog takes over from here.
                    self.quit_answered();
                    self.end_run_watch();
                    self.start_watchdog(match self.shared.end() {
                        Some(End::Quit) => QUIT_LIMIT_MS,
                        _ if self.shared.has_errand() => QUIT_LIMIT_MS,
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
            match self.shared.run().clock {
                RunClock::NoRun => self.start_watchdog(TAKEOVER_LIMIT_MS),
                _ => self.watch_run(RUN_LIMIT_MS),
            }
        }
    }

    // --- The run of a game ---

    fn run_changed(&mut self) {
        let run = self.shared.run();
        self.show_tip();
        if run.blocks_end != self.blocks_end {
            self.blocks_end = run.blocks_end;
            unsafe { ShutdownBlockReasonDestroy(self.hwnd) };
        }
        if run.blocks_end {
            let text = match run.step {
                RunStep::Saving if run.stays => "Looking after a save",
                RunStep::Saving => "Saving to the Steam cloud",
                _ => "A game is running",
            };
            unsafe { ShutdownBlockReasonCreate(self.hwnd, wide(text).as_ptr()) };
        }
        if self.snapshot.state == CoreState::Stopping {
            match run.clock {
                RunClock::NoRun if self.snapshot.games == 0 => {
                    self.end_run_watch();
                    self.start_watchdog(TAKEOVER_LIMIT_MS);
                }
                RunClock::NoRun => {}
                _ => self.follow_run_clock(run),
            }
        }
    }

    /// Only the core thread knows when the game has ended and how long its save may take.
    fn follow_run_clock(&mut self, run: RunState) {
        let limit = match run.clock {
            RunClock::NoRun | RunClock::Open => return,
            RunClock::Game => return self.stop_watchdog(),
            RunClock::At(at) => at.saturating_sub(self.shared.now()),
        };
        self.watch_run(limit.clamp(1, RUN_LIMIT_MS.into()) as u32);
    }

    fn watch_run(&mut self, limit_ms: u32) {
        self.stop_watchdog();
        self.start_watchdog(limit_ms);
        self.watches_run = true;
    }

    /// The run is over, and two live cores side by side get no more time than without one.
    fn end_run_watch(&mut self) {
        if self.watches_run {
            self.stop_watchdog();
        }
    }

    /// Without a name, whatever the user has chosen for notices.
    fn save_not_safe(&mut self) {
        if self.link.is_none() && self.shared.settings().notify != Notify::Off {
            log!(Info, "play.told");
            self.balloon(TEXT_NOT_SAVED, false);
        }
    }

    fn play_order(&mut self, order: PlayOrder) {
        if let PlayOrder::Act {
            request,
            app,
            what: RunAct::InSteam,
        } = order
        {
            // As for a Quit.
            if self.web.is_payment() {
                self.shared.answer_play(request, app, PlayWhy::Busy);
                self.content_changed();
                return self.send_ui(HostMsg::Denied(Denial::Payment));
            }
        }
        if self.shared.refuse_play_order(order) {
            self.content_changed();
        }
    }

    fn open_licence(&mut self) {
        let Some(page) = self.shared.take_licence() else {
            return;
        };
        self.web.open_licence(page, self.keep_web());
        self.web_changed();
    }

    fn quit(&mut self) {
        // From here on it is the user who waits for an answer.
        self.setup_asks = false;
        // At a takeover the page ends anyway, and a forced end is never denied.
        let stops = self.shared.snapshot().state == CoreState::Stopping;
        if self.web.is_payment() && !self.quit_unanswered && !stops {
            return self.quit_denied(Denial::Payment);
        }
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

    /// As `quit`, but it never forces an end, it is no first Quit after which the next one could, and
    /// it says nothing to the user: the setup does that.
    fn quit_for_setup(&mut self) {
        let asked = (SETUP_QUIT.load(SeqCst) >> 1) + 1;
        SETUP_QUIT.store(asked << 1, SeqCst);
        log!(Info, "host.setup_asks");
        if self.quit_pending {
            return; // the user was first, and one end is enough
        }
        self.setup_asks = true;
        let stops = self.shared.snapshot().state == CoreState::Stopping;
        if self.web.is_payment() && !stops {
            return self.quit_denied(Denial::Payment);
        }
        self.quit_wanted = true;
        self.shared.send(core_thread::QUIT_FOR_SETUP);
        unsafe { SetTimer(self.hwnd, TIMER_QUIT_ANSWER, QUIT_ANSWER_LIMIT_MS, None) };
    }

    /// Everything goes on as if the setup had not asked.
    fn deny_setup(&mut self) {
        self.setup_asks = false;
        self.quit_wanted = false;
        SETUP_QUIT.fetch_or(1, SeqCst);
        unsafe { KillTimer(self.hwnd, TIMER_QUIT_ANSWER) };
    }

    fn quit_answered(&mut self) {
        self.setup_asks = false;
        self.quit_pending = false;
        self.quit_unanswered = false;
        unsafe { KillTimer(self.hwnd, TIMER_QUIT_ANSWER) };
    }

    /// The core hangs, but a game may depend on it. Only the user can decide to end it.
    fn quit_answer_expired(&mut self) {
        if self.setup_asks {
            log!(Warn, "host.setup_unanswered");
            // Or a core that comes back to life would still end, long after the setup has given up.
            self.shared.withdraw(core_thread::QUIT_FOR_SETUP);
            return self.deny_setup();
        }
        let pending = self.quit_pending;
        self.quit_answered();
        if pending {
            log!(Error, "host.quit_unanswered");
            self.quit_unanswered = true;
            self.balloon(TEXT_NOT_RESPONDING, true);
        }
    }

    fn quit_denied(&mut self, why: Denial) {
        log!(Info, "host.quit_denied", why = Code(why.code()));
        if self.setup_asks {
            return self.deny_setup();
        }
        // The answer for the user counts for a setup that came later, too.
        SETUP_QUIT.fetch_or(1, SeqCst);
        self.quit_answered();
        self.quit_wanted = false;
        let text = match why {
            Denial::Busy => TEXT_UNINSTALLING,
            Denial::Payment => TEXT_PAYMENT,
            Denial::Saving => match self.shared.run() {
                run if run.stops => TEXT_STOPPING,
                run if run.stays => TEXT_STAYS,
                _ => TEXT_SAVING,
            },
            _ => TEXT_GAME_RUNNING,
        };
        self.balloon(text, false);
        self.send_ui(HostMsg::Denied(why));
    }

    fn resume(&mut self) {
        // Only `accept` leads past the first page.
        if !is_parked(self.shared) || self.welcome {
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
        self.web.say_bye();
        let event = self.shared.finished_event();
        let result = unsafe { WaitForSingleObject(event, SESSION_END_LIMIT_MS) };
        log!(Info, "host.session_end", closed = result == 0);
    }

    // --- Sign-in ---

    fn show_tip(&mut self) {
        let signed_in = self.account.core().is_in();
        let downloads = self.shared.downloads.load(SeqCst);
        let unread = self.shared.social(|desk| desk.has_unread());
        let run = self.shared.run().step;
        self.tray
            .update(&self.snapshot, signed_in, downloads, unread, run);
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
        // A live test uses the saved sign-in only.
        self.args.social_test.is_none()
            && self.args.play_test.is_none()
            && self.shared.snapshot().state == CoreState::Ready
            && self.shared.auth().may_start()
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
        if self.web.is_payment() {
            return self.send_ui(HostMsg::Denied(Denial::Payment));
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

    // --- Friends ---

    fn social_changed(&mut self) {
        self.show_tip();
        if self.shared.social(|desk| desk.announce()) {
            self.send(Outgoing::Many);
        }
    }

    fn give_notice(&mut self) {
        let Some((notice, text)) = self.shared.take_notice() else {
            return;
        };
        if !tray::accepts_notices() {
            return;
        }
        self.target = self.target.and(notice);
        self.tray
            .notice(std::str::from_utf8(text.as_bytes()).unwrap_or_default());
    }

    /// Any other balloon. A click on it, or on an older one, only opens the window.
    fn balloon(&mut self, text: &str, warning: bool) {
        self.target = Target::None;
        self.tray.balloon(text, warning);
    }

    fn balloon_clicked(&mut self) {
        match std::mem::replace(&mut self.target, Target::None) {
            Target::None => self.show_ui(),
            Target::Chat(friend) => self.show_at(Show::Chat(friend)),
            Target::Friends => self.show_at(Show::Friends),
            Target::Downloads => self.show_at(Show::Downloads),
        }
    }

    /// Opens the window at this place, or brings it there.
    fn show_at(&mut self, show: Show) {
        self.show = Some(show);
        self.show_ui();
        self.pass_show_on();
    }

    /// As soon as the window has said hello.
    fn pass_show_on(&mut self) {
        let listens = |link: &UiLink| link.greeted && !link.refreshing;
        if self.link.as_ref().is_some_and(listens) {
            if let Some(show) = self.show.take() {
                self.send_ui(HostMsg::Show(show));
            }
        }
    }

    fn own(&mut self, own: Own) {
        match own {
            Own::State(state) => {
                self.shared.order(Order::State(state));
                self.social_changed();
            }
            Own::Notices(notify) => {
                self.shared.change_settings(|s| s.notify = notify);
                self.social_changed();
            }
            // The old folder has to be gone first. Until then the switch shows off.
            Own::KeepWeb(true) if !self.keep_web() && self.web.has_kept() => {
                self.shared.social(|desk| desk.repeat_state());
                self.clean_web();
            }
            Own::KeepWeb(keep) => {
                self.shared.change_settings(|s| s.keep_web = keep);
                self.clean_web();
            }
        }
    }

    // --- Web program ---

    fn keep_web(&self) -> bool {
        self.shared.settings().keep_web
    }

    fn clean_web(&mut self) {
        self.web.clean(self.keep_web());
        self.web_changed();
    }

    fn open_web(&mut self, page: Page, id: u32) {
        if self.welcome {
            return self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        let opened = self.web.open(page, id, self.keep_web());
        self.web_opened(opened.then_some(page));
    }

    /// `page`: what the web program was given just now.
    fn web_opened(&mut self, page: Option<Page>) {
        if page == Some(Page::News) {
            self.shared.social(|desk| desk.change(|s| s.news = false));
        }
        self.web_changed();
    }

    /// Passes the state on and sets the clocks.
    fn web_changed(&mut self) {
        let clock = |timer, on: bool, ms| unsafe {
            if on {
                SetTimer(self.hwnd, timer, ms, None);
            } else {
                KillTimer(self.hwnd, timer);
            }
        };
        let (silent, waiting) = (self.web.is_silent(), self.web.is_waiting());
        if silent != self.web_silent {
            clock(TIMER_WEB_HELLO, silent, HELLO_LIMIT_MS);
        }
        if waiting != self.web_waiting {
            clock(TIMER_WEB_WAIT, waiting, WEB_WAIT_LIMIT_MS);
        }
        (self.web_silent, self.web_waiting) = (silent, waiting);
        self.shared.web.store(self.web.is_there(), SeqCst);
        self.shared.set_licence_open(self.web.licence());
        let (state, why) = self.web.state();
        self.shared.social(|desk| desk.set_web(state, why));
        self.social_changed();
    }

    fn web_messages(&mut self) {
        let show = self.web.messages(self.keep_web());
        self.web_changed();
        if let Some(show) = show {
            self.show_at(show);
        }
    }

    fn web_exited(&mut self) {
        let show = self.web.exited(self.keep_web());
        self.web_changed();
        if let Some(show) = show {
            self.show_at(show);
        }
    }

    fn web_hello_expired(&mut self) {
        self.web.hello_expired(self.keep_web());
        self.web_changed();
    }

    fn web_wait_expired(&mut self) {
        self.web.wait_expired();
        self.web_changed();
    }

    #[cfg(feature = "attended")]
    fn begin_web_test(&mut self) {
        let opens = [args::SocialTest::Web, args::SocialTest::Handover];
        if self
            .args
            .social_test
            .is_some_and(|test| opens.contains(&test))
            && self.keep_web()
        {
            // It would show pages with the sign-in of the owner.
            log!(Warn, "probe.social.stopped", why = Code("kept-sign-in"));
            return self.quit();
        }
        match self.args.social_test {
            Some(args::SocialTest::Web) => {
                self.web_script = Some(WebScript::new(self.args.mock.is_some()));
                unsafe { SetTimer(self.hwnd, TIMER_WEB_TEST, 500, None) };
            }
            // A takeover has to end this one.
            Some(args::SocialTest::Handover) => self.open_web(Page::Store, 0),
            _ => {}
        }
    }

    #[cfg(feature = "attended")]
    fn follow_web_test(&mut self) {
        let (state, _) = self.web.state();
        let is_there = self.web.is_there();
        let Some(script) = &mut self.web_script else {
            return;
        };
        match script.next(state, is_there) {
            WebStep::Nothing => {}
            WebStep::Open(page, id) => self.open_web(page, id),
            WebStep::Measure => {
                if let Some((in_job, mb)) = self.web.measure() {
                    let mb = Count(mb);
                    log!(Info, "probe.social.web", all_in_job = in_job, peak_mb = mb);
                }
            }
            WebStep::End => {
                self.web.end_view(self.keep_web());
                self.web_changed();
            }
            WebStep::Kill => unsafe {
                TerminateProcess(GetCurrentProcess(), 0);
            },
            WebStep::Quit => {
                self.web_script = None;
                self.quit();
            }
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
        self.watches_run = false;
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
        // Without a wait for the program, but before the next process looks for the folder.
        self.web.finish(Instant::now());
        if end == End::Quit {
            self.web.delete_last(self.keep_web());
        }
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
        // In a window the owner could disturb the script.
        if self.args.has_script() {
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
                self.shared.set_window_pid(link.pid);
                self.link = Some(link);
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0) as u32;
                log!(Error, "ui.start_failed", code = Os(code));
                self.show = None;
                self.balloon(TEXT_NO_WINDOW, true);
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
        self.shared.set_window_pid(0);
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
                    self.social_changed();
                    self.show_pc_and_updates();
                    self.pass_show_on();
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
            UiMsg::Look(look) => self.shared.order(Order::Look(look)),
            UiMsg::Own(own) => self.own(own),
            UiMsg::Say {
                request,
                friend,
                text,
            } => {
                self.shared.order(Order::Say {
                    request,
                    friend,
                    text,
                    at: Instant::now(),
                });
                // It may have been refused already.
                self.social_changed();
            }
            UiMsg::Seen { friend } => self.shared.order(Order::Seen(friend)),
            UiMsg::Older { friend } => self.shared.order(Order::Older(friend)),
            UiMsg::Web { page, id } => self.open_web(page, id),
            UiMsg::WebFront => {
                self.web.bring_front(self.keep_web());
                self.web_changed();
            }
            UiMsg::Update(act) => self.update_act(act),
            UiMsg::SetUpdates(choice) => self.set_updates(choice),
            UiMsg::SetAutostart(on) => self.set_autostart(on),
            UiMsg::Accept { text } => self.accept(text),
            UiMsg::FindSteam => self.find_steam(),
            UiMsg::Open(link) => self.open_link(link),
            UiMsg::Play(order) => self.play_order(order),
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

    fn mismatch(&mut self) {
        log!(Error, "ui.mismatch");
        self.balloon(TEXT_MISMATCH, true);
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
        // Both get their goodbye now and share the time for it.
        let deadline = Instant::now() + UI_BYE_LIMIT;
        self.web.say_bye();
        if let Some(link) = self.link.take() {
            had_ui = link.refreshing || link.exit_code().is_none();
            link.send(Outgoing::Msg(HostMsg::Bye(match self.end() {
                End::Quit => ByeReason::Quit,
                End::Park(..) => ByeReason::Restarting,
            })));
            link.exited_within(UI_BYE_LIMIT);
        }
        self.tray.remove();
        self.end_updates();
        // A successor deletes the folder, and must not find it in use.
        self.web.finish(deadline);
        // Nobody read the queue while we waited for the window. After DestroyWindow a sender
        // learns that we are gone, but a Quit from before must still count.
        self.take_late_quit();
        let end = self.end();
        if end == End::Quit {
            self.web.delete_last(self.keep_web());
        }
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
        if self.args.no_announce {
            args.push(args::NO_ANNOUNCE.to_owned());
        }
        if !with_ui {
            args.push("--tray".to_owned());
            // Of a run that the core thread has not ended, nobody has said anything yet.
            if self.shared.has_untold_save() || self.shared.run().blocks_end {
                args.push(args::NOT_SAVED.to_owned());
            }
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
