//! The downloads of the mock: a few numbers in memory. It never touches a file.

use crate::content::{
    row_flags, unsupported, STATE_BEGUN, STATE_INSTALLED, STATE_RUNNING, STATE_SHARED,
    STATE_STARTED, STATE_UNINSTALLED, STATE_UNINSTALLING, STATE_UPDATE,
};
use crate::guard::{self, Ask, No, Now};
use crate::mock_apps::{mock_app, mock_app_id};
use crate::{Answer, AppRead, CoreError, CoreEvent, Facts, MockSpec, Order, Progress};
use hushwisp_ipc::{
    Act, Folder, Logon, Part, Reach, Why, INSTALLED, INSTALL_KNOWN, LIMIT_OF_STEAM, MINUTES_KNOWN,
    PLAYED_KNOWN, UPDATE_NEEDED,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_GEN_FAILURE;

/// How a job goes wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockFail {
    None,
    /// The disk is full at half of it.
    Disk,
    /// No connection, right at the start.
    Net,
    /// A file is in use, when everything was downloaded.
    Locked,
    /// Accepted, but nothing happens.
    Silent,
    /// The call itself fails.
    Error,
}

// Apps that are special, by their index. All others follow the flags of their row.
/// Lacks a list of its files.
const NO_MANIFEST: u32 = 3;
const WITH_LICENCE: u32 = 7;
const NO_SIZE: u32 = 8;
/// Other apps still need its files.
const SHARED: u32 = 12;
/// The app that the core starts by itself: installed, and it needs an update.
const FOREIGN: u32 = 18;

/// Comes in front of the first install, as with the real core.
const REDIST: u32 = 228_980;
const REDIST_TIME: Duration = Duration::from_millis(100);

const FIRST_AFTER: Duration = Duration::from_secs(2);
const NEXT_AFTER: Duration = Duration::from_secs(1);
const MB: u64 = 1_000_000;

pub(crate) struct MockContent {
    reach: Reach,
    fail: MockFail,
    stop: Duration,
    uninstall: Duration,
    /// Bytes of a job.
    size: u64,
    /// Bytes per second.
    speed: u64,
    /// In kbit/s, 0 for none.
    limit: u32,
    /// Foreign starts that are still to come.
    foreign: u32,
    /// When the next of them is due.
    next: Option<Instant>,
    /// Jobs only move on while the core is signed in.
    signed_in: bool,
    /// Only what has changed since the start.
    states: HashMap<u32, u32>,
    /// Bytes that were handled, and the last error.
    done: HashMap<u32, (u64, u8)>,
    /// Given to the core, starts in the next step.
    queued: Option<u32>,
    running: Option<u32>,
    /// The running job is one that nobody asked for. It has no end of its own.
    is_foreign: bool,
    /// When the running job has stopped.
    stopped_at: Option<Instant>,
    /// When the redistributables are finished, and what comes after them.
    redist: Option<(Instant, u32)>,
    redist_wanted: bool,
    licence_accepted: bool,
    removing: Option<(u32, Instant)>,
    /// State changes that the next step reports.
    changes: Vec<CoreEvent>,
    stepped_at: Instant,
    #[cfg(feature = "attended")]
    only: Option<Option<u32>>,
}

/// The index of an app that `mock_app_id` made.
fn index(app: u32) -> Option<u32> {
    let offset = app.checked_sub(mock_app_id(0))?;
    let n = offset / (mock_app_id(1) - mock_app_id(0));
    (mock_app_id(n) == app).then_some(n)
}

impl MockContent {
    pub fn new(spec: &MockSpec) -> Self {
        Self {
            reach: spec.reach,
            fail: spec.dl_fail,
            stop: Duration::from_millis(spec.stop_ms.into()),
            uninstall: Duration::from_millis(spec.uninstall_ms.into()),
            size: u64::from(spec.size_mb) * MB,
            speed: u64::from(spec.dl_mbps) * MB / 8,
            limit: 0,
            foreign: spec.foreign,
            next: None,
            signed_in: false,
            states: HashMap::new(),
            done: HashMap::new(),
            queued: None,
            running: None,
            is_foreign: false,
            stopped_at: None,
            redist: None,
            redist_wanted: true,
            licence_accepted: false,
            removing: None,
            changes: Vec::new(),
            stepped_at: Instant::now(),
            #[cfg(feature = "attended")]
            only: None,
        }
    }

