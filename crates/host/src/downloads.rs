//! The part of `fs-core` for downloads: the calls behind the rules of `content` and `queue`, and
//! what the window is told about them.

use std::time::{Duration, Instant};

use hushwisp_auth::Risk;
use hushwisp_core::{row_flags, Answer, Core, CoreError, Facts, Mode, Order, ProcessWatch};
use hushwisp_ipc::{
    Act, AppInfo, Denial, Downloads, Entry, Folder, HostMsg, Logon, Reach, UpdateWhy, Watch, Why,
    CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, LIMIT_OF_STEAM,
};
use hushwisp_log::{log, Code, EResult, Os};

use super::{
    lock, log_stop, ms_since, no_games, to_ms, CoreThread, Phase, CONTENT, CONTENT_CHANGED,
    FAST_MS, RISK_LIMIT,
};
use crate::args::ContentTest;
use crate::content::{Limits, Signs, REDIST, RUNNING, UNINSTALLING};
use crate::desk::{self, Change};
use crate::queue::{Job, Look, Queue, Todo};

/// While a job runs. Parts of the core may only move on in its frame.
const JOB_MS: u32 = 250;
/// Once per second, on a tick that may come a little early.
const SECOND: Duration = Duration::from_millis(950);
/// An answer such as "close the game first" is looked at again after this time.
const AGAIN: Duration = Duration::from_secs(5);
/// After a sleep of the PC, no clock may jump.
const LONGEST_TICK: Duration = Duration::from_secs(2);
/// A list that was read this short a time ago may not have reached the window yet.
const LIBRARY_ON_ITS_WAY: Duration = Duration::from_secs(5);

pub struct Content {
    pub(super) queue: Queue,
    reach: Reach,
    /// Something went wrong. No calls and no clicks for the rest of this run.
    pub(super) off: bool,
    /// In kbit/s, or `LIMIT_OF_STEAM`.
    limit: u32,
    view: View,
    /// States since the last look, newest only.
    rows: Vec<(u32, u32)>,
    /// Go out after the picture that shows what they say yes to.
    answers: Vec<(u32, HostMsg)>,
    ticked: Option<Instant>,
    asked_for_games: Option<Instant>,
    was_in: bool,
    was_online: bool,
    /// Has to be updated without a click. Of a mock only.
    mock_job: Option<u32>,
    pub(super) library_read: Option<Instant>,
    pub(super) job_ms: u32,
    #[cfg(feature = "attended")]
    pub(super) script: Option<super::content_test::Script>,
    /// What the last install of a live test said that it needs.
    #[cfg(feature = "attended")]
    pub(super) test_size: u64,
    /// The longest step of the core during an uninstall.
    #[cfg(feature = "attended")]
    pub(super) longest_step: Duration,
}

/// What the current window was told and still has to be told.
struct View {
    watch: Watch,
    downloads_due: bool,
    folders_due: bool,
    app_due: bool,
    downloads_at: Option<Instant>,
    app_at: Option<Instant>,
    /// The reason in the last `App` can go away without an event.
    app_may_change: bool,
    last: Option<Downloads>,
    /// App and full path of the last `App`: what a question about an uninstall was about.
    shown: Option<(u32, String)>,
    /// Indexes and paths of the last `Folders`.
    folders: Vec<(u16, String)>,
}

impl View {
    /// `due`: there is a window, and it knows nothing.
    fn new(due: bool) -> Self {
        Self {
            watch: Watch::Nothing,
            downloads_due: due,
            folders_due: due,
            app_due: false,
            downloads_at: None,
            app_at: None,
            app_may_change: false,
            last: None,
            shown: None,
            folders: Vec::new(),
        }
    }

    fn app(&self) -> Option<u32> {
        match self.watch {
            Watch::App(app) => Some(app),
            _ => None,
        }
    }

    fn app_is_due(&self, now: Instant) -> bool {
        let since = |time| self.app_at.is_none_or(|at| at + time <= now);
        (self.app_due && since(SECOND)) || (self.app_may_change && since(AGAIN))
    }
}

impl Content {
    pub fn new(mode: &Mode, _test: Option<ContentTest>) -> Self {
        let job = match mode {
            Mode::Mock(spec) if spec.job => Some(hushwisp_core::mock_app_id(9)),
            _ => None,
        };
        Self {
            queue: Queue::default(),
            reach: Reach::None,
            off: false,
            limit: LIMIT_OF_STEAM,
            view: View::new(false),
            rows: Vec::new(),
            answers: Vec::new(),
            ticked: None,
            asked_for_games: None,
            was_in: false,
            was_online: false,
            mock_job: job,
            library_read: None,
            job_ms: JOB_MS,
            #[cfg(feature = "attended")]
            script: _test.map(|test| super::content_test::Script::new(test, mode)),
            #[cfg(feature = "attended")]
            test_size: 0,
            #[cfg(feature = "attended")]
            longest_step: Duration::ZERO,
        }
    }

    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;
    }

    pub fn block(&mut self) {
        self.off = true;
    }

    /// What the window knows about this app is old.
    pub(super) fn app_changed(&mut self, app: u32) {
        self.view.app_due |= self.view.app() == Some(app);
    }

    fn picture(&self, held: bool, rate: u32) -> Downloads {
        Downloads {
            reach: self.reach,
            run: self.queue.run(),
            held,
            rate,
            limit_kbps: self.limit,
            entries: self.queue.entries(),
        }
    }

    /// Whether the window looks at the job that runs.
    fn is_watched(&self) -> bool {
        let running = self.queue.running().map(|(app, _)| app);
        match self.view.watch {
            Watch::Nothing => false,
            Watch::Downloads => running.is_some(),
            Watch::App(app) => running == Some(app),
        }
    }
}

