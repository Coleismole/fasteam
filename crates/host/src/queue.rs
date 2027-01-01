//! Our own list of downloads. Only the first job is ever given to the core.
//!
//! The core has a queue as well, but it holds entries of others, and to pause one of them is a
//! setting that stock Steam shares. Only rules here, without a call or a clock of its own. Nothing
//! has a `Debug`: jobs hold ids and paths.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use hushwisp_core::Order;
use hushwisp_ipc::{Act, Entry, Part, Run, Step, Why};

use crate::content::{
    INSTALLED, REDIST, RUNNING, SHARED_ONLY, STARTED, UNINSTALLING, UPDATE_REQUIRED,
};

/// What a message to the window can hold.
pub const MAX_JOBS: usize = 32;

/// Until the core begins to work on a job.
const START_LIMIT: Duration = Duration::from_secs(60);
/// Without any work on a job that had begun.
const STILL_LIMIT: Duration = Duration::from_secs(30);
/// The same if the core names a reason that does not pass by itself.
const LASTING_LIMIT: Duration = Duration::from_secs(3);
/// Disk faults, a full disk, no permission, a file in use.
const LASTING: [u8; 9] = [10, 11, 12, 15, 30, 37, 38, 39, 43];
/// The core waits up to 250 s for the uninstall program of a game.
const UNINSTALL_LIMIT: Duration = Duration::from_secs(280);
/// From the end of an uninstall until the game must be gone.
const GONE_LIMIT: Duration = Duration::from_secs(10);
/// For something foreign to stop that had pushed itself in front of our job.
const FOREIGN_LIMIT: Duration = Duration::from_secs(10);
const FOREIGN_TIMES: usize = 3;
const FOREIGN_WITHIN: Duration = Duration::from_secs(10 * 60);

/// A job is not over while its app has one of these.
const UNFINISHED: u32 = UPDATE_REQUIRED | 8 | RUNNING | STARTED | UNINSTALLING;
/// The core has something to go on with.
const BEGUN: u32 = UPDATE_REQUIRED | 0x10 | 0x200 | STARTED;

pub struct Job {
    pub app: u32,
    pub act: Act,
    /// Of the library folder, for an install.
    pub folder: u16,
    /// The folder that the user has seen: of the library for an install, of the game for an
    /// uninstall. Otherwise empty.
    pub path: String,
    ended: Option<Step>,
    why: Why,
    code: u8,
    part: Part,
    done: u64,
    total: u64,
    /// The core has accepted an order for it once.
    begun: bool,
    /// The core should be working on it now.
    given: bool,
    /// The core was seen at work on it, ever and since the last order.
    active: bool,
    fresh: bool,
    /// Time without work, or for an uninstall all of its time.
    still: Duration,
    /// Time that the core needed to become idle, or to end an uninstall.
    waited: Duration,
    /// The connection was lost meanwhile, so one more order is no fault.
    again: bool,
    /// The one order after an interruption that the core reported was used.
    repeated: bool,
    /// When something foreign pushed itself in front.
    pushed: Vec<Instant>,
}

impl Job {
    pub fn new(act: Act, app: u32, folder: u16, path: String) -> Self {
        Self {
            app,
            act,
            folder,
            path,
            ended: None,
            why: Why::None,
            code: 0,
            part: match act {
                Act::Verify => Part::Check,
                Act::Uninstall => Part::Remove,
                _ => Part::Download,
            },
            done: 0,
            total: 0,
            begun: false,
            given: false,
            active: false,
            fresh: false,
            still: Duration::ZERO,
            waited: Duration::ZERO,
            again: false,
            repeated: false,
            pushed: Vec::new(),
        }
    }

    fn is_uninstall(&self) -> bool {
        self.act == Act::Uninstall
    }

    /// The core has the order to delete the game.
    fn is_deleting(&self) -> bool {
        self.given && self.is_uninstall()
    }

    /// What to tell the core. After a pause it goes on, unless there is nothing to go on with: then
    /// it has to begin again.
    pub fn order(&self, state: u32) -> Order {
        let app = self.app;
        match self.act {
            Act::Install if !self.begun || state <= 1 => Order::Install {
                app,
                folder: self.folder,
            },
            Act::Verify if !self.begun || state & BEGUN == 0 => Order::Verify(app),
            Act::Uninstall => Order::Uninstall(app),
            _ => Order::Go(app),
        }
    }

    fn end(&mut self, step: Step, why: Why, code: u8) {
        (self.ended, self.why, self.code) = (Some(step), why, code);
        self.given = false;
    }

    fn fail(&mut self, why: Why, code: u8) -> Todo {
        self.end(Step::Failed, why, code);
        Todo::Ended
    }