    /// The app with a licence.
    pub fn licensed(&self) -> u32 {
        mock_app_id(WITH_LICENCE)
    }

    pub fn accept_licence(&mut self) {
        self.licence_accepted = true;
    }

    pub fn reach(&self) -> Reach {
        self.reach
    }

    pub fn state_of(&self, app: u32) -> u32 {
        if let Some(state) = self.states.get(&app) {
            return *state;
        }
        let mut state = 0;
        mock_app(app, &mut |row| {
            state = match row.flags & (INSTALL_KNOWN | INSTALLED | UPDATE_NEEDED) {
                0 => 0,
                flags if flags & INSTALLED == 0 => STATE_UNINSTALLED,
                flags if flags & UPDATE_NEEDED == 0 => STATE_INSTALLED,
                _ => STATE_INSTALLED | STATE_UPDATE,
            };
        });
        state
    }

    /// `flags`: what the row says without any job.
    pub fn row_flags(&self, app: u32, flags: u8) -> u8 {
        match self.states.get(&app) {
            Some(state) => flags & (MINUTES_KNOWN | PLAYED_KNOWN) | row_flags(*state),
            None => flags,
        }
    }

    fn set(&mut self, app: u32, state: u32, error: u32) {
        let old = self.state_of(app);
        self.states.insert(app, state);
        self.changes.push(CoreEvent::AppState {
            app,
            old,
            state,
            error,
        });
    }

    fn begin(&mut self, app: u32) {
        self.running = Some(app);
        self.set(app, self.state_of(app) | STATE_RUNNING | STATE_STARTED, 0);
        self.changes.push(CoreEvent::Transfers { on: true });
    }

    /// The running job stops, for whatever reason.
    fn end(&mut self, now: Instant, state: u32, error: u8) {
        self.stopped_at = None;
        self.redist = None;
        let Some(app) = self.running.take() else {
            return;
        };
        if let Some(done) = self.done.get_mut(&app) {
            done.1 = error;
        }
        if std::mem::take(&mut self.is_foreign) {
            self.next = self.signed_in.then(|| now + NEXT_AFTER);
        }
        self.set(app, state, error.into());
        self.changes.push(CoreEvent::Transfers { on: false });
    }

    fn end_unfinished(&mut self, now: Instant, error: u8) {
        let state = self.running.map_or(0, |app| self.state_of(app));
        self.end(now, state & !STATE_RUNNING, error);
    }

    /// Jobs begin and end only in here, as those of the real core do in its frame.
    pub fn step(&mut self, logon: Logon, on: &mut dyn FnMut(CoreEvent)) {
        let now = Instant::now();
        let time = now - std::mem::replace(&mut self.stepped_at, now);
        let signed_in = logon == Logon::In;
        if signed_in != self.signed_in {
            self.signed_in = signed_in;
            self.next = signed_in.then(|| now + FIRST_AFTER);
        }
        // Without a connection a job only waits. A log-off ends it.
        if logon == Logon::Leaving {
            self.stop(now);
        }
        if let Some((app, at)) = self.removing {
            if now >= at {
                self.removing = None;
                self.done.remove(&app);
                let state = match index(app) {
                    Some(SHARED) => STATE_INSTALLED | STATE_SHARED,
                    _ => STATE_UNINSTALLED,
                };
                self.set(app, state, 0);
            }
        }
        if self.stopped_at.is_some_and(|at| now >= at) {
            self.end_unfinished(now, 0);
        } else if signed_in && self.stopped_at.is_none() {
            self.work(now, time);
        }
        let due = self.foreign > 0 && self.next.is_some_and(|at| now >= at);
        if due && self.stopped_at.is_none() {
            self.next = None;
            self.foreign -= 1;
            // In front of our own job, if there is one.
            self.end_unfinished(now, 0);
            self.is_foreign = true;
            self.begin(mock_app_id(FOREIGN));
        }
        if signed_in && self.running.is_none() {
            if let Some(app) = self.queued.take() {
                self.start(app, now);
            }
        }
        for change in self.changes.drain(..) {
            on(change);
        }
    }