/// Whether only numbers differ.
fn same_shape(a: &Downloads, b: &Downloads) -> bool {
    let shape = |e: &Entry| (e.id, e.act, e.step, e.part, e.why, e.code);
    (a.reach, a.run, a.held, a.limit_kbps) == (b.reach, b.run, b.held, b.limit_kbps)
        && a.entries.iter().map(shape).eq(b.entries.iter().map(shape))
}

/// The first answer to a click for an app. The core crate checks again before the call.
fn why_not(act: Act, facts: &Facts) -> Option<Why> {
    let need = match act {
        Act::Install => CAN_INSTALL,
        Act::Update => CAN_UPDATE,
        Act::Verify => CAN_VERIFY,
        _ => CAN_UNINSTALL,
    };
    if facts.can & need != 0 {
        return None;
    }
    let of_uninstall = matches!(facts.why, Why::Files | Why::Shared | Why::Folder)
        && !matches!(act, Act::Install | Act::Uninstall);
    Some(match facts.why {
        Why::None => Why::State,
        _ if of_uninstall => Why::State,
        why => why,
    })
}

/// A yes, or why not with a number of Valve's error list.
type Reply = Result<(), (Why, u8)>;

fn no(why: Why) -> Result<Reply, CoreError> {
    Ok(Err((why, 0)))
}

fn log_error(event: &'static str, error: CoreError) {
    let (op, code) = match error {
        CoreError::Os { op, code } => (op, code),
        _ => (error.park().code(), error.detail().into()),
    };
    match event {
        "hold" => log!(Error, "dl.hold_failed", op = Code(op), code = Os(code)),
        _ => log!(Error, "dl.blocked", op = Code(op), code = Os(code)),
    }
}

impl CoreThread {
    pub(super) fn begin_content(&mut self, _core: &mut dyn Core) {
        lock(&self.shared.desk).set_working(true);
        lock(&self.shared.social).set_working(true);
        // Before anything else: no app may be changed until the script has chosen its own.
        #[cfg(feature = "attended")]
        if self.content.script.is_some() {
            if let Err(error) = _core.content_test(None, false) {
                self.give_up(_core, error);
            }
        }
    }

    /// The longest wait that downloads allow.
    pub(super) fn content_ms(&self) -> u32 {
        let job_ms = match self.content.queue.is_busy(self.is_online()) {
            true => self.content.job_ms,
            false => u32::MAX,
        };
        #[cfg(feature = "attended")]
        let job_ms = self
            .content
            .script
            .as_ref()
            .map_or(job_ms, |script| job_ms.min(script.wait_ms()));
        job_ms
    }

    /// Whether a click waits that can be answered now.
    pub(super) fn has_clicks(&self) -> bool {
        lock(&self.shared.desk).has_changes() && self.may_answer()
    }

    pub(super) fn may_answer(&self) -> bool {
        !self.is_online() || self.is_free()
    }

    pub(super) fn is_online(&self) -> bool {
        self.logon() == Logon::In && matches!(self.phase, Phase::Wanted { .. })
    }

    /// An order has a mark of its own in the vault, and there is room for one. The one for friends
    /// gives way: it comes back with the next of those calls.
    pub(super) fn is_free(&self) -> bool {
        let free = matches!(
            self.risk,
            None | Some((Risk::Content | Risk::Social | Risk::Play, _))
        );
        !self.brake.on_trial() && free
    }

    /// Why neither a Quit nor a sign-out is possible now. A start that is under way is cancelled.
    /// `setup`: the setup asks, not the user.
    pub(super) fn denial(&mut self, core: &mut dyn Core, setup: bool) -> Option<Denial> {
        if self.content.queue.uninstalling() {
            return Some(Denial::Busy);
        }
        if let Some(why) = self.run_denies(core, setup) {
            return Some(why);
        }
        (!no_games(core)).then_some(Denial::GamesRunning)
    }

    /// Why an update of hushwisp must not begin now, `None` if it may. The setup would only hear a no
    /// later, or interrupt something.
    pub(super) fn update_hurdle(&self, core: &mut dyn Core) -> UpdateWhy {
        let running = self.content.queue.running();
        if matches!(running, Some((_, Act::Uninstall | Act::Verify)))
            || self.content.queue.uninstalling()
        {
            return UpdateWhy::Busy;
        }
        // Not `denial`: that would cancel a start.
        match self.run_blocks_update() || !no_games(core) {
            true => UpdateWhy::GameRuns,
            false => UpdateWhy::None,
        }
    }

    /// The end of everything that somebody has clicked. No click survives into another sign-in.
    pub(super) fn drop_content(&mut self) {
        let any = lock(&self.shared.desk).refuse_all(Why::SignedOut);
        self.content.queue.clear();
        self.content.view.watch = Watch::Nothing;
        self.publish();
        if any {
            self.post(CONTENT_CHANGED);
        }
    }

    fn publish(&self) {
        let new = self.content.queue.query();
        let old = self
            .shared
            .downloads
            .swap(new, std::sync::atomic::Ordering::SeqCst);
        if old != new {
            self.post(CONTENT_CHANGED);
        }
    }

    // --- In every step ---

    pub(super) fn see_apps(&mut self, apps: &[(u32, u32)]) {
        let now = Instant::now();
        for &(app, state) in apps {
            self.content.queue.saw(app, state);
            self.content.rows.retain(|(old, _)| *old != app);
            self.content.rows.push((app, state));
            self.content.view.app_due |= self.content.view.app() == Some(app);
            self.games.page.is_due |= self.content.view.app() == Some(app);
        }
        // The list that the window gets next may be older than this.
        let recent = |at: Instant| now < at + LIBRARY_ON_ITS_WAY;
        let late = self.library.reading() || self.content.library_read.is_some_and(recent);
        if late && !apps.is_empty() {
            self.library.changed(now);
        }
    }

