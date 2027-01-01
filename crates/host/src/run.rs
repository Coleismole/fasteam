//! The part of `fs-core` for the run of a game: it gives the machine in `play` what it has to see,
//! and passes on what comes of it (docs/phase5/SPEC.md, section 8).

use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Instant;

use hushwisp_auth::Risk;
use hushwisp_core::{is_only_account, Core, Mode, PlayEvent, ProcessWatch};
use hushwisp_ipc::{
    Act, CoreState, Denial, HostMsg, ParkReason, PlayMsg, PlayOrder, PlayWhy, RunAct, RunStep,
    UnsavedApp,
};
use hushwisp_log::{log, Code, EResult, Ms};
use windows_sys::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};

use super::extras::Page;
use super::{
    lock, no_games, CoreThread, End, Phase, CONTENT_CHANGED, FORCE_QUIT, QUIT, QUIT_FOR_SETUP,
    RISK_LIMIT, RUN_CHANGED, SAVE_IS_SLOW, SAVE_NOT_SAFE,
};
use crate::hand_over;
use crate::play::{Deny, Leave, Machine, Said, Seen, View};
use crate::run_note::{NoteFile, Trouble};
use crate::spawn::Environment;

/// The machine wants short steps.
const BUSY_MS: u32 = 250;

/// What `fs-main` has to know at any moment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RunState {
    pub step: RunStep,
    /// As in `View`.
    pub stays: bool,
    /// A start is being taken back.
    pub stops: bool,
    /// Windows must not end the session without a question.
    pub blocks_end: bool,
    pub clock: RunClock,
}

/// When a core that does not answer may be cut off, after stock Steam has come.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunClock {
    /// There is no run. The limits of a plain takeover count.
    NoRun,
    /// There is one, and this thread has not heard of the takeover yet.
    Open,
    /// Not before the game has ended.
    Game,
    /// On the clock of `Shared::now`.
    At(u64),
}

impl RunState {
    pub const NONE: Self = Self {
        step: RunStep::Idle,
        stays: false,
        stops: false,
        blocks_end: false,
        clock: RunClock::NoRun,
    };
}

/// What the window was told last.
#[derive(Clone, PartialEq)]
struct Told {
    view: View,
    unsaved: Vec<UnsavedApp>,
}

pub struct Games {
    pub(super) machine: Machine,
    keep: NoteFile,
    /// Nothing is started in this process: the last one may have crashed in it.
    blocked: bool,
    /// The core ends. What it still reports begins nothing.
    off: bool,
    /// Only the account that is signed in has used Steam on this PC, at the last look.
    pub(super) own_account: bool,
    was_online: bool,
    told: Option<Told>,
    /// A window knows nothing yet.
    pub(super) is_due: bool,
    step_since: u64,
    awake: bool,
    /// The user has asked for a Quit while a save was on its way.
    wants_quit: bool,
    pub(super) page: Page,
    /// The game that stock Steam has to start once this core has gone.
    pub(super) errand: Option<u32>,
    pub(super) in_steam: bool,
    pub(super) is_mock: bool,
    #[cfg(feature = "attended")]
    pub(super) probe_goals: Option<hushwisp_core::Goals>,
    data: Option<PathBuf>,
    environment: Option<Environment>,
}

impl Games {
    pub fn new(mode: &Mode, data: Option<PathBuf>, environment: Option<Environment>) -> Self {
        let (keep, note) = NoteFile::open(data.clone());
        Self {
            machine: Machine::new(note, &keep),
            keep,
            blocked: false,
            off: false,
            own_account: false,
            was_online: false,
            told: None,
            is_due: false,
            step_since: 0,
            awake: false,
            wants_quit: false,
            page: Page::default(),
            errand: None,
            in_steam: hand_over::is_open(mode),
            is_mock: matches!(mode, Mode::Mock(_)),
            #[cfg(feature = "attended")]
            probe_goals: None,
            data,
            environment,
        }
    }

    pub fn block(&mut self) {
        self.blocked = true;
    }

    /// From the click to the end of the save.
    pub(super) fn is_open(&self) -> bool {
        self.machine.is_open()
    }