    fn start(&mut self, app: u32, now: Instant) {
        let first_install = self.redist_wanted && self.state_of(app) & STATE_INSTALLED == 0;
        if first_install {
            self.redist = Some((now + REDIST_TIME, app));
            self.begin(REDIST);
        } else {
            self.begin(app);
        }
    }

    fn work(&mut self, now: Instant, time: Duration) {
        if let Some((at, app)) = self.redist {
            if now >= at {
                self.redist_wanted = false;
                self.end(now, STATE_INSTALLED, 0);
                self.begin(app);
            }
            return;
        }
        let Some(app) = self.running.filter(|_| !self.is_foreign) else {
            return;
        };
        let (rate, size) = (self.rate(), self.size);
        let done = self.done.entry(app).or_default();
        // One step between the last byte and the end, so that `Part::Finish` is seen.
        let all = done.0 == size;
        let more = (u128::from(rate) * time.as_micros() / 1_000_000) as u64;
        done.0 = done.0.saturating_add(more).min(size);
        match self.fail {
            MockFail::Net => self.end_unfinished(now, 21),
            MockFail::Disk if done.0 >= size / 2 => {
                done.0 = size / 2;
                self.end_unfinished(now, 12);
            }
            MockFail::Locked if all => self.end_unfinished(now, 39),
            _ if all => self.end(now, STATE_INSTALLED, 0),
            _ => {}
        }
    }

    fn stop(&mut self, now: Instant) {
        self.queued = None;
        if self.running.is_some() && self.stopped_at.is_none() {
            self.stopped_at = Some(now + self.stop);
        }
    }

    pub fn hold(&mut self) -> Result<(), CoreError> {
        if self.reach == Reach::None {
            return Err(unsupported());
        }
        self.stop(Instant::now());
        Ok(())
    }

    pub fn downloading(&self) -> Result<u32, CoreError> {
        match self.reach {
            Reach::None => Err(unsupported()),
            _ => Ok(self.running.unwrap_or(0)),
        }
    }

    pub fn progress(&self, app: u32, act: Act) -> Option<Progress> {
        if self.reach != Reach::Change {
            return None;
        }
        if act == Act::Uninstall {
            return Some(Progress {
                part: Part::Remove,
                done: 0,
                total: 0,
                error: 0,
            });
        }
        let (done, error) = *self.done.get(&app)?;
        let (part, done, total) = match act {
            Act::Verify => (Part::Check, done, self.size),
            Act::Install | Act::Update if done == self.size => (Part::Finish, done, self.size),
            Act::Install | Act::Update => (Part::Download, done, self.size),
            _ => return None,
        };
        Some(Progress {
            part,
            done,
            total,
            error,
        })
    }

    pub fn rate(&self) -> u32 {
        if self.reach != Reach::Change || self.running.is_none() || !self.signed_in {
            return 0;
        }
        let limit = match self.limit {
            0 => u64::MAX,
            kbps => u64::from(kbps) * 125,
        };
        self.speed.min(limit).try_into().unwrap_or(u32::MAX)
    }

    pub fn facts(&self, app: u32, now: Now) -> Result<Facts, CoreError> {
        guard::facts(app, now, self, &|_, _| self.allows(app))
    }

