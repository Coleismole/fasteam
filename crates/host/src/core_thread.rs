//! The `fs-core` thread: the only one that touches the core.
//!
//! It never uses `SendMessage`, because `fs-main` may be waiting for it.

use std::ffi::CStr;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use fasteam_auth::{MockService, Risk, Session, Vault, VaultError};
use fasteam_core::{Core, CoreError, CoreEvent, Login, Mode, ProcessWatch, Refusal, Site};
use fasteam_ipc::{CoreState, Logon, Note, ParkReason, Secret, Snapshot};
use fasteam_log::{log, Code, Count, EResult, Ms, Os};
use windows_sys::Win32::Foundation::{HANDLE, HWND};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::account::{verdict, CoreAuth, Retry, Verdict};
use crate::library::{Library, LoadResult, Work};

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

/// Posted to the main window. WPARAM is one of the values below.
pub const WM_CORE: u32 = WM_APP + 1;
pub const CHANGED: usize = 0;
pub const DENIED: usize = 1;
pub const FINISHED: usize = 2;
pub const AUTH_CHANGED: usize = 3;
pub const LIBRARY_READY: usize = 4;
pub const SIGN_OUT_DENIED: usize = 5;

/// 1000 ms gave slightly more than one thread switch per second.
const IDLE_MS: u32 = 1100;
/// While connecting or logging off.
const FAST_MS: u32 = 50;
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const LOG_OFF_QUIT: Duration = Duration::from_secs(5);
const LOG_OFF_FORCED: Duration = Duration::from_secs(2);
/// Until then two cores of one account share the install.
const LOG_OFF_TAKEOVER: Duration = Duration::from_secs(1);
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
}