    fn is_syncing(&self) -> bool {
        self.machine.query() & 2 != 0
    }

    pub(super) fn has_run(&self) -> bool {
        self.is_open() || self.is_syncing()
    }

    fn unsaved(&self) -> Vec<UnsavedApp> {
        let bad = UnsavedApp {
            app: 0,
            why: PlayWhy::Disk,
            again: false,
            in_steam: false,
        };
        let bad = (self.machine.trouble() == Trouble::Bad).then_some(bad);
        let games = self
            .machine
            .note()
            .unsaved()
            .iter()
            .map(|entry| UnsavedApp {
                app: entry.app,
                why: entry.why,
                again: self.machine.can_try(entry.app),
                in_steam: self.in_steam,
            });
        // The game that runs is in the note, but nobody knows yet how it ends.
        let open = self.is_open().then(|| self.machine.view().app);
        let games = games.filter(|unsaved| Some(unsaved.app) != open);
        bad.into_iter().chain(games).take(33).collect()
    }
}

fn denial(deny: Deny) -> Denial {
    match deny {
        Deny::GamesRunning => Denial::GamesRunning,
        Deny::Saving => Denial::Saving,
        Deny::NotNow => Denial::NotNow,
    }
}

impl CoreThread {
    // --- In every step ---

    /// Directly after a step of the core and before anything else: the exit step has to go out in
    /// the step in which the end of the game was seen.
    pub(super) fn follow_run(&mut self, core: &mut dyn Core) {
        let events = core.play_events();
        if self.games.off || core.play().is_none() {
            return;
        }
        for event in &events {
            self.log_sync(*event);
        }
        let games = core.games_running().ok();
        self.mark_run();
        let seen = self.seen(core, &events, games);
        if let Some(play) = core.play() {
            let Games { machine, keep, .. } = &mut self.games;
            machine.tick(&seen, play, keep);
        }
        self.publish_run(games);
        if self.games.machine.holds_downloads() && self.content.queue.set_game(true) {
            self.hold(core);
        }
        self.show_run(core);
    }

