//! The `fs-core` thread: the only one that touches the core.
//!
//! It never uses `SendMessage`, because `fs-main` may be waiting for it.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fasteam_core::{Core, CoreError, CoreEvent, Mode, ProcessWatch, Site};
use fasteam_ipc::{CoreState, Logon, ParkReason, Snapshot};
use fasteam_log::{log, Code, Count, EResult, Ms, Os};
use windows_sys::Win32::Foundation::{HANDLE, HWND};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Commands to this thread, as bits.
pub const RESUME: u32 = 1;
pub const QUIT: u32 = 2;
pub const TAKEOVER: u32 = 4;
pub const FORCE_QUIT: u32 = 8;

/// Posted to the main window. WPARAM is one of the three below.
pub const WM_CORE: u32 = WM_APP + 1;
pub const CHANGED: usize = 0;
pub const DENIED: usize = 1;
pub const FINISHED: usize = 2;

/// 1000 ms gave slightly more than one thread switch per second.
const IDLE_MS: u32 = 1100;
/// While connecting or logging off.
const FAST_MS: u32 = 50;
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const LOG_OFF_QUIT: Duration = Duration::from_secs(5);
const LOG_OFF_URGENT: Duration = Duration::from_secs(2);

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
        })
    }

    pub fn send(&self, command: u32) {
        self.commands.fetch_or(command, SeqCst);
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

/// Starts the thread. With `parked` it repairs the registry but does not open the core.
pub fn start(
    shared: &'static Shared,
    hwnd: HWND,
    mode: Mode,
    site: SiteResult,
    parked: Option<(ParkReason, u16)>,
) -> io::Result<()> {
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
    Ms(start.elapsed().as_millis().try_into().unwrap_or(u32::MAX))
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
            log!(
                Info,
                "core.ready",
                ms = ms_since(start),
                trust = Code(core.trust().code())
            );
            Ok((core, ProcessWatch::new(site)))
        }
        Err(e) => {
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

struct CoreThread {
    shared: &'static Shared,
    hwnd: isize,
    idle_ms: u32,
    /// Commands received but not yet acted on.
    bits: u32,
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
                    Ok((core, watch)) => return self.live(core, watch),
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
        let mut connect_until = Some(Instant::now() + CONNECT_LIMIT);
        loop {
            connect_until = connect_until.filter(|end| Instant::now() < *end);
            let tick = match connect_until {
                Some(_) => FAST_MS,
                None => self.idle_ms,
            };
            self.wait(tick);

            if self.take(FORCE_QUIT) {
                return self.quit(core, LOG_OFF_URGENT);
            }
            if self.take(QUIT) {
                match core.games_running() {
                    Ok(0) => return self.quit(core, LOG_OFF_QUIT),
                    // Closing the core under a game hangs that game.
                    Ok(_) => self.post(DENIED),
                    Err(error) => {
                        // Unknown counts as a running game. Say so, or the denial looks wrong.
                        log!(
                            Error,
                            "core.games_unknown",
                            detail = Count(error.detail().into())
                        );
                        self.post(DENIED);
                    }
                }
            }
            let asked = self.take(TAKEOVER);
            if asked || watch.poll() {
                log!(Info, "core.takeover", by_registry = asked);
                return self.hand_over(core, End::Park(ParkReason::StockSteam, 0));
            }
            match self.step(core.as_mut()) {
                Ok(true) => connect_until = None,
                Ok(false) => {}
                Err(error) => {
                    log!(
                        Error,
                        "core.step_failed",
                        detail = Count(error.detail().into())
                    );
                    return self.hand_over(core, End::Park(ParkReason::Failed, error.detail()));
                }
            }
        }
    }

    fn quit(&mut self, mut core: Box<dyn Core>, limit: Duration) {
        self.begin_stop(End::Quit);
        self.log_off(core.as_mut(), limit);
        close(core);
    }

    /// Frees the Steam install for stock Steam as soon as no game depends on our core.
    fn hand_over(&mut self, mut core: Box<dyn Core>, end: End) {
        self.begin_stop(end);
        self.log_off(core.as_mut(), LOG_OFF_URGENT);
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

    fn begin_stop(&mut self, end: End) {
        *lock(&self.shared.end) = Some(end);
        self.update(|s| s.state = CoreState::Stopping);
    }

    fn log_off(&mut self, core: &mut dyn Core, limit: Duration) {
        if self.shared.snapshot().logon == Logon::Out {
            return;
        }
        let start = Instant::now();
        if core.begin_log_off().is_ok() {
            while self.shared.snapshot().logon != Logon::Out {
                let urgent = self.bits & FORCE_QUIT != 0;
                let limit = if urgent { LOG_OFF_URGENT } else { limit };
                if start.elapsed() >= limit || self.step(core).is_err() {
                    break;
                }
                self.wait(FAST_MS);
            }
        }
        let done = self.shared.snapshot().logon == Logon::Out;
        log!(Info, "core.log_off", ms = ms_since(start), done = done);
    }

    /// True if the first connection attempt is over.
    fn step(&mut self, core: &mut dyn Core) -> Result<bool, CoreError> {
        let mut settled = false;
        let mut logon = None;
        core.step(&mut |event| match event {
            CoreEvent::Connected => {
                settled = true;
                log!(Info, "core.connected");
            }
            CoreEvent::ConnectFailed(result) => {
                settled = true;
                log!(Warn, "core.connect_failed", result = EResult(result));
            }
            CoreEvent::Disconnected(result) => {
                log!(Warn, "core.disconnected", result = EResult(result));
            }
            CoreEvent::Logon(state) => {
                logon = Some(state);
                log!(Info, "core.logon", state = Code(state.code()));
            }
        })?;
        if let Some(logon) = logon {
            self.update(|s| s.logon = logon);
        }
        Ok(settled)
    }

    /// Waits for a command or the timeout, and collects new commands in `bits`.
    fn wait(&mut self, timeout_ms: u32) {
        let handles = [self.shared.wake.as_raw_handle()];
        unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, timeout_ms) };
        self.shared.wakes.fetch_add(1, SeqCst);
        self.bits |= self.shared.commands.swap(0, SeqCst);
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