    /// Part of every step, so that no loop can forget it.
    pub(super) fn brake(&mut self, core: &mut dyn Core, signs: Signs) {
        if self.brake.begin(signs) {
            // A crash in here would come back at every start. Without a session there is no such
            // start, and that mark must not be lost.
            if !self.marked() {
                self.set_risk(Risk::Content);
            }
            self.hold(core);
            return;
        }
        if !self.brake.is_on() {
            return;
        }
        let app = self.downloading(core);
        let job = self.content.queue.loading().map(|app| [app, REDIST]);
        let allowed = job.as_ref().map_or(&[][..], |job| job);
        let last = self.content.queue.last().map(|(app, _)| app);
        let advice = self.brake.look(app, allowed, last, signs, Instant::now());
        if advice.hold {
            self.hold(core);
        }
        if let Some(held) = advice.held {
            log!(Info, "dl.held", ms = to_ms(held));
        }
        if self.brake.end_trial() && matches!(self.risk, Some((Risk::Content, _))) {
            self.clear_risk();
        }
    }

    pub(super) fn hold(&mut self, core: &mut dyn Core) {
        if let Err(error) = core.hold() {
            self.log_hold_failed(error);
        }
    }

    fn downloading(&mut self, core: &mut dyn Core) -> Option<u32> {
        match core.downloading() {
            Ok(app) => Some(app),
            Err(error) => {
                self.log_hold_failed(error);
                None
            }
        }
    }

    fn log_hold_failed(&mut self, error: CoreError) {
        if self.brake.log_failure() {
            log_error("hold", error);
        }
    }

    /// Tells the core to stop all downloads. True if there is nothing to wait for.
    pub(super) fn stop(&mut self, core: &mut dyn Core) -> bool {
        if !self.brake.is_on() {
            return true;
        }
        self.hold(core);
        self.downloading(core) == Some(0) && !self.last_job_works(core)
    }

    /// After a step.
    pub(super) fn is_quiet(&self, core: &mut dyn Core) -> bool {
        !self.brake.running() && !self.last_job_works(core)
    }

    /// The core can still write files of an app that it does not name any more.
    pub(super) fn last_job_works(&self, core: &mut dyn Core) -> bool {
        let Some((app, act)) = self.content.queue.last() else {
            return false;
        };
        let bits = match act {
            Act::Uninstall => RUNNING | UNINSTALLING,
            _ => RUNNING,
        };
        core.app_state(app).is_ok_and(|state| state & bits != 0)
    }

    /// The same, and waits. Two cores that write into one folder are worse than a slower end.
    pub(super) fn stop_and_wait(
        &mut self,
        core: &mut dyn Core,
        limits: Limits,
        mut watch: Option<&mut ProcessWatch>,
    ) {
        let start = Instant::now();
        if self.stop(core) {
            return;
        }
        let mut done = false;
        while !done {
            let limit = self.hurry(limits, &mut watch).stop;
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            self.wait(FAST_MS.min(left.as_millis() as u32 + 1));
            if self.step(core).is_err() {
                break;
            }
            // The fate of a text may show meanwhile.
            self.follow_requests_to_the_end(core);
            done = self.is_quiet(core);
        }
        log_stop(start, done);
    }

    // --- Once per round ---

    pub(super) fn work_on_content(&mut self, core: &mut dyn Core) {
        let now = Instant::now();
        let before = self.content.ticked.replace(now).unwrap_or(now);
        let time = (now - before).min(LONGEST_TICK);
        self.follow_sign_in();
        if self.take(CONTENT) {
            self.hear();
        }
        if let Some((Risk::Content, since)) = self.risk {
            if now >= since + RISK_LIMIT && !self.brake.on_trial() {
                self.clear_risk();
            }
        }
        self.answer_a_click(core);
        if let Err(error) = self.work_on_job(core, time, now) {
            self.give_up(core, error);
        }
        #[cfg(feature = "attended")]
        self.follow_script(core);
        self.publish();
        self.show(core, now);
    }

    fn follow_sign_in(&mut self) {
        let is_in = self.shared.auth().is_in();
        if self.content.was_in && !is_in {
            self.drop_content();
        }
        self.content.was_in = is_in;
        let online = self.is_online();
        if online && !self.content.was_online {
            self.content.queue.reconnected();
            self.content.view.app_due = true;
            if let Some(app) = self.content.mock_job.take() {
                let job = Job::new(Act::Update, app, 0, String::new());
                self.content.queue.add(job);
            }
        }
        self.content.was_online = online;
    }

    pub(super) fn hear(&mut self) {
        let news = lock(&self.shared.desk).news();
        if news.opened || news.closed {
            self.content.view = View::new(news.opened);
            self.content.answers.clear();
            self.games.page.show(None);
            self.games.is_due = news.opened;
        }
        if let Some(watch) = news.watch {
            let view = &mut self.content.view;
            view.watch = watch;
            view.downloads_due |= watch == Watch::Downloads;
            view.folders_due |= watch != Watch::Nothing;
            view.app_due = view.app().is_some();
            view.app_at = None;
            view.app_may_change = false;
            self.games.page.show(view.app());
        }
    }

