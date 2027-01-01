//! The `fs-core` thread: the only one that touches the core.
//!
//! It never uses `SendMessage`, because `fs-main` may be waiting for it.

use std::ffi::CStr;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use hushwisp_auth::{MockService, Risk, Session, Vault, VaultError};
use hushwisp_core::{Core, CoreError, CoreEvent, Login, Mode, ProcessWatch, Refusal, Site};
use hushwisp_ipc::{
    CoreState, Denial, HostMsg, LicencePage, Logon, Note, Notify, ParkReason, PlayMsg, PlayOrder,
    PlayWhy, Presence, Reach, Secret, Snapshot, Watch, Why,
};
use hushwisp_log::{log, Code, Count, EResult, Ms, Os};
use windows_sys::Win32::Foundation::{HANDLE, HWND};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, WM_APP,
};

use crate::account::{verdict, CoreAuth, Retry, Verdict};
use crate::args::{ContentTest, PlayTest, SocialTest};
use crate::content::{begins, Brake, Limits, Signs};
use crate::desk::{self, Change, Desk};
use crate::library::{Library, LoadResult, Work};
use crate::settings::{Keeper, Settings};
use crate::social::{Notice, Order, Out, SocialDesk};
use crate::spawn::Environment;
use crate::update::{Clock, Due};

#[cfg(feature = "attended")]
#[path = "content_test.rs"]
mod content_test;
#[path = "downloads.rs"]
mod downloads;
#[path = "extras.rs"]
mod extras;
#[path = "friends.rs"]
mod friends;
#[cfg(feature = "attended")]
#[path = "play_test.rs"]
mod play_test;
#[path = "run.rs"]
mod run;
#[cfg(feature = "attended")]
#[path = "social_test.rs"]
pub mod social_test;

use downloads::Content;
use friends::Friends;
use run::Games;
pub use run::{RunClock, RunState};

/// Commands to this thread, as bits.
pub const RESUME: u32 = 1;
pub const QUIT: u32 = 2;
pub const TAKEOVER: u32 = 4;
pub const FORCE_QUIT: u32 = 8;
/// Store the session of the slot and sign in with it.
const LOG_ON: u32 = 16;
pub const SIGN_OUT: u32 = 32;
/// Sign in with the stored session.
const USE_SAVED: u32 = 64;
/// A window wants the list of games. Also restarts a reading for an older window.
pub const LIB_ON: u32 = 128;
pub const LIB_OFF: u32 = 256;
/// Something lies on the desk.
const CONTENT: u32 = 512;
/// The window wants something about friends, or has come or gone.
const SOCIAL: u32 = 1024;
/// Whether an update may close the core now. The answer is `MAY_UPDATE_ANSWER`.
pub const MAY_UPDATE: u32 = 2048;
/// The window wants something about starting games, or the page of a licence is open.
const PLAY: u32 = 4096;
/// As `QUIT`, but it never costs a save.
pub const QUIT_FOR_SETUP: u32 = 8192;

/// Posted to the main window. WPARAM is one of the values below.
pub const WM_CORE: u32 = WM_APP + 1;
pub const CHANGED: usize = 0;
/// The LPARAM is a `Denial`.
pub const DENIED: usize = 1;
pub const FINISHED: usize = 2;
pub const AUTH_CHANGED: usize = 3;
pub const LIBRARY_READY: usize = 4;
/// The LPARAM is a `Denial`.
pub const SIGN_OUT_DENIED: usize = 5;
/// There is something for the window, or `downloads` has changed.
pub const CONTENT_CHANGED: usize = 6;
/// There is something about friends for the window, or the picture has changed.
pub const SOCIAL_CHANGED: usize = 7;
/// `take_notice` has something.
pub const SOCIAL_NOTICE: usize = 8;
/// A sign-in has ended.
pub const SOCIAL_ENDED: usize = 9;
/// The user signs out, also of the web pages.
pub const SIGNED_OUT: usize = 10;
/// Somebody else signs in: a kept web sign-in has to go.
pub const OTHER_ACCOUNT: usize = 11;
/// The LPARAM is an `UpdateWhy`.
pub const MAY_UPDATE_ANSWER: usize = 12;
/// It is time to look for an update.
pub const LOOK_DUE: usize = 13;
/// Something waits until the setup is done.
pub const TIDY_DUE: usize = 14;
/// `Shared::run` has changed.
pub const RUN_CHANGED: usize = 15;
/// A save takes long, and the user has asked for a Quit: the next one is taken.
pub const SAVE_IS_SLOW: usize = 16;
/// There is one more save that is not in the cloud, and no window to say so.
pub const SAVE_NOT_SAFE: usize = 17;
/// `take_licence` has something.
pub const OPEN_LICENCE: usize = 18;

/// 1000 ms gave slightly more than one thread switch per second.
const IDLE_MS: u32 = 1100;
/// While connecting or logging off.
const FAST_MS: u32 = 50;
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// For signing in and signing out while the core stays loaded.
const LOG_OFF_STAY: Duration = Duration::from_secs(5);
/// How long a sign-in is watched closely.
const LOG_ON_FAST: Duration = Duration::from_secs(30);
/// A core that survived a sign-in for this long is not going to crash from it.
const RISK_LIMIT: Duration = Duration::from_secs(10);
/// Between two slices of the library: only look for commands. A pause of 15 ms, which Windows
/// makes longer, took most of the 1.4 s that a real library needed.
const READING_MS: u32 = 0;

/// EResult.
const OK: i32 = 1;

/// Whether a sign-out also tells Valve to forget our token. Off for good: live test L-4 has shown
/// that stock Steam goes on with the same token, so this would sign it out, too.
pub const REVOKE_ON_SIGN_OUT: bool = false;

pub type SiteResult = Result<Site, CoreError>;

/// How this process ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Quit,
    /// Start again without a core.
    Park(ParkReason, u16),
}

/// Shared between `fs-main` and `fs-core`.
pub struct Shared {
    /// Times the wait of `fs-core` returned.
    pub wakes: AtomicU32,
    /// The answer to `QUERY_DOWNLOADS`.
    pub downloads: AtomicU32,
    /// The answer to `QUERY_PLAY`.
    pub play: AtomicU32,
    /// The core ends so that stock Steam can start a game.
    errand: AtomicBool,
    /// A save did not get into the cloud when it was too late to tell the user.
    not_told: AtomicBool,
    run: Mutex<RunState>,
    /// The page that `fs-main` has to open, and the one that is open.
    licence: Mutex<Option<LicencePage>>,
    licence_open: Mutex<Option<LicencePage>>,
    begun: Instant,
    commands: AtomicU32,
    wake: OwnedHandle,
    /// Manual reset: set once `fs-core` is done with the core.
    finished: OwnedHandle,
    snapshot: Mutex<Snapshot>,
    end: Mutex<Option<End>>,
    /// Where to open the core on the next resume.
    site: Mutex<Option<SiteResult>>,
    auth: Mutex<CoreAuth>,
    /// For `LOG_ON` on the way to the core, and for a revoke on the way back.
    session: Mutex<Option<Session>>,
    load: Mutex<Option<LoadResult>>,
    desk: Mutex<Desk>,
    social: Mutex<SocialDesk>,
    /// Text of the balloon that is due.
    notice: Mutex<Option<(Notice, Secret)>>,
    /// Never locked while one of the others is held.
    settings: Mutex<Keeper>,
    /// Process of the window, or 0.
    window_pid: AtomicU32,
    /// The web program runs, or its folder is still there.
    pub web: AtomicBool,
    pub clock: Clock,
}