    fn seen<'a>(
        &self,
        core: &mut dyn Core,
        events: &'a [PlayEvent],
        games: Option<u32>,
    ) -> Seen<'a> {
        let settled = matches!(self.phase, Phase::Wanted { .. } | Phase::Idle);
        // Only a start wants to know it.
        let asks = self.games.is_open();
        Seen {
            now: self.shared.now(),
            events,
            games,
            online: self.is_online(),
            window: lock(&self.shared.desk).is_open(),
            downloading: asks.then(|| core.downloading().ok()).flatten(),
            other_work: !settled || self.content.queue.uninstalling(),
            own_account: self.games.own_account,
        }
    }

    /// The mark stays as long as orders can go out, and a few seconds more. An exit step never waits
    /// for it, and the marks of others are left alone.
    fn mark_run(&mut self) {
        let step = self.games.machine.view().step;
        let works = self.games.has_run() && step != RunStep::Running;
        let now = Instant::now();
        match self.risk {
            Some((Risk::Play, _)) if works => self.risk = Some((Risk::Play, now)),
            Some((Risk::Play, since)) if now >= since + RISK_LIMIT => self.clear_risk(),
            None | Some((Risk::Content | Risk::Social, _)) if works && !self.brake.on_trial() => {
                self.set_risk(Risk::Play);
            }
            _ => {}
        }
    }

    fn log_sync(&self, event: PlayEvent) {
        let ms = Ms(self.shared.now().saturating_sub(self.games.step_since) as u32);
        if let PlayEvent::Synced { up, result, .. } = event {
            match up {
                false => log!(Info, "play.down", result = EResult(result), ms = ms),
                true => log!(Info, "play.up", result = EResult(result), ms = ms),
            }
        }
    }

    /// For `fs-main`, before it can hear of anything else that this thread does.
    fn publish_run(&mut self, games: Option<u32>) {
        let machine = &self.games.machine;
        let view = machine.view();
        let clock = if self.games.off || !self.games.has_run() {
            RunClock::NoRun
        } else if !machine.is_leaving() {
            RunClock::Open
        } else {
            machine.watchdog(games).map_or(RunClock::Game, RunClock::At)
        };
        let state = RunState {
            step: view.step,
            stays: view.stays,
            stops: machine.is_cancelled(),
            blocks_end: machine.blocks_session_end(),
            clock,
        };
        let query = machine.query().into();
        self.shared.play.store(query, SeqCst);
        let awake = machine.keeps_awake();
        let old = std::mem::replace(&mut *lock(&self.shared.run), state);
        if old != state {
            self.post(RUN_CHANGED);
        }
        if awake != self.games.awake {
            self.games.awake = awake;
            let more = if awake { ES_SYSTEM_REQUIRED } else { 0 };
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | more) };
        }
        let now = self.shared.now();
        if self.games.wants_quit && self.games.machine.may_leave_save(now) {
            self.games.wants_quit = false;
            self.post(SAVE_IS_SLOW);
        }
    }

    // --- For the window ---

    /// Everything about the run, if something of it has changed.
    fn show_run(&mut self, core: &mut dyn Core) {
        self.log_run();
        let told = Told {
            view: self.games.machine.view(),
            unsaved: self.games.unsaved(),
        };
        let old = self.games.told.as_ref();
        if old == Some(&told) && !self.games.is_due {
            return;
        }
        let is_new = |one: &UnsavedApp| {
            let known = |old: &Told| old.unsaved.iter().any(|known| known.app == one.app);
            one.app != 0 && old.is_some_and(|old| !known(old))
        };
        let is_open = lock(&self.shared.desk).is_open();
        if told.unsaved.iter().any(is_new) && !is_open {
            match *lock(&self.shared.end) {
                // The balloon would go with our icon.
                Some(_) => self.shared.not_told.store(true, SeqCst),
                None => self.post(SAVE_NOT_SAFE),
            }
        }
        self.games.page.is_due = true;
        self.games.is_due = false;
        if is_open {
            let mut clash = |app: u32, why: PlayWhy| {
                let play = core.play().filter(|_| why == PlayWhy::Conflict)?;
                let (here, cloud) = play.clash(app).ok().flatten()?;
                Some(PlayMsg::Clash { app, here, cloud })
            };
            let View { app, why, .. } = told.view;
            let mut out = vec![PlayMsg::Run {
                app,
                step: told.view.step,
                why,
                code: told.view.code,
                foreign: told.view.foreign,
                stays: told.view.stays,
            }];
            out.extend(clash(app, why));
            out.push(PlayMsg::Unsaved(told.unsaved.clone()));
            out.extend(
                told.unsaved
                    .iter()
                    .filter_map(|one| clash(one.app, one.why)),
            );
            lock(&self.shared.desk).post_run(out);
            self.post(CONTENT_CHANGED);
        }
        self.games.told = Some(told);
    }

    fn log_run(&mut self) {
        for said in self.games.machine.take_said() {
            let now = self.shared.now();
            match said {
                Said::Step(step) => {
                    let ms = Ms(now.saturating_sub(self.games.step_since) as u32);
                    self.games.step_since = now;
                    log!(Info, "play.step", step = Code(step.code()), ms = ms);
                }
                Said::Refused(why) => log!(Info, "play.refused", why = Code(why.code())),
                Said::End(why, code) => {
                    self.games.wants_quit = false;
                    let code = EResult(code.into());
                    log!(Info, "play.end", why = Code(why.code()), code = code);
                }
                Said::Lost => log!(Warn, "play.lost"),
            }
        }
    }

    // --- Once per round ---

    pub(super) fn run_ms(&self) -> u32 {
        let run = self.games.machine.tick_ms();
        let run = if run <= BUSY_MS { run } else { u32::MAX };
        #[cfg(feature = "attended")]
        let run = match &self.play_script {
            Some(script) => run.min(script.wait_ms()),
            None => run,
        };
        run.min(self.page_ms())
    }

    /// Whether an order waits that can be done now.
    pub(super) fn has_orders(&self) -> bool {
        lock(&self.shared.desk).has_orders() && self.may_answer()
    }

    pub(super) fn work_on_games(&mut self, core: &mut dyn Core) {
        // It only wakes us.
        self.take(super::PLAY);
        let online = self.is_online();
        if online != self.games.was_online {
            self.games.was_online = online;
            self.games.page.is_due = true;
            self.look_at_accounts();
        }
        if self.may_answer() {
            let order = lock(&self.shared.desk).next_order();
            if let Some((window, order)) = order {
                self.do_play_order(core, window, order);
            }
        }
        self.work_on_page(core);
        self.publish_run(core.games_running().ok());
        self.show_run(core);
    }

    /// Why a start would be refused now, whatever the rules for this game say.
    pub(super) fn start_hurdle(&mut self, core: &mut dyn Core, app: u32) -> PlayWhy {
        if self.games.blocked {
            return PlayWhy::Blocked;
        }
        let games = core.games_running().ok();
        let seen = self.seen(core, &[], games);
        self.games.machine.may_start(app, &seen)
    }

    /// Stock Steam can have been used with another account since the last look.
    fn look_at_accounts(&mut self) {
        let account = match &self.phase {
            // The lower half of a SteamID is the number of the account.
            Phase::Wanted { session, .. } => session.steam_id as u32,
            _ => 0,
        };
        let site = self.site.as_ref().ok();
        self.games.own_account =
            account != 0 && site.is_some_and(|site| is_only_account(site, &self.mode, account));
    }

    fn do_play_order(&mut self, core: &mut dyn Core, window: u32, order: PlayOrder) {
        let (request, app, why) = match order {
            PlayOrder::Start {
                request,
                app,
                option,
            } => (request, app, self.start_game(core, app, option)),
            PlayOrder::Act { request, app, what } => (request, app, self.act(core, app, what)),
            PlayOrder::SetText { request, app, text } => {
                (request, app, self.set_launch_text(core, app, &text))
            }
            PlayOrder::Accept {
                request,
                app,
                version,
                id,
            } => (request, app, self.accept_licence(core, app, &id, version)),
            PlayOrder::ReadLicence { app, id } => return self.read_licence(core, app, id),
            PlayOrder::See { what, app } => return self.see(core, what, app),
        };
        let answer = PlayMsg::Answer {
            request,
            app,
            why,
            code: 0,
        };
        self.games.page.is_due = true;
        lock(&self.shared.desk).answer(window, HostMsg::Play(answer));
        self.post(CONTENT_CHANGED);
    }

    fn start_game(&mut self, core: &mut dyn Core, app: u32, option: u32) -> PlayWhy {
        self.look_at_accounts();
        let games = core.games_running().ok();
        let seen = self.seen(core, &[], games);
        let Some(play) = core.play() else {
            return PlayWhy::Unsupported;
        };
        if self.games.blocked {
            return PlayWhy::Blocked;
        }
        // With the gate shut nothing begins at all. Everything else is checked step by step.
        match play.play_facts(app) {
            Ok(facts) if facts.why != PlayWhy::Gate => {}
            Ok(_) => return PlayWhy::Gate,
            Err(_) => return PlayWhy::Failed,
        }
        let Games { machine, keep, .. } = &mut self.games;
        machine.start(app, option, &seen, keep)
    }

    fn act(&mut self, core: &mut dyn Core, app: u32, what: RunAct) -> PlayWhy {
        let done = |done: bool| match done {
            true => PlayWhy::None,
            false => PlayWhy::Failed,
        };
        match what {
            RunAct::InSteam => return self.may_hand_over(core, app),
            RunAct::OpenFolder => return self.open_folder(core, app),
            RunAct::AlwaysOn | RunAct::AlwaysOff => {
                let Games { machine, keep, .. } = &mut self.games;
                return machine.set_always(app, what == RunAct::AlwaysOn, keep);
            }
            RunAct::Cancel => {
                let ours = self.games.machine.view().app == app;
                return done(ours && self.games.machine.cancel());
            }
            RunAct::SaveAgain if self.games.blocked => return PlayWhy::Blocked,
            _ => {}
        }
        self.look_at_accounts();
        let games = core.games_running().ok();
        let seen = self.seen(core, &[], games);
        let Some(play) = core.play() else {
            return PlayWhy::Unsupported;
        };
        let Games { machine, keep, .. } = &mut self.games;
        match what {
            RunAct::Stop => done(machine.stop(app, play)),
            RunAct::SaveAgain => machine.try_again(app, &seen, play),
            _ => machine.done_in_steam(app, play, keep),
        }
    }

    // --- Start in Steam ---

    /// Why **Start in Steam** is not possible for this game. Everything here only reads.
    pub(super) fn steam_hurdle(&mut self, core: &mut dyn Core, app: u32) -> PlayWhy {
        if !self.games.in_steam {
            return PlayWhy::Gate;
        }
        if self.games.has_run() || self.content.queue.uninstalling() {
            return PlayWhy::Busy;
        }
        if !core
            .app_state(app)
            .is_ok_and(|state| state & INSTALLED != 0)
        {
            return PlayWhy::NotInstalled;
        }
        if self.folder_is_missing(core, app) {
            return PlayWhy::Folder;
        }
        match no_games(core) {
            true => PlayWhy::None,
            false => PlayWhy::GameRuns,
        }
    }

    /// Stock Steam would take the folder for deleted, and delete in the cloud, too.
    fn folder_is_missing(&self, core: &mut dyn Core, app: u32) -> bool {
        let entry = self.games.machine.note().get(app);
        if entry.is_none_or(|entry| entry.why != PlayWhy::Folder) {
            return false;
        }
        let there = core.play().map(|play| play.folders_there(app));
        !matches!(there, Some(Ok(true)))
    }

    fn may_hand_over(&mut self, core: &mut dyn Core, app: u32) -> PlayWhy {
        let why = self.steam_hurdle(core, app);
        if why == PlayWhy::None {
            self.games.errand = Some(app);
        }
        why
    }

    /// The core ends as for a Quit. `do_errand` is the rest.
    pub(super) fn leave_for_steam(&mut self, core: Box<dyn Core>, watch: &mut ProcessWatch) {
        let end = End::Park(ParkReason::StockSteam, hand_over::NOT_ENDED);
        self.shared.set_errand();
        self.end_core(core, end, crate::content::Limits::QUIT, watch);
    }

    /// Starts stock Steam once no core of ours is loaded. `None` if nobody has asked for it.
    pub(super) fn do_errand(&mut self) -> Option<End> {
        let app = self.games.errand.take()?;
        // The end of the Windows session, or a user who does not want to wait.
        if self.take(FORCE_QUIT) {
            return None;
        }
        let Games {
            data, environment, ..
        } = &self.games;
        let code = hand_over::start(&self.site, data.as_deref(), environment.as_ref(), app);
        Some(End::Park(ParkReason::StockSteam, code))
    }

    /// The window while there is no core. What comes of a start of stock Steam, if there was one.
    pub(super) fn parked_round(&mut self) -> Option<End> {
        self.take(super::PLAY);
        if self.take(super::CONTENT) {
            self.hear();
        }
        let order = lock(&self.shared.desk).next_order();
        let mut end = None;
        if let Some((window, PlayOrder::Act { request, app, what })) = order {
            let state = self.shared.snapshot();
            let waits = state.state == CoreState::Parked && state.park != ParkReason::Welcome;
            let note = self.games.machine.note().get(app);
            let why = if what != RunAct::InSteam {
                PlayWhy::SignedOut
            } else if !self.games.in_steam {
                PlayWhy::Gate
            } else if note.is_some_and(|entry| entry.why == PlayWhy::Folder) {
                // Without a core nobody can look whether it is back.
                PlayWhy::Folder
            } else if !waits || app == 0 {
                PlayWhy::Busy
            } else {
                self.games.errand = Some(app);
                end = self.do_errand();
                PlayWhy::None
            };
            let answer = PlayMsg::Answer {
                request,
                app,
                why,
                code: 0,
            };
            lock(&self.shared.desk).answer(window, HostMsg::Play(answer));
            self.post(CONTENT_CHANGED);
        }
        if self.games.is_due {
            self.show_parked_run();
        }
        end
    }

    /// Without a core there are no times of a conflict.
    fn show_parked_run(&mut self) {
        self.games.is_due = false;
        let unsaved = self.games.unsaved();
        let run = PlayMsg::Run {
            app: 0,
            step: RunStep::Idle,
            why: PlayWhy::None,
            code: 0,
            foreign: false,
            stays: false,
        };
        lock(&self.shared.desk).post_run(vec![run, PlayMsg::Unsaved(unsaved)]);
        self.post(CONTENT_CHANGED);
    }

    // --- End ---

    /// Why the run does not allow a Quit or a sign-out. It cancels a start that is under way.
    pub(super) fn run_denies(&mut self, core: &mut dyn Core, setup: bool) -> Option<Denial> {
        let now = self.shared.now();
        self.games.machine.take_others(core.games_running().ok());
        let denied = self.games.machine.quit(now, setup).err();
        let saving = denied == Some(Deny::Saving);
        self.games.wants_quit |= saving && !setup && !self.games.machine.is_cancelled();
        denied.map(denial)
    }

    /// Whether an update of hushwisp would come in between.
    pub(super) fn run_blocks_update(&self) -> bool {
        self.games.has_run()
    }

    /// No job may touch this app now.
    pub(super) fn run_blocks(&self, act: Act, app: u32) -> bool {
        match act {
            Act::Uninstall => self.games.machine.blocks_uninstall(app),
            _ => self.games.machine.blocks_work(app),
        }
    }

    /// The user has signed out, or another account comes.
    pub(super) fn forget_run(&mut self) {
        let Games { machine, keep, .. } = &mut self.games;
        if !machine.signed_out(keep) {
            log!(Warn, "play.not_noted");
        }
        self.publish_run(None);
    }

    /// Stock Steam is there. A run that has started a game is still brought to its end.
    pub(super) fn run_is_taken_over(&mut self, core: &mut dyn Core) {
        let now = self.shared.now();
        self.games.machine.take_over(now);
        self.publish_run(core.games_running().ok());
    }

    /// The core is about to end. What is not finished stays in the note.
    pub(super) fn end_run(&mut self) {
        let old = self.games.unsaved();
        let Games { machine, keep, .. } = &mut self.games;
        machine.core_ends(keep);
        self.games.off = true;
        let is_new = |one: &UnsavedApp| !old.iter().any(|known| known.app == one.app);
        if self.games.unsaved().iter().any(is_new) && !lock(&self.shared.desk).is_open() {
            self.shared.not_told.store(true, SeqCst);
        }
        self.publish_run(None);
        self.log_run();
    }

    /// The Windows session ends. The game is asked to end before us, so this step can be the first one
    /// that sees its end, and there is no other one for the exit step.
    pub(super) fn session_ends(&mut self, core: &mut dyn Core) {
        let now = self.shared.now();
        self.games.machine.end_session(now);
        // Before the start of the game there is nothing to save, and no new order goes out.
        if self.games.machine.blocks_session_end() {
            let _ = self.step(core);
        }
    }

    /// Until the core may log off: after the game, and after its save.
    pub(super) fn wait_for_run(&mut self, core: &mut dyn Core) {
        let since = Instant::now();
        if !self.games.has_run() {
            return;
        }
        loop {
            if self.take(FORCE_QUIT) {
                self.session_ends(core);
            }
            let games = core.games_running().ok();
            let leave = self.games.machine.leave(self.shared.now(), games);
            if leave == Leave::Now || !self.games.has_run() {
                break;
            }
            let runs = leave == Leave::AfterGame;
            self.update(|s| s.games = u16::from(runs));
            self.wait(self.games.machine.tick_ms().min(self.idle_ms));
            let setup = self.take(QUIT_FOR_SETUP);
            if self.take(QUIT) || setup {
                match self.run_denies(core, setup) {
                    Some(why) => self.post_with(super::DENIED, why),
                    None => break,
                }
            }
            if self.step(core).is_err() {
                break;
            }
        }
        self.update(|s| s.games = 0);
        log!(Info, "play.waited", ms = super::ms_since(since));
    }
}

/// A bit of the install state.
const INSTALLED: u32 = 4;