    /// `before` runs between the checks and the call.
    pub fn order(
        &mut self,
        order: &Order,
        now: Now,
        before: &dyn Fn(),
    ) -> Result<Answer, CoreError> {
        let (app, act) = order.target();
        if act != Act::Limit && !self.allows(app) {
            return Ok(Answer::No(Why::Unsupported, 0));
        }
        match guard::check(order, now, self) {
            Ok(()) => {}
            Err(No::Why(why)) => return Ok(Answer::No(why, 0)),
            Err(No::Core(error)) => return Err(error),
        }
        before();
        match self.fail {
            MockFail::Error => {
                return Err(CoreError::Os {
                    op: "mock_order",
                    code: ERROR_GEN_FAILURE,
                })
            }
            MockFail::Silent => return Ok(Answer::Sent),
            _ => {}
        }
        let state = self.state_of(app);
        match *order {
            Order::Limit(kbps) => self.limit = if kbps == LIMIT_OF_STEAM { 0 } else { kbps },
            Order::Uninstall(_) => {
                self.removing = Some((app, Instant::now() + self.uninstall));
                self.set(app, state | STATE_UNINSTALLING, 0);
            }
            Order::Install { .. } | Order::Verify(_) => {
                self.done.insert(app, (0, 0));
                let begun = match act {
                    Act::Install => STATE_BEGUN & !0x200,
                    _ => state | STATE_STARTED,
                };
                self.set(app, begun, 0);
                self.queued = Some(app);
            }
            Order::Go(_) => {
                let done = self.done.entry(app).or_default();
                if done.0 == self.size {
                    done.0 = 0;
                }
                done.1 = 0;
                self.set(app, state | STATE_STARTED, 0);
                if self.running != Some(app) || self.stopped_at.is_some() {
                    self.queued = Some(app);
                }
            }
        }
        Ok(Answer::Sent)
    }

    #[cfg(feature = "attended")]
    pub fn content_test(&mut self, app: Option<u32>, ours: bool) -> bool {
        let app = app.filter(|&app| {
            let there = self.state_of(app) & STATE_INSTALLED != 0;
            app == crate::mock::TEST_APP && (ours || !there)
        });
        self.only = Some(app);
        app.is_some()
    }

    fn allows(&self, _app: u32) -> bool {
        #[cfg(feature = "attended")]
        return self.only.is_none_or(|only| only == Some(_app));
        #[cfg(not(feature = "attended"))]
        true
    }
}

impl Ask for MockContent {
    fn state(&self, app: u32) -> Result<Option<u32>, CoreError> {
        Ok(Some(self.state_of(app)))
    }

    fn type_known(&self, app: u32) -> Result<bool, CoreError> {
        Ok(mock_app(app, &mut |_| {}) != AppRead::NoInfo)
    }

    fn has_licence(&self, app: u32) -> Result<bool, CoreError> {
        Ok(index(app) == Some(WITH_LICENCE) && !self.licence_accepted)
    }

    fn replaces(&self, _app: u32) -> Result<bool, CoreError> {
        Ok(false)
    }

    fn taken(&self, _app: u32, _folder: &Folder) -> Result<bool, CoreError> {
        Ok(false)
    }

    fn folders(&self) -> Result<Vec<Folder>, CoreError> {
        let folder = |index: u16, path: &str, free, total| Folder {
            index,
            usable: true,
            free,
            total,
            path: path.to_owned(),
        };
        Ok(match self.reach {
            Reach::Change => vec![
                folder(0, r"X:\Mock", 8_000_000 * MB, 16_000_000 * MB),
                folder(1, r"Y:\Mock", 10 * MB, 1_000_000 * MB),
            ],
            _ => Vec::new(),
        })
    }

    fn needed(&self, app: u32) -> Result<u64, CoreError> {
        Ok(match index(app) {
            Some(NO_SIZE) => 0,
            _ => self.size,
        })
    }

    fn on_disk(&self, _app: u32) -> Result<u64, CoreError> {
        Ok(self.size)
    }

    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError> {
        Ok(index(app).map(|n| format!(r"X:\Mock\steamapps\common\Sample {n}")))
    }

    fn removable(&self, app: u32, _thorough: bool) -> Result<(), No> {
        match index(app) {
            Some(NO_MANIFEST) => Err(No::Why(Why::Files)),
            Some(_) => Ok(()),
            None => Err(No::Why(Why::Folder)),
        }
    }
}