    /// One per round, so that many of them do not hold up a takeover.
    fn answer_a_click(&mut self, core: &mut dyn Core) {
        if !self.may_answer() {
            return;
        }
        let Some((window, change)) = lock(&self.shared.desk).next_change() else {
            return;
        };
        let reply = self.change(core, &change).unwrap_or_else(|error| {
            self.give_up(core, error);
            Err((Why::Blocked, 0))
        });
        let (why, code) = reply.err().unwrap_or((Why::None, 0));
        match why {
            // A game page must not offer a button for a job that is in the list already.
            Why::None => self.content.view.downloads_due = true,
            _ => log!(
                Info,
                "dl.refused",
                act = Code(change.act.code()),
                why = Code(why.code())
            ),
        }
        let msg = desk::done(&change, why, code);
        self.content.answers.push((window, msg));
    }

    pub(super) fn change(
        &mut self,
        core: &mut dyn Core,
        change: &Change,
    ) -> Result<Reply, CoreError> {
        let queue = &mut self.content.queue;
        match change.act {
            Act::Pause => {
                if queue.pause() {
                    self.hold(core);
                }
                return Ok(Ok(()));
            }
            Act::Resume => {
                queue.resume();
                return Ok(Ok(()));
            }
            _ => {}
        }
        if self.content.off {
            return no(Why::Blocked);
        }
        if !self.is_online() {
            return no(Why::SignedOut);
        }
        let queue = &mut self.content.queue;
        match change.act {
            Act::Remove => match queue.remove(change.app) {
                Ok(stop) => {
                    if stop {
                        self.hold(core);
                    }
                    Ok(Ok(()))
                }
                Err(why) => no(why),
            },
            Act::First => Ok(queue.first(change.app).map_err(|why| (why, 0))),
            Act::Limit => {
                let reply = self.order(core, Act::Limit, &Order::Limit(change.arg))?;
                if reply.is_ok() {
                    self.content.limit = change.arg;
                }
                Ok(reply)
            }
            act => self.new_job(core, act, change),
        }
    }

    fn new_job(
        &mut self,
        core: &mut dyn Core,
        act: Act,
        change: &Change,
    ) -> Result<Reply, CoreError> {
        let app = change.app;
        if let Some(why) = self.content.queue.refuses(act, app) {
            return no(why);
        }
        if self.run_blocks(act, app) {
            return no(Why::Saving);
        }
        let facts = core.facts(app)?;
        if let Some(why) = why_not(act, &facts) {
            return no(why);
        }
        let (mut folder, mut path) = (0, String::new());
        match act {
            Act::Install => {
                // The index means what the window has seen, not what it may mean by now.
                let seen = &self.content.view.folders;
                let seen = seen.iter().find(|(i, _)| u32::from(*i) == change.arg);
                let Some((index, seen)) = seen.cloned() else {
                    return no(Why::Folder);
                };
                let mut folders = Vec::new();
                core.folders(&mut folders)?;
                match folders.iter().find(|f| is_folder(f, index, &seen)) {
                    Some(found) if found.free < facts.needed => return no(Why::Space),
                    Some(_) => (folder, path) = (index, seen),
                    None => return no(Why::Folder),
                }
            }
            // The user has said yes to this folder and to no other.
            Act::Uninstall => {
                let same = |shown: &(u32, String)| *shown == (app, facts.path.clone());
                if !self.content.view.shown.as_ref().is_some_and(same) {
                    return no(Why::State);
                }
                path = facts.path;
            }
            _ => {}
        }
        self.content.queue.add(Job::new(act, app, folder, path));
        Ok(Ok(()))
    }

    fn work_on_job(
        &mut self,
        core: &mut dyn Core,
        time: Duration,
        now: Instant,
    ) -> Result<(), CoreError> {
        if self.content.off {
            self.wait_for_uninstall(core, time, now);
            return Ok(());
        }
        let asked = self.content.asked_for_games;
        if self.content.queue.asks_for_games() && asked.is_none_or(|at| at + SECOND <= now) {
            self.content.asked_for_games = Some(now);
            // Unknown counts as a running game.
            let runs = self.games.machine.holds_downloads() || core.games_running() != Ok(0);
            if self.content.queue.set_game(runs) {
                self.hold(core);
            }
        }
        let Some((app, act)) = self.content.queue.current().map(|job| (job.app, job.act)) else {
            return Ok(());
        };
        let look = Look {
            state: core.app_state(app)?,
            downloading: match self.brake.app() {
                Some(app) => app,
                // The brake could not find out. Asked again for the reason.
                None => core.downloading()?,
            },
            online: self.is_online(),
            free: self.is_free(),
        };
        let mut todo = self.content.queue.tick(look, time, now);
        if todo == Todo::Order {
            todo = self.give(core, look.state)?;
        }
        if todo == Todo::Stuck {
            let error = core
                .progress(app, act)?
                .map_or(0, |progress| progress.error);
            todo = self.content.queue.stuck(error);
        }
        self.stop_after(core, &todo);
        Ok(())
    }

    fn stop_after(&mut self, core: &mut dyn Core, todo: &Todo) {
        if matches!(todo, Todo::Ended | Todo::Again) {
            self.hold(core);
        }
        if *todo == Todo::Ended {
            self.job_ended();
        }
    }

    /// Nothing else is asked for after an error. But the core goes on deleting, and a Quit is denied
    /// until that has an end.
    fn wait_for_uninstall(&mut self, core: &mut dyn Core, time: Duration, now: Instant) {
        let running = self.content.queue.running();
        let Some((app, Act::Uninstall)) = running else {
            return;
        };
        let look = Look {
            // Unknown counts as still at it. The clock ends that.
            state: core.app_state(app).unwrap_or(UNINSTALLING),
            downloading: 0,
            online: false,
            free: false,
        };
        let todo = self.content.queue.tick(look, time, now);
        self.stop_after(core, &todo);
    }