impl Shared {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            wakes: AtomicU32::new(0),
            commands: AtomicU32::new(0),
            wake: event(false)?,
            finished: event(true)?,
            snapshot: Mutex::new(Snapshot::START),
            end: Mutex::new(None),
            site: Mutex::new(None),
            auth: Mutex::new(CoreAuth::Unknown),
            session: Mutex::new(None),
            load: Mutex::new(None),
        })
    }

    pub fn send(&self, command: u32) {
        self.commands
            .update(SeqCst, SeqCst, |old| keep_order(old, command));
        unsafe { SetEvent(self.wake.as_raw_handle()) };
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
    } = setup;
    let hwnd = hwnd as isize;
    if let Some((reason, detail)) = parked {
        *lock(&shared.snapshot) = parked_snapshot(reason, detail);
    }
    thread::Builder::new()
        .name("fs-core".to_owned())
        .spawn(move || {
            let mut thread = CoreThread {
                shared,
                hwnd,
                idle_ms: idle_ms(&mode),
                bits: 0,
                vault,
                risk: None,
                phase: Phase::Start,
                retry: Retry::new(),
                library: Library::new(no_library),
                library_works: false,
                revoke_only,
            };
            thread.run(&mode, site, parked.is_some());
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

/// On failure also says whether this process is spoiled for another attempt.
fn open(
    site: &SiteResult,
    mode: &Mode,
) -> Result<(Box<dyn Core>, ProcessWatch), (CoreError, bool)> {
    let start = Instant::now();
    let site = site.as_ref().map_err(|e| (*e, false))?;
    match fasteam_core::open(site, mode) {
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
    revoke_only: bool,
}

impl CoreThread {
    /// Returns when the process should end.
    fn run(&mut self, mode: &Mode, mut site: SiteResult, start_parked: bool) {
        if let Ok(site) = &site {
            if site.repair_stale() {
                log!(Info, "core.repaired");
            }
        }
        let mut open_now = !start_parked;
        loop {
            if open_now {
                match open(&site, mode) {
                    Ok((core, watch)) => {
                        self.store_mock_session(mode);
                        self.live(core, watch);
                        // One that arrived while the core closed.
                        self.wait(0);
                        self.last_sign_out();
                        self.clear_risk();
                        self.forget_again();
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
                // Nothing is loaded, so there is nothing to hand over.
                self.take(TAKEOVER);
                if self.take(RESUME) {
                    break;
                }
            }
            if let Some(next) = lock(&self.shared.site).take() {
                site = next;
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
        let mut connect_until = Some(Instant::now() + CONNECT_LIMIT);
        loop {
            connect_until = connect_until.filter(|end| Instant::now() < *end);
            self.wait(self.tick_ms(connect_until.is_some()));

            if self.take(FORCE_QUIT) {
                return self.quit(core, LOG_OFF_FORCED, &mut watch);
            }
            if self.take(QUIT) {
                if no_games(core.as_mut()) {
                    return self.quit(core, LOG_OFF_QUIT, &mut watch);
                }
                // Closing the core under a game hangs that game.
                self.post(DENIED);
            }
            let asked = self.take(TAKEOVER);
            if asked || watch.poll() {
                log!(Info, "core.takeover", by_registry = asked);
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
                return self.hand_over(core, End::Park(error.park(), error.detail()));
            }
            self.read_library(core.as_mut());
        }
    }

    fn tick_ms(&self, connecting: bool) -> u32 {
        let signing = match &self.phase {
            Phase::Wanted { fast_until, .. } => {
                self.logon() != Logon::In && Instant::now() < *fast_until
            }
            Phase::Start | Phase::Ready(_) | Phase::Leaving { .. } => true,
            Phase::Idle => false,
        };
        if self.library.reading() {
            READING_MS
        } else if connecting || signing {
            FAST_MS
        } else {
            self.idle_ms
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
        let saved = match &self.vault {
            Some(vault) => vault.save(&session).map_err(log_vault_error),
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
        self.clear_risk();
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
        if !no_games(core) {
            self.post(SIGN_OUT_DENIED);
            return;
        }
        self.set_auth(CoreAuth::Leaving);
        self.take(LOG_ON | USE_SAVED);
        drop(self.shared.take_session());
        self.library.stop();
        let revoke = match REVOKE_ON_SIGN_OUT {
            true => self.vault.as_ref().and_then(|v| v.load().ok().flatten()),
            false => None,
        };
        // First of all, so that a crash cannot sign the user in again.
        let _ = self.forget();
        self.clear_risk();
        *lock(&self.shared.session) = revoke;
        if self.logon() != Logon::Out || matches!(self.phase, Phase::Wanted { .. }) {
            let _ = core.begin_log_off();
        }
        self.phase = Phase::Leaving {
            since: Instant::now(),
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

    /// Deletes the stored session. If that fails, a mark in the vault keeps this process and the
    /// next one from using it. The error is the OS code.
    fn forget(&mut self) -> Result<(), i32> {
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

    fn store_mock_session(&self, mode: &Mode) {
        let (Mode::Mock(spec), Some(vault)) = (mode, &self.vault) else {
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
        let signed_in = matches!(self.phase, Phase::Wanted { .. }) && self.logon() == Logon::In;
        if signed_in && self.library.has_work(now) {
            if !self.library_works && self.risk.is_none() {
                self.set_risk(Risk::Library);
            }
            let load = match self.library.work(core, now) {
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

    fn quit(&mut self, mut core: Box<dyn Core>, limit: Duration, watch: &mut ProcessWatch) {
        self.begin_stop(End::Quit);
        self.last_sign_out();
        self.log_off(core.as_mut(), limit, Some(watch));
        close(core);
    }

    /// Frees the Steam install for stock Steam as soon as no game depends on our core.
    fn hand_over(&mut self, mut core: Box<dyn Core>, end: End) {
        self.begin_stop(end);
        self.last_sign_out();
        self.log_off(core.as_mut(), LOG_OFF_TAKEOVER, None);
        // An error counts as no games here, because two live cores are worse.
        while let Ok(games @ 1..) = core.games_running() {
            self.update(|s| s.games = games.try_into().unwrap_or(u16::MAX));
            self.wait(self.idle_ms);
            if self.take(FORCE_QUIT) {
                break;
            }
            if self.take(QUIT) {
                self.post(DENIED);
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
    }

    /// With `watch`, a start of stock Steam shortens the limit. `fs-main` does not look any more.
    fn log_off(
        &mut self,
        core: &mut dyn Core,
        mut limit: Duration,
        mut watch: Option<&mut ProcessWatch>,
    ) {
        // A logon that was started a moment ago does not show in the state yet.
        if self.logon() == Logon::Out && !matches!(self.phase, Phase::Wanted { .. }) {
            return;
        }
        // From here on the core only reports what we did ourselves.
        let _before = std::mem::replace(&mut self.phase, Phase::Idle);
        let start = Instant::now();
        if core.begin_log_off().is_ok() {
            while self.step(core).is_ok() && self.logon() != Logon::Out {
                if self.bits & FORCE_QUIT != 0 {
                    limit = limit.min(LOG_OFF_FORCED);
                }
                let steam = watch.as_mut().is_some_and(|watch| watch.poll());
                if steam || self.bits & TAKEOVER != 0 {
                    limit = limit.min(LOG_OFF_TAKEOVER);
                }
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
                log!(Info, "core.logon", state = Code(state.code()));
            }
            CoreEvent::LibraryChanged => seen.library_changed = true,
        })?;
        if let Some(logon) = logon {
            seen.fell_out = logon == Logon::Out && self.logon() != Logon::Out;
            self.update(|s| s.logon = logon);
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_later_library_command_counts() {
        assert_eq!(keep_order(QUIT, LIB_ON), QUIT | LIB_ON);
        assert_eq!(keep_order(QUIT | LIB_ON, LIB_OFF), QUIT | LIB_OFF);
        assert_eq!(keep_order(LIB_OFF, LIB_ON | RESUME), LIB_ON | RESUME);
        assert_eq!(keep_order(LIB_OFF, SIGN_OUT), LIB_OFF | SIGN_OUT);
    }
}
