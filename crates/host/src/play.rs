//! One run of a game: from the click to the moment when its save is safe (docs/phase5/SPEC.md,
//! sections 6 to 8).
//!
//! A state machine. Time, notices and the state of the PC come in with `Seen`, the core and the
//! note on the disk are traits, so the tests can play every order of events. The rule behind it: no
//! save may be lost. If something is not clear, no order goes out, and the game is on the list of
//! unsaved ones.

use hushwisp_core::{
    Again, Closed, CloudKind, Down, Launch, OpenRun, PlayCore, PlayEvent, Prepare, Ready,
};
use hushwisp_ipc::{PlayWhy, RunStep};

use crate::run_note::{Keep, Note, Stage, Trouble, Unsaved};

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;

/// For the order before the start.
const DOWN_LIMIT: u64 = 120 * SECOND;
/// For both signals that a game has started.
const START_LIMIT: u64 = 30 * SECOND;
/// For an upload, and for the end of a sync that is in the way of the exit step.
const UP_LIMIT: u64 = 10 * MINUTE;
/// For an exit step without an upload.
const LOOK_LIMIT: u64 = 30 * SECOND;
/// After this long, the next Quit is taken although a save is still on its way.
const QUIT_AFTER: u64 = MINUTE;
/// Later tries that we make by ourselves.
const TRIES: [u64; 3] = [MINUTE, 5 * MINUTE, 30 * MINUTE];
const TRY_FOR: u64 = 60 * MINUTE;
/// The number of games can be this far behind the notices. Nobody has measured it yet.
const LAG: u64 = 10 * SECOND;
/// For a game that the number has never shown.
const NEVER_SHOWN: u64 = 30 * SECOND;

const BUSY_TICK: u32 = 250;
const QUIET_TICK: u32 = 1100;

/// What the host knows in one tick.
pub struct Seen<'a> {
    /// Milliseconds of any clock that never goes back.
    pub now: u64,
    /// What came out of the core in this step.
    pub events: &'a [PlayEvent],
    /// `None` if the core gives no number.
    pub games: Option<u32>,
    /// Signed in and connected.
    pub online: bool,
    /// The window is there.
    pub window: bool,
    /// The app that the core is updating. `None` if unknown.
    pub downloading: Option<u32>,
    /// A sign-in, a sign-out or an uninstall is under way.
    pub other_work: bool,
    /// Only the account that is signed in has used Steam on this PC. False if that is not known.
    pub own_account: bool,
}

/// What the window and the tray are told.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// 0 if we do not know which game runs.
    pub app: u32,
    pub step: RunStep,
    pub why: PlayWhy,
    /// Number of Valve.
    pub code: u8,
    /// Not started by us.
    pub foreign: bool,
    /// Nothing of its saves comes from the cloud or goes there in this step.
    pub stays: bool,
}

const NOTHING: View = View {
    app: 0,
    step: RunStep::Idle,
    why: PlayWhy::None,
    code: 0,
    foreign: false,
    stays: false,
};

/// Why a Quit or a sign-out has to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deny {
    GamesRunning,
    Saving,
    NotNow,
}

/// When the core may end, because stock Steam has come or Windows ends the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    Now,
    /// At this time at the latest.
    At(u64),
    /// When the game has ended.
    AfterGame,
}

/// For the log. Nothing here says which game it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Step(RunStep),
    Refused(PlayWhy),
    End(PlayWhy, u8),
    /// A run ended without its exit step.
    Lost,
}

/// The steps of `Preparing`, each with its limit and the reason when it is over.
const STEPS: [(Step, u64, PlayWhy); 8] = [
    (Step::Core(Prepare::Rules), MINUTE, PlayWhy::Busy),
    (Step::Downloads, 10 * SECOND, PlayWhy::Busy),
    (
        Step::Core(Prepare::OtherSession),
        10 * SECOND,
        PlayWhy::OtherSession,
    ),
    (Step::Core(Prepare::Ticket), 10 * SECOND, PlayWhy::Steam),
    (Step::Core(Prepare::Binaries), MINUTE, PlayWhy::Prepare),
    (Step::Core(Prepare::Script), 10 * MINUTE, PlayWhy::Script),
    (
        Step::Core(Prepare::Quiet),
        30 * SECOND,
        PlayWhy::CloudFailed,
    ),
    // The script may have changed files.
    (Step::Core(Prepare::Rules), MINUTE, PlayWhy::Busy),
];

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Core(Prepare),
    Downloads,
}

/// Notices of the game that runs.
#[derive(Clone, Copy, Default)]
struct Count {
    started: u32,
    ended: u32,
}

impl Count {
    fn add(&mut self, ended: bool) {
        if !ended {
            self.started += 1;
        } else if self.ended < self.started {
            // Any other end is the late notice of an earlier run.
            self.ended += 1;
        }
    }

    fn over(self) -> bool {
        self.started > 0 && self.ended >= self.started
    }
}

/// How a run ends if its save is safe: `None` after a game, else why there was none.
type After = Option<(PlayWhy, u8)>;

enum Phase {
    Preparing {
        at: usize,
        asked: bool,
    },
    Down {
        open: OpenRun,
        result: Option<i32>,
    },
    Starting {
        open: OpenRun,
        taken: bool,
        count: Count,
    },
    Running {
        /// `None` if we can not trust the notices any more. Then there is no exit step.
        open: Option<OpenRun>,
        count: Count,
    },
    /// Waits for the end of a sync that is in the way.
    Closing {
        open: OpenRun,
        online: bool,
        after: After,
    },
    Saving {
        /// When the order went out.
        sent: u64,
        /// How often in a row there was one game more than we know of.
        strangers: u32,
        kind: CloudKind,
        up: bool,
        launched: bool,
        result: Option<i32>,
        /// It was good in the last step. Ours can still come after that of an earlier job.
        good: bool,
        after: After,
    },
}

struct Run {
    app: u32,
    option: u32,
    phase: Phase,
    /// From `Closing` on this is the end of the game.
    since: u64,
    /// The click does not count any more, and why.
    cancelled: Option<PlayWhy>,
    /// The user has asked the game to end.
    stopped: bool,
    /// The same game was started past us.
    disturbed: bool,
    number: Number,
}

/// What the number of games has said about ours.
#[derive(Clone, Copy, Default)]
struct Number {
    /// It has counted it.
    shown: bool,
    /// Since when it says that it does not run.
    none_since: Option<u64>,
}