    fn job_ended(&mut self) {
        if let Some((act, why, code)) = self.content.queue.last_end() {
            #[cfg(feature = "attended")]
            if act == Act::Uninstall {
                let longest = std::mem::take(&mut self.content.longest_step);
                log!(Info, "probe.content.longest_step", ms = to_ms(longest));
            }
            log!(
                Info,
                "dl.end",
                act = Code(act.code()),
                why = Code(why.code()),
                code = EResult(code.into())
            );
            let last = self.content.queue.last().map(|(app, _)| app);
            let done = self.content.queue.current().is_none();
            if let (Some(app), true, Act::Install | Act::Update) = (last, done, act) {
                if !self.shared.window_in_front() {
                    self.friends.notices.downloads(app, why != Why::None);
                }
            }
        }
        let view = &mut self.content.view;
        view.folders_due |= view.watch != Watch::Nothing;
        view.app_due |= view.app().is_some();
    }

    /// Gives the first job to the core, if everything is still as the user has seen it.
    fn give(&mut self, core: &mut dyn Core, state: u32) -> Result<Todo, CoreError> {
        let Some(job) = self.content.queue.current() else {
            return Ok(Todo::Nothing);
        };
        let (app, act, order) = (job.app, job.act, job.order(state));
        let changed = match order {
            // It was accepted before the run or its save had begun.
            _ if self.run_blocks(act, app) => Some(Why::Saving),
            Order::Install { folder, .. } => {
                let mut folders = Vec::new();
                core.folders(&mut folders)?;
                let same = folders.iter().any(|f| is_folder(f, folder, &job.path));
                (!same).then_some(Why::Folder)
            }
            Order::Uninstall(app) => (core.facts(app)?.path != job.path).then_some(Why::State),
            _ => None,
        };
        let reply = match changed {
            Some(why) => Ok(Err((why, 0))),
            None => self.order(core, act, &order),
        };
        // A call that fails may have begun to delete all the same.
        let deletes = |state| state & UNINSTALLING != 0;
        if act == Act::Uninstall && reply.is_err() && core.app_state(app).is_ok_and(deletes) {
            self.content.queue.answered(Ok(()));
        }
        let reply = reply?;
        // The core may still name the fault of an earlier attempt.
        #[cfg(feature = "attended")]
        if reply.is_ok() {
            let error = core.progress(app, act).ok().flatten().map(|p| p.error);
            match error {
                Some(code) => log!(
                    Info,
                    "probe.content.first_error",
                    code = EResult(code.into())
                ),
                None => log!(Info, "probe.content.first_error", code = Code("unknown")),
            }
        }
        Ok(self.content.queue.answered(reply))
    }

    /// The only place that changes something on the disk.
    fn order(&mut self, core: &mut dyn Core, act: Act, order: &Order) -> Result<Reply, CoreError> {
        self.set_risk(Risk::Content);
        // The log below names the job. A live test has to know whether it was begun or continued.
        #[cfg(feature = "attended")]
        log!(
            Info,
            "probe.content.order",
            goes_on = matches!(order, Order::Go(_))
        );
        let start = Instant::now();
        let answer = core.order(order)?;
        let act = Code(act.code());
        let result = match answer {
            Answer::Sent => 0,
            Answer::No(Why::Steam, code) => code,
            Answer::No(why, _) => {
                log!(Info, "dl.refused", act = act, why = Code(why.code()));
                return Ok(Err((why, 0)));
            }
        };
        log!(
            Info,
            "dl.order",
            act = act,
            result = EResult(result.into()),
            ms = ms_since(start)
        );
        Ok(match answer {
            Answer::Sent => Ok(()),
            Answer::No(why, code) => Err((why, code)),
        })
    }

    /// The core did something that it must not. It stays, but nobody asks it about games any more.
    pub(super) fn give_up(&mut self, core: &mut dyn Core, error: CoreError) {
        log_error("blocked", error);
        self.content.off = true;
        self.content.queue.fail_all(Why::Blocked);
        self.job_ended();
        if self.brake.is_on() {
            self.hold(core);
        }
    }

    // --- For the window ---

    fn show(&mut self, core: &mut dyn Core, now: Instant) {
        let rows = std::mem::take(&mut self.content.rows);
        if !lock(&self.shared.desk).is_open() {
            return;
        }
        let mut out = Vec::new();
        if let Err(error) = self.fill(core, now, &mut out) {
            self.give_up(core, error);
            // No more calls now, so this one cannot fail.
            let _ = self.fill(core, now, &mut out);
        }
        out.extend(rows.iter().map(|&(id, state)| HostMsg::RowState {
            id,
            flags: row_flags(state),
        }));
        let answers = std::mem::take(&mut self.content.answers);
        if out.is_empty() && answers.is_empty() {
            return;
        }
        {
            let mut desk = lock(&self.shared.desk);
            // Somebody may have closed the window since `hear`. The next one gets everything.
            out.into_iter().for_each(|msg| desk.post(msg));
            for (window, msg) in answers {
                desk.answer(window, msg);
            }
        }
        self.post(CONTENT_CHANGED);
    }

