//! The downloads of the mock: a few numbers in memory. It never touches a file.

use crate::content::unsupported;
use crate::mock_apps::mock_app_id;
use crate::{CoreError, CoreEvent, MockSpec};
use fasteam_ipc::Reach;
use std::time::{Duration, Instant};

/// The app that the core starts by itself: installed, and it needs an update.
const FOREIGN: u32 = 18;
const FIRST_AFTER: Duration = Duration::from_secs(2);
const NEXT_AFTER: Duration = Duration::from_secs(1);

// Bits of the install state.
const UPDATE_REQUIRED: u32 = 2;
const INSTALLED: u32 = 4;
const RUNNING: u32 = 0x100;
const STARTED: u32 = 0x400;

pub(crate) struct MockContent {
    reach: Reach,
    stop: Duration,
    /// Starts that are still to come.
    foreign: u32,
    /// When the next of them is due.
    next: Option<Instant>,
    foreign_state: u32,
    /// The core starts jobs only while it is signed in.
    signed_in: bool,
    running: bool,
    /// When the running job has stopped.
    stopped_at: Option<Instant>,
}

impl MockContent {
    pub fn new(spec: &MockSpec) -> Self {
        Self {
            reach: spec.reach,
            stop: Duration::from_millis(spec.stop_ms.into()),
            foreign: spec.foreign,
            next: None,
            foreign_state: UPDATE_REQUIRED | INSTALLED,
            signed_in: false,
            running: false,
            stopped_at: None,
        }
    }

    pub fn reach(&self) -> Reach {
        self.reach
    }

    /// Jobs begin and end only in here, as those of the real core do in its frame.
    pub fn step(&mut self, signed_in: bool, on: &mut dyn FnMut(CoreEvent)) {
        let now = Instant::now();
        if signed_in != self.signed_in {
            self.signed_in = signed_in;
            self.next = signed_in.then(|| now + FIRST_AFTER);
            if !signed_in {
                self.stop(now);
            }
        }
        if self.stopped_at.is_some_and(|at| now >= at) {
            self.stopped_at = None;
            self.running = false;
            self.next = self.signed_in.then(|| now + NEXT_AFTER);
            self.change(self.foreign_state & !RUNNING, on);
        }
        if !self.running && self.foreign > 0 && self.next.is_some_and(|at| now >= at) {
            self.next = None;
            self.foreign -= 1;
            self.running = true;
            self.change(self.foreign_state | RUNNING | STARTED, on);
        }
    }

    fn change(&mut self, state: u32, on: &mut dyn FnMut(CoreEvent)) {
        on(CoreEvent::AppState {
            app: mock_app_id(FOREIGN),
            old: self.foreign_state,
            state,
            error: 0,
        });
        on(CoreEvent::Transfers { on: self.running });
        self.foreign_state = state;
    }

    fn stop(&mut self, now: Instant) {
        if self.running && self.stopped_at.is_none() {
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
            _ if self.running => Ok(mock_app_id(FOREIGN)),
            _ => Ok(0),
        }
    }
}