    fn finish(&mut self) -> Todo {
        self.end(Step::Finished, Why::None, 0);
        self.done = self.total;
        Todo::Ended
    }
}

/// What the core says about the first job.
#[derive(Clone, Copy)]
pub struct Look {
    /// Bits of the install state of its app.
    pub state: u32,
    /// The app that the core is working on, or 0.
    pub downloading: u32,
    /// The core is signed in at the moment.
    pub online: bool,
    /// An order may be given now.
    pub free: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Todo {
    Nothing,
    /// Give the first job to the core, then call `answered`.
    Order,
    /// Ask the core for its last error, then call `stuck`.
    Stuck,
    /// The job is over. `last_end` says how. Downloads have to be stopped.
    Ended,
    /// The job gets another order later. Until then downloads have to be stopped: nobody else would
    /// do it after a pause.
    Again,
}

#[derive(Default)]
pub struct Queue {
    jobs: VecDeque<Job>,
    paused: bool,
    /// A game runs, so nothing is downloaded.
    game: bool,
    /// App of the last job that the core was given.
    last: Option<(u32, Act)>,
    ended: Option<(Act, Why, u8)>,
}

impl Queue {
    fn current_at(&self) -> Option<usize> {
        self.jobs.iter().position(|job| job.ended.is_none())
    }

    /// The first job that has not ended.
    pub fn current(&self) -> Option<&Job> {
        self.jobs.iter().find(|job| job.ended.is_none())
    }