impl Number {
    /// The exit step for a game that runs could lose its save, so notices and number have to agree.
    /// Where they do not, only a long silence of the number counts.
    fn is_over(self, count: Count, seen: &Seen) -> bool {
        let Some(since) = self.none_since else {
            return seen.games.is_none() && count.over();
        };
        let wait = match (self.shown, count.over()) {
            (true, true) => 0,
            (true, false) => LAG,
            (false, true) => NEVER_SHOWN,
            (false, false) => return false,
        };
        seen.now >= since + wait
    }

    /// Only the notice of the start speaks for the game. It can be over, or the number is of no use
    /// and it still runs.
    fn is_unclear(self, count: Count, now: u64) -> bool {
        let long = self.none_since.is_some_and(|at| now >= at + NEVER_SHOWN);
        !self.shown && !count.over() && long
    }
}

/// What becomes of a run in one tick.
enum Next {
    Stay(Run),
    /// The next phase begins at once.
    Go(Run),
    /// The save is safe, or nothing of the user has changed.
    Safe(After),
    /// `None`: the stage in the note stays.
    Unsaved(PlayWhy, Option<Stage>),
    /// Not even the first order has gone out.
    Refused(PlayWhy, u8),
}

/// An upload of an earlier run.
struct Retry {
    app: u32,
    since: u64,
    result: Option<i32>,
    /// As in `Saving`.
    good: bool,
    strangers: u32,
}

/// A run of this process whose upload we may try again by ourselves.
struct Try {
    app: u32,
    ended: u64,
    next: u64,
    tried: usize,
}

pub struct Machine {
    note: Note,
    trouble: Trouble,
    /// The note on the disk is older than ours. We write it again in each tick.
    dirty: bool,
    /// What the disk has.
    kept: Note,
    run: Option<Run>,
    view: View,
    /// Games that somebody else has started, and how many of their processes run.
    foreign: Vec<(u32, u32)>,
    /// When the last one of them ended. The number may still have it.
    foreign_gone: Option<u64>,
    zeros: u32,
    /// The number of games without a run of ours.
    others: bool,
    retry: Option<Retry>,
    tries: Vec<Try>,
    takeover: Option<u64>,
    session_ends: Option<u64>,
    /// The core has done something that it must not: no more starts.
    dead: bool,
    /// And no more orders for saves.
    cloud_dead: bool,
    binaries: bool,
    said: Vec<Said>,
    /// A live test reads only. Games of others get no entry then: a later build with its gates shut
    /// could never take it off the list again.
    pub only_reads: bool,
}

impl Machine {
    pub fn new(note: Note, keep: &dyn Keep) -> Self {
        Self {
            kept: note.clone(),
            note,
            trouble: keep.trouble(),
            dirty: false,
            run: None,
            view: NOTHING,
            foreign: Vec::new(),
            foreign_gone: None,
            zeros: 0,
            others: false,
            retry: None,
            tries: Vec::new(),
            takeover: None,
            session_ends: None,
            dead: false,
            cloud_dead: false,
            binaries: false,
            said: Vec::new(),
            only_reads: false,
        }
    }

    // ---- what the host asks ----

    pub fn note(&self) -> &Note {
        &self.note
    }

    pub fn trouble(&self) -> Trouble {
        self.trouble
    }

    pub fn view(&self) -> View {
        let step = match self.run.as_ref().map(|run| &run.phase) {
            None if !self.foreign.is_empty() || self.others => {
                return View {
                    app: self.foreign.first().map_or(0, |(app, _)| *app),
                    step: RunStep::Running,
                    foreign: true,
                    ..NOTHING
                };
            }
            None => return self.view,
            Some(Phase::Preparing { .. }) => RunStep::Preparing,
            Some(Phase::Down { .. }) => RunStep::Cloud,
            Some(Phase::Starting { .. }) => RunStep::Starting,
            Some(Phase::Running { .. }) => RunStep::Running,
            Some(Phase::Closing { .. } | Phase::Saving { .. }) => RunStep::Saving,
        };
        let app = self.run.as_ref().map_or(0, |run| run.app);
        let stays = match self.run.as_ref().map(|run| &run.phase) {
            Some(Phase::Down { open, .. }) => open.kind() != CloudKind::On,
            Some(Phase::Closing { open, online, .. }) => {
                open.kind() != CloudKind::On || !open.is_launched() || !online
            }
            Some(Phase::Saving { up, .. }) => !up,
            _ => false,
        };
        View {
            app,
            step,
            stays,
            ..NOTHING
        }
    }

    pub fn take_said(&mut self) -> Vec<Said> {
        std::mem::take(&mut self.said)
    }

    pub fn tick_ms(&self) -> u32 {
        match &self.run {
            Some(Run {
                phase: Phase::Running { .. },
                ..
            })
            | None => {
                if self.retry.is_some() {
                    BUSY_TICK
                } else {
                    QUIET_TICK
                }
            }
            Some(_) => BUSY_TICK,
        }
    }

    /// From the click to the end of the save. Downloads stand still.
    pub fn is_open(&self) -> bool {
        self.run.is_some()
    }

    pub fn holds_downloads(&self) -> bool {
        self.run.is_some() || !self.foreign.is_empty() || self.others
    }

    /// May an install, an update or a check of this app not begin?
    pub fn blocks_work(&self, app: u32) -> bool {
        self.run.is_some() || self.note.get(app).is_some()
    }

    /// The same for an uninstall. It can take the only copy of a save with it, and without the list
    /// nobody knows of which game.
    pub fn blocks_uninstall(&self, app: u32) -> bool {
        self.trouble != Trouble::None || self.blocks_work(app)
    }

    /// Windows should not go to sleep by itself.
    pub fn keeps_awake(&self) -> bool {
        matches!(
            self.run.as_ref().map(|run| &run.phase),
            Some(Phase::Down { .. } | Phase::Closing { .. } | Phase::Saving { .. })
        )
    }