    fn fill(
        &mut self,
        core: &mut dyn Core,
        now: Instant,
        out: &mut Vec<HostMsg>,
    ) -> Result<(), CoreError> {
        let held = self.brake.held();
        let content = &mut self.content;
        let passed = |at: Option<Instant>| at.is_none_or(|at| at + SECOND <= now);

        let watched = content.is_watched() && !content.off;
        let mut picture = content.picture(held, 0);
        let same = content.view.last.as_ref();
        let moved = !same.is_some_and(|last| same_shape(last, &picture));
        if content.view.downloads_due || moved || (watched && passed(content.view.downloads_at)) {
            if let Some((app, act)) = content.queue.running().filter(|_| watched) {
                match core.progress(app, act)? {
                    Some(p) => content.queue.set_progress(p.part, p.done, p.total),
                    None => {
                        let part = picture.entries.iter().find(|entry| entry.id == app);
                        let part = part.map_or(hushwisp_ipc::Part::Download, |entry| entry.part);
                        content.queue.set_progress(part, 0, 0);
                    }
                }
                picture = content.picture(held, core.rate()?);
            }
            content.view.downloads_due = false;
            content.view.downloads_at = Some(now);
            content.view.last = Some(picture.clone());
            out.push(HostMsg::Downloads(picture));
        }

        if content.view.folders_due {
            let mut folders = Vec::new();
            if !content.off {
                core.folders(&mut folders)?;
            }
            content.view.folders_due = false;
            let seen = folders.iter().map(|f| (f.index, f.path.clone()));
            content.view.folders = seen.collect();
            out.push(HostMsg::Folders(folders));
        }

        let app = content.view.app().filter(|_| content.view.app_is_due(now));
        if let Some(id) = app {
            let facts = match content.off {
                true => Facts {
                    state: core.app_state(id).unwrap_or(0),
                    why: Why::Blocked,
                    can: 0,
                    needed: 0,
                    on_disk: 0,
                    path: String::new(),
                },
                false => core.facts(id)?,
            };
            content.view.app_due = false;
            content.view.app_at = Some(now);
            content.view.app_may_change =
                matches!(facts.why, Why::GameRuns | Why::SignedOut | Why::NoSize);
            content.view.shown = Some((id, facts.path.clone()));
            out.push(HostMsg::App(AppInfo {
                id,
                flags: row_flags(facts.state),
                can: facts.can,
                why: facts.why,
                needed: facts.needed,
                on_disk: facts.on_disk,
                path: facts.path,
            }));
        }
        Ok(())
    }
}

