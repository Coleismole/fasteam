//! The brake: whatever the core downloads without a click of the user is stopped.
//!
//! The switch for downloads is off when a core starts, but the core turns it on by itself, for
//! example for a game that has a high priority in stock Steam. It cannot be read, so we never ask
//! for it, we send. Only rules here; the calls are in `core_thread`.

use std::time::{Duration, Instant};

use hushwisp_ipc::Reach;

// Bits of the install state.
pub const UPDATE_REQUIRED: u32 = 2;
pub const INSTALLED: u32 = 4;
pub const SHARED_ONLY: u32 = 0x40;
/// The core works on this app right now.
pub const RUNNING: u32 = 0x100;
pub const STARTED: u32 = 0x400;
pub const UNINSTALLING: u32 = 0x800;

/// The shared redistributables. The core adds them to installs, so they belong to every job.
pub const REDIST: u32 = 228_980;

/// Shortest time between two `hold`s for the same app. Steps can follow each other without a pause.
const REPEAT: Duration = Duration::from_millis(50);

/// What the events of one step say about downloads.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Signs {
    /// The sign-in has just become `In`.
    pub arrived: bool,
    /// Something may have begun.
    pub begun: bool,
}

/// Whether the core has begun to work on an app.
pub fn begins(old: u32, new: u32) -> bool {
    new & !old & RUNNING != 0
}

#[derive(Debug, PartialEq, Eq)]
pub struct Advice {
    pub hold: bool,
    /// Something foreign has stopped, after this time.
    pub held: Option<Duration>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Not possible with this core, or switched off for this run.
    Never,
    /// Nothing starts by itself before the first sign-in.
    Waiting,
    /// The first `hold` was sent. If that crashes the core, it does so in the next step.
    Trial,
    On,
}

pub struct Brake {
    stage: Stage,
    /// The last answer of the core was not "nothing". No answer counts as well.
    running: bool,
    /// The last answer.
    app: Option<u32>,
    /// Something was named that no job of ours can explain.
    held: bool,
    /// When something foreign was noticed.
    since: Option<Instant>,
    /// The last `hold` for what still runs.
    sent: Option<Instant>,
    failure_logged: bool,
}

impl Brake {
    pub fn new(reach: Reach) -> Self {
        Self {
            stage: match reach {
                Reach::None => Stage::Never,
                Reach::Hold | Reach::Change => Stage::Waiting,
            },
            running: false,
            app: Some(0),
            held: false,
            since: None,
            sent: None,
            failure_logged: false,
        }
    }

    /// Whether the core may be asked and told something.
    pub fn is_on(&self) -> bool {
        matches!(self.stage, Stage::Trial | Stage::On)
    }

    pub fn on_trial(&self) -> bool {
        self.stage == Stage::Trial
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// What the core is downloading, 0 for nothing and `None` for no answer.
    pub fn app(&self) -> Option<u32> {
        self.app
    }

    /// Whether the core has started something by itself in this run.
    pub fn held(&self) -> bool {
        self.held
    }

    /// True at the first `In` of this process: the first `hold` is due.
    pub fn begin(&mut self, signs: Signs) -> bool {
        let first = signs.arrived && self.stage == Stage::Waiting;
        if first {
            self.stage = Stage::Trial;
        }
        first
    }

    /// True if the first `hold` has just turned out to be harmless.
    pub fn end_trial(&mut self) -> bool {
        let ended = self.on_trial();
        if ended {
            self.stage = Stage::On;
        }
        ended
    }

    /// After every step from then on. `app` is what the core says it is downloading, 0 for nothing
    /// and `None` for no answer. `allowed` is empty while no job runs. `last` is the app of the last
    /// job: it is stopped as well, but it is no stranger while it takes its time.
    pub fn look(
        &mut self,
        app: Option<u32>,
        allowed: &[u32],
        last: Option<u32>,
        signs: Signs,
        now: Instant,
    ) -> Advice {
        self.running = app != Some(0);
        self.app = app;
        let no_job = allowed.is_empty();
        let foreign = app.is_none_or(|app| app != 0 && !allowed.contains(&app));
        // On a build that we do not know, only one of the two may work.
        let begun = no_job && signs.begun;
        let ours = last.is_some() && (app == last || app == Some(REDIST));
        self.held |= foreign && !ours && app.is_some();
        if (foreign && !ours) || (begun && last.is_none()) {
            self.since.get_or_insert(now);
        }
        if !foreign {
            self.sent = None;
        }
        let due = self.sent.is_none_or(|sent| sent + REPEAT <= now);
        let hold = begun || (no_job && signs.arrived) || (foreign && due);
        if hold && foreign {
            self.sent = Some(now);
        }
        Advice {
            hold,
            held: match foreign {
                true => None,
                false => self.since.take().map(|since| now - since),
            },
        }
    }

    /// True for the first failure only.
    pub fn log_failure(&mut self) -> bool {
        !std::mem::replace(&mut self.failure_logged, true)
    }
}

/// How long the parts of an end may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Until nothing downloads any more.
    pub stop: Duration,
    pub log_off: Duration,
}