    /// Whether the end of the Windows session has to be asked about first.
    pub fn blocks_session_end(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|run| !matches!(run.phase, Phase::Preparing { .. } | Phase::Down { .. }))
    }

    /// The answer to `QUERY_PLAY`: 1 a run is open, 2 a sync of ours runs, 4 the list has entries, or
    /// nobody knows what it has.
    pub fn query(&self) -> u8 {
        let phase = self.run.as_ref().map(|run| &run.phase);
        let open = phase.is_some_and(|phase| !matches!(phase, Phase::Preparing { .. }));
        let sync = self.retry.is_some()
            || matches!(
                phase,
                Some(Phase::Down { .. } | Phase::Closing { .. } | Phase::Saving { .. })
            );
        let list = !self.note.unsaved().is_empty() || self.trouble != Trouble::None;
        u8::from(open) | u8::from(sync) << 1 | u8::from(list) << 2
    }

    /// A start is being taken back.
    pub fn is_cancelled(&self) -> bool {
        self.run.as_ref().is_some_and(|run| match &run.phase {
            Phase::Closing { after, .. } | Phase::Saving { after, .. } => after.is_some(),
            _ => run.cancelled.is_some(),
        })
    }

    /// The next Quit is taken, although a save is still on its way.
    pub fn may_leave_save(&self, now: u64) -> bool {
        self.run.as_ref().is_some_and(|run| {
            let saves = matches!(run.phase, Phase::Closing { .. } | Phase::Saving { .. });
            saves && now >= run.since + QUIT_AFTER
        })
    }

    /// Can `stop` do something?
    pub fn can_stop(&self, app: u32) -> bool {
        self.run.as_ref().is_some_and(|run| {
            let ours = matches!(
                run.phase,
                Phase::Starting { .. } | Phase::Running { open: Some(_), .. }
            );
            ours && run.app == app && !run.stopped
        })
    }

    /// May **Try again** be offered?
    pub fn can_try(&self, app: u32) -> bool {
        self.note.get(app).is_some_and(|entry| {
            entry.stage == Stage::Closed
                && matches!(entry.why, PlayWhy::Offline | PlayWhy::CloudFailed)
        })
    }

    // ---- what the user does ----

    /// `None` begins a run. Any other answer is the reason why not.
    pub fn start(&mut self, app: u32, option: u32, seen: &Seen, keep: &mut dyn Keep) -> PlayWhy {
        let why = self.may_start(app, seen);
        // Better to know it now than after all the checks.
        let why = if why == PlayWhy::None && !self.write(keep) {
            PlayWhy::Disk
        } else {
            why
        };
        if why != PlayWhy::None {
            self.said.push(Said::Refused(why));
            return why;
        }
        self.view = NOTHING;
        self.binaries = false;
        self.said.push(Said::Step(RunStep::Preparing));
        self.run = Some(Run {
            app,
            option,
            phase: Phase::Preparing {
                at: 0,
                asked: false,
            },
            since: seen.now,
            cancelled: None,
            stopped: false,
            disturbed: false,
            number: Number::default(),
        });
        PlayWhy::None
    }

    /// Why `start` would say no, as far as this part knows.
    pub fn may_start(&self, app: u32, seen: &Seen) -> PlayWhy {
        if self.run.is_some() || self.retry.is_some() || self.is_leaving() || seen.other_work {
            PlayWhy::Busy
        } else if self.dead {
            PlayWhy::Failed
        } else if self.note.is_always(app) {
            PlayWhy::Always
        } else if !seen.online {
            PlayWhy::SignedOut
        } else if !self.foreign.is_empty() || seen.games != Some(0) {
            PlayWhy::GameRuns
        } else if !seen.own_account {
            PlayWhy::Account
        } else if let Some(entry) = self.note.get(app) {
            entry.why
        } else if self.trouble != Trouble::None || self.note.is_full() {
            PlayWhy::Disk
        } else {
            PlayWhy::None
        }
    }

    /// True if there was something to cancel. After the start of the game there is not.
    pub fn cancel(&mut self) -> bool {
        self.cancel_for(PlayWhy::Cancelled)
    }

    fn cancel_for(&mut self, why: PlayWhy) -> bool {
        let Some(run) = &mut self.run else {
            return false;
        };
        let early = matches!(run.phase, Phase::Preparing { .. } | Phase::Down { .. });
        if early {
            run.cancelled.get_or_insert(why);
        }
        early
    }

    /// Asks the game that we have started to end. Once.
    pub fn stop(&mut self, app: u32, core: &mut dyn PlayCore) -> bool {
        let can = self.can_stop(app);
        let Some(run) = self.run.as_mut().filter(|_| can) else {
            return false;
        };
        run.stopped = true;
        core.stop_game(run.app).unwrap_or_else(|_| {
            self.dead = true;
            false
        })
    }

    /// The button. The window has asked before whether the game was played elsewhere since.
    pub fn try_again(&mut self, app: u32, seen: &Seen, core: &mut dyn PlayCore) -> PlayWhy {
        if self.run.is_some() || self.retry.is_some() || self.is_leaving() || seen.other_work {
            return PlayWhy::Busy;
        }
        if !self.can_try(app) {
            return PlayWhy::Failed;
        }
        if !seen.online {
            return PlayWhy::Offline;
        }
        // The note does not say whose save it is, and a change of account can move saves aside.
        if !seen.own_account {
            return PlayWhy::Account;
        }
        if seen.games != Some(0) || !self.foreign.is_empty() {
            return PlayWhy::GameRuns;
        }
        self.begin_try(app, seen.now, core)
    }

    /// The user says that Steam has the save. With app 0: that he has looked after all of them.
    pub fn done_in_steam(
        &mut self,
        app: u32,
        core: &mut dyn PlayCore,
        keep: &mut dyn Keep,
    ) -> PlayWhy {
        if app == 0 {
            // First, as the next process trusts the file again.
            self.save_note(keep);
            if self.dirty {
                return PlayWhy::Disk;
            }
            let gone = keep.forget_bad();
            self.trouble = keep.trouble();
            return if gone { PlayWhy::None } else { PlayWhy::Disk };
        }
        if self.run.is_some() || self.retry.is_some() {
            return PlayWhy::Busy;
        }
        if self.is_foreign(app) {
            return PlayWhy::GameRuns;
        }
        if self.cloud_dead {
            return PlayWhy::Failed;
        }
        match core.settled(app) {
            Ok(true) => {
                self.note.remove(app);
                self.save_note(keep);
                self.tries.retain(|other| other.app != app);
                if self.view.app == app {
                    self.view = NOTHING;
                }
                PlayWhy::None
            }
            Ok(false) => PlayWhy::CloudFailed,
            Err(_) => {
                self.lose_core(true);
                PlayWhy::Failed
            }
        }
    }

    pub fn set_always(&mut self, app: u32, on: bool, keep: &mut dyn Keep) -> PlayWhy {
        let mut note = self.note.clone();
        if app == 0 || !note.set_always(app, on) || !keep.write(&note) {
            return PlayWhy::Disk;
        }
        self.kept = note.clone();
        self.note = note;
        PlayWhy::None
    }

    /// A Quit, or a sign-out. `setup`: for an update of hushwisp, which never costs a save.
    pub fn quit(&mut self, now: u64, setup: bool) -> Result<(), Deny> {
        if !self.foreign.is_empty() || self.others {
            return Err(Deny::GamesRunning);
        }
        let Some(run) = &self.run else {
            return match self.retry {
                Some(_) if setup => Err(Deny::Saving),
                _ => Ok(()),
            };
        };
        match run.phase {
            Phase::Preparing { at, asked } => {
                let script = asked && STEPS[at].0 == Step::Core(Prepare::Script);
                self.cancel();
                if script {
                    Err(Deny::NotNow)
                } else {
                    self.finish();
                    Ok(())
                }
            }
            Phase::Down { .. } => {
                self.cancel();
                Err(Deny::Saving)
            }
            Phase::Starting { .. } | Phase::Running { .. } => Err(Deny::GamesRunning),
            Phase::Closing { .. } | Phase::Saving { .. } => {
                if !setup && now >= run.since + QUIT_AFTER {
                    Ok(())
                } else {
                    Err(Deny::Saving)
                }
            }
        }
    }

    // ---- what happens to us ----

    /// The user has signed out, or another account has come. A run that is open ends here, or its
    /// upload could be tried again for the wrong account. False if the disk does not know yet.
    pub fn signed_out(&mut self, keep: &mut dyn Keep) -> bool {
        self.note.no_more_tries();
        self.core_ends(keep);
        self.save_note(keep);
        !self.dirty
    }

    /// Stock Steam is there.
    pub fn take_over(&mut self, now: u64) {
        self.takeover.get_or_insert(now);
        self.cancel_for(PlayWhy::Cancelled);
    }

    /// Windows ends the session, whatever we say.
    pub fn end_session(&mut self, now: u64) {
        self.session_ends.get_or_insert(now);
        self.cancel_for(PlayWhy::Cancelled);
    }

    pub fn has_session_ended(&self) -> bool {
        self.session_ends.is_some()
    }

    /// The core has to go.
    pub fn is_leaving(&self) -> bool {
        self.takeover.is_some() || self.session_ends.is_some()
    }

    /// When the core has to log off, once `take_over` or `end_session` was called.
    pub fn leave(&self, now: u64, games: Option<u32>) -> Leave {
        let leave = match (self.session_ends, self.takeover) {
            // A game that still runs gets no exit step then: nobody would wait for it.
            (Some(at), _) => match self.save_since() {
                Some(_) => Leave::At(at + 4 * SECOND),
                None => Leave::Now,
            },
            (None, Some(at)) => self.leave_to_steam(at, games, 5 * SECOND, 30 * SECOND),
            (None, None) => Leave::AfterGame,
        };
        match leave {
            Leave::At(at) if at <= now => Leave::Now,
            leave => leave,
        }
    }

    /// When the main thread may end a core that does not answer, after a takeover.
    pub fn watchdog(&self, games: Option<u32>) -> Option<u64> {
        let at = self.takeover?;
        let open = 35 * SECOND;
        Some(match self.leave_to_steam(at, games, open, open) {
            Leave::AfterGame => return None,
            Leave::Now if self.run.is_none() => at + 5 * SECOND,
            Leave::Now => at + open,
            Leave::At(at) => at,
        })
    }

    fn leave_to_steam(&self, at: u64, games: Option<u32>, before: u64, after: u64) -> Leave {
        let Some(run) = &self.run else {
            return match self.retry {
                _ if self.foreign_runs() && games.is_some() => Leave::AfterGame,
                Some(_) => Leave::At(at + before),
                None => Leave::Now,
            };
        };
        match &run.phase {
            Phase::Preparing { .. } => Leave::Now,
            Phase::Starting { .. } | Phase::Running { .. } if games.is_none() => Leave::Now,
            Phase::Starting { .. } | Phase::Running { .. } => Leave::AfterGame,
            _ => match self.save_since() {
                Some(since) => Leave::At(since.max(at) + after),
                None => Leave::At(at + before),
            },
        }
    }

    /// Since when the save of a game that has run is on its way.
    fn save_since(&self) -> Option<u64> {
        let run = self.run.as_ref()?;
        let launched = match &run.phase {
            Phase::Closing { open, .. } => open.is_launched(),
            Phase::Saving { launched, .. } => *launched,
            _ => false,
        };
        launched.then_some(run.since)
    }

    /// The core is about to end, or has ended. What is not finished stays in the note.
    pub fn core_ends(&mut self, keep: &mut dyn Keep) {
        self.retry = None;
        // Another core will not know of the runs of this one.
        self.tries.clear();
        if matches!(&self.run, Some(run) if matches!(run.phase, Phase::Preparing { .. })) {
            self.finish();
        }
        let Some(run) = self.run.take() else {
            return;
        };
        let why = match run.phase {
            Phase::Closing { .. } | Phase::Saving { .. } => PlayWhy::CloudFailed,
            _ => PlayWhy::Crashed,
        };
        self.said.push(Said::Lost);
        self.end_unsaved(run.app, why, None, (0, 0), keep);
        self.tries.clear();
    }

    // ---- the tick ----

    /// Has to come before anything else that the host does in a step: the exit step must go out in
    /// the same step in which the end of the game was seen.
    pub fn tick(&mut self, seen: &Seen, core: &mut dyn PlayCore, keep: &mut dyn Keep) {
        if self.dirty {
            self.save_note(keep);
        }
        let (begun, ended) = self.take_events(seen);
        self.take_number(seen);
        self.list_foreign(begun, core, keep);
        if !seen.window {
            self.cancel_for(PlayWhy::Cancelled);
        }
        while let Some(run) = self.run.take() {
            let app = run.app;
            let ended = match run.phase {
                Phase::Closing { .. } | Phase::Saving { .. } => run.since,
                _ => seen.now,
            };
            match self.advance(run, seen, core, keep) {
                Next::Stay(run) => {
                    self.run = Some(run);
                    break;
                }
                Next::Go(run) => self.run = Some(run),
                Next::Safe(after) => {
                    self.note.remove(app);
                    self.save_note(keep);
                    self.view = NOTHING;
                    self.finish_with(app, after);
                }
                Next::Unsaved(why, stage) => {
                    self.end_unsaved(app, why, stage, (ended, seen.now), keep);
                }
                Next::Refused(why, code) => self.finish_with(app, Some((why, code))),
            }
        }
        self.look_at_foreign(ended, seen, core, keep);
        self.go_on_trying(seen, core, keep);
    }

    /// Of a run that has not sent an order.
    fn finish(&mut self) {
        if let Some(run) = self.run.take() {
            self.finish_with(run.app, Some((PlayWhy::Cancelled, 0)));
        }
    }

    fn finish_with(&mut self, app: u32, after: After) {
        let (why, code) = after.unwrap_or((PlayWhy::None, 0));
        self.view = View {
            app,
            step: match after {
                None => RunStep::Ended,
                Some(_) => RunStep::Idle,
            },
            why,
            code,
            ..NOTHING
        };
        self.said.push(Said::End(why, code));
    }

    /// The times are the end of the game, and now.
    fn end_unsaved(
        &mut self,
        app: u32,
        why: PlayWhy,
        stage: Option<Stage>,
        (ended, now): (u64, u64),
        keep: &mut dyn Keep,
    ) {
        let old = self.note.get(app).map(|entry| entry.stage);
        let stage = stage.or(old).unwrap_or(Stage::Started);
        self.note.set(app, stage, why);
        self.save_note(keep);
        self.view = View {
            app,
            step: RunStep::Unsaved,
            why,
            ..NOTHING
        };
        self.said.push(Said::End(why, 0));
        self.tries.retain(|other| other.app != app);
        if self.can_try(app) {
            // Without a connection we wait for it, else for a better moment.
            let offline = why == PlayWhy::Offline;
            self.tries.push(Try {
                app,
                ended,
                next: if offline { now } else { now + TRIES[0] },
                tried: usize::from(!offline),
            });
        }
    }

    fn write(&mut self, keep: &mut dyn Keep) -> bool {
        let written = keep.write(&self.note);
        if written {
            self.kept = self.note.clone();
            self.dirty = false;
        }
        written
    }

    fn save_note(&mut self, keep: &mut dyn Keep) {
        self.dirty = !self.write(keep);
        // If we die now, the next process must not miss a game, or offer a try that is not allowed.
        let less = |entry: &Unsaved| {
            let kept = self.kept.get(entry.app);
            kept.is_none_or(|kept| kept.stage > entry.stage)
        };
        if self.dirty && self.note.unsaved().iter().any(less) {
            keep.spoil();
        }
    }

    /// Also between two ticks: a Quit must not be denied for a game that has just ended.
    pub fn take_others(&mut self, games: Option<u32>) {
        self.others = self.run.is_none() && games.is_some_and(|games| games > 0);
    }

    fn lose_core(&mut self, cloud: bool) {
        self.dead = true;
        self.cloud_dead |= cloud;
    }

    /// A game runs, and nobody has said which one. It could be the one that we want to start.
    fn stranger_runs(&self, seen: &Seen) -> bool {
        seen.games
            .is_none_or(|games| games as usize > self.foreign.len())
    }

    fn is_foreign(&self, app: u32) -> bool {
        self.foreign.iter().any(|(other, _)| *other == app)
    }

    fn foreign_runs(&self) -> bool {
        !self.foreign.is_empty() || self.others
    }

    /// Returns the foreign games that have begun, and those that have ended.
    fn take_events(&mut self, seen: &Seen) -> (Vec<u32>, Vec<u32>) {
        let [mut begun, mut ended_games] = [Vec::new(), Vec::new()];
        for event in seen.events {
            match *event {
                PlayEvent::Binaries => self.binaries = true,
                PlayEvent::Strange { cloud } => {
                    self.lose_core(cloud);
                    if !cloud {
                        self.stop_counting();
                    }
                }
                PlayEvent::Synced { app, up, result } => self.take_result(app, up, result),
                PlayEvent::Game { app, ended } => {
                    if let Some(count) = self.own_count(app) {
                        count.add(ended);
                    } else if ended {
                        // Without a start that we have seen, this is an echo of a run that is over.
                        if let Some(at) = self.foreign.iter().position(|(of, _)| *of == app) {
                            self.foreign[at].1 -= 1;
                            if self.foreign[at].1 == 0 {
                                self.foreign.remove(at);
                                self.foreign_gone = Some(seen.now);
                                ended_games.push(app);
                            }
                        }
                    } else {
                        if let Some(run) = self.run.as_mut().filter(|run| run.app == app) {
                            run.disturbed = true;
                        }
                        match self.foreign.iter_mut().find(|(of, _)| *of == app) {
                            Some((_, n)) => *n += 1,
                            None => {
                                self.foreign.push((app, 1));
                                begun.push(app);
                            }
                        }
                    }
                }
            }
        }
        (begun, ended_games)
    }

    fn take_number(&mut self, seen: &Seen) {
        let foreign = self.foreign.len();
        let late = self.foreign_gone.is_some_and(|at| seen.now < at + LAG);
        let Some(run) = &mut self.run else {
            return;
        };
        let (Phase::Starting { count, .. } | Phase::Running { count, .. }) = run.phase else {
            return;
        };
        let games = seen.games.map(|games| games as usize);
        // A game of somebody else is not ours, also if the number still has it after its end.
        run.number.shown |= !late && games.is_some_and(|games| games > foreign);
        // A foreign game could be long over without a notice. So without one of ours only 0 counts.
        let none = games.is_some_and(|n| n == 0 || count.over() && n <= foreign);
        let begun = PlayEvent::Game {
            app: run.app,
            ended: false,
        };
        if none && !seen.events.contains(&begun) {
            run.number.none_since.get_or_insert(seen.now);
        } else {
            run.number.none_since = None;
        }
    }

    fn own_count(&mut self, app: u32) -> Option<&mut Count> {
        match self.run.as_mut().filter(|run| run.app == app)?.phase {
            Phase::Starting { ref mut count, .. } | Phase::Running { ref mut count, .. } => {
                Some(count)
            }
            _ => None,
        }
    }

    /// The last result counts: one before it can be that of an earlier job.
    fn take_result(&mut self, app: u32, up: bool, new: i32) {
        if let Some(run) = self.run.as_mut().filter(|run| run.app == app) {
            match &mut run.phase {
                Phase::Down { result, .. } if !up => *result = Some(new),
                Phase::Saving {
                    result, up: true, ..
                } if up => *result = Some(new),
                _ => {}
            }
        }
        if let Some(retry) = self.retry.as_mut().filter(|retry| retry.app == app && up) {
            retry.result = Some(new);
        }
    }

    /// We cannot read the notices about games. A run that has started a game loses its exit step.
    fn stop_counting(&mut self) {
        let Some(run) = &mut self.run else {
            return;
        };
        if let Phase::Starting { count, .. } | Phase::Running { count, .. } = run.phase {
            run.phase = Phase::Running { open: None, count };
        }
    }

    fn advance(
        &mut self,
        run: Run,
        seen: &Seen,
        core: &mut dyn PlayCore,
        keep: &mut dyn Keep,
    ) -> Next {
        match run.phase {
            Phase::Preparing { .. } => self.prepare(run, seen, core, keep),
            Phase::Down { .. } => self.wait_for_down(run, seen, core, keep),
            Phase::Starting { .. } => self.wait_for_start(run, seen, core),
            Phase::Running { .. } => self.watch(run, seen),
            Phase::Closing { .. } => self.close(run, seen, core),
            Phase::Saving { .. } => self.wait_for_save(run, seen, core, keep),
        }
    }

    fn prepare(
        &mut self,
        mut run: Run,
        seen: &Seen,
        core: &mut dyn PlayCore,
        keep: &mut dyn Keep,
    ) -> Next {
        let Phase::Preparing { at, asked } = &mut run.phase else {
            return Next::Stay(run);
        };
        let (step, limit, late) = STEPS[*at];
        let in_script = *asked && step == Step::Core(Prepare::Script);
        let stop = if let Some(why) = run.cancelled {
            Some(why)
        } else if self.dead {
            Some(PlayWhy::Failed)
        } else if !seen.online {
            Some(PlayWhy::SignedOut)
        } else if seen.games != Some(0) || !self.foreign.is_empty() || run.disturbed {
            Some(PlayWhy::GameRuns)
        } else {
            seen.other_work.then_some(PlayWhy::Busy)
        };
        // A script that runs is not broken off. Its end is awaited, then nothing more happens.
        if let Some(why) = stop.filter(|_| !in_script || self.is_leaving()) {
            return Next::Refused(why, 0);
        }
        let ready = match step {
            Step::Downloads if seen.downloading == Some(0) => Ready::Done,
            Step::Downloads => Ready::Wait,
            // The core says when it is worth asking again.
            Step::Core(Prepare::Binaries) if *asked && !self.binaries => Ready::Wait,
            Step::Core(step) => {
                let again = *asked;
                *asked = true;
                self.binaries = false;
                match core.prepare(run.app, step) {
                    Ok(Ready::Wait) if again && step == Prepare::Binaries => {
                        Ready::No(PlayWhy::Prepare)
                    }
                    Ok(ready) => ready,
                    Err(_) => {
                        self.lose_core(step == Prepare::Quiet);
                        Ready::No(PlayWhy::Failed)
                    }
                }
            }
        };
        match ready {
            Ready::No(why) => Next::Refused(why, 0),
            Ready::Wait if seen.now >= run.since + limit => Next::Refused(stop.unwrap_or(late), 0),
            Ready::Wait => Next::Stay(run),
            Ready::Done => {
                if let Some(why) = stop {
                    return Next::Refused(why, 0);
                }
                run.since = seen.now;
                let next = *at + 1;
                if next < STEPS.len() {
                    run.phase = Phase::Preparing {
                        at: next,
                        asked: false,
                    };
                    return Next::Stay(run);
                }
                self.open(run, core, keep)
            }
        }
    }

    /// The note comes before the order: after a kill it must not say less than what was done.
    fn open(&mut self, mut run: Run, core: &mut dyn PlayCore, keep: &mut dyn Keep) -> Next {
        // Other games may have come since the click, and the file has no room for one more.
        if self.note.is_full() {
            return Next::Refused(PlayWhy::Disk, 0);
        }
        self.note.set(run.app, Stage::Opened, PlayWhy::Crashed);
        if !self.write(keep) {
            self.note.remove(run.app);
            self.dirty = true;
            return Next::Refused(PlayWhy::Disk, 0);
        }
        match core.run_open(run.app, run.option) {
            Ok(Ok(open)) => {
                self.said.push(Said::Step(RunStep::Cloud));
                run.phase = Phase::Down { open, result: None };
                Next::Go(run)
            }
            Ok(Err(why)) => Next::Safe(Some((why, 0))),
            Err(_) => {
                self.lose_core(true);
                Next::Unsaved(PlayWhy::Crashed, None)
            }
        }
    }

    fn wait_for_down(
        &mut self,
        mut run: Run,
        seen: &Seen,
        core: &mut dyn PlayCore,
        keep: &mut dyn Keep,
    ) -> Next {
        let Phase::Down { mut open, result } = run.phase else {
            return Next::Stay(run);
        };
        if run.disturbed || self.stranger_runs(seen) {
            // Somebody was faster. An order for a game that runs could do anything.
            return self.give_up(open.kind(), PlayWhy::Foreign);
        }
        let down = match core.run_down(&mut open, result) {
            Ok(down) => down,
            Err(_) => {
                self.lose_core(true);
                return self.give_up(open.kind(), PlayWhy::Crashed);
            }
        };
        let good = down == Down::Good;
        let stop = if let Some(why) = run.cancelled {
            Some(why)
        } else if self.dead {
            Some(PlayWhy::Failed)
        } else if !seen.online {
            Some(PlayWhy::Offline)
        } else {
            match down {
                Down::Bad(why) => Some(why),
                Down::Wait if seen.now >= run.since + DOWN_LIMIT => Some(PlayWhy::CloudFailed),
                Down::Good if seen.games != Some(0) || !self.foreign.is_empty() => {
                    Some(PlayWhy::GameRuns)
                }
                Down::Good => {
                    // Before the start, for the same reason as above.
                    self.note.set(run.app, Stage::Started, PlayWhy::Crashed);
                    let written = self.write(keep);
                    (!written).then_some(PlayWhy::Disk)
                }
                Down::Wait => None,
            }
        };
        if let Some(why) = stop {
            run.since = seen.now;
            run.phase = Phase::Closing {
                open,
                online: seen.online,
                after: Some((why, 0)),
            };
            return Next::Go(run);
        }
        if !good {
            run.phase = Phase::Down { open, result };
            return Next::Stay(run);
        }
        // After an error the game may have started all the same, so we look for it as usual.
        if core.run_start(&mut open).is_err() {
            self.lose_core(false);
        }
        self.said.push(Said::Step(RunStep::Starting));
        run.since = seen.now;
        run.phase = Phase::Starting {
            open,
            taken: false,
            count: Count::default(),
        };
        Next::Stay(run)
    }

    /// The run ends without an exit step. Only a game without a cloud has nothing to lose by that.
    fn give_up(&mut self, kind: CloudKind, why: PlayWhy) -> Next {
        if kind == CloudKind::None {
            return Next::Safe(Some((why, 0)));
        }
        self.said.push(Said::Lost);
        Next::Unsaved(why, Some(Stage::Started))
    }

    fn wait_for_start(&mut self, mut run: Run, seen: &Seen, core: &mut dyn PlayCore) -> Next {
        let Phase::Starting {
            open,
            mut taken,
            count,
        } = run.phase
        else {
            return Next::Stay(run);
        };
        let mut failed = None;
        match core.run_started(&open) {
            Ok(Launch::Started) => taken = true,
            Ok(Launch::Failed(why, code)) => failed = Some((why, code)),
            Ok(Launch::Wait) => {}
            Err(_) => self.lose_core(false),
        }
        let ran = count.started > 0 || run.number.shown;
        let none_runs = seen.games == Some(0) && !ran;
        // It is over already, with a notice or without one.
        let over = ran && run.number.is_over(count, seen);
        let late = seen.now >= run.since + START_LIMIT;
        let after = match failed {
            Some(_) if !open.is_launched() || none_runs => failed,
            None if late && none_runs => Some((PlayWhy::NotStarted, 0)),
            _ => None,
        };
        if after.is_some() {
            run.since = seen.now;
            run.phase = Phase::Closing {
                open,
                online: seen.online,
                after,
            };
            return Next::Go(run);
        }
        if taken && count.started > 0 || over || late {
            self.said.push(Said::Step(RunStep::Running));
            run.since = seen.now;
            run.phase = Phase::Running {
                open: Some(open),
                count,
            };
            return Next::Go(run);
        }
        run.phase = Phase::Starting { open, taken, count };
        Next::Stay(run)
    }

    fn watch(&mut self, mut run: Run, seen: &Seen) -> Next {
        let Phase::Running { open, count } = run.phase else {
            return Next::Stay(run);
        };
        if let Some(open) = &open {
            if run.number.is_unclear(count, seen.now) {
                return self.give_up(open.kind(), PlayWhy::Crashed);
            }
        }
        let over = match &open {
            Some(_) => run.number.is_over(count, seen),
            // There will be no order, so two steps are enough.
            None => run.number.none_since.is_some_and(|since| since < seen.now),
        };
        if !over {
            run.phase = Phase::Running { open, count };
            return Next::Stay(run);
        }
        let Some(open) = open else {
            return self.give_up(CloudKind::On, PlayWhy::Crashed);
        };
        self.said.push(Said::Step(RunStep::Saving));
        run.since = seen.now;
        run.phase = Phase::Closing {
            open,
            online: seen.online,
            after: None,
        };
        Next::Go(run)
    }

    /// The exit step.
    fn close(&mut self, mut run: Run, seen: &Seen, core: &mut dyn PlayCore) -> Next {
        let Phase::Closing {
            open,
            online,
            after,
        } = run.phase
        else {
            return Next::Stay(run);
        };
        let (kind, launched) = (open.kind(), open.is_launched());
        if run.disturbed || !launched && self.stranger_runs(seen) {
            return self.give_up(kind, PlayWhy::Foreign);
        }
        if self.cloud_dead {
            return self.give_up(kind, PlayWhy::Crashed);
        }
        if seen.games.is_some() && self.stranger_runs(seen) {
            // The core may count our game for one more step. After that it is another one, or the
            // same one once more, and an order for a game that runs could do anything.
            if seen.now > run.since {
                return self.give_up(kind, PlayWhy::Foreign);
            }
            run.phase = Phase::Closing {
                open,
                online,
                after,
            };
            return Next::Stay(run);
        }
        if seen.now >= run.since + UP_LIMIT {
            return self.give_up(kind, PlayWhy::CloudFailed);
        }
        let online = online && seen.online;
        if launched && self.takeover.is_some() && !online {
            // Stock Steam has the same files by now.
            return self.give_up(kind, PlayWhy::Offline);
        }
        let up = match core.run_close(open, online) {
            Ok(Closed::Wait(open)) => {
                run.phase = Phase::Closing {
                    open,
                    online,
                    after,
                };
                return Next::Stay(run);
            }
            Ok(Closed::Upload) => true,
            Ok(Closed::Local) => false,
            Ok(Closed::Nothing) => return Next::Safe(after),
            Ok(Closed::Refused(why)) => return self.give_up(kind, why),
            Err(_) => {
                self.lose_core(true);
                return self.give_up(kind, PlayWhy::Crashed);
            }
        };
        run.phase = Phase::Saving {
            sent: seen.now,
            strangers: 0,
            kind,
            up,
            launched,
            result: None,
            good: false,
            after,
        };
        Next::Stay(run)
    }

    fn wait_for_save(
        &mut self,
        mut run: Run,
        seen: &Seen,
        core: &mut dyn PlayCore,
        keep: &mut dyn Keep,
    ) -> Next {
        // Without a notice it can be our game that has come late, or once more. The number may be
        // wrong for one step, and until the next one nothing is decided.
        let stranger = seen.games.is_some() && self.stranger_runs(seen);
        let Phase::Saving {
            sent,
            ref mut strangers,
            kind,
            up,
            launched,
            result,
            ref mut good,
            after,
        } = run.phase
        else {
            return Next::Stay(run);
        };
        *strangers = if stranger { *strangers + 1 } else { 0 };
        run.disturbed |= *strangers >= 2;
        if stranger && !run.disturbed {
            return Next::Stay(run);
        }
        let again = run.disturbed && kind == CloudKind::On;
        // The new files of the second game are in no list.
        let safe = || match again {
            true => Next::Unsaved(PlayWhy::Foreign, Some(Stage::Started)),
            false => Next::Safe(after),
        };
        let saved = match core.saved(run.app) {
            // Else a notice was in a form that we do not know, so a good one proves nothing either.
            Ok(saved) if !self.cloud_dead => saved,
            _ => {
                self.lose_core(true);
                return Next::Unsaved(PlayWhy::Crashed, None);
            }
        };
        let since = seen.now - sent;
        if !up {
            return match () {
                // Without a game nothing of the user has changed.
                () if !saved.busy && (kind != CloudKind::On || !launched || again) => safe(),
                // Nobody tells us that this exit step was good. Only the state can.
                () if !saved.busy => {
                    Next::Unsaved(PlayWhy::Offline, saved.found.then_some(Stage::Closed))
                }
                () if since >= LOOK_LIMIT => Next::Unsaved(PlayWhy::CloudFailed, None),
                () => Next::Stay(run),
            };
        }
        // Only when nothing of this game is on its way any more, the result is that of our job, and
        // the look at the files is over for sure.
        let over = result.is_some() && !saved.busy;
        let judged = saved.judge(result);
        let sure = std::mem::replace(good, judged == Down::Good);
        match judged {
            Down::Good if sure => safe(),
            Down::Good => Next::Stay(run),
            Down::Bad(_) if again => safe(),
            Down::Bad(why) => Next::Unsaved(why, over.then_some(Stage::Closed)),
            Down::Wait if since >= UP_LIMIT => {
                let stage = (over && !again).then_some(Stage::Closed);
                Next::Unsaved(PlayWhy::CloudFailed, stage)
            }
            Down::Wait => {
                let old = self.note.get(run.app).map(|entry| entry.stage);
                if over && !again && old != Some(Stage::Closed) {
                    self.note.set(run.app, Stage::Closed, PlayWhy::CloudFailed);
                    self.save_note(keep);
                }
                Next::Stay(run)
            }
        }
    }

    /// Games that somebody else has started. They are on the list from the start on: if we die
    /// before their end, the next process has to know. Nothing is ever sent for them, as the core
    /// has no list of their files from before.
    fn list_foreign(&mut self, begun: Vec<u32>, core: &mut dyn PlayCore, keep: &mut dyn Keep) {
        for app in begun {
            self.list_if_cloud(app, core, keep);
        }
    }

    fn list_if_cloud(&mut self, app: u32, core: &mut dyn PlayCore, keep: &mut dyn Keep) {
        if self.note.get(app).is_none() {
            // Nothing could ever take it off the list again.
            if self.only_reads || !core.watches_saves() {
                return;
            }
            let kind = if self.cloud_dead {
                None
            } else {
                core.cloud_kind(app).unwrap_or_else(|_| {
                    self.lose_core(true);
                    None
                })
            };
            if !matches!(kind, None | Some(CloudKind::On)) {
                return;
            }
        }
        self.list_as_foreign(app, keep);
    }

    fn list_as_foreign(&mut self, app: u32, keep: &mut dyn Keep) {
        self.note.set(app, Stage::Started, PlayWhy::Foreign);
        self.tries.retain(|other| other.app != app);
        self.save_note(keep);
    }

    fn look_at_foreign(
        &mut self,
        mut ended: Vec<u32>,
        seen: &Seen,
        core: &dyn PlayCore,
        keep: &mut dyn Keep,
    ) {
        self.take_others(seen.games);
        self.zeros = if seen.games == Some(0) && !self.foreign.is_empty() {
            self.zeros + 1
        } else {
            0
        };
        if self.zeros >= 2 {
            ended.extend(self.foreign.drain(..).map(|(app, _)| app));
            self.zeros = 0;
        }
        for app in ended {
            let own = self.run.as_ref().is_some_and(|run| run.app == app);
            if own {
                continue;
            }
            if self.note.get(app).is_some() {
                let stage = Some(Stage::Started);
                self.end_unsaved(app, PlayWhy::Foreign, stage, (seen.now, seen.now), keep);
            } else if self.only_reads || !core.watches_saves() {
                // It is on no list, but the user has to hear of it.
                self.view = View {
                    app,
                    why: PlayWhy::Foreign,
                    foreign: true,
                    ..NOTHING
                };
                self.said.push(Said::End(PlayWhy::Foreign, 0));
            }
        }
    }

    // ---- later tries ----

    fn begin_try(&mut self, app: u32, now: u64, core: &mut dyn PlayCore) -> PlayWhy {
        match core.save_again(app) {
            Ok(Again::Sent) => {
                self.retry = Some(Retry {
                    app,
                    since: now,
                    result: None,
                    good: false,
                    strangers: 0,
                });
                PlayWhy::None
            }
            Ok(Again::Done) => {
                self.saved_later(app);
                PlayWhy::None
            }
            Ok(Again::No(why)) => {
                if !matches!(why, PlayWhy::Busy | PlayWhy::GameRuns | PlayWhy::SignedOut) {
                    self.failed_later(app, why, now);
                }
                why
            }
            Err(_) => {
                self.lose_core(true);
                self.tries.clear();
                PlayWhy::Failed
            }
        }
    }

    fn saved_later(&mut self, app: u32) {
        self.note.remove(app);
        self.dirty = true;
        self.tries.retain(|other| other.app != app);
        if self.view.app == app {
            self.view = NOTHING;
        }
    }

    fn failed_later(&mut self, app: u32, why: PlayWhy, now: u64) {
        if let Some(entry) = self.note.get(app) {
            self.note.set(app, entry.stage, why);
            self.dirty = true;
        }
        if self.view.app == app {
            self.view.why = why;
        }
        for other in self.tries.iter_mut().filter(|other| other.app == app) {
            other.next = TRIES.get(other.tried).map_or(u64::MAX, |wait| now + wait);
            other.tried += 1;
        }
        if !self.can_try(app) {
            self.tries.retain(|other| other.app != app);
        }
    }

    fn go_on_trying(&mut self, seen: &Seen, core: &mut dyn PlayCore, keep: &mut dyn Keep) {
        let stranger = seen.games.is_some() && self.stranger_runs(seen);
        if let Some(retry) = &mut self.retry {
            retry.strangers = if stranger { retry.strangers + 1 } else { 0 };
            let (app, strangers, result) = (retry.app, retry.strangers, retry.result);
            let late = seen.now >= retry.since + UP_LIMIT;
            // As in `wait_for_save`: it can be the same game.
            match strangers {
                1 => return,
                2 => self.list_as_foreign(app, keep),
                _ => {}
            }
            let judged = match core.saved(app) {
                Ok(saved) if !self.cloud_dead => saved.judge(result),
                _ => {
                    self.lose_core(true);
                    Down::Bad(PlayWhy::Crashed)
                }
            };
            let good = judged == Down::Good;
            let sure = match &mut self.retry {
                Some(retry) => std::mem::replace(&mut retry.good, good),
                None => false,
            };
            let entry = self.note.get(app);
            let played = entry.is_some_and(|entry| entry.why == PlayWhy::Foreign);
            match judged {
                Down::Wait if !late => return,
                Down::Good if !sure => return,
                // The game was started past us in the meantime.
                _ if played => self.failed_later(app, PlayWhy::Foreign, seen.now),
                Down::Good => self.saved_later(app),
                Down::Wait => self.failed_later(app, PlayWhy::CloudFailed, seen.now),
                Down::Bad(why) => self.failed_later(app, why, seen.now),
            }
            self.retry = None;
        }
        self.tries
            .retain(|other| seen.now <= other.ended + TRY_FOR && other.next != u64::MAX);
        let quiet = self.run.is_none()
            && !self.is_leaving()
            && !self.dead
            && !seen.other_work
            && seen.online
            && seen.own_account
            && seen.games == Some(0)
            && self.foreign.is_empty();
        let due = self.tries.iter().find(|other| seen.now >= other.next);
        if let Some(app) = due.map(|other| other.app).filter(|_| quiet) {
            if self.can_try(app) {
                self.begin_try(app, seen.now, core);
            } else {
                self.tries.retain(|other| other.app != app);
            }
        }
        if self.dirty {
            self.save_note(keep);
        }
    }
}

#[cfg(test)]
mod tests;