fn is_folder(folder: &Folder, index: u16, path: &str) -> bool {
    folder.usable && folder.index == index && folder.path == path
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Rig, FAILURE};
    use super::super::{SIGN_OUT, TAKEOVER};
    use super::*;
    use hushwisp_core::CoreEvent;
    use hushwisp_ipc::{CoreState, Run, Step};

    const APP: u32 = 10;
    const STILL_THERE: (Step, Why) = (Step::Failed, Why::StillThere);

    struct Test {
        rig: Rig,
        window: u32,
        request: u32,
    }

    fn folder(index: u16, path: &str) -> Folder {
        Folder {
            index,
            usable: true,
            free: 1000,
            total: 2000,
            path: path.to_owned(),
        }
    }

    impl Test {
        /// Signed in, with a window that got its first pictures.
        fn new(name: &str) -> Self {
            let mut rig = Rig::signed_in_with(name, Reach::Change);
            rig.core.folders = vec![folder(0, r"C:\S"), folder(2, r"D:\S")];
            rig.thread.begin_content(&mut rig.core);
            rig.thread.update(|s| s.state = CoreState::Ready);
            let window = rig.thread.shared.new_window();
            rig.thread.shared.open_window();
            let mut test = Self {
                rig,
                window,
                request: 0,
            };
            test.tick();
            let first = test.messages();
            assert!(matches!(
                first[..],
                [HostMsg::Downloads(_), HostMsg::Folders(_)]
            ));
            test
        }

        fn tick(&mut self) {
            self.rig.thread.wait(0);
            self.rig.tick(vec![]);
        }

        fn click(&mut self, act: Act, app: u32, arg: u32) {
            self.request += 1;
            let change = Change {
                request: self.request,
                act,
                app,
                arg,
            };
            self.rig.thread.shared.change(change).unwrap();
        }

        /// Clicks and returns the answer after one round.
        fn ask(&mut self, act: Act, app: u32, arg: u32) -> Why {
            self.click(act, app, arg);
            self.tick();
            self.answers().pop().unwrap()
        }

        fn messages(&self) -> Vec<HostMsg> {
            self.rig.thread.shared.fetch(self.window)
        }

        fn answers(&self) -> Vec<Why> {
            let why = |msg| match msg {
                HostMsg::Done { why, .. } => Some(why),
                _ => None,
            };
            self.messages().into_iter().filter_map(why).collect()
        }

        fn watch(&mut self, app: u32) {
            self.rig.thread.shared.watch(Watch::App(app));
            self.tick();
        }

        fn job(&self) -> Option<(Step, Why)> {
            let entries = self.rig.thread.content.queue.entries();
            entries.first().map(|entry| (entry.step, entry.why))
        }

        fn denial(&mut self) -> Option<Denial> {
            self.rig.thread.denial(&mut self.rig.core, false)
        }

        fn orders(&mut self) -> usize {
            std::mem::take(&mut self.rig.core.orders).len()
        }
    }

    #[test]
    fn an_order_has_a_mark_and_waits_for_other_marks() {
        let mut test = Test::new("mark");
        for other in [Risk::Library, Risk::SignOut] {
            test.rig.thread.set_risk(other);
            // The reading of the library would clear its own mark in the same round.
            test.click(Act::Update, APP, 0);
            test.rig.thread.wait(0);
            test.rig.thread.work_on_content(&mut test.rig.core);
            assert!(test.job().is_none() && test.answers().is_empty());
            assert!(!test.rig.thread.has_clicks(), "no hurry");
            assert_eq!(test.rig.risk().unwrap(), [other as u8]);
            test.rig.thread.unmark();
            test.rig.thread.clear_risk();
            let _ = test
                .rig
                .thread
                .shared
                .desk
                .lock()
                .unwrap()
                .refuse_all(Why::Busy);
            test.messages();
        }
        assert_eq!(test.ask(Act::Update, APP, 0), Why::None);
        assert_eq!(test.job(), Some((Step::Running, Why::None)));
        assert_eq!((test.orders(), test.rig.risk().unwrap()), (1, vec![4]));
        // As if ten seconds had passed.
        let past = Instant::now().checked_sub(RISK_LIMIT).unwrap();
        test.rig.thread.risk = Some((Risk::Content, past));
        test.tick();
        assert_eq!(test.rig.risk(), None);
    }

    #[test]
    fn an_uninstall_is_about_the_folder_on_the_screen() {
        let mut test = Test::new("uninstall");
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::State, "never shown");
        test.watch(APP + 1);
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::State, "another app");
        test.watch(APP);
        let shown = test.rig.core.path;
        test.rig.core.path = r"D:\S\steamapps\common\Other";
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::State);
        assert!(test.job().is_none() && test.orders() == 0);

        // It changes between the click and the call.
        test.rig.core.path = shown;
        test.rig.core.app = Ok(APP + 7);
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::None);
        assert_eq!(test.job(), Some((Step::Waiting, Why::None)));
        test.rig.core.path = r"D:\S\steamapps\common\Other";
        test.rig.core.app = Ok(0);
        test.tick();
        assert_eq!(test.job(), Some((Step::Failed, Why::State)));
        assert_eq!(test.orders(), 0);

        // A new window has shown nothing yet.
        test.rig.core.path = shown;
        test.window = test.rig.thread.shared.new_window();
        test.rig.thread.shared.open_window();
        test.tick();
        test.messages();
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::State);
        test.watch(APP);
        assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::None);
        assert_eq!(test.orders(), 1);
        assert_eq!(
            test.rig.thread.denial(&mut test.rig.core, false),
            Some(Denial::Busy)
        );
        assert_eq!(test.ask(Act::Update, APP + 1, 0), Why::Busy);
        assert_eq!(test.ask(Act::Pause, 0, 0), Why::None);
        assert_eq!(test.job(), Some((Step::Running, Why::None)));
    }

    #[test]
    fn a_folder_number_means_what_the_window_has_seen() {
        let mut test = Test::new("folder");
        test.rig.core.state = Ok(0);
        assert_eq!(test.ask(Act::Install, APP, 1), Why::Folder, "a hole");
        test.rig.core.folders[1].path = r"E:\S".to_owned();
        assert_eq!(test.ask(Act::Install, APP, 2), Why::Folder);
        test.rig.core.folders[1].path = r"D:\S".to_owned();
        test.rig.core.folders[1].free = 99;
        assert_eq!(test.ask(Act::Install, APP, 2), Why::Space);
        test.rig.core.folders[1].free = 1000;
        test.rig.core.app = Ok(APP + 7);
        assert_eq!(test.ask(Act::Install, APP, 2), Why::None);
        test.rig.core.folders.swap(0, 1);
        test.rig.core.folders[0].index = 0;
        test.rig.core.folders[1].index = 2;
        test.rig.core.app = Ok(0);
        test.tick();
        assert_eq!(test.job(), Some((Step::Failed, Why::Folder)));
        assert_eq!(test.orders(), 0);
    }

    #[test]
    fn a_failing_call_ends_everything_about_downloads_but_nothing_else() {
        let mut test = Test::new("error");
        assert_eq!(test.ask(Act::Update, APP + 1, 0), Why::None);
        assert_eq!(test.ask(Act::Update, APP, 0), Why::None);
        test.rig.core.state = Err(FAILURE);
        test.tick();
        let failed = |e: &Entry| (e.step, e.why) == (Step::Failed, Why::Blocked);
        assert!(test.rig.thread.content.queue.entries().iter().all(failed));
        for act in [
            Act::Update,
            Act::Uninstall,
            Act::Remove,
            Act::First,
            Act::Limit,
        ] {
            assert_eq!(test.ask(act, APP, 0), Why::Blocked);
        }
        test.watch(APP);
        let blocked = |msg: &HostMsg| matches!(msg, HostMsg::App(app) if app.why == Why::Blocked);
        assert!(test.messages().iter().any(blocked));
        assert!(test.rig.thread.shared.auth().is_in());

        let mut test = Test::new("error-order");
        test.rig.core.answer = Err(FAILURE);
        assert_eq!(test.ask(Act::Update, APP, 0), Why::None);
        assert_eq!(test.job(), Some((Step::Failed, Why::Blocked)));
        // The brake goes on.
        test.rig.core.app = Ok(7);
        assert!(test.rig.tick(vec![]).contains(&"hold"));
    }

    #[test]
    fn an_uninstall_is_protected_until_it_ends() {
        // Used elsewhere, or a call that fails, before or in the order itself.
        for how in ["lost", "error", "order"] {
            for (state, end) in [
                (Ok(1), (Step::Finished, Why::None)),
                (Ok(0x804), STILL_THERE),
            ] {
                let mut test = Test::new(&format!("protected-{how}"));
                test.watch(APP);
                if how == "order" {
                    test.rig.core.answer = Err(FAILURE);
                }
                test.rig.core.state = Ok(0x804);
                assert_eq!(test.ask(Act::Uninstall, APP, 0), Why::None);
                match how {
                    "lost" => drop(test.rig.tick(vec![CoreEvent::Disconnected(6)])),
                    "error" => test.rig.thread.give_up(&mut test.rig.core, FAILURE),
                    _ => {}
                }
                test.tick();
                let running = Some((Step::Running, Why::None));
                let busy = Some(Denial::Busy);
                assert_eq!((test.job(), test.denial()), (running, busy), "{how}");
                assert!(test.rig.thread.last_job_works(&mut test.rig.core));
                assert_eq!(test.rig.thread.tick_ms(false), JOB_MS);
                // Not knowing is no end.
                if how != "lost" {
                    test.rig.core.state = Err(FAILURE);
                    test.tick();
                    assert_eq!(test.denial(), busy, "{how}");
                }
                test.rig.core.state = state;
                // 280 s, two at a time.
                let rounds = (1..200).find(|_| {
                    let past = Instant::now().checked_sub(LONGEST_TICK);
                    test.rig.thread.content.ticked = past;
                    test.tick();
                    test.denial().is_none()
                });
                assert_eq!(test.job(), Some(end), "{how}");
                let want = if state == Ok(1) { 1..=1 } else { 138..=140 };
                assert!(want.contains(&rounds.unwrap()), "{how} {rounds:?}");
            }
        }
    }

    /// The core was at work, the connection was lost and came back, and nothing happens any more.
    #[test]
    fn the_switch_is_off_while_a_job_waits_for_its_next_order() {
        for act in [Act::Pause, Act::Remove] {
            let mut test = Test::new(&format!("again-{}", act.code()));
            test.rig.core.state = Ok(0x406);
            test.ask(Act::Update, APP, 0);
            test.rig.core.app = Ok(APP);
            test.tick();
            test.rig.core.app = Ok(0);
            test.rig.tick(vec![CoreEvent::Logon(Logon::Connecting)]);
            test.rig.tick(vec![CoreEvent::Logon(Logon::In)]);
            let mut calls = Vec::new();
            while test.rig.thread.content.queue.running().is_some() {
                assert!(!calls.contains(&"hold"));
                test.rig.thread.content.ticked = Instant::now().checked_sub(LONGEST_TICK);
                calls = test.rig.tick(vec![]);
            }
            assert!(calls.contains(&"hold"));
            assert_eq!(test.orders(), 1);
            let app = if act == Act::Remove { APP } else { 0 };
            assert_eq!(test.ask(act, app, 0), Why::None);
            assert_eq!(test.orders(), 0);
        }
    }

    #[test]
    fn a_running_job_is_not_held_but_everything_else_is() {
        let mut test = Test::new("allowed");
        test.rig.core.state = Ok(0x406);
        test.ask(Act::Update, APP, 0);
        for (app, hold) in [(APP, false), (REDIST, false), (0, false), (7, true)] {
            test.rig.core.app = Ok(app);
            let on = CoreEvent::Transfers { on: true };
            assert_eq!(test.rig.tick(vec![on]).contains(&"hold"), hold, "{app}");
        }
        assert_eq!(test.job(), Some((Step::Waiting, Why::None)));
        let run = |test: &Test| test.rig.thread.content.queue.run();
        test.rig.core.app = Ok(0);
        test.tick();
        assert_eq!((test.orders(), run(&test)), (2, Run::Running));

        // A game starts, and it ends.
        test.rig.core.games = 1;
        test.rig.thread.content.asked_for_games = None;
        assert!(test.rig.tick(vec![]).contains(&"hold"));
        assert_eq!((test.orders(), run(&test)), (0, Run::GameRuns));
        assert_eq!(test.rig.thread.tick_ms(false), super::super::IDLE_MS);
        test.rig.core.games = 0;
        test.rig.thread.content.asked_for_games = None;
        test.tick();
        assert_eq!((test.orders(), run(&test)), (1, Run::Running));
        assert_eq!(test.rig.thread.tick_ms(false), JOB_MS);
    }

    #[test]
    fn clicks_do_not_survive_an_end() {
        for command in [SIGN_OUT, TAKEOVER] {
            let mut test = Test::new(&format!("end-{command}"));
            test.ask(Act::Update, APP, 0);
            test.click(Act::Update, APP + 1, 0);
            test.click(Act::Update, APP + 2, 0);
            match command {
                SIGN_OUT => {
                    test.rig.thread.shared.send(SIGN_OUT);
                    test.tick();
                }
                _ => test.rig.thread.drop_content(),
            }
            assert_eq!(test.answers(), [Why::SignedOut; 2]);
            assert!(test.job().is_none() && test.orders() == 1);
        }
        // Without a connection the job waits, and clicks are refused.
        let mut test = Test::new("offline");
        test.ask(Act::Update, APP, 0);
        test.rig.tick(vec![CoreEvent::Logon(Logon::Connecting)]);
        assert_eq!(test.ask(Act::Update, APP + 1, 0), Why::SignedOut);
        assert_eq!(test.job(), Some((Step::Running, Why::None)));
        let back = test.rig.tick(vec![CoreEvent::Logon(Logon::In)]);
        assert!(!back.contains(&"hold"));
    }

    #[test]
    fn first_answers() {
        let facts = |can, why| Facts {
            state: 4,
            why,
            can,
            needed: 0,
            on_disk: 0,
            path: String::new(),
        };
        for (act, can, why, want) in [
            (Act::Install, CAN_INSTALL, Why::None, None),
            (Act::Update, CAN_UPDATE | CAN_VERIFY, Why::Files, None),
            (Act::Install, 0, Why::Eula, Some(Why::Eula)),
            (Act::Install, 0, Why::Folder, Some(Why::Folder)),
            (Act::Update, CAN_VERIFY, Why::None, Some(Why::State)),
            // That was about an uninstall.
            (Act::Update, CAN_VERIFY, Why::Files, Some(Why::State)),
            (Act::Uninstall, CAN_VERIFY, Why::Files, Some(Why::Files)),
            (Act::Verify, 0, Why::GameRuns, Some(Why::GameRuns)),
        ] {
            assert!(why_not(act, &facts(can, why)) == want, "{}", act.code());
        }
    }
}