    fn current_mut(&mut self) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.ended.is_none())
    }

    fn open_job(&self, app: u32) -> Option<usize> {
        let mut jobs = self.jobs.iter();
        jobs.position(|job| job.app == app && job.ended.is_none())
    }

    /// The job that the core works on.
    fn given(&self) -> Option<&Job> {
        self.current().filter(|job| job.given)
    }

    /// The app of the running job, if that is a download.
    pub fn loading(&self) -> Option<u32> {
        let job = self.given().filter(|job| !job.is_uninstall());
        job.map(|job| job.app)
    }

    pub fn running(&self) -> Option<(u32, Act)> {
        self.given().map(|job| (job.app, job.act))
    }

    /// Neither a Quit nor anything else may come in between.
    pub fn uninstalling(&self) -> bool {
        self.current().is_some_and(Job::is_deleting)
    }

    pub fn last(&self) -> Option<(u32, Act)> {
        self.last
    }

    pub fn last_end(&mut self) -> Option<(Act, Why, u8)> {
        self.ended.take()
    }

    /// Whether the ticks have to be short. A pause, a game and a lost connection can last hours.
    pub fn is_busy(&self, online: bool) -> bool {
        let waits = self.paused || self.game || !online;
        self.current()
            .is_some_and(|job| job.is_uninstall() || !waits)
    }

    // --- Clicks ---

    /// Why a new job of this kind is not possible, as far as the list can tell.
    pub fn refuses(&self, act: Act, app: u32) -> Option<Why> {
        let Some(current) = self.current() else {
            return self.is_full(app).then_some(Why::QueueFull);
        };
        // Behind a long download, an uninstall would delete hours after the question.
        let alone = act == Act::Uninstall || current.is_uninstall();
        if alone || self.open_job(app).is_some() {
            return Some(Why::Busy);
        }
        self.is_full(app).then_some(Why::QueueFull)
    }

    /// An ended job of the same app makes room.
    fn is_full(&self, app: u32) -> bool {
        self.jobs.iter().filter(|job| job.app != app).count() >= MAX_JOBS
    }

    /// Only after `refuses`.
    pub fn add(&mut self, job: Job) {
        // Two entries for one app could not be told apart by a later `Remove`.
        self.jobs.retain(|old| old.app != job.app);
        self.jobs.push_back(job);
    }

    /// True if downloads have to be stopped.
    pub fn pause(&mut self) -> bool {
        match self.current_mut() {
            Some(job) if !job.is_uninstall() => {
                let stop = std::mem::take(&mut job.given);
                self.paused = true;
                stop
            }
            _ => false,
        }
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// `Ok(true)` if downloads have to be stopped.
    pub fn remove(&mut self, app: u32) -> Result<bool, Why> {
        if self.uninstalling() {
            return Err(Why::Busy);
        }
        let ended = || self.jobs.iter().position(|job| job.app == app);
        let at = self.open_job(app).or_else(ended).ok_or(Why::State)?;
        let stop = self.jobs.remove(at).is_some_and(|job| job.given);
        self.settle();
        Ok(stop)
    }

    /// Directly behind the job that runs.
    pub fn first(&mut self, app: u32) -> Result<(), Why> {
        if self.uninstalling() {
            return Err(Why::Busy);
        }
        let from = self.open_job(app).ok_or(Why::State)?;
        let current = self.current_at().unwrap_or(from);
        // One that was begun and paused stays in front as well.
        let to = current + usize::from(self.jobs[current].begun);
        if from > to {
            if let Some(job) = self.jobs.remove(from) {
                self.jobs.insert(to, job);
            }
        }
        Ok(())
    }

    /// A pause ends with the last job, or the next click would seem to do nothing.
    fn settle(&mut self) {
        if self.current().is_none() {
            self.paused = false;
            self.game = false;
        }
    }

    /// Nobody waits for any of it any more. But the core goes on with an uninstall whatever happens.
    pub fn clear(&mut self) {
        self.jobs.retain(Job::is_deleting);
        self.settle();
    }

    /// All but an uninstall that the core is working on.
    pub fn fail_all(&mut self, why: Why) {
        let open = |job: &&mut Job| job.ended.is_none() && !job.is_deleting();
        for job in self.jobs.iter_mut().filter(open) {
            job.fail(why, 0);
            self.ended = Some((job.act, why, 0));
        }
        self.settle();
    }

    // --- The first job ---

    /// Whether it matters if a game runs.
    pub fn asks_for_games(&self) -> bool {
        let waits = self.current().is_some_and(|job| !job.is_uninstall());
        waits && !self.paused
    }

    /// True if downloads have to be stopped.
    pub fn set_game(&mut self, runs: bool) -> bool {
        self.game = runs;
        match self.current_mut() {
            Some(job) if runs && !job.is_uninstall() => std::mem::take(&mut job.given),
            _ => false,
        }
    }

    /// The core has reported a state of an app. A short job may have come and gone by now.
    pub fn saw(&mut self, app: u32, state: u32) {
        let job = self.current_mut().filter(|job| job.given && job.app == app);
        if let Some(job) = job {
            if state & RUNNING != 0 {
                (job.active, job.fresh) = (true, true);
            }
            if job.is_uninstall() && state & UNINSTALLING != 0 {
                job.fresh = true;
            }
        }
    }

    /// The core is signed in again.
    pub fn reconnected(&mut self) {
        if let Some(job) = self.current_mut().filter(|job| job.given) {
            if !job.is_uninstall() {
                job.again = true;
                job.still = Duration::ZERO;
            }
        }
    }

    /// Called after every step of the core. `time` has passed since the last call.
    pub fn tick(&mut self, look: Look, time: Duration, now: Instant) -> Todo {
        let waits = self.paused || self.game || !look.online;
        let last = self.last.map(|(app, _)| app);
        let Some(job) = self.current_mut() else {
            return Todo::Nothing;
        };
        let todo = match job.is_uninstall() {
            true => job.tick_uninstall(look, time),
            false => job.tick(look, last, waits, time, now),
        };
        self.note_end(todo)
    }

    fn note_end(&mut self, todo: Todo) -> Todo {
        if todo == Todo::Ended {
            let ended = self.jobs.iter().rfind(|job| job.ended.is_some());
            self.ended = ended.map(|job| (job.act, job.why, job.code));
            self.settle();
        }
        todo
    }

    /// Ends the first job.
    pub fn fail(&mut self, why: Why, code: u8) -> Todo {
        let Some(job) = self.current_mut() else {
            return Todo::Nothing;
        };
        let (act, todo) = (job.act, job.fail(why, code));
        self.ended = Some((act, why, code));
        self.settle();
        todo
    }

    /// The core has said yes or no to the order for the first job.
    pub fn answered(&mut self, answer: Result<(), (Why, u8)>) -> Todo {
        let Some(job) = self.current_mut() else {
            return Todo::Nothing;
        };
        match answer {
            Ok(()) => {
                job.begun = true;
                job.given = true;
                job.fresh = false;
                job.again = false;
                job.still = Duration::ZERO;
                job.waited = Duration::ZERO;
                self.last = Some((job.app, job.act));
                Todo::Nothing
            }
            // These pass. But nothing is deleted long after the question.
            Err((Why::GameRuns, _)) if !job.is_uninstall() => {
                self.game = true;
                Todo::Nothing
            }
            Err((Why::SignedOut, _)) if !job.is_uninstall() => Todo::Nothing,
            Err((why, code)) => self.fail(why, code),
        }
    }

    /// The core has stopped in the middle of the first job. `error` is its last one.
    pub fn stuck(&mut self, error: u8) -> Todo {
        let Some(job) = self.current_mut() else {
            return Todo::Nothing;
        };
        if job.still < STILL_LIMIT && !LASTING.contains(&error) {
            return Todo::Nothing;
        }
        // No fault: somebody has interrupted it.
        if matches!(error, 2..=4) && !job.repeated {
            job.repeated = true;
            job.given = false;
            return Todo::Again;
        }
        self.fail(Why::Steam, error)
    }

    /// `total` 0 if unknown.
    pub fn set_progress(&mut self, part: Part, done: u64, total: u64) {
        if let Some(job) = self.current_mut() {
            (job.part, job.done, job.total) = (part, done, total);
        }
    }

    // --- For others ---

    pub fn run(&self) -> Run {
        match self.current() {
            None => Run::Idle,
            Some(_) if self.paused => Run::Paused,
            Some(_) if self.game => Run::GameRuns,
            Some(_) => Run::Running,
        }
    }

    /// The answer to `QUERY_DOWNLOADS`.
    pub fn query(&self) -> u32 {
        match (self.current(), self.given()) {
            (None, _) => 0,
            (_, None) => 1,
            (_, Some(_)) => 2,
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let current = self.current_at();
        let step = |at: usize, job: &Job| match job.ended {
            Some(step) => step,
            None if job.given => Step::Running,
            None if self.paused && Some(at) == current => Step::Paused,
            None => Step::Waiting,
        };
        let entry = |(at, job): (usize, &Job)| Entry {
            id: job.app,
            act: job.act,
            step: step(at, job),
            part: job.part,
            why: job.why,
            code: job.code,
            done: job.done,
            total: job.total,
        };
        self.jobs.iter().enumerate().map(entry).collect()
    }
}

impl Job {
    /// `last` is the app of the last order. While this job waits, that one may still be stopping.
    fn tick(
        &mut self,
        look: Look,
        last: Option<u32>,
        waits: bool,
        time: Duration,
        now: Instant,
    ) -> Todo {
        let own = look.downloading == self.app;
        // Of the core's own additions only the clocks take notice.
        let ours = own || look.downloading == REDIST || Some(look.downloading) == last;
        let works = own || look.state & RUNNING != 0;
        if self.given && works {
            (self.active, self.fresh) = (true, true);
        }
        // A check that did not start looks exactly like one that found nothing.
        let seen = match self.act {
            Act::Verify => self.given && self.fresh,
            _ => self.active,
        };
        let done = look.state & INSTALLED != 0 && look.state & UNFINISHED == 0;
        if seen && done && !ours {
            return self.finish();
        }
        if waits {
            return Todo::Nothing;
        }
        if !self.given {
            return self.wait_for_idle(look, ours, time);
        }
        if look.downloading != 0 && !ours {
            // The brake has stopped everything by now, our job as well.
            self.given = false;
            self.waited = Duration::ZERO;
            self.pushed.retain(|at| now - *at < FOREIGN_WITHIN);
            self.pushed.push(now);
            return match self.pushed.len() {
                FOREIGN_TIMES.. => self.fail(Why::Foreign, 0),
                _ => Todo::Nothing,
            };
        }
        if ours || works {
            self.still = Duration::ZERO;
            return Todo::Nothing;
        }
        self.still += time;
        if self.again && self.still >= STILL_LIMIT {
            self.given = false;
            return Todo::Again;
        }
        match self.active {
            true if self.still >= STILL_LIMIT => Todo::Stuck,
            // Asked once, in the round that passes the limit.
            true if self.still >= LASTING_LIMIT && self.still - time < LASTING_LIMIT => Todo::Stuck,
            false if self.still >= START_LIMIT => self.fail(Why::NotStarted, 0),
            _ => Todo::Nothing,
        }
    }

    fn wait_for_idle(&mut self, look: Look, ours: bool, time: Duration) -> Todo {
        if look.downloading == 0 {
            self.waited = Duration::ZERO;
            return match look.free {
                true => Todo::Order,
                false => Todo::Nothing,
            };
        }
        self.waited += time;
        match ours {
            true if self.waited >= START_LIMIT => self.fail(Why::NotStarted, 0),
            false if self.waited >= FOREIGN_LIMIT => self.fail(Why::Foreign, 0),
            _ => Todo::Nothing,
        }
    }

    /// Its clock never stands still. Quit is denied meanwhile, so there must be an end.
    fn tick_uninstall(&mut self, look: Look, time: Duration) -> Todo {
        self.still += time;
        if !self.given {
            let ready = look.downloading == 0 && look.online && look.free;
            return match ready {
                _ if self.still >= START_LIMIT => self.fail(Why::NotStarted, 0),
                true => Todo::Order,
                false => Todo::Nothing,
            };
        }
        let at_it = look.state & UNINSTALLING != 0;
        self.fresh |= at_it;
        if look.state <= 1 {
            return self.finish();
        }
        if !at_it && look.state & SHARED_ONLY != 0 {
            return self.fail(Why::Shared, 0);
        }
        if self.fresh && !at_it {
            self.waited += time;
        }
        match self.still >= UNINSTALL_LIMIT || self.waited >= GONE_LIMIT {
            true => self.fail(Why::StillThere, 0),
            false => Todo::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: u32 = 10;
    const WORKS: u32 = 0x506;
    const SECOND: Duration = Duration::from_secs(1);

    fn job(act: Act, app: u32) -> Job {
        Job::new(act, app, 0, String::new())
    }

    fn look(state: u32, downloading: u32) -> Look {
        Look {
            state,
            downloading,
            online: true,
            free: true,
        }
    }

    /// A queue with one job that the core has accepted.
    fn given(act: Act) -> Queue {
        let mut queue = Queue::default();
        queue.add(job(act, APP));
        assert!(queue.tick(look(6, 0), SECOND, Instant::now()) == Todo::Order);
        assert!(queue.answered(Ok(())) == Todo::Nothing);
        queue
    }

    /// One second per look. How it ended and after how many seconds.
    fn play(queue: &mut Queue, looks: impl Iterator<Item = Look>) -> (Option<Why>, usize) {
        let start = Instant::now();
        for (n, look) in looks.enumerate() {
            match queue.tick(look, SECOND, start + SECOND * n as u32) {
                Todo::Nothing | Todo::Again => {}
                Todo::Order => {
                    queue.answered(Ok(()));
                }
                Todo::Stuck => {
                    if queue.stuck(0) == Todo::Ended {
                        return (queue.last_end().map(|end| end.1), n + 1);
                    }
                }
                Todo::Ended => return (queue.last_end().map(|end| end.1), n + 1),
            }
        }
        (None, 0)
    }

    fn times(look: Look, n: usize) -> impl Iterator<Item = Look> {
        std::iter::repeat_n(look, n)
    }

    #[test]
    fn finished_needs_work_and_a_clean_state() {
        for act in [Act::Install, Act::Update, Act::Verify] {
            for (state, downloading, over) in [
                (4, 0, true),
                (4 | 0x40, 0, true),
                (4, 7, true),
                (4, APP, false),
                (4, REDIST, false),
                (0, 0, false),
                (4 | 2, 0, false),
                (4 | 8, 0, false),
                (4 | 0x100, 0, false),
                (4 | 0x400, 0, false),
                (4 | 0x800, 0, false),
            ] {
                for seen in [true, false] {
                    let mut queue = given(act);
                    if seen {
                        let todo = queue.tick(look(WORKS, APP), SECOND, Instant::now());
                        assert_eq!(todo, Todo::Nothing);
                    }
                    let own = downloading == APP;
                    let todo = queue.tick(look(state, downloading), SECOND, Instant::now());
                    let what = format!("{} {state:#x} {downloading} {seen}", act.code());
                    assert_eq!(todo == Todo::Ended, seen && over, "{what}");
                    assert!(seen || own || queue.entries()[0].step != Step::Finished);
                }
            }
        }
    }

    #[test]
    fn an_event_is_enough_to_see_a_short_job() {
        let mut queue = given(Act::Verify);
        queue.saw(APP + 1, WORKS);
        assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Nothing);
        queue.saw(APP, WORKS);
        queue.saw(APP, 4);
        assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Ended);
        assert!(queue.last_end() == Some((Act::Verify, Why::None, 0)));
        assert!(queue.last_end().is_none() && queue.query() == 0);
    }

    #[test]
    fn when_a_job_fails() {
        // Accepted, but nothing happens.
        for act in [Act::Install, Act::Update, Act::Verify] {
            let end = play(&mut given(act), times(look(4, 0), 100));
            assert_eq!(end, (Some(Why::NotStarted), 60));
        }
        // Begun, and then nothing more.
        let looks = times(look(WORKS, APP), 5).chain(times(look(0x406, 0), 100));
        assert_eq!(play(&mut given(Act::Update), looks), (Some(Why::Steam), 35));
        // The redistributables in front of it take their time.
        let looks = times(look(0x402, REDIST), 200).chain(times(look(0x402, 0), 100));
        let end = play(&mut given(Act::Install), looks);
        assert_eq!(end, (Some(Why::NotStarted), 260));
        // A long download.
        let end = play(&mut given(Act::Update), times(look(WORKS, APP), 5000));
        assert_eq!(end.0, None);
    }

    #[test]
    fn clocks_stand_still_while_nothing_can_happen() {
        let away = Look {
            online: false,
            ..look(0x406, 0)
        };
        let mut queue = given(Act::Update);
        assert_eq!(play(&mut queue, times(away, 1000)).0, None);
        queue.pause();
        assert_eq!(play(&mut queue, times(look(0x406, 0), 1000)).0, None);
        queue.resume();
        queue.set_game(true);
        assert_eq!(play(&mut queue, times(look(0x406, 0), 1000)).0, None);
        queue.set_game(false);
        // The first look gives the order.
        let end = play(&mut queue, times(look(0x406, 0), 100));
        assert_eq!(end, (Some(Why::NotStarted), 61));
    }

    #[test]
    fn a_lost_connection_is_worth_one_more_order() {
        let mut queue = given(Act::Update);
        play(&mut queue, times(look(WORKS, APP), 5));
        queue.reconnected();
        let mut orders = 0;
        let mut end = None;
        for n in 1..=200 {
            match queue.tick(look(0x406, 0), SECOND, Instant::now()) {
                Todo::Order => {
                    orders += 1;
                    assert_eq!(n, 31);
                    queue.answered(Ok(()));
                }
                Todo::Stuck if queue.stuck(0) == Todo::Ended => {
                    end = Some(n);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!((orders, end), (1, Some(61)));
    }

    #[test]
    fn a_lasting_fault_is_told_early() {
        for (error, seconds) in [(12, 3), (39, 3), (6, 30), (13, 30), (0, 30)] {
            let mut queue = given(Act::Update);
            queue.tick(look(WORKS, APP), SECOND, Instant::now());
            let mut asked = 0;
            let end = (1..100).find(|_| {
                let todo = queue.tick(look(0x406, 0), SECOND, Instant::now());
                asked += u32::from(todo == Todo::Stuck);
                todo == Todo::Stuck && queue.stuck(error) == Todo::Ended
            });
            assert_eq!((end, asked), (Some(seconds), 1 + u32::from(seconds > 3)));
        }
    }

    #[test]
    fn an_interruption_is_no_fault_the_first_time() {
        for error in 0..=57 {
            let mut queue = given(Act::Update);
            let wait = |queue: &mut Queue| queue.current_mut().unwrap().still = STILL_LIMIT;
            wait(&mut queue);
            let again = matches!(error, 2..=4);
            assert_eq!(queue.stuck(error) == Todo::Again, again, "{error}");
            if again {
                assert!(queue.tick(look(0x406, 0), SECOND, Instant::now()) == Todo::Order);
                queue.answered(Ok(()));
                wait(&mut queue);
                assert!(queue.stuck(error) == Todo::Ended);
            }
            let end = (Act::Update, Why::Steam, error);
            assert!(queue.last_end() == Some(end));
        }
    }

    #[test]
    fn something_foreign_in_front() {
        let foreign = look(0x406, 7);
        let push = |queue: &mut Queue, at: Instant| {
            assert!(queue.tick(look(0x406, 0), SECOND, at) != Todo::Ended);
            queue.answered(Ok(()));
            queue.tick(foreign, SECOND, at)
        };
        let start = Instant::now();
        let mut queue = given(Act::Update);
        assert!(push(&mut queue, start) == Todo::Nothing);
        assert_eq!((queue.query(), queue.loading()), (1, None));
        assert!(push(&mut queue, start + 60 * SECOND) == Todo::Nothing);
        assert!(push(&mut queue, start + 599 * SECOND) == Todo::Ended);
        assert!(queue.last_end() == Some((Act::Update, Why::Foreign, 0)));
        // Not three times within ten minutes.
        let mut queue = given(Act::Update);
        for minutes in [0, 6, 12, 18, 24] {
            assert!(push(&mut queue, start + minutes * 60 * SECOND) == Todo::Nothing);
        }
        // It does not go away.
        let end = play(&mut given(Act::Update), times(foreign, 100));
        assert_eq!(end, (Some(Why::Foreign), 11));
    }

    #[test]
    fn the_job_before_may_take_its_time_to_stop() {
        let mut queue = given(Act::Update);
        play(&mut queue, times(look(WORKS, APP), 2));
        queue.add(job(Act::Update, 11));
        assert_eq!(queue.remove(APP), Ok(true));
        assert_eq!(play(&mut queue, times(look(6, APP), 50)).0, None);
        assert!(queue.tick(look(6, 0), SECOND, Instant::now()) == Todo::Order);
        // But not for ever.
        let end = play(&mut queue, times(look(6, APP), 100));
        assert_eq!(end, (Some(Why::NotStarted), 60));
    }

    #[test]
    fn how_an_uninstall_ends() {
        let looks = |states: &[(u32, usize)]| {
            let of = |(state, n): &(u32, usize)| times(look(*state, 0), *n).collect::<Vec<_>>();
            states.iter().flat_map(of).collect::<Vec<_>>().into_iter()
        };
        for (states, end) in [
            (&[(0x804, 5), (1, 1)][..], (Some(Why::None), 6)),
            (&[(0, 1)], (Some(Why::None), 1)),
            (&[(0x804, 5), (0x44, 1)], (Some(Why::Shared), 6)),
            (&[(0x44, 1)], (Some(Why::Shared), 1)),
            (&[(0x804, 5), (4, 100)], (Some(Why::StillThere), 15)),
            (&[(0x804, 1000)], (Some(Why::StillThere), 280)),
            (&[(4, 1000)], (Some(Why::StillThere), 280)),
        ] {
            assert_eq!(play(&mut given(Act::Uninstall), looks(states)), end);
        }
        // Nor without a connection, or with a game: Quit is denied all the time.
        let mut queue = given(Act::Uninstall);
        assert!(!queue.pause() && !queue.set_game(true) && queue.uninstalling());
        let away = Look {
            online: false,
            ..look(0x804, 0)
        };
        assert_eq!(play(&mut queue, times(away, 1000)).1, 280);
    }

    #[test]
    fn an_uninstall_begins_soon_or_never() {
        for why in [Why::GameRuns, Why::SignedOut, Why::Folder] {
            let mut queue = Queue::default();
            queue.add(job(Act::Uninstall, APP));
            assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Order);
            assert!(queue.answered(Err((why, 0))) == Todo::Ended);
        }
        let mut queue = Queue::default();
        queue.add(job(Act::Uninstall, APP));
        let away = Look {
            online: false,
            ..look(4, 0)
        };
        let end = play(&mut queue, times(away, 100));
        assert_eq!(end, (Some(Why::NotStarted), 60));
    }

    #[test]
    fn a_job_that_waits_for_others_is_not_lost() {
        for why in [Why::GameRuns, Why::SignedOut] {
            let mut queue = Queue::default();
            queue.add(job(Act::Install, APP));
            assert!(queue.answered(Err((why, 0))) == Todo::Nothing);
            assert_eq!(queue.query(), 1);
            queue.set_game(false);
            assert!(queue.tick(look(1, 0), SECOND, Instant::now()) == Todo::Order);
        }
        let mut queue = Queue::default();
        queue.add(job(Act::Install, APP));
        assert!(queue.answered(Err((Why::Space, 0))) == Todo::Ended);
        // A mark of something else in the vault.
        queue.add(job(Act::Install, APP));
        let marked = Look {
            free: false,
            ..look(1, 0)
        };
        assert!(queue.tick(marked, SECOND, Instant::now()) == Todo::Nothing);
    }

    #[test]
    fn which_order() {
        let install = |begun| Job {
            begun,
            folder: 3,
            ..job(Act::Install, APP)
        };
        let first = |order| {
            matches!(
                order,
                Order::Install {
                    app: APP,
                    folder: 3
                }
            )
        };
        assert!(first(install(false).order(1)));
        assert!(first(install(true).order(0)), "nothing was begun");
        assert!(install(true).order(0x402) == Order::Go(APP));
        let verify = |begun| Job {
            begun,
            ..job(Act::Verify, APP)
        };
        assert!(verify(false).order(6) == Order::Verify(APP));
        assert!(verify(true).order(4) == Order::Verify(APP), "forgotten");
        assert!(verify(true).order(0x404) == Order::Go(APP));
        assert!(job(Act::Update, APP).order(6) == Order::Go(APP));
        assert!(job(Act::Uninstall, APP).order(4) == Order::Uninstall(APP));
    }

    #[test]
    fn the_paused_state_of_a_finished_job() {
        // It was done at the moment of the pause.
        let mut queue = given(Act::Update);
        play(&mut queue, times(look(WORKS, APP), 2));
        assert!(queue.pause() && queue.run() == Run::Paused);
        assert!(!queue.pause(), "nothing more to stop");
        assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Ended);
        assert!(queue.run() == Run::Idle);
        // A check that is not over may look the same. It begins again.
        let mut queue = given(Act::Verify);
        play(&mut queue, times(look(0x504, APP), 2));
        queue.pause();
        assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Nothing);
        queue.resume();
        assert!(queue.tick(look(4, 0), SECOND, Instant::now()) == Todo::Order);
    }

    fn ids(queue: &Queue) -> Vec<(u32, Step)> {
        let entries = queue.entries();
        entries.iter().map(|entry| (entry.id, entry.step)).collect()
    }

    #[test]
    fn order_of_the_list() {
        use Step::*;
        let mut queue = given(Act::Update);
        for app in [11, 12, 13] {
            assert_eq!(queue.refuses(Act::Install, app), None);
            queue.add(job(Act::Install, app));
        }
        queue.first(13).unwrap();
        let list = [(10, Running), (13, Waiting), (11, Waiting), (12, Waiting)];
        assert_eq!(ids(&queue), list);
        // Those that are first already stay where they are.
        assert!(queue.first(13).is_ok() && queue.first(10).is_ok());
        assert_eq!(ids(&queue), list);
        assert_eq!(queue.first(99), Err(Why::State));
        assert_eq!(queue.remove(99), Err(Why::State));

        assert!(queue.pause());
        assert_eq!(ids(&queue)[..2], [(10, Paused), (13, Waiting)]);
        assert_eq!((queue.run(), queue.query()), (Run::Paused, 1));
        queue.first(12).unwrap();
        assert_eq!(ids(&queue)[1], (12, Waiting), "behind the paused one");
        queue.resume();
        assert_eq!(ids(&queue)[0], (10, Waiting), "until the core has it");
        queue.answered(Ok(()));

        // A finished one stays, and the next one is on.
        play(&mut queue, times(look(WORKS, APP), 1));
        play(&mut queue, times(look(4, 0), 1));
        assert_eq!(ids(&queue)[..2], [(10, Finished), (12, Waiting)]);
        assert_eq!(queue.current().map(|job| job.app), Some(12));
        queue.first(11).unwrap();
        let order: Vec<_> = ids(&queue).iter().map(|(id, _)| *id).collect();
        assert_eq!(order, [10, 11, 12, 13]);
        assert_eq!(queue.remove(10), Ok(false));
        queue.answered(Ok(()));
        assert_eq!(queue.remove(11), Ok(true), "it runs");
        assert_eq!(queue.remove(13), Ok(false));
        assert_eq!(ids(&queue), [(12, Waiting)]);
        queue.clear();
        assert_eq!((ids(&queue).len(), queue.query()), (0, 0));
        assert_eq!(queue.last(), Some((11, Act::Install)), "may still stop");
    }

    #[test]
    fn who_may_join() {
        let mut queue = Queue::default();
        for app in 1..=32 {
            assert_eq!(queue.refuses(Act::Update, app), None);
            queue.add(job(Act::Update, app));
        }
        assert_eq!(queue.refuses(Act::Update, 33), Some(Why::QueueFull));
        assert_eq!(queue.refuses(Act::Verify, 32), Some(Why::Busy));
        assert_eq!(queue.refuses(Act::Uninstall, 33), Some(Why::Busy));
        queue.fail_all(Why::Blocked);
        assert!(queue
            .entries()
            .iter()
            .all(|entry| entry.why == Why::Blocked));
        assert_eq!(queue.refuses(Act::Update, 33), Some(Why::QueueFull));
        // The same app again takes the place of its own failure.
        assert_eq!(queue.refuses(Act::Uninstall, 7), None);
        queue.add(job(Act::Uninstall, 7));
        assert_eq!(queue.entries().len(), 32);
        queue.answered(Ok(()));
        // The core deletes it anyway, so it keeps its line and its end.
        queue.fail_all(Why::Blocked);
        assert!(queue.uninstalling());
        for act in [Act::Install, Act::Update, Act::Verify, Act::Uninstall] {
            assert_eq!(queue.refuses(act, 8), Some(Why::Busy));
        }
        assert_eq!(queue.remove(7), Err(Why::Busy));
        assert_eq!(queue.remove(8), Err(Why::Busy));
        assert_eq!(queue.first(8), Err(Why::Busy));
        assert_eq!((queue.loading(), queue.query()), (None, 2));
        queue.clear();
        assert_eq!(ids(&queue), [(7, Step::Running)]);
        assert!(queue.tick(look(1, 0), SECOND, Instant::now()) == Todo::Ended);
        queue.clear();
        assert!(queue.entries().is_empty());
    }

    #[test]
    fn a_pause_does_not_outlive_the_last_job() {
        let mut queue = Queue::default();
        assert!(!queue.pause() && queue.run() == Run::Idle);
        queue.add(job(Act::Update, 1));
        assert!(!queue.pause());
        queue.remove(1).unwrap();
        queue.add(job(Act::Update, 1));
        assert!(queue.run() == Run::Running);
    }

    #[test]
    fn short_ticks_only_while_something_can_happen() {
        let mut queue = given(Act::Update);
        assert!(queue.is_busy(true) && !queue.is_busy(false));
        assert!(queue.asks_for_games());
        assert!(queue.set_game(true) && queue.asks_for_games());
        assert!(!queue.is_busy(true) && queue.run() == Run::GameRuns);
        queue.set_game(false);
        queue.pause();
        assert!(!queue.is_busy(true) && !queue.asks_for_games());
        assert!(!Queue::default().is_busy(true));
        assert!(given(Act::Uninstall).is_busy(false));
    }
}