impl Shared {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            wakes: AtomicU32::new(0),
            downloads: AtomicU32::new(0),
            play: AtomicU32::new(0),
            errand: AtomicBool::new(false),
            not_told: AtomicBool::new(false),
            run: Mutex::new(RunState::NONE),
            licence: Mutex::new(None),
            licence_open: Mutex::new(None),
            begun: Instant::now(),
            commands: AtomicU32::new(0),
            wake: event(false)?,
            finished: event(true)?,
            snapshot: Mutex::new(Snapshot::START),
            end: Mutex::new(None),
            site: Mutex::new(None),
            auth: Mutex::new(CoreAuth::Unknown),
            session: Mutex::new(None),
            load: Mutex::new(None),
            desk: Mutex::default(),
            social: Mutex::default(),
            notice: Mutex::new(None),
            settings: Mutex::new(Keeper::new(None, None)),
            window_pid: AtomicU32::new(0),
            web: AtomicBool::new(false),
            clock: Clock::new(),
        })
    }

    pub fn send(&self, command: u32) {
        self.commands
            .update(SeqCst, SeqCst, |old| keep_order(old, command));
        unsafe { SetEvent(self.wake.as_raw_handle()) };
    }

    /// Takes a command back if `fs-core` has not seen it yet, because it hangs.
    pub fn withdraw(&self, command: u32) {
        self.commands.fetch_and(!command, SeqCst);
    }

    pub fn snapshot(&self) -> Snapshot {
        *lock(&self.snapshot)
    }

    /// `None` until the core begins to stop.
    pub fn end(&self) -> Option<End> {
        *lock(&self.end)
    }

    pub fn finished_event(&self) -> HANDLE {
        self.finished.as_raw_handle()
    }

    /// Leaves the parked state right here on the caller, so that a second request and any
    /// message about the old state cannot be mistaken for something new.
    pub fn resume(&self, site: SiteResult) {
        *lock(&self.site) = Some(site);
        *lock(&self.snapshot) = Snapshot::START;
        self.send(RESUME);
    }

    pub fn auth(&self) -> CoreAuth {
        lock(&self.auth).clone()
    }

    /// Signs in with a new session. False, and the session is dropped, if this is not the time.
    ///
    /// Like `resume`, this changes the state on the caller, so that no second request fits in.
    pub fn log_on(&self, session: Session) -> bool {
        let mut auth = lock(&self.auth);
        if !auth.may_start() {
            return false;
        }
        *auth = CoreAuth::Connecting(Note::None, 0);
        *lock(&self.session) = Some(session);
        self.send(LOG_ON);
        true
    }

    /// Signs in with the stored session, as `log_on`. False if this is not the time.
    pub fn use_saved(&self) -> bool {
        let mut auth = lock(&self.auth);
        if !auth.may_use_saved() {
            return false;
        }
        auth.use_saved();
        self.send(USE_SAVED);
        true
    }

    pub fn take_session(&self) -> Option<Session> {
        lock(&self.session).take()
    }

    pub fn take_load(&self) -> Option<LoadResult> {
        lock(&self.load).take()
    }

    /// Before a window starts. Returns its number for `fetch`.
    pub fn new_window(&self) -> u32 {
        let number = lock(&self.desk).new_window();
        lock(&self.social).new_window(number);
        number
    }

    /// Whose window is ours. 0 for none.
    pub fn set_window_pid(&self, pid: u32) {
        self.window_pid.store(pid, SeqCst);
    }

    fn window_in_front(&self) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
        pid != 0 && pid == self.window_pid.load(SeqCst)
    }

    /// The window has said hello.
    pub fn open_window(&self) {
        lock(&self.desk).open();
        lock(&self.social).open();
        self.send(CONTENT | SOCIAL);
    }

    pub fn close_window(&self) {
        // Outside of the lock, because `fs-core` will ask for it at once.
        let was_open = lock(&self.desk).close();
        lock(&self.social).close();
        if was_open {
            self.send(CONTENT | SOCIAL);
        }
    }

    pub fn watch(&self, what: Watch) {
        lock(&self.desk).watch(what);
        self.send(CONTENT);
    }

    /// `Err` if nobody will look at it. The window has its answer then.
    pub fn change(&self, change: Change) -> Result<(), Why> {
        let ready = self.snapshot().state == CoreState::Ready;
        {
            let mut desk = lock(&self.desk);
            let put = match ready {
                true => desk.put(change),
                false => Err(Why::State),
            };
            if let Err(why) = put {
                desk.post(desk::done(&change, why, 0));
                return Err(why);
            }
        }
        self.send(CONTENT);
        Ok(())
    }

    /// A complete picture for the window, if there is one. `Outgoing::Content` carries it.
    pub fn post(&self, msg: HostMsg) {
        lock(&self.desk).post(msg);
    }

    /// True if `Outgoing::Content` has to be sent.
    pub fn announce(&self) -> bool {
        lock(&self.desk).announce()
    }

    /// For the writer of the window with this number.
    pub fn fetch(&self, window: u32) -> Vec<HostMsg> {
        lock(&self.desk).fetch(window)
    }

    // --- Games ---

    /// Milliseconds since the start of this process.
    pub fn now(&self) -> u64 {
        self.begun.elapsed().as_millis() as u64
    }

    pub fn run(&self) -> RunState {
        *lock(&self.run)
    }

    /// If nobody will look at it, the window has its answer then. True in that case.
    pub fn refuse_play_order(&self, order: PlayOrder) -> bool {
        let id = match &order {
            PlayOrder::Start { request, app, .. }
            | PlayOrder::Act { request, app, .. }
            | PlayOrder::SetText { request, app, .. }
            | PlayOrder::Accept { request, app, .. } => Some((*request, *app)),
            PlayOrder::ReadLicence { .. } | PlayOrder::See { .. } => None,
        };
        let put = lock(&self.desk).put_order(order);
        match put {
            Ok(()) => self.send(PLAY),
            Err(why) => {
                if let Some((request, app)) = id {
                    self.answer_play(request, app, why);
                }
            }
        }
        put.is_err()
    }

    pub fn answer_play(&self, request: u32, app: u32, why: PlayWhy) {
        self.post(HostMsg::Play(PlayMsg::Answer {
            request,
            app,
            why,
            code: 0,
        }));
    }

    fn want_licence(&self, page: LicencePage) {
        *lock(&self.licence) = Some(page);
    }

    pub fn take_licence(&self) -> Option<LicencePage> {
        lock(&self.licence).take()
    }

    /// The page of a licence that the web window shows.
    pub fn set_licence_open(&self, page: Option<LicencePage>) {
        let old = std::mem::replace(&mut *lock(&self.licence_open), page.clone());
        if old != page {
            self.send(PLAY);
        }
    }

    fn licence_open(&self) -> Option<LicencePage> {
        lock(&self.licence_open).clone()
    }

    fn set_errand(&self) {
        self.errand.store(true, SeqCst);
    }

    /// Whether the core ends as for a Quit, although this process goes on parked.
    /// Whether the next process has to say it.
    pub fn has_untold_save(&self) -> bool {
        self.not_told.load(SeqCst)
    }

    pub fn has_errand(&self) -> bool {
        self.errand.load(SeqCst)
    }

    // --- Friends ---

    pub fn order(&self, order: Order) {
        lock(&self.social).put(order);
        self.send(SOCIAL);
    }

    pub fn social<R>(&self, with: impl FnOnce(&mut SocialDesk) -> R) -> R {
        with(&mut lock(&self.social))
    }

    /// For the writer of the window with this number.
    pub fn fetch_social(&self, window: u32) -> Vec<Out> {
        lock(&self.social).fetch(window)
    }

    pub fn take_notice(&self) -> Option<(Notice, Secret)> {
        lock(&self.notice).take()
    }

    // --- Settings ---

    pub fn settings(&self) -> Settings {
        lock(&self.settings).now()
    }

    /// At the start. `own` replaces the stored choice of a mock.
    pub fn load_settings(&self, mut keeper: Keeper, own: Option<Presence>) {
        if let Some(own) = own {
            keeper.pretend(own);
        }
        let now = keeper.now();
        *lock(&self.settings) = keeper;
        self.publish_settings(now);
    }

    pub fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let now = {
            let mut keeper = lock(&self.settings);
            keeper.change(change);
            keeper.now()
        };
        self.publish_settings(now);
    }

    /// Writes what had to wait until the setup was done.
    pub fn catch_up_settings(&self) {
        lock(&self.settings).catch_up();
    }

    fn reset_settings(&self, change: impl Fn(&mut Settings)) -> io::Result<()> {
        let (result, now) = {
            let mut keeper = lock(&self.settings);
            (keeper.reset(change), keeper.now())
        };
        self.publish_settings(now);
        result
    }

    /// The choice of a state is published by `fs-core`, together with what is announced.
    fn publish_settings(&self, now: Settings) {
        lock(&self.social).change(|s| (s.notify, s.keep) = (now.notify, now.keep_web));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn event(manual_reset: bool) -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(null(), manual_reset.into(), 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub struct Setup {
    pub mode: Mode,
    pub site: SiteResult,
    /// Repair the registry but do not open the core.
    pub parked: Option<(ParkReason, u16)>,
    /// `None` if this user has no folder for our data. Nothing can be stored then.
    pub vault: Option<Vault>,
    /// Never read the library.
    pub no_library: bool,
    /// Hand the stored session over for a revoke instead of using it, and keep it.
    pub revoke_only: bool,
    /// Always `None` without the feature `attended`.
    pub content_test: Option<ContentTest>,
    /// Neither use nor change the state that the user has chosen, and announce nothing.
    pub no_announce: bool,
    /// Always `None` without the feature `attended`.
    pub social_test: Option<SocialTest>,
    /// The same.
    pub play_test: Option<PlayTest>,
    /// The folder of our data.
    pub data: Option<PathBuf>,
    /// From before the core was loaded, for the programs that are not ours.
    pub environment: Environment,
}

/// Starts the thread.
pub fn start(shared: &'static Shared, hwnd: HWND, setup: Setup) -> io::Result<()> {
    let Setup {
        mode,
        site,
        parked,
        vault,
        no_library,
        revoke_only,
        content_test,
        no_announce,
        social_test,
        play_test,
        data,
        environment,
    } = setup;
    #[cfg(not(feature = "attended"))]
    let _ = (social_test, play_test);
    let hwnd = hwnd as isize;
    if let Some((reason, detail)) = parked {
        *lock(&shared.snapshot) = parked_snapshot(reason, detail);
    }
    thread::Builder::new()
        .name("fs-core".to_owned())
        .spawn(move || {
            let idle_ms = idle_ms(&mode);
            let mut thread = CoreThread {
                shared,
                hwnd,
                idle_ms,
                bits: 0,
                vault,
                risk: None,
                phase: Phase::Start,
                retry: Retry::new(),
                library: Library::new(no_library),
                library_works: false,
                brake: Brake::new(Reach::None),
                content: Content::new(&mode, content_test),
                friends: Friends::new(shared.settings().own, no_announce),
                games: Games::new(&mode, data, Some(environment)),
                site: Err(CoreError::NoInstall),
                #[cfg(feature = "attended")]
                social_gates: social_test,
                #[cfg(feature = "attended")]
                play_script: play_test.map(play_test::Script::new),
                #[cfg(feature = "attended")]
                social_script: social_test.and_then(|test| social_test::Script::new(test, &mode)),
                mode,
                revoke_only,
            };
            #[cfg(feature = "attended")]
            {
                thread.games.machine.only_reads = thread.play_script.is_some();
            }
            thread.run(site, parked.is_some());
            unsafe { SetEvent(shared.finished_event()) };
            thread.post(FINISHED);
        })?;
    Ok(())
}

fn parked_snapshot(park: ParkReason, detail: u16) -> Snapshot {
    Snapshot {
        state: CoreState::Parked,
        park,
        detail,
        ..Snapshot::START
    }
}

fn ms_since(start: Instant) -> Ms {
    to_ms(start.elapsed())
}

fn to_ms(time: Duration) -> Ms {
    Ms(time.as_millis().try_into().unwrap_or(u32::MAX))
}

/// Adds commands to older ones. Of the two for the library only the later one counts.
fn keep_order(old: u32, new: u32) -> u32 {
    const LIBRARY: u32 = LIB_ON | LIB_OFF;
    match new & LIBRARY {
        0 => old | new,
        _ => (old & !LIBRARY) | new,
    }
}

/// Unknown counts as a running game. The log says so, or a denial would look wrong.
fn no_games(core: &mut dyn Core) -> bool {
    match core.games_running() {
        Ok(games) => games == 0,
        Err(error) => {
            log!(
                Error,
                "core.games_unknown",
                detail = Count(error.detail().into())
            );
            false
        }
    }
}

fn idle_ms(mode: &Mode) -> u32 {
    match mode {
        Mode::Real => IDLE_MS,
        Mode::Mock(spec) => spec.tick_ms.unwrap_or(IDLE_MS),
    }
}

/// How long the end of all downloads took. `done` is false if we did not wait for it any longer.
fn log_stop(since: Instant, done: bool) {
    log!(Info, "dl.stop", ms = ms_since(since), done = done);
}

/// On failure also says whether this process is spoiled for another attempt.
fn open(
    site: &SiteResult,
    mode: &Mode,
) -> Result<(Box<dyn Core>, ProcessWatch), (CoreError, bool)> {
    let start = Instant::now();
    let site = site.as_ref().map_err(|e| (*e, false))?;
    match hushwisp_core::open(site, mode) {
        Ok(core) => {
            if let Some(ms) = core.signature_ms() {
                log!(Info, "core.signature", ok = true, ms = Ms(ms));
            }
            log!(
                Info,
                "core.ready",
                ms = ms_since(start),
                trust = Code(core.trust().code())
            );
            Ok((core, ProcessWatch::new(site)))
        }
        Err(e) => {
            log_signature(e.error);
            if let CoreError::Os { op, code } = e.error {
                log!(Error, "core.open_os", op = Code(op), code = Os(code));
            }
            log!(
                Error,
                "core.open_failed",
                ms = ms_since(start),
                dirty = e.dirty
            );
            Err((e.error, e.dirty))
        }
    }
}

fn log_signature(error: CoreError) {
    if error == CoreError::Refused(Refusal::Signature) {
        log!(Error, "core.signature", ok = false);
        #[cfg(feature = "attended")]
        crate::probe::suspect();
    }
}

fn close(core: Box<dyn Core>) {
    let start = Instant::now();
    let report = core.close();
    log!(
        Info,
        "core.closed",
        ms = ms_since(start),
        pipe_released = report.pipe_released,
        shut_down = report.shut_down,
        user_restored = report.user_restored
    );
}

fn log_vault_error(error: VaultError) -> i32 {
    let (op, code) = match error {
        VaultError::Damaged => ("damaged", 0),
        VaultError::Os { op, code } => (op, code),
    };
    log!(Error, "vault.failed", op = Code(op), code = Os(code));
    code as i32
}

fn unix_now() -> u64 {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .map_or(0, |since| since.as_secs())
}

/// Where the sign-in stands. `CoreAuth` is what others may see of it.
enum Phase {
    /// The first step of the core comes first.
    Start,
    /// Signed out, or held.
    Idle,
    /// Signs in as soon as the core is out, or at this time.
    Ready(Instant),
    /// Signed in or on the way. What the core reports counts as an answer to that.
    Wanted {
        /// Without its token.
        session: Session,
        fast_until: Instant,
    },
    /// Signs out as soon as nothing downloads any more.
    Stopping {
        since: Instant,
    },
    Leaving {
        since: Instant,
    },
}

#[cfg(feature = "attended")]
impl Phase {
    fn account(&self) -> Option<&Secret> {
        match self {
            Phase::Wanted { session, .. } => Some(&session.account),
            _ => None,
        }
    }
}

/// What one step of the core reported.
#[derive(Default)]
struct Seen {
    /// The first connection attempt is over.
    settled: bool,
    /// EResult, and whether the core tries again.
    failures: Vec<(i32, Option<bool>)>,
    /// The sign-in ended, for whatever reason.
    fell_out: bool,
    library_changed: bool,
    downloads: Signs,
    /// App and state, in the order in which they came.
    apps: Vec<(u32, u32)>,
    /// Whose row may have changed.
    friends: Vec<u32>,
    friends_changed: bool,
    news: bool,
}

struct CoreThread {
    shared: &'static Shared,
    hwnd: isize,
    idle_ms: u32,
    /// Commands received but not yet acted on.
    bits: u32,
    vault: Option<Vault>,
    /// The mark that is set in the vault, and since when.
    risk: Option<(Risk, Instant)>,
    phase: Phase,
    retry: Retry,
    library: Library,
    /// This process has read the whole library once.
    library_works: bool,
    brake: Brake,
    content: Content,
    friends: Friends,
    games: Games,
    site: SiteResult,
    mode: Mode,
    #[cfg(feature = "attended")]
    social_gates: Option<SocialTest>,
    #[cfg(feature = "attended")]
    play_script: Option<play_test::Script>,
    #[cfg(feature = "attended")]
    social_script: Option<social_test::Script>,
    revoke_only: bool,
}

impl CoreThread {
    /// Returns when the process should end.
    fn run(&mut self, site: SiteResult, start_parked: bool) {
        self.site = site;
        if let Ok(site) = &self.site {
            if site.repair_stale() {
                log!(Info, "core.repaired");
            }
        }
        let mut open_now = !start_parked;
        loop {
            if open_now {
                match open(&self.site, &self.mode) {
                    Ok((core, watch)) => {
                        self.store_mock_session();
                        self.live(core, watch);
                        #[cfg(feature = "attended")]
                        if let Some(script) = &mut self.content.script {
                            script.finish();
                        }
                        // One that arrived while the core closed.
                        self.wait(0);
                        self.last_sign_out();
                        self.clear_risk();
                        self.forget_again();
                        if let Some(end) = self.do_errand() {
                            *lock(&self.shared.end) = Some(end);
                        }
                        return;
                    }
                    Err((error, true)) => {
                        // Valve's code is mapped here, so this process must not try again.
                        self.begin_stop(End::Park(error.park(), error.detail()));
                        return;
                    }
                    Err((error, false)) => {
                        self.update(|s| *s = parked_snapshot(error.park(), error.detail()));
                    }
                }
            }
            loop {
                self.wait(INFINITE);
                if self.take(QUIT | FORCE_QUIT) {
                    self.begin_stop(End::Quit);
                    return;
                }
                if self.take(QUIT_FOR_SETUP) {
                    self.begin_stop(End::Quit);
                    return;
                }
                // Nothing is loaded, so there is nothing to hand over.
                self.take(TAKEOVER);
                if let Some(End::Park(park, detail)) = self.parked_round() {
                    self.update(|s| *s = parked_snapshot(park, detail));
                }
                if self.take(RESUME) {
                    break;
                }
            }
            if let Some(next) = lock(&self.shared.site).take() {
                self.site = next;
            }
            open_now = true;
        }
    }

    fn live(&mut self, mut core: Box<dyn Core>, mut watch: ProcessWatch) {
        let trust = core.trust();
        self.update(|s| {
            s.state = CoreState::Ready;
            s.trust = trust;
        });
        #[cfg(feature = "attended")]
        crate::probe::modules(core.as_ref());
        #[cfg(feature = "attended")]
        social_test::open_gates(core.as_mut(), self.social_gates);
        #[cfg(feature = "attended")]
        if let Some(script) = &self.play_script {
            script.open_gates(core.as_mut());
        }
        if let Some(extras) = core.extras() {
            extras.licence_pages(hushwisp_net::LICENCES);
        }
        self.begin_content(core.as_mut());
        let mut connect_until = Some(Instant::now() + CONNECT_LIMIT);
        loop {
            connect_until = connect_until.filter(|end| Instant::now() < *end);
            self.wait(self.tick_ms(connect_until.is_some()));

            if self.take(FORCE_QUIT) {
                return self.quit(core, Limits::FORCED, &mut watch);
            }
            let setup = self.take(QUIT_FOR_SETUP);
            let user = self.take(QUIT);
            if user || setup {
                // Closing the core under a game hangs that game, and one that is half deleted is worse
                // than waiting.
                match self.denial(core.as_mut(), !user) {
                    None => return self.quit(core, Limits::QUIT, &mut watch),
                    Some(why) => self.post_with(DENIED, why),
                }
            }
            if self.take(MAY_UPDATE) {
                let why = self.update_hurdle(core.as_mut());
                self.post_value(MAY_UPDATE_ANSWER, why as isize);
            }
            match self.shared.clock.due() {
                Some(Due::Look) => self.post(LOOK_DUE),
                Some(Due::Tidy) => self.post(TIDY_DUE),
                None => {}
            }
            let asked = self.take(TAKEOVER);
            if asked || watch.poll() {
                log!(Info, "core.takeover", by_registry = asked);
                self.run_is_taken_over(core.as_mut());
                return self.hand_over(core, End::Park(ParkReason::StockSteam, 0));
            }
            let result = self.step(core.as_mut()).and_then(|seen| {
                if seen.settled {
                    connect_until = None;
                }
                if seen.library_changed {
                    self.library.changed(Instant::now());
                }
                self.sign_in(core.as_mut(), &seen)
            });
            if let Err(error) = result {
                log_signature(error);
                log!(
                    Error,
                    "core.step_failed",
                    park = Code(error.park().code()),
                    detail = Count(error.detail().into())
                );
                self.end_run();
                return self.hand_over(core, End::Park(error.park(), error.detail()));
            }
            self.read_library(core.as_mut());
            self.work_on_games(core.as_mut());
            #[cfg(feature = "attended")]
            self.follow_play_script(core.as_mut());
            if self.games.errand.is_some() {
                return self.leave_for_steam(core, &mut watch);
            }
            self.work_on_content(core.as_mut());
            self.work_on_social(core.as_mut());
            #[cfg(feature = "attended")]
            self.follow_social_script(core.as_mut());
        }
    }

    fn tick_ms(&self, connecting: bool) -> u32 {
        let signing = match &self.phase {
            Phase::Wanted { fast_until, .. } => {
                self.logon() != Logon::In && Instant::now() < *fast_until
            }
            Phase::Start | Phase::Ready(_) | Phase::Stopping { .. } | Phase::Leaving { .. } => true,
            Phase::Idle => false,
        };
        if self.library.reading() {
            READING_MS
        } else if self.has_clicks() || self.has_orders() || self.social_ms() == 0 {
            0
        } else if connecting || signing || self.brake.on_trial() {
            FAST_MS
        } else {
            let ms = self.idle_ms.min(self.content_ms());
            ms.min(self.social_ms()).min(self.run_ms())
        }
    }

    // --- Sign-in ---

    /// Called after every step. An error means that this core must be given up.
    fn sign_in(&mut self, core: &mut dyn Core, seen: &Seen) -> Result<(), CoreError> {
        let now = Instant::now();
        if let Some((Risk::SignIn, since)) = self.risk {
            if now >= since + RISK_LIMIT {
                self.clear_risk();
            }
        }
        for &(result, retrying) in &seen.failures {
            self.judge(core, result, retrying);
        }
        if seen.fell_out {
            // Counts only while we still want to be signed in.
            self.retry.need(None);
        }
        match self.phase {
            Phase::Start => self.first_sign_in(core),
            Phase::Wanted { .. } if self.logon() == Logon::In => {
                #[cfg(feature = "attended")]
                if !self.shared.auth().is_in() {
                    crate::probe::write(core, "signed-in", self.phase.account());
                    self.log_expiry();
                }
                self.arrived();
            }
            Phase::Stopping { since } => {
                let quiet = self.is_quiet(core);
                let done = quiet && !self.say_holds_up(since);
                if done || now >= since + Limits::QUIT.stop {
                    log_stop(since, quiet);
                    self.end_social(core, true);
                    let _ = core.begin_log_off();
                    self.phase = Phase::Leaving { since: now };
                }
            }
            Phase::Leaving { since } => {
                let out = self.logon() == Logon::Out;
                if out || now >= since + LOG_OFF_STAY {
                    log!(Info, "core.log_off", ms = ms_since(since), done = out);
                    self.signed_out();
                }
            }
            _ => {}
        }

        // A sign-out beats a sign-in that was asked for just before.
        if self.take(SIGN_OUT) {
            self.sign_out(core);
        }
        if self.take(LOG_ON) {
            self.store_and_use();
        }
        // The click may come just after we have tried again by ourselves. The core can still
        // say Out then, so what counts is whether we are waiting.
        let trying = matches!(self.phase, Phase::Wanted { .. })
            && (self.logon() != Logon::Out || self.retry.waiting().is_none());
        if self.take(USE_SAVED) && !trying {
            // Even if the user had signed out before: this is the later wish.
            self.unmark();
            self.phase = Phase::Ready(now + LOG_OFF_STAY);
            self.retry = Retry::new();
        }
        if matches!(self.phase, Phase::Idle) {
            self.forget_again();
        }

        let out = self.logon() == Logon::Out;
        let log_on = match self.phase {
            Phase::Ready(limit) => out || now >= limit,
            Phase::Wanted { .. } => self.retry.due(out, now),
            _ => false,
        };
        if log_on {
            self.log_on(core)?;
        }
        let waiting = match self.phase {
            Phase::Wanted { .. } => self.retry.waiting(),
            _ => None,
        };
        self.change_auth(|auth| auth.set_waiting(waiting));
        Ok(())
    }

    /// Uses the stored session, unless the last use of it may have crashed us.
    fn first_sign_in(&mut self, core: &mut dyn Core) {
        let risk = self.vault.as_ref().and_then(Vault::take_risk);
        if risk == Some(Risk::Library) {
            log!(Warn, "lib.blocked");
            self.library.block();
        }
        let mut reach = core.reach();
        if risk == Some(Risk::Content) {
            log!(Warn, "dl.blocked");
            // The crash may have been in the brake itself.
            reach = Reach::None;
            self.content.block();
        }
        self.begin_social(core, risk == Some(Risk::Social));
        if risk == Some(Risk::Play) {
            log!(Warn, "play.blocked");
            self.games.block();
        }
        log!(Info, "dl.reach", reach = Code(reach.code()));
        self.brake = Brake::new(reach);
        self.content.set_reach(reach);
        self.phase = Phase::Idle;
        let kept = match risk {
            // The last run could not delete it. Whatever happens, it is not used.
            Some(Risk::SignOut) => self.forget().err(),
            _ => None,
        };
        if !core.can_sign_in() {
            self.set_auth(CoreAuth::Out(Note::NotSupported, 0));
        } else if let Some(code) = kept {
            self.set_auth(CoreAuth::Held(Note::NotRemoved, code));
        } else if self.revoke_only {
            *lock(&self.shared.session) = self.load();
            self.set_auth(CoreAuth::Out(Note::None, 0));
        } else if let Some(session) = self.load() {
            drop(session);
            if risk == Some(Risk::SignIn) {
                self.set_auth(CoreAuth::Held(Note::Interrupted, 0));
            } else {
                self.set_auth(CoreAuth::Connecting(Note::None, 0));
                self.phase = Phase::Ready(Instant::now());
            }
        }
    }

    /// `LOG_ON`: a fresh session takes the same way as a stored one from here on.
    fn store_and_use(&mut self) {
        let Some(session) = self.shared.take_session() else {
            return;
        };
        let ready = self.welcome(&session);
        let saved = match &self.vault {
            Some(vault) => ready.and_then(|()| vault.save(&session).map_err(log_vault_error)),
            None => Err(0),
        };
        match saved {
            Ok(()) => {
                self.unmark();
                self.phase = Phase::Ready(Instant::now() + LOG_OFF_STAY);
                self.retry = Retry::new();
            }
            // Every hand-over to stock Steam restarts us, so this sign-in would not last.
            Err(code) => {
                self.phase = Phase::Idle;
                // `save` leaves an older file alone. As long as there is one, the user must be
                // able to sign out of it.
                let old = self.vault.as_ref().map(Vault::load);
                self.set_auth(match old {
                    None | Some(Ok(None)) => CoreAuth::Out(Note::NotStored, code),
                    Some(_) if self.marked() => CoreAuth::Held(Note::NotRemoved, 0),
                    Some(_) => CoreAuth::Held(Note::OldKept, code),
                });
            }
        }
    }

    /// Before a new session is stored. What another account has chosen must not count for this one,
    /// and the last one may have gone without a sign-out. The error is the OS code.
    fn welcome(&mut self, session: &Session) -> Result<(), i32> {
        let old = self.vault.as_ref().map(Vault::load);
        if matches!(old, Some(Ok(Some(old))) if old.steam_id == session.steam_id) {
            return Ok(());
        }
        self.friends.own.reset();
        self.forget_run();
        let reset = self.shared.reset_settings(|s| {
            s.own = Presence::Unset;
            s.keep_web = false;
        });
        self.post(OTHER_ACCOUNT);
        reset.map_err(|e| e.raw_os_error().unwrap_or(0))
    }

    /// The stored session if it can be used. Otherwise `CoreAuth` says why not.
    fn load(&mut self) -> Option<Session> {
        let loaded = match &self.vault {
            Some(vault) => vault.load(),
            None => Ok(None),
        };
        let auth = match loaded {
            Ok(Some(session)) if session.expires != 0 && session.expires <= unix_now() => {
                let _ = self.forget();
                CoreAuth::Out(Note::SavedInvalid, 0)
            }
            Ok(Some(session)) => return Some(session),
            Ok(None) => CoreAuth::Out(Note::None, 0),
            Err(error @ VaultError::Damaged) => {
                log_vault_error(error);
                let _ = self.forget();
                CoreAuth::Out(Note::SavedInvalid, 0)
            }
            // The file may be fine, so keep it.
            Err(error) => CoreAuth::Held(Note::Other, log_vault_error(error)),
        };
        self.phase = Phase::Idle;
        self.set_auth(auth);
        None
    }

    fn log_on(&mut self, core: &mut dyn Core) -> Result<(), CoreError> {
        let Some(session) = self.load() else {
            return Ok(());
        };
        let text = |secret| CStr::from_bytes_with_nul(Secret::as_bytes(secret)).ok();
        let (Some(account), Some(token)) = (text(&session.account), text(&session.token)) else {
            let _ = self.forget();
            self.phase = Phase::Idle;
            self.set_auth(CoreAuth::Out(Note::SavedInvalid, 0));
            return Ok(());
        };
        #[cfg(feature = "attended")]
        crate::probe::write(core, "before-sign-in", Some(&session.account));
        self.set_risk(Risk::SignIn);
        let start = Instant::now();
        let result = core.log_on(&Login {
            steam_id: session.steam_id,
            account,
            token,
        })?;
        log!(
            Info,
            "core.log_on",
            result = EResult(result),
            ms = ms_since(start)
        );
        self.phase = Phase::Wanted {
            session: Session {
                token: Secret::with_capacity(0),
                ..session
            },
            fast_until: start + LOG_ON_FAST,
        };
        if result != OK {
            self.judge(core, result, None);
        }
        Ok(())
    }

    /// The core is signed in. Called on every step while it is.
    fn arrived(&mut self) {
        if matches!(self.risk, Some((Risk::SignIn, _))) {
            self.clear_risk();
        }
        self.retry = Retry::new();
        let Phase::Wanted { session, .. } = &self.phase else {
            return;
        };
        // Also moves the days on while we run for weeks.
        self.set_auth(CoreAuth::In {
            account: session.account_text(),
            expires_days: session.days_left(unix_now()),
            note: Note::None,
            code: 0,
        });
    }

    #[cfg(feature = "attended")]
    fn log_expiry(&self) {
        if let Phase::Wanted { session, .. } = &self.phase {
            crate::probe::expiry(session.days_left(unix_now()));
        }
    }

    /// The core reported a failure. It only means something while we want to be signed in.
    fn judge(&mut self, core: &mut dyn Core, result: i32, retrying: Option<bool>) {
        if !matches!(self.phase, Phase::Wanted { .. }) {
            return;
        }
        // Other marks belong to other calls: the same step may have sent the first `hold`.
        if !matches!(
            self.risk,
            Some((Risk::Content | Risk::Social | Risk::Play, _))
        ) {
            self.clear_risk();
        }
        let verdict = verdict(result, retrying);
        let note = match verdict {
            Verdict::Wait => "wait",
            Verdict::Retry => "retry",
            Verdict::Forget => Note::SavedInvalid.code(),
            Verdict::Hold(note) => note.code(),
        };
        let again = match retrying {
            None => "unknown",
            Some(true) => "yes",
            Some(false) => "no",
        };
        log!(
            Warn,
            "core.verdict",
            note = Code(note),
            code = EResult(result),
            retrying = Code(again)
        );
        let auth = match verdict {
            Verdict::Wait => return,
            Verdict::Retry => return self.retry.need(Some(result)),
            Verdict::Forget => {
                let _ = self.forget();
                CoreAuth::Out(Note::SavedInvalid, result)
            }
            Verdict::Hold(note) => CoreAuth::Held(note, result),
        };
        self.phase = Phase::Idle;
        self.drop_content();
        self.stop(core);
        if matches!(auth, CoreAuth::Out(..)) {
            // Or a choice that still waits would be stored for the next account.
            self.set_auth(auth.clone());
        }
        self.end_social(core, false);
        if self.logon() != Logon::Out {
            let _ = core.begin_log_off();
        }
        self.set_auth(auth);
    }

    fn sign_out(&mut self, core: &mut dyn Core) {
        // Two clicks: the first one has done it, or is about to.
        if !self.shared.auth().may_sign_out() {
            return;
        }
        if let Some(why) = self.denial(core, false) {
            self.post_with(SIGN_OUT_DENIED, why);
            return;
        }
        self.forget_run();
        self.set_auth(CoreAuth::Leaving);
        self.take(LOG_ON | USE_SAVED);
        drop(self.shared.take_session());
        self.library.stop();
        let revoke = match REVOKE_ON_SIGN_OUT {
            true => self.vault.as_ref().and_then(|v| v.load().ok().flatten()),
            false => None,
        };
        // First of all, so that a crash cannot sign the user in again.
        self.forget_choices();
        let _ = self.forget();
        self.clear_risk();
        *lock(&self.shared.session) = revoke;
        self.drop_content();
        let since = Instant::now();
        self.phase = if self.is_out() {
            Phase::Leaving { since }
        } else if self.stop(core) && !self.friends.say_is_open() {
            self.end_social(core, true);
            let _ = core.begin_log_off();
            Phase::Leaving { since }
        } else {
            Phase::Stopping { since }
        };
    }

    fn signed_out(&mut self) {
        self.phase = Phase::Idle;
        // Another program may have had the file open. If it is still there, the user must know.
        let kept = match self.marked() {
            true => self.forget().err(),
            false => None,
        };
        self.set_auth(match kept {
            Some(code) => CoreAuth::Held(Note::NotRemoved, code),
            None => CoreAuth::Out(Note::None, 0),
        });
    }

    /// The user signs out: also of the web pages.
    fn forget_choices(&mut self) {
        let _ = self.shared.reset_settings(|s| {
            s.own = Presence::Unset;
            s.keep_web = false;
        });
        self.post(SIGNED_OUT);
    }

    /// Deletes the stored session. If that fails, a mark in the vault keeps this process and the
    /// next one from using it. The error is the OS code.
    fn forget(&mut self) -> Result<(), i32> {
        // The state was chosen for this account. Without a file that can be changed, the next
        // sign-in is not stored either.
        self.friends.own.reset();
        let _ = self.shared.reset_settings(|s| s.own = Presence::Unset);
        match self.vault.as_ref().map(Vault::forget) {
            Some(Err(error)) => {
                self.set_risk(Risk::SignOut);
                Err(log_vault_error(error))
            }
            _ => {
                self.unmark();
                Ok(())
            }
        }
    }

    /// Whether a session is stored that should be gone.
    fn marked(&self) -> bool {
        matches!(self.risk, Some((Risk::SignOut, _)))
    }

    fn unmark(&mut self) {
        if self.marked() {
            self.risk = None;
            if let Some(vault) = &self.vault {
                vault.clear_risk();
            }
        }
    }

    /// Tries to delete what could not be deleted before. A failure is no news for the log.
    fn forget_again(&mut self) {
        let deleted = |vault: &Vault| vault.forget().is_ok();
        if !self.marked() || !self.vault.as_ref().is_some_and(deleted) {
            return;
        }
        self.unmark();
        self.change_auth(|auth| {
            if matches!(auth, CoreAuth::Held(Note::NotRemoved, _)) {
                *auth = CoreAuth::Out(Note::None, 0);
            }
        });
    }

    fn set_risk(&mut self, risk: Risk) {
        if let Some(vault) = &self.vault {
            vault.set_risk(risk);
            self.risk = Some((risk, Instant::now()));
        }
    }

    /// The step that could crash us is over. `unmark` is for the other kind of mark.
    fn clear_risk(&mut self) {
        if self.marked() {
            return;
        }
        if let (Some(vault), Some(_)) = (&self.vault, self.risk.take()) {
            vault.clear_risk();
        }
    }

    fn store_mock_session(&self) {
        let (Mode::Mock(spec), Some(vault)) = (&self.mode, &self.vault) else {
            return;
        };
        if spec.signed_in && matches!(vault.load(), Ok(None)) {
            if let Err(error) = vault.save(&MockService::session()) {
                log_vault_error(error);
            }
        }
    }

    fn logon(&self) -> Logon {
        self.shared.snapshot().logon
    }

    /// Whether there is nothing to log off from. A logon that was started a moment ago does not
    /// show in the state yet.
    fn is_out(&self) -> bool {
        let wanted = matches!(self.phase, Phase::Wanted { .. } | Phase::Stopping { .. });
        self.logon() == Logon::Out && !wanted
    }

    fn set_auth(&self, new: CoreAuth) {
        self.change_auth(|auth| *auth = new);
    }

    fn change_auth(&self, change: impl FnOnce(&mut CoreAuth)) {
        let mut auth = lock(&self.shared.auth);
        let old = auth.clone();
        change(&mut auth);
        if *auth != old {
            self.post(AUTH_CHANGED);
        }
    }

    // --- Library ---

    fn read_library(&mut self, core: &mut dyn Core) {
        let now = Instant::now();
        // `keep_order` makes sure that the later one of the two is the one that is left.
        if self.take(LIB_OFF) {
            self.library.stop();
        }
        if self.take(LIB_ON) {
            self.library.start(now);
        }
        if self.brake.on_trial() {
            // Each of the two has its own mark, and there is room for one.
            return;
        }
        let signed_in = matches!(self.phase, Phase::Wanted { .. }) && self.logon() == Logon::In;
        if signed_in && self.library.has_work(now) {
            // The mark for friends gives way: it comes back with the next of those calls.
            if !self.library_works && matches!(self.risk, None | Some((Risk::Social, _))) {
                self.set_risk(Risk::Library);
            }
            let work = self.library.work(core, now);
            if matches!(work, Work::Ready(..)) {
                self.content.library_read = Some(now);
            }
            let load = match work {
                Work::None | Work::More => None,
                Work::Ready(load, took) => {
                    self.library_works = true;
                    log!(Info, "lib.read", ms = to_ms(took));
                    #[cfg(feature = "attended")]
                    crate::probe::write(core, "library", self.phase.account());
                    Some(LoadResult::Ready(load))
                }
                Work::Failed(error) => {
                    if let Some(CoreError::Os { op, code }) = error {
                        log!(Error, "lib.failed", op = Code(op), code = Os(code));
                    } else {
                        log!(Error, "lib.failed");
                    }
                    Some(LoadResult::Unavailable)
                }
            };
            if let Some(load) = load {
                *lock(&self.shared.load) = Some(load);
                self.post(LIBRARY_READY);
            }
        } else if !signed_in {
            self.library.pause(now);
        }
        if !self.library.reading() && matches!(self.risk, Some((Risk::Library, _))) {
            self.clear_risk();
        }
    }

    // --- End ---

    fn quit(&mut self, core: Box<dyn Core>, limits: Limits, watch: &mut ProcessWatch) {
        self.end_core(core, End::Quit, limits, watch);
    }

    fn end_core(
        &mut self,
        mut core: Box<dyn Core>,
        end: End,
        limits: Limits,
        watch: &mut ProcessWatch,
    ) {
        let since = Instant::now();
        if limits == Limits::FORCED {
            // The Windows session ends. The save of a game that has just ended goes first.
            self.session_ends(core.as_mut());
            self.wait_for_run(core.as_mut());
        }
        self.end_run();
        self.begin_stop(end);
        self.last_sign_out();
        self.drop_content();
        self.stop_and_wait(core.as_mut(), limits, Some(watch));
        // Its time runs together with that of the downloads, so a Quit does not take longer.
        let patient = |thread: &Self, watch: &mut ProcessWatch| {
            limits != Limits::FORCED && !thread.is_urgent(watch)
        };
        if patient(self, watch) {
            self.wait_for_say(core.as_mut(), since, watch);
        }
        let goodbye = patient(self, watch);
        self.end_social(core.as_mut(), goodbye);
        self.log_off(core.as_mut(), limits, Some(watch));
        close(core);
    }

    /// Frees the Steam install for stock Steam as soon as no game depends on our core.
    fn hand_over(&mut self, mut core: Box<dyn Core>, end: End) {
        self.begin_stop(end);
        // With a run it has to wait: it would cut off the game from its exit step.
        if !self.games.has_run() {
            self.last_sign_out();
        }
        self.drop_content();
        self.stop_and_wait(core.as_mut(), Limits::TAKEOVER, None);
        self.end_social(core.as_mut(), false);
        // Without a connection no save could go up.
        self.wait_for_run(core.as_mut());
        self.end_run();
        self.last_sign_out();
        self.log_off(core.as_mut(), Limits::TAKEOVER, None);
        // An error counts as no games here, because two live cores are worse.
        while let Ok(games @ 1..) = core.games_running() {
            // `wait_for_run` may have used up the command.
            if self.games.machine.has_session_ended() {
                break;
            }
            self.update(|s| s.games = games.try_into().unwrap_or(u16::MAX));
            self.wait(self.idle_ms);
            if self.take(FORCE_QUIT) {
                break;
            }
            if self.take(QUIT | QUIT_FOR_SETUP) {
                self.post_with(DENIED, Denial::GamesRunning);
            }
            if self.step(core.as_mut()).is_err() {
                break;
            }
        }
        self.update(|s| s.games = 0);
        close(core);
    }

    /// A sign-out that came together with the end. The core logs off anyway, but the stored
    /// session must go too, or the next process would sign in with it. The window hears of it
    /// before its goodbye and deletes the covers.
    fn last_sign_out(&mut self) {
        if self.take(SIGN_OUT) {
            drop(self.shared.take_session());
            self.forget_run();
            self.forget_choices();
            let forgotten = self.forget();
            self.set_auth(match forgotten {
                Ok(()) => CoreAuth::Out(Note::None, 0),
                Err(code) => CoreAuth::Held(Note::NotRemoved, code),
            });
        }
    }

    fn begin_stop(&mut self, end: End) {
        *lock(&self.shared.end) = Some(end);
        self.update(|s| s.state = CoreState::Stopping);
        lock(&self.shared.desk).set_working(false);
        lock(&self.shared.social).set_working(false);
    }

    /// The limits of what has happened since. With `watch`, a start of stock Steam counts, too.
    /// `fs-main` does not look any more.
    fn hurry(&self, mut limits: Limits, watch: &mut Option<&mut ProcessWatch>) -> Limits {
        if self.bits & FORCE_QUIT != 0 {
            limits = limits.and(Limits::FORCED);
        }
        let steam = watch.as_mut().is_some_and(|watch| watch.poll());
        if steam || self.bits & TAKEOVER != 0 {
            limits = limits.and(Limits::TAKEOVER);
        }
        limits
    }

    fn log_off(
        &mut self,
        core: &mut dyn Core,
        limits: Limits,
        mut watch: Option<&mut ProcessWatch>,
    ) {
        if self.is_out() {
            return;
        }
        // From here on the core only reports what we did ourselves.
        let _before = std::mem::replace(&mut self.phase, Phase::Idle);
        let start = Instant::now();
        if core.begin_log_off().is_ok() {
            while self.step(core).is_ok() && self.logon() != Logon::Out {
                let limit = self.hurry(limits, &mut watch).log_off;
                let left = limit.saturating_sub(start.elapsed());
                if left.is_zero() {
                    break;
                }
                self.wait(FAST_MS.min(left.as_millis() as u32 + 1));
            }
        }
        let done = self.logon() == Logon::Out;
        log!(Info, "core.log_off", ms = ms_since(start), done = done);
        #[cfg(feature = "attended")]
        crate::probe::write(core, "log-off", _before.account());
    }

    fn step(&mut self, core: &mut dyn Core) -> Result<Seen, CoreError> {
        let mut seen = Seen::default();
        let mut logon = None;
        #[cfg(feature = "attended")]
        let start = Instant::now();
        core.step(&mut |event| match event {
            CoreEvent::Connected => {
                seen.settled = true;
                log!(Info, "core.connected");
            }
            CoreEvent::ConnectFailed { result, retrying } => {
                seen.settled = true;
                seen.failures.push((result, retrying));
                log!(Warn, "core.connect_failed", result = EResult(result));
            }
            CoreEvent::Disconnected(result) => {
                // "OK" is how the core reports the end of our own log-off, and that may come after
                // the next sign-in has begun.
                if result != OK {
                    seen.failures.push((result, None));
                }
                log!(Warn, "core.disconnected", result = EResult(result));
            }
            CoreEvent::Logon(state) => {
                logon = Some(state);
                seen.downloads.arrived |= state == Logon::In;
                log!(Info, "core.logon", state = Code(state.code()));
            }
            CoreEvent::LibraryChanged => seen.library_changed = true,
            CoreEvent::AppState {
                app, old, state, ..
            } => {
                seen.apps.push((app, state));
                seen.downloads.begun |= begins(old, state);
            }
            CoreEvent::Transfers { on } => seen.downloads.begun |= on,
            CoreEvent::FriendChanged(friend) => seen.friends.push(friend),
            CoreEvent::FriendsChanged => seen.friends_changed = true,
            // Asked for in every round anyway.
            CoreEvent::LinkMessage => {}
            CoreEvent::News => seen.news = true,
        })?;
        #[cfg(feature = "attended")]
        self.content.stepped(start.elapsed(), &seen);
        if let Some(logon) = logon {
            seen.fell_out = logon == Logon::Out && self.logon() != Logon::Out;
            self.update(|s| s.logon = logon);
        }
        self.follow_run(core);
        let counts = self.shared.settings().notify != Notify::Off;
        self.friends.stepped(&seen, counts);
        self.see_apps(&seen.apps);
        self.brake(core, seen.downloads);
        Ok(seen)
    }

    /// Waits for a command or the timeout, and collects new commands in `bits`.
    fn wait(&mut self, timeout_ms: u32) {
        let handles = [self.shared.wake.as_raw_handle()];
        unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, timeout_ms) };
        self.shared.wakes.fetch_add(1, SeqCst);
        self.bits = keep_order(self.bits, self.shared.commands.swap(0, SeqCst));
    }

    /// True if any of these commands had arrived. They are used up.
    fn take(&mut self, commands: u32) -> bool {
        let found = self.bits & commands != 0;
        self.bits &= !commands;
        found
    }

    fn update(&mut self, change: impl FnOnce(&mut Snapshot)) {
        let (old, new) = {
            let mut snapshot = lock(&self.shared.snapshot);
            let old = *snapshot;
            change(&mut snapshot);
            (old, *snapshot)
        };
        if old == new {
            return;
        }
        if old.state != new.state {
            log!(
                Info,
                "core.state",
                state = Code(new.state.code()),
                park = Code(new.park.code()),
                detail = Count(new.detail.into())
            );
        }
        self.post(CHANGED);
    }

    fn post(&self, what: usize) {
        unsafe { PostMessageW(self.hwnd as HWND, WM_CORE, what, 0) };
    }

    fn post_with(&self, what: usize, why: Denial) {
        self.post_value(what, why as isize);
    }

    fn post_value(&self, what: usize, value: isize) {
        unsafe { PostMessageW(self.hwnd as HWND, WM_CORE, what, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_core::{Answer, AppRead, Ask, CloseReport, Facts, Order, Push, Reply, Ticket};
    use hushwisp_ipc::{FriendRow, Mood, Relation, Row, Shown, SocialReach, Trust};

    #[test]
    fn the_later_library_command_counts() {
        assert_eq!(keep_order(QUIT, LIB_ON), QUIT | LIB_ON);
        assert_eq!(keep_order(QUIT | LIB_ON, LIB_OFF), QUIT | LIB_OFF);
        assert_eq!(keep_order(LIB_OFF, LIB_ON | RESUME), LIB_ON | RESUME);
        assert_eq!(keep_order(LIB_OFF, SIGN_OUT), LIB_OFF | SIGN_OUT);
    }

    /// Says what the test wants and writes down what it is asked to do.
    pub(super) struct Fake {
        reach: Reach,
        pub events: Vec<CoreEvent>,
        pub app: Result<u32, CoreError>,
        hold: Result<(), CoreError>,
        pub calls: Vec<&'static str>,
        pub state: Result<u32, CoreError>,
        pub games: u32,
        pub path: &'static str,
        pub folders: Vec<hushwisp_ipc::Folder>,
        pub answer: Result<Answer, CoreError>,
        pub orders: Vec<Order>,
        pub owned: Vec<u32>,
        pub signature: Option<u32>,
        pub social: SocialReach,
        /// Answer of `link_open`, `ask` and `friends`.
        pub link: Result<(), CoreError>,
        pub texts: u32,
        pub states: Vec<Shown>,
        /// Requests stay open until there is a reply.
        pub gives_tickets: bool,
        tickets: u64,
        pub open: Vec<(u64, Ask)>,
        pub replies: Vec<(u64, Reply)>,
        pub pushed: Vec<Push>,
        pub read: Vec<(u32, u32)>,
        #[cfg(feature = "attended")]
        pub test_app: Option<u32>,
    }

    pub(super) const FAILURE: CoreError = CoreError::Os { op: "x", code: 1 };

    impl Fake {
        fn new(reach: Reach) -> Self {
            Self {
                reach,
                events: Vec::new(),
                app: Ok(0),
                hold: Ok(()),
                calls: Vec::new(),
                state: Ok(4),
                games: 0,
                path: r"D:\S\steamapps\common\G",
                folders: Vec::new(),
                answer: Ok(Answer::Sent),
                orders: Vec::new(),
                owned: Vec::new(),
                signature: None,
                social: SocialReach::None,
                link: Ok(()),
                texts: 0,
                states: Vec::new(),
                gives_tickets: false,
                tickets: 0,
                open: Vec::new(),
                replies: Vec::new(),
                pushed: Vec::new(),
                read: Vec::new(),
                #[cfg(feature = "attended")]
                test_app: None,
            }
        }
    }

    impl Core for Fake {
        fn trust(&self) -> Trust {
            Trust::Unknown
        }
        fn signature_ms(&self) -> Option<u32> {
            self.signature
        }
        #[cfg(feature = "attended")]
        fn check_modules(&self) -> Result<(), CoreError> {
            Ok(())
        }
        #[cfg(feature = "attended")]
        fn probe(&mut self, _: Option<&CStr>) -> hushwisp_core::Probe {
            Default::default()
        }
        fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
            self.events.drain(..).for_each(on);
            Ok(())
        }
        fn games_running(&mut self) -> Result<u32, CoreError> {
            Ok(self.games)
        }
        fn begin_log_off(&mut self) -> Result<(), CoreError> {
            self.calls.push("log-off");
            Ok(())
        }
        fn can_sign_in(&self) -> bool {
            true
        }
        fn log_on(&mut self, _: &Login) -> Result<i32, CoreError> {
            Ok(OK)
        }
        fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError> {
            self.calls.push("library");
            out.extend(&self.owned);
            Ok(())
        }
        fn read_app(&mut self, _: u32, _: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError> {
            Ok(AppRead::NoInfo)
        }
        fn reach(&self) -> Reach {
            self.reach
        }
        fn hold(&mut self) -> Result<(), CoreError> {
            self.calls.push("hold");
            self.hold
        }
        fn downloading(&mut self) -> Result<u32, CoreError> {
            self.calls.push("ask");
            self.app
        }
        fn app_state(&mut self, _: u32) -> Result<u32, CoreError> {
            self.state
        }
        fn folders(&mut self, out: &mut Vec<hushwisp_ipc::Folder>) -> Result<(), CoreError> {
            out.clone_from(&self.folders);
            Ok(())
        }
        fn facts(&mut self, _: u32) -> Result<Facts, CoreError> {
            Ok(Facts {
                state: self.state?,
                why: Why::None,
                can: 15,
                needed: 100,
                on_disk: 0,
                path: self.path.to_owned(),
            })
        }
        fn order(&mut self, order: &Order) -> Result<Answer, CoreError> {
            self.orders.push(*order);
            self.answer
        }
        #[cfg(feature = "attended")]
        fn find_test_app(&mut self) -> Result<Option<u32>, CoreError> {
            Ok(self.test_app)
        }
        #[cfg(feature = "attended")]
        fn content_test(&mut self, app: Option<u32>, _: bool) -> Result<bool, CoreError> {
            Ok(app.is_some())
        }
        fn social_reach(&self) -> SocialReach {
            self.social
        }
        fn social_can(&self) -> u8 {
            3
        }
        fn friends(&mut self, out: &mut Vec<u32>) -> Result<Option<()>, CoreError> {
            out.clear();
            self.link.map(Some)
        }
        fn friend(&mut self, id: u32, on: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError> {
            on(&FriendRow {
                id,
                relation: Relation::Friend,
                mood: Mood::Offline,
                app: 0,
                avatar: [0; 20],
                name: "",
                nick: "",
                game: "",
            });
            Ok(())
        }
        fn link_open(&mut self) -> Result<bool, CoreError> {
            self.link.map(|()| true)
        }
        fn announce(&mut self, state: Shown, _: bool) -> Result<bool, CoreError> {
            self.states.push(state);
            Ok(true)
        }
        fn ask(&mut self, ask: Ask) -> Result<Option<Ticket>, CoreError> {
            self.texts += u32::from(matches!(ask, Ask::Say { .. }));
            self.link?;
            if !self.gives_tickets {
                // Nothing was sent, as far as the host can know.
                return Ok(None);
            }
            self.tickets += 1;
            self.open.push((self.tickets, ask));
            Ok(Some(Ticket(self.tickets)))
        }
        fn answer(&mut self, ticket: &Ticket) -> Result<Option<Reply>, CoreError> {
            let at = self.replies.iter().position(|(id, _)| *id == ticket.0);
            let reply = at.map(|at| self.replies.remove(at).1);
            if reply.is_some() {
                self.open.retain(|(id, _)| *id != ticket.0);
            }
            Ok(reply)
        }
        fn forget(&mut self, ticket: Ticket) {
            self.open.retain(|(id, _)| *id != ticket.0);
        }
        fn mark_read(&mut self, friend: u32, time: u32) -> Result<(), CoreError> {
            self.read.push((friend, time));
            Ok(())
        }
        fn pushes(&mut self, on: &mut dyn FnMut(Push)) -> Result<(), CoreError> {
            self.pushed.drain(..).for_each(on);
            Ok(())
        }
        fn close(self: Box<Self>) -> CloseReport {
            unreachable!()
        }
    }

    /// A thread with a vault of its own, and its core, without the loop around them.
    pub(super) struct Rig {
        pub thread: CoreThread,
        pub core: Fake,
        pub folder: PathBuf,
    }

    impl Rig {
        pub fn new(name: &str, reach: Reach) -> Self {
            let folder =
                std::env::temp_dir().join(format!("hushwisp-brake-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let vault = Vault::new(folder.clone());
            vault.save(&MockService::session()).unwrap();
            let thread = CoreThread {
                shared: Box::leak(Box::new(Shared::new().unwrap())),
                // Messages without a window go to this thread, which never reads them.
                hwnd: 0,
                idle_ms: IDLE_MS,
                bits: 0,
                vault: Some(vault),
                risk: None,
                phase: Phase::Start,
                retry: Retry::new(),
                library: Library::new(false),
                library_works: false,
                brake: Brake::new(Reach::None),
                content: Content::new(&Mode::Real, None),
                friends: Friends::new(Presence::Unset, false),
                games: Games::new(&Mode::Real, Some(folder.clone()), None),
                site: Err(CoreError::NoInstall),
                mode: Mode::Real,
                #[cfg(feature = "attended")]
                social_gates: None,
                #[cfg(feature = "attended")]
                play_script: None,
                #[cfg(feature = "attended")]
                social_script: None,
                revoke_only: false,
            };
            Self {
                thread,
                core: Fake::new(reach),
                folder,
            }
        }

        /// One round of `live`. Returns the calls.
        pub fn tick(&mut self, events: Vec<CoreEvent>) -> Vec<&'static str> {
            self.core.events = events;
            let seen = self.thread.step(&mut self.core).unwrap();
            self.thread.sign_in(&mut self.core, &seen).unwrap();
            self.thread.read_library(&mut self.core);
            self.thread.work_on_games(&mut self.core);
            self.thread.work_on_content(&mut self.core);
            self.thread.work_on_social(&mut self.core);
            std::mem::take(&mut self.core.calls)
        }

        /// Signed in, with the first two steps of the brake done.
        fn signed_in(name: &str) -> Self {
            Self::signed_in_with(name, Reach::Hold)
        }

        pub fn signed_in_with(name: &str, reach: Reach) -> Self {
            let mut rig = Self::new(name, reach);
            rig.tick(vec![]);
            rig.tick(vec![CoreEvent::Logon(Logon::In)]);
            rig.tick(vec![]);
            assert!(rig.thread.brake.is_on() && rig.risk().is_none());
            rig
        }

        pub fn risk(&self) -> Option<Vec<u8>> {
            std::fs::read(self.folder.join("risk.bin")).ok()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    const NOTHING: [&str; 0] = [];

    #[test]
    fn the_first_hold_has_a_mark_of_its_own() {
        let mut rig = Rig::new("first", Reach::Change);
        assert_eq!(rig.tick(vec![]), NOTHING);
        assert_eq!(rig.risk().as_deref(), Some(&[1][..]), "sign-in");
        // Even if the core says that something runs: not before the sign-in.
        let signs = [CoreEvent::Transfers { on: true }];
        assert_eq!(rig.tick(signs.into()), NOTHING);
        // A window waits for the library. That has to wait as well.
        rig.thread.bits |= LIB_ON;
        assert_eq!(rig.tick(vec![CoreEvent::Logon(Logon::In)]), ["hold"]);
        assert_eq!(rig.risk().as_deref(), Some(&[4][..]), "content");
        assert_eq!(rig.thread.tick_ms(false), FAST_MS);
        assert_eq!(rig.tick(vec![]), ["ask", "library"]);
        assert_eq!(rig.risk(), None);
        rig.thread.bits |= LIB_OFF;
        assert_eq!(rig.tick(vec![]), ["ask"]);
        assert_eq!(rig.risk(), None);
        // From now on as before, also while something foreign runs.
        assert_eq!(rig.thread.tick_ms(false), IDLE_MS);
        rig.core.app = Ok(7);
        assert_eq!(rig.tick(vec![]), ["ask", "hold"]);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(rig.tick(vec![]), ["ask", "hold"]);
        assert_eq!(rig.thread.tick_ms(false), IDLE_MS);
        assert!(rig.risk().is_none() && rig.thread.shared.auth().is_in());
    }

    #[test]
    fn a_failed_attempt_in_the_same_step_leaves_the_mark() {
        let mut rig = Rig::new("same-step", Reach::Change);
        rig.tick(vec![]);
        let failed = CoreEvent::ConnectFailed {
            result: 3,
            retrying: Some(true),
        };
        assert_eq!(
            rig.tick(vec![failed, CoreEvent::Logon(Logon::In)]),
            ["hold"]
        );
        assert_eq!(rig.risk().as_deref(), Some(&[4][..]), "content");
        rig.tick(vec![]);
        assert_eq!(rig.risk(), None);
    }

    #[test]
    fn a_mark_of_a_crash_switches_the_brake_off_once() {
        let mut rig = Rig::new("blocked", Reach::Change);
        std::fs::write(rig.folder.join("risk.bin"), [4]).unwrap();
        rig.core.app = Ok(7);
        rig.tick(vec![]);
        assert_eq!(rig.tick(vec![CoreEvent::Logon(Logon::In)]), NOTHING);
        assert_eq!(rig.tick(vec![CoreEvent::Transfers { on: true }]), NOTHING);
        assert!(rig.thread.stop(&mut rig.core) && rig.core.calls.is_empty());
        assert!(rig.risk().is_none() && rig.thread.shared.auth().is_in());
    }

    #[test]
    fn the_mark_of_a_sign_out_stays() {
        let mut rig = Rig::new("sign-out", Reach::Change);
        rig.tick(vec![]);
        rig.thread.set_risk(Risk::SignOut);
        for events in [vec![CoreEvent::Logon(Logon::In)], vec![]] {
            rig.core.events = events;
            rig.thread.step(&mut rig.core).unwrap();
            assert_eq!(rig.risk().as_deref(), Some(&[3][..]));
        }
        assert_eq!(rig.core.calls, ["hold", "ask"]);
    }

    #[test]
    fn events_are_enough_to_hold() {
        let mut rig = Rig::signed_in("events");
        let state = |old, state| CoreEvent::AppState {
            app: 7,
            old,
            state,
            error: 0,
        };
        for (event, hold) in [
            (CoreEvent::Transfers { on: true }, true),
            (CoreEvent::Transfers { on: false }, false),
            (state(6, 0x506), true),
            (state(0x506, 0x406), false),
            (CoreEvent::LibraryChanged, false),
        ] {
            assert_eq!(rig.tick(vec![event]).contains(&"hold"), hold);
        }
        let both = [state(6, 0x506), CoreEvent::Transfers { on: true }];
        assert_eq!(rig.tick(both.into()), ["ask", "hold"], "once per step");
    }

    #[test]
    fn a_lost_connection_does_not_end_the_brake() {
        let mut rig = Rig::signed_in("connection");
        let lost = [
            CoreEvent::Disconnected(3),
            CoreEvent::Logon(Logon::Connecting),
        ];
        assert_eq!(rig.tick(lost.into()), ["ask"]);
        assert_eq!(rig.tick(vec![]), ["ask"]);
        rig.core.app = Ok(7);
        assert_eq!(rig.tick(vec![]), ["ask", "hold"]);
        rig.core.app = Ok(0);
        assert_eq!(rig.tick(vec![CoreEvent::Logon(Logon::Out)]), ["ask"]);
        // Every new `In`, but only the first one of a process has a mark.
        assert_eq!(rig.tick(vec![CoreEvent::Logon(Logon::In)]), ["ask", "hold"]);
        assert!(rig.risk().is_none() && rig.thread.shared.auth().is_in());
    }

    #[test]
    fn a_sign_in_that_is_lost_for_good_holds_first() {
        let mut rig = Rig::signed_in("lost");
        // Used elsewhere, and the core still says `In`.
        let calls = rig.tick(vec![CoreEvent::Disconnected(6)]);
        assert_eq!(calls, ["ask", "hold", "ask", "log-off"]);
        assert_eq!(rig.tick(vec![]), ["ask"]);
    }

    #[test]
    fn a_failing_brake_costs_nothing_else() {
        let mut rig = Rig::new("failing", Reach::Hold);
        rig.core.hold = Err(FAILURE);
        rig.core.app = Err(FAILURE);
        rig.tick(vec![]);
        assert_eq!(rig.tick(vec![CoreEvent::Logon(Logon::In)]), ["hold"]);
        // No answer is no permission.
        assert_eq!(rig.tick(vec![]), ["ask", "hold"]);
        assert!(rig.risk().is_none() && rig.thread.shared.auth().is_in());
        assert!(!rig.thread.brake.log_failure(), "logged already");
    }

    #[test]
    fn a_sign_out_waits_for_the_stop_and_goes_on_after_it() {
        let mut rig = Rig::signed_in("leaving");
        rig.core.app = Ok(7);
        rig.thread.bits |= SIGN_OUT;
        assert_eq!(rig.tick(vec![]), ["ask", "hold", "hold", "ask"]);
        assert!(matches!(rig.thread.phase, Phase::Stopping { .. }));
        assert!(!rig.folder.join("session.bin").exists(), "first of all");
        assert_eq!(rig.thread.tick_ms(false), FAST_MS);
        assert_eq!(rig.tick(vec![]), ["ask"], "a repeat waits");
        rig.core.app = Ok(0);
        assert_eq!(rig.tick(vec![]), ["ask", "log-off"]);
        rig.tick(vec![CoreEvent::Logon(Logon::Out)]);
        assert!(matches!(rig.thread.phase, Phase::Idle));

        // Without a download there is nothing to wait for.
        let mut rig = Rig::signed_in("leaving-idle");
        rig.thread.bits |= SIGN_OUT;
        assert_eq!(rig.tick(vec![]), ["ask", "hold", "ask", "log-off"]);
        assert!(matches!(rig.thread.phase, Phase::Leaving { .. }));
    }

    #[test]
    fn an_end_waits_for_the_stop_only_if_something_runs() {
        let mut rig = Rig::signed_in("end");
        let wait = |rig: &mut Rig, limits| {
            let start = Instant::now();
            rig.thread.stop_and_wait(&mut rig.core, limits, None);
            (std::mem::take(&mut rig.core.calls), start.elapsed())
        };
        let (calls, _) = wait(&mut rig, Limits::QUIT);
        assert_eq!(calls, ["hold", "ask"], "not one more step");

        rig.core.app = Ok(7);
        let (calls, took) = wait(&mut rig, Limits::FORCED);
        // The brake works in here, too.
        assert!(calls.len() > 6 && calls[2..4] == ["ask", "hold"]);
        assert!(took >= Limits::FORCED.stop && took < Limits::TAKEOVER.stop);
        // Stock Steam starts during a Quit.
        rig.thread.bits |= TAKEOVER;
        let (_, took) = wait(&mut rig, Limits::QUIT);
        assert!(took >= Limits::TAKEOVER.stop && took < Limits::QUIT.stop);
    }
}