impl Limits {
    pub const QUIT: Self = Self::new(3_000, 5_000);
    /// Until the end of it two cores of one account share the install.
    pub const TAKEOVER: Self = Self::new(1_500, 1_000);
    pub const FORCED: Self = Self::new(1_000, 2_000);

    const fn new(stop_ms: u64, log_off_ms: u64) -> Self {
        Self {
            stop: Duration::from_millis(stop_ms),
            log_off: Duration::from_millis(log_off_ms),
        }
    }

    /// The shorter one of each.
    pub fn and(self, other: Self) -> Self {
        Self {
            stop: self.stop.min(other.stop),
            log_off: self.log_off.min(other.log_off),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Signs = Signs {
        arrived: false,
        begun: false,
    };
    const ARRIVED: Signs = Signs {
        arrived: true,
        begun: false,
    };
    const BEGUN: Signs = Signs {
        arrived: false,
        begun: true,
    };

    #[test]
    fn a_hold_is_not_repeated_without_a_pause() {
        let mut brake = Brake::new(Reach::Change);
        let start = Instant::now();
        let mut hold = |ms, app, signs| {
            let now = start + Duration::from_millis(ms);
            brake.look(Some(app), &[], None, signs, now).hold
        };
        assert!(hold(0, 7, NONE));
        assert!(!hold(8, 7, NONE));
        assert!(hold(16, 7, BEGUN), "something new has begun");
        assert!(!hold(60, 7, NONE));
        assert!(hold(66, 7, NONE));
        assert!(!hold(70, 0, NONE));
        assert!(hold(71, 7, NONE), "started again");
    }

    #[test]
    fn when_to_hold() {
        const JOB: &[u32] = &[10, 228_980];
        for (app, allowed, signs, hold) in [
            (Some(0), &[][..], NONE, false),
            (Some(0), &[], ARRIVED, true),
            (Some(0), &[], BEGUN, true),
            (Some(7), &[], NONE, true),
            (Some(7), &[], BEGUN, true),
            (Some(228_980), &[], NONE, true),
            // Not knowing is no permission.
            (None, &[], NONE, true),
            // A job of ours runs. The events of its own app must not stop it, nor a new `In`.
            (Some(10), JOB, NONE, false),
            (Some(10), JOB, BEGUN, false),
            (Some(10), JOB, ARRIVED, false),
            (Some(228_980), JOB, NONE, false),
            (Some(0), JOB, BEGUN, false),
            (Some(0), JOB, ARRIVED, false),
            (Some(7), JOB, NONE, true),
        ] {
            let mut brake = Brake::new(Reach::Hold);
            let advice = brake.look(app, allowed, None, signs, Instant::now());
            assert_eq!(advice.hold, hold, "{app:?} {allowed:?} {signs:?}");
            assert_eq!(brake.running(), app != Some(0));
        }
    }

    #[test]
    fn measures_until_nothing_foreign_runs() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        let mut brake = Brake::new(Reach::Change);
        let mut look = |app, signs, at| {
            let advice = brake.look(Some(app), &[], None, signs, ms(at));
            (advice.hold, advice.held.map(|held| held.as_millis()))
        };
        assert_eq!(look(0, ARRIVED, 0), (true, None), "nothing was held");
        assert_eq!(look(7, BEGUN, 1_000), (true, None));
        assert_eq!(look(7, NONE, 2_000), (true, None));
        assert_eq!(look(8, NONE, 3_000), (true, None));
        assert_eq!(look(0, NONE, 4_000), (false, Some(3_000)));
        assert_eq!(look(0, NONE, 5_000), (false, None));
        // Began and ended within one step.
        assert_eq!(look(0, BEGUN, 6_000), (true, Some(0)));
        assert_eq!(look(0, NONE, 7_000), (false, None));
    }

    #[test]
    fn a_late_event_of_our_own_job_is_no_stranger() {
        let now = Instant::now();
        for (app, allowed, last, held) in [
            (10, &[10, REDIST][..], Some(10), false),
            (REDIST, &[10, REDIST], Some(10), false),
            (7, &[10, REDIST], Some(10), true),
            // Stopped a moment ago.
            (10, &[], Some(10), false),
            (REDIST, &[], Some(10), false),
            (7, &[], Some(10), true),
            (REDIST, &[], None, true),
        ] {
            let mut brake = Brake::new(Reach::Change);
            let advice = brake.look(Some(app), allowed, last, BEGUN, now);
            assert_eq!(brake.held(), held, "{app} {allowed:?} {last:?}");
            let stop = allowed.is_empty() || !allowed.contains(&app);
            assert_eq!(advice.hold, stop, "{app} {allowed:?}");
            // Only a stranger is measured, and it stays on record.
            let after = brake.look(Some(0), allowed, last, NONE, now);
            assert_eq!(after.held.is_some(), held);
            assert_eq!(brake.held(), held);
        }
        let mut brake = Brake::new(Reach::Change);
        brake.look(None, &[], None, NONE, now);
        assert!(!brake.held(), "no answer names nobody");
    }

    #[test]
    fn begins_with_the_first_sign_in() {
        for reach in [Reach::Hold, Reach::Change] {
            let mut brake = Brake::new(reach);
            assert!(!brake.is_on() && !brake.begin(NONE) && !brake.begin(BEGUN));
            assert!(!brake.end_trial() && !brake.is_on());
            assert!(brake.begin(ARRIVED));
            assert!(brake.is_on() && brake.on_trial());
            assert!(brake.end_trial() && !brake.end_trial());
            assert!(brake.is_on() && !brake.on_trial());
            assert!(!brake.begin(ARRIVED), "only once");
        }
        let mut brake = Brake::new(Reach::None);
        assert!(!brake.begin(ARRIVED) && !brake.is_on());
    }

    #[test]
    fn only_the_first_failure_is_logged() {
        let mut brake = Brake::new(Reach::Hold);
        assert!(brake.log_failure() && !brake.log_failure());
    }

    #[test]
    fn which_states_begin_something() {
        assert!(begins(6, 0x506) && begins(0, 0x100));
        assert!(!begins(0x506, 0x406) && !begins(0x100, 0x506) && !begins(4, 6));
    }

    #[test]
    fn the_shorter_limit_counts() {
        assert_eq!(Limits::QUIT.and(Limits::TAKEOVER), Limits::TAKEOVER);
        assert_eq!(Limits::TAKEOVER.and(Limits::QUIT), Limits::TAKEOVER);
        let both = Limits::TAKEOVER.and(Limits::FORCED);
        assert_eq!(both, Limits::new(1_000, 1_000));
    }
}
