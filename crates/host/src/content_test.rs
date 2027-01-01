//! The live tests of downloads, as fixed scripts. Only with the feature `attended`.
//!
//! A script clicks where a user would click: its jobs go through the same queue, checks and calls.
//! The core crate refuses every app but the one test app meanwhile. The log gets yes or no, times,
//! Valve's codes and percentages, and rate and memory for the test app.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hushwisp_core::{Core, CoreError, Installed, Mode};
use hushwisp_ipc::{Act, Folder, Part, Step, LIMIT_OF_STEAM};
use hushwisp_log::{data_dir, log, Code, Count, EResult};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use super::{ms_since, to_ms, CoreAuth, CoreThread, FAST_MS, QUIT};
use crate::args::ContentTest;
use crate::content::{INSTALLED, REDIST, RUNNING, UPDATE_REQUIRED};
use crate::queue::Job;

/// Longest time that a stop may take, and that anything foreign may run.
const STOP_LIMIT: Duration = Duration::from_secs(5);
/// Until the saved sign-in must have worked.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(120);
/// After it, until the core must know the apps of the account.
const LIBRARY_LIMIT: Duration = Duration::from_secs(60);
/// Without any news about apps, so that it knows all of them.
const SETTLED: Duration = Duration::from_secs(5);
/// A measurement without a connection for longer than this says nothing.
const OFFLINE_LIMIT: Duration = Duration::from_secs(60);
/// For any single step. The largest test app needs 14 minutes at 5 Mbit/s.
const STEP_LIMIT: Duration = Duration::from_secs(30 * 60);
const LEAST_FREE: u64 = 10_000_000_000;
const SLICE: Duration = Duration::from_millis(8);
const SLOW_KBPS: u32 = 5_000;
const FAST_KBPS: u32 = 50_000;

const OUR_FILE: &str = "hushwisp-content-test.txt";
/// In the folder for our data: which app the tests have installed, and the speed limit of Steam.
const NOTE: &str = "content-test.txt";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Do {
    Tick(u32),
    Limit(u32),
    Click(Act),
    /// Until the core works on the job, or has done so.
    Active,
    Wait(Duration),
    /// As soon as there is something to stop.
    Pause,
    /// Until nothing downloads. This is what everything else depends on.
    Quiet,
    Resume,
    Percent(u8),
    /// Until the job has finished.
    End,
    LookAtInstall,
    PutFile,
    /// One that an earlier test has put.
    FindFile,
    LookForFile,
    Read,
    Measure(Duration),
    /// Somebody starts stock Steam now.
    WaitForSteam,
    Quit,
}

impl Do {
    fn code(self) -> &'static str {
        match self {
            Do::Tick(_) => "tick",
            Do::Limit(_) => "limit",
            Do::Click(act) => act.code(),
            Do::Active => "active",
            Do::Wait(_) => "wait",
            Do::Pause => "pause",
            Do::Quiet => "quiet",
            Do::Resume => "resume",
            Do::Percent(_) => "percent",
            Do::End => "end",
            Do::LookAtInstall => "look-at-install",
            Do::PutFile => "put-file",
            Do::FindFile => "find-file",
            Do::LookForFile => "look-for-file",
            Do::Read => "read",
            Do::Measure(_) => "measure",
            Do::WaitForSteam => "wait-for-steam",
            Do::Quit => "quit",
        }
    }
}

fn steps(test: ContentTest, short: bool) -> Vec<Do> {
    use Do::*;
    // A mock has nothing to measure.
    let time = |secs| Duration::from_secs(if short { 1 } else { secs });
    let round = |tick| {
        [
            Tick(tick),
            Limit(SLOW_KBPS),
            Click(Act::Install),
            Active,
            Wait(time(5)),
            Pause,
            Quiet,
            Limit(FAST_KBPS),
            Resume,
            End,
            LookAtInstall,
            Click(Act::Verify),
            End,
            Click(Act::Verify),
            Active,
            Pause,
            Quiet,
            Resume,
            End,
            PutFile,
            Click(Act::Uninstall),
            End,
            LookForFile,
        ]
    };
    let half = [
        Limit(SLOW_KBPS),
        Click(Act::Install),
        Percent(20),
        Pause,
        Quiet,
        Resume,
        Percent(50),
    ];
    match test {
        ContentTest::Read => vec![Read, Quit],
        ContentTest::Hold => vec![Measure(time(15 * 60)), Quit],
        ContentTest::Cycle => {
            let mut all = round(250).to_vec();
            all.extend(round(1100));
            all.extend([Limit(LIMIT_OF_STEAM), Measure(time(5 * 60)), Quit]);
            all
        }
        ContentTest::Stop => [&half[..], &[Quit]].concat(),
        ContentTest::Takeover => [&half[..], &[WaitForSteam, Quit]].concat(),
        // The rest is decided when the state is known. A `Quit` in front would end it before that.
        ContentTest::Clean => vec![Wait(Duration::ZERO), Quit],
    }
}

/// To get rid of the test app in this state.
fn clean_steps(state: u32) -> Vec<Do> {
    let mut steps = Vec::new();
    if state > 1 {
        // The core deletes only what is complete.
        if state & INSTALLED == 0 || state & UPDATE_REQUIRED != 0 {
            steps.extend([Do::Click(Act::Update), Do::End]);
        }
        steps.extend([
            Do::FindFile,
            Do::Click(Act::Uninstall),
            Do::End,
            Do::LookForFile,
        ]);
    }
    steps.push(Do::Quit);
    steps
}

pub struct Script {
    test: ContentTest,
    steps: VecDeque<Do>,
    born: Instant,
    /// When the current step began.
    since: Instant,
    started: bool,
    /// Signed in for the first time.
    online: Option<Instant>,
    /// Since when there is no connection.
    offline: Option<Instant>,
    /// The last news about apps, and how long there must be none.
    moved: Instant,
    settled: Duration,
    /// Why it ends early.
    stopped: Option<&'static str>,
    asked_to_quit: Option<Instant>,
    app: Option<u32>,
    folders: Vec<Folder>,
    before: Option<Installed>,
    /// Left to look at, for `Read`.
    owned: Option<Vec<u32>>,
    /// Folder of the test app while it is installed.
    dir: Option<PathBuf>,
    file_put: bool,
    /// Rates of the current download, for the average.
    rates: (u64, u32),
    /// Since when something runs that is not ours.
    stray: Option<Instant>,
    usage: Option<Usage>,
    note: Option<PathBuf>,
}

/// What this process has used so far.
struct Usage {
    at: Instant,
    /// In 100 ns.
    cpu: u64,
    wakes: u32,
}

impl Usage {
    fn now(wakes: u32) -> Self {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
        let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Self {
            at: Instant::now(),
            cpu: ticks(kernel) + ticks(user),
            wakes: wakes.wrapping_add(crate::app::wakes()),
        }
    }
}

/// Private bytes now, and the most so far, in KB.
fn memory_kb() -> (u32, u32) {
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let to = (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>();
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), to, size) };
    let kb = |bytes: usize| (bytes / 1024) as u32;
    (kb(memory.PrivateUsage), kb(memory.PeakPagefileUsage))
}

impl Script {
    pub fn new(test: ContentTest, mode: &Mode) -> Self {
        let short = matches!(mode, Mode::Mock(_));
        let now = Instant::now();
        Self {
            test,
            steps: steps(test, short).into(),
            born: now,
            since: now,
            started: false,
            online: None,
            offline: None,
            moved: now,
            settled: match short {
                true => Duration::from_secs(1),
                false => SETTLED,
            },
            stopped: None,
            asked_to_quit: None,
            app: None,
            folders: Vec::new(),
            before: None,
            owned: None,
            dir: None,
            file_put: false,
            rates: (0, 0),
            stray: None,
            usage: None,
            note: data_dir(mode.instance().as_deref()).map(|dir| dir.join(NOTE)),
        }
    }

    /// How soon it has to look again.
    pub fn wait_ms(&self) -> u32 {
        match self.steps.front() {
            Some(Do::Read) if self.started => 0,
            Some(Do::Quiet | Do::Active | Do::Pause) => FAST_MS,
            _ => u32::MAX,
        }
    }

    fn read_note(&self) -> Option<(u32, i32)> {
        let text = fs::read_to_string(self.note.as_ref()?).ok()?;
        let (app, limit) = text.trim().split_once(' ')?;
        Some((app.parse().ok()?, limit.parse().ok()?))
    }

    fn write_note(&self, app: u32, limit: i32) -> bool {
        let Some(path) = &self.note else {
            return false;
        };
        let folder = path.parent().map_or(Ok(()), fs::create_dir_all);
        folder.is_ok() && fs::write(path, format!("{app} {limit}")).is_ok()
    }

    fn quit(&mut self, why: &'static str) {
        log!(Warn, "probe.content.stopped", why = Code(why));
        self.steps = [Do::Quit].into();
        self.stopped = Some(why);
    }

    /// After the core is closed. Stock Steam must not have started again by then.
    pub fn finish(&mut self) {
        let Some(before) = &self.before else {
            return;
        };
        let changes = before.compare(&Installed::read(&self.folders), self.app);
        log!(
            Info,
            "probe.content.changes",
            readable = changes.readable,
            others_same = changes.others_same,
            others_added = changes.others_added,
            update_required = changes.update_required,
            started = changes.started,
            other_state = changes.other_state,
            folders_same = changes.folders_same,
            redist_same = changes.redist_same,
            test_app = changes.test_app
        );
        // The script has ended while the core still uninstalled.
        if !changes.test_app {
            self.look_for_file();
        }
        // Without this note `clean` does nothing, so it stays as long as its app is there.
        let noted = self.app.is_some() && self.read_note().map(|(app, _)| app) == self.app;
        if changes.readable && !changes.test_app && noted {
            let _ = self.note.as_ref().map(fs::remove_file);
        }
    }
}

impl Script {
    /// After the uninstall: is our file still there? It is removed either way. `None` without one.
    fn look_for_file(&mut self) -> Option<bool> {
        let put = std::mem::take(&mut self.file_put);
        let dir = self.dir.take().filter(|_| put)?;
        let kept = dir.join(OUR_FILE).is_file();
        log!(Info, "probe.content.file", kept = kept);
        let _ = fs::remove_file(dir.join(OUR_FILE));
        // Fails if anything else is left in there, and that is intended.
        let _ = fs::remove_dir(&dir);
        Some(kept)
    }
}

impl CoreThread {
    pub(super) fn follow_script(&mut self, core: &mut dyn Core) {
        // Taken out, so that both can be used at once.
        let Some(mut script) = self.content.script.take() else {
            return;
        };
        let before = script.stopped;
        if let Err(error) = self.play(core, &mut script) {
            self.give_up(core, error);
            script.quit("error");
        }
        // Its job stops at once: the end can take a while, for example until a game is closed.
        let deletes = self.content.queue.uninstalling();
        if script.stopped != before && self.brake.is_on() && !deletes {
            self.content.queue.pause();
            self.hold(core);
        }
        self.content.script = Some(script);
    }

    fn play(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        let quits = script.steps.front() == Some(&Do::Quit);
        // Never a new sign-in.
        let refused = matches!(self.shared.auth(), CoreAuth::Out(..) | CoreAuth::Held(..));
        if !script.started && !quits {
            // The second one is for a connection that was there and does not come back.
            let age = script.born.elapsed();
            let late = age > SIGN_IN_LIMIT + LIBRARY_LIMIT
                || script.online.is_none() && age > SIGN_IN_LIMIT;
            if refused || late {
                script.quit("sign-in");
            } else if self.content.off {
                script.quit("blocked");
            } else if self.is_online() && self.is_free() && knows_library(core, script)? {
                script.started = true;
                self.start_script(core, script)?;
                script.since = Instant::now();
            }
            return Ok(());
        }
        if !quits {
            script.offline = match self.is_online() {
                true => None,
                false => script.offline.or_else(|| Some(Instant::now())),
            };
            let lost = |since: Instant| since.elapsed() > OFFLINE_LIMIT;
            let measures = matches!(script.steps.front(), Some(Do::Measure(_)));
            if refused {
                script.quit("sign-in");
            } else if self.content.off {
                script.quit("blocked");
            } else if self.is_stray(script) {
                script.quit("stray");
            } else if measures && script.offline.is_some_and(lost) {
                script.quit("offline");
            } else if script.since.elapsed() > STEP_LIMIT && !measures {
                script.quit("too-long");
            }
        }
        // Several short ones may follow each other in one round.
        while let Some(&step) = script.steps.front() {
            if !self.play_step(core, script, step)? {
                break;
            }
            log!(
                Info,
                "probe.content.step",
                step = Code(step.code()),
                ms = ms_since(script.since)
            );
            // Unless it has stopped the script.
            if script.steps.front() == Some(&step) {
                script.steps.pop_front();
            }
            script.since = Instant::now();
        }
        Ok(())
    }

    /// Something that nobody asked for runs for too long. Without a job that is everything: what
    /// our own one has left has the same time to stop.
    fn is_stray(&self, script: &mut Script) -> bool {
        let job = self.content.queue.loading().is_some();
        let ours = |app: u32| app == 0 || (job && (Some(app) == script.app || app == REDIST));
        if self.brake.app().is_some_and(ours) {
            script.stray = None;
        }
        let since = match self.brake.app().is_some_and(ours) {
            true => return false,
            false => *script.stray.get_or_insert_with(Instant::now),
        };
        since.elapsed() > STOP_LIMIT
    }

    fn start_script(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        core.folders(&mut script.folders)?;
        let before = Installed::read(&script.folders);
        let limit = core.stored_limit()?.unwrap_or(-1);
        let note = script.read_note();
        if let Some((_, old)) = note {
            log!(
                Info,
                "probe.content.limit",
                same_in_new_process = old == limit
            );
        }
        script.usage = Some(Usage::now(self.wakes()));
        let installs = match script.test {
            ContentTest::Read | ContentTest::Hold => {
                let found = core.find_test_app()?.is_some();
                log!(
                    Info,
                    "probe.content.start",
                    test_app = found,
                    idle = before.is_idle(None)
                );
                script.before = Some(before);
                return Ok(());
            }
            ContentTest::Clean => false,
            _ => true,
        };
        // Our note about that app would be lost, and with it the right to remove the app.
        let left = |app| !core.app_state(app).is_ok_and(|state| state <= 1);
        if installs && note.map(|(app, _)| app).is_some_and(left) {
            script.quit("clean-first");
            return Ok(());
        }
        script.app = match installs {
            true => core.find_test_app()?,
            // Never one that the owner has installed himself.
            false => note.map(|(app, _)| app),
        };
        // Only with a note of ours may it be there already.
        let accepted = script.app.is_some() && core.content_test(script.app, !installs)?;
        let Some(app) = script.app.filter(|_| accepted) else {
            script.quit("no-test-app");
            return Ok(());
        };
        let idle = before.is_idle(Some(app));
        let room = script
            .folders
            .iter()
            .any(|f| f.usable && f.free >= LEAST_FREE);
        log!(
            Info,
            "probe.content.start",
            test_app = true,
            idle = idle,
            room = room
        );
        script.before = Some(before);
        if !(idle && room) && has_folders(core) {
            script.quit("not-idle");
            return Ok(());
        }
        if installs {
            if !script.write_note(app, limit) {
                script.quit("note");
            }
            return Ok(());
        }
        script.steps = clean_steps(core.app_state(app)?).into();
        Ok(())
    }

    fn wakes(&self) -> u32 {
        self.shared.wakes.load(super::SeqCst)
    }

    /// True if the step is over.
    fn play_step(
        &mut self,
        core: &mut dyn Core,
        script: &mut Script,
        step: Do,
    ) -> Result<bool, CoreError> {
        let app = script.app.unwrap_or(0);
        Ok(match step {
            Do::Tick(ms) => {
                self.content.job_ms = ms;
                true
            }
            Do::Limit(kbps) => {
                let change = crate::desk::Change {
                    request: 0,
                    act: Act::Limit,
                    app: 0,
                    arg: kbps,
                };
                if self.change(core, &change)?.is_err() {
                    script.quit("limit");
                }
                true
            }
            Do::Click(act) => {
                script.rates = (0, 0);
                // All others switch downloads on, for every app.
                if act != Act::Uninstall {
                    if let Some(why) = others_moved(core, script) {
                        script.quit(why);
                        return Ok(true);
                    }
                }
                match self.test_job(core, script, act)? {
                    Some(job) => self.content.queue.add(job),
                    None => script.quit("no-job"),
                }
                true
            }
            Do::Active => {
                let state = core.app_state(app)?;
                let works = self.brake.app() == Some(app) || state & RUNNING != 0;
                works || self.test_job_ended().is_some()
            }
            Do::Wait(time) => script.since.elapsed() >= time,
            Do::Pause => {
                let running = self.brake.app().is_some_and(|a| a == app || a == REDIST);
                let works = self.content.queue.loading() == Some(app)
                    && (running || core.app_state(app)? & RUNNING != 0);
                let end = self.test_job_ended();
                if !works && end.is_none() {
                    return Ok(false);
                }
                log!(Info, "probe.content.pause", at_work = end.is_none());
                match (end, self.content.queue.last()) {
                    (None, _) => {
                        self.content.queue.pause();
                        self.hold(core);
                    }
                    // Nothing goes on before a stop was seen to work.
                    (Some(end), Some((_, Act::Install))) => {
                        log_end(end);
                        script.quit("ended-early");
                    }
                    // A check of a small app can be over by now.
                    _ => {}
                }
                true
            }
            Do::Quiet => {
                let quiet = self.brake.app() == Some(0) && !self.last_job_works(core);
                if !quiet && script.since.elapsed() > STOP_LIMIT {
                    script.quit("not-quiet");
                }
                quiet
            }
            Do::Resume => {
                self.content.queue.resume();
                true
            }
            Do::Percent(want) => {
                if let Some(end) = self.test_job_ended() {
                    log_end(end);
                    script.quit("ended-early");
                    return Ok(true);
                }
                core.progress(app, Act::Install)?.is_some_and(|p| {
                    let part = u128::from(p.done) * 100 / u128::from(p.total.max(1));
                    p.part == Part::Finish || part >= want.into()
                })
            }
            Do::End => {
                let rate = core.rate()?;
                if rate > 0 {
                    script.rates.0 += u64::from(rate);
                    script.rates.1 += 1;
                }
                let Some(end) = self.test_job_ended() else {
                    return Ok(false);
                };
                log_end(end);
                if let Some(average) = script.rates.0.checked_div(script.rates.1.into()) {
                    let kb = Count((average / 1000) as u32);
                    log!(Info, "probe.content.rate", kb_per_s = kb);
                }
                if end.0 != Step::Finished {
                    script.quit("failed");
                }
                true
            }
            Do::LookAtInstall => {
                let facts = core.facts(app)?;
                let dir = PathBuf::from(&facts.path);
                log!(
                    Info,
                    "probe.content.installed",
                    by_state = facts.state & INSTALLED != 0,
                    on_disk = !facts.path.is_empty() && dir.is_dir(),
                    needed_pct = Count(self.content.needed_pct(facts.on_disk))
                );
                // It can have been there before, left by an older install of the same app.
                if let Some(before) = script.before.as_mut().filter(|_| is_game_folder(&dir)) {
                    before.forget_folder(&dir);
                }
                true
            }
            Do::PutFile => {
                script.dir = Some(PathBuf::from(core.facts(app)?.path));
                let dir = script.dir.as_deref().filter(|dir| is_game_folder(dir));
                script.file_put = dir.is_some_and(|dir| {
                    let mut new = fs::OpenOptions::new();
                    new.write(true)
                        .create_new(true)
                        .open(dir.join(OUR_FILE))
                        .is_ok()
                });
                log!(Info, "probe.content.file", put = script.file_put);
                // Without it the uninstall would prove nothing.
                if !script.file_put && has_folders(core) {
                    script.quit("file");
                }
                true
            }
            Do::FindFile => {
                let dir = PathBuf::from(core.facts(app)?.path);
                script.file_put = is_game_folder(&dir) && dir.join(OUR_FILE).is_file();
                script.dir = Some(dir);
                log!(Info, "probe.content.file", found = script.file_put);
                true
            }
            Do::LookForFile => {
                if script.look_for_file() == Some(false) {
                    script.quit("file-gone");
                }
                true
            }
            Do::Read => {
                if script.owned.is_none() {
                    let mut ids = Vec::new();
                    core.owned(&mut ids)?;
                    if ids.is_empty() {
                        script.quit("library");
                        return Ok(true);
                    }
                    script.owned = Some(ids);
                }
                let start = Instant::now();
                while let Some(id) = script.owned.as_mut().and_then(Vec::pop) {
                    core.read_content(id)?;
                    if start.elapsed() >= SLICE {
                        return Ok(false);
                    }
                }
                crate::probe::write(core, "content", None);
                true
            }
            Do::Measure(time) => {
                let start = script.usage.get_or_insert_with(|| Usage::now(self.wakes()));
                if script.since > start.at {
                    *start = Usage::now(self.wakes());
                    script.since = start.at;
                }
                let took = start.at.elapsed();
                if took < time {
                    return Ok(false);
                }
                let now = Usage::now(self.wakes());
                let ms = took.as_millis().max(1) as u64;
                // Of one core: 100 ns per ms are 0.01%.
                let cpu = (now.cpu - start.cpu) * 10 / ms;
                let wakes = u64::from(now.wakes.wrapping_sub(start.wakes)) * 100_000 / ms;
                let (private, peak) = memory_kb();
                log!(
                    Info,
                    "probe.content.usage",
                    ms = to_ms(took),
                    cpu_thousandths_pct = Count(cpu as u32),
                    wakes_per_100_s = Count(wakes as u32),
                    private_kb = Count(private),
                    peak_kb = Count(peak),
                    held = self.brake.held()
                );
                true
            }
            // The takeover ends this run. A download that is over has nothing to test any more.
            Do::WaitForSteam => self.test_job_ended().is_some(),
            Do::Quit => {
                let again = Duration::from_secs(5);
                if script.asked_to_quit.is_none_or(|at| at.elapsed() > again) {
                    script.asked_to_quit = Some(Instant::now());
                    self.bits |= QUIT;
                }
                false
            }
        })
    }

    fn test_job(
        &mut self,
        core: &mut dyn Core,
        script: &Script,
        act: Act,
    ) -> Result<Option<Job>, CoreError> {
        let Some(app) = script.app else {
            return Ok(None);
        };
        let facts = core.facts(app)?;
        Ok(match act {
            Act::Install => {
                self.content.test_size = facts.needed;
                let mut folders = Vec::new();
                core.folders(&mut folders)?;
                let usable = folders.into_iter().filter(|folder| folder.usable);
                let best = usable.max_by_key(|folder| folder.free);
                best.map(|folder| Job::new(act, app, folder.index, folder.path))
            }
            Act::Uninstall => Some(Job::new(act, app, 0, facts.path)),
            _ => Some(Job::new(act, app, 0, String::new())),
        })
    }

    /// How the job of the test app ended. `None` as long as there is one.
    fn test_job_ended(&self) -> Option<(Step, &'static str, u8)> {
        let entries = self.content.queue.entries();
        let job = entries.first()?;
        let over = matches!(job.step, Step::Finished | Step::Failed);
        over.then(|| (job.step, job.why.code(), job.code))
    }
}

impl super::Content {
    /// After every step of the core.
    pub(super) fn stepped(&mut self, took: Duration, seen: &super::Seen) {
        if self.queue.uninstalling() {
            self.longest_step = self.longest_step.max(took);
        }
        let news = seen.library_changed || seen.downloads.arrived || !seen.apps.is_empty();
        if let Some(script) = self.script.as_mut().filter(|_| news) {
            script.moved = Instant::now();
        }
    }

    /// What an install said that it needs, in percent of what it takes.
    fn needed_pct(&self, on_disk: u64) -> u32 {
        let pct = u128::from(self.test_size) * 100 / u128::from(on_disk.max(1));
        pct.try_into().unwrap_or(u32::MAX)
    }
}

/// A mock has no folders on the disk that could be read.
fn has_folders(core: &dyn Core) -> bool {
    core.signature_ms().is_some()
}

/// Right after a sign-in the core may not know the apps of the account, or only some of them.
fn knows_library(core: &mut dyn Core, script: &mut Script) -> Result<bool, CoreError> {
    let online = *script.online.get_or_insert_with(Instant::now);
    if script.moved.elapsed() >= script.settled {
        let mut ids = Vec::new();
        core.owned(&mut ids)?;
        if !ids.is_empty() {
            return Ok(true);
        }
    }
    if online.elapsed() > LIBRARY_LIMIT {
        script.quit("library");
    }
    Ok(false)
}

/// Why no order may be given that switches downloads on. An earlier one can have made the core look
/// for updates of other apps.
fn others_moved(core: &dyn Core, script: &Script) -> Option<&'static str> {
    let before = script.before.as_ref().filter(|_| has_folders(core))?;
    let now = Installed::read(&script.folders);
    let changes = before.compare(&now, script.app);
    if !(changes.readable && changes.others_same && changes.folders_same) {
        return Some("others-changed");
    }
    (!now.is_idle(script.app)).then_some("not-idle")
}

fn log_end((step, why, code): (Step, &'static str, u8)) {
    log!(
        Info,
        "probe.content.end",
        step = Code(step.code()),
        why = Code(why),
        code = EResult(code.into())
    );
}

/// Where a game may lie. Our file goes nowhere else.
fn is_game_folder(dir: &Path) -> bool {
    let parent = dir.parent().and_then(Path::file_name);
    dir.is_absolute()
        && dir.is_dir()
        && parent.is_some_and(|name| name.eq_ignore_ascii_case("common"))
}

#[cfg(test)]
mod tests {
    use super::super::tests::Rig;
    use super::*;
    use hushwisp_core::CoreEvent;
    use hushwisp_ipc::{Logon, Reach};

    #[test]
    fn scripts_stop_before_they_go_on_and_leave_nothing() {
        for short in [false, true] {
            let cycle = steps(ContentTest::Cycle, short);
            let at = |step| cycle.iter().position(|s| *s == step).unwrap();
            // The slow limit first, and the first stop before anything faster.
            assert!(at(Do::Limit(SLOW_KBPS)) < at(Do::Click(Act::Install)));
            assert!(at(Do::Quiet) < at(Do::Limit(FAST_KBPS)));
            assert!(at(Do::PutFile) < at(Do::Click(Act::Uninstall)));
            let count = |step| cycle.iter().filter(|s| **s == step).count();
            assert_eq!(count(Do::Click(Act::Install)), 2);
            assert_eq!(count(Do::Click(Act::Uninstall)), 2);
            for test in [
                ContentTest::Read,
                ContentTest::Hold,
                ContentTest::Cycle,
                ContentTest::Stop,
                ContentTest::Takeover,
                ContentTest::Clean,
            ] {
                assert_eq!(steps(test, short).last(), Some(&Do::Quit));
                assert_ne!(steps(test, short).first(), Some(&Do::Quit), "never begins");
            }
        }
        for test in [ContentTest::Read, ContentTest::Hold] {
            let changes = |s: &Do| matches!(s, Do::Click(_) | Do::Limit(_) | Do::PutFile);
            assert!(!steps(test, false).iter().any(changes));
        }
    }

    #[test]
    fn cleaning_up() {
        let update = [Do::Click(Act::Update), Do::End];
        let uninstall = [
            Do::FindFile,
            Do::Click(Act::Uninstall),
            Do::End,
            Do::LookForFile,
            Do::Quit,
        ];
        for state in [0, 1] {
            assert_eq!(clean_steps(state), [Do::Quit]);
        }
        assert_eq!(clean_steps(4), uninstall);
        for state in [0x402, 6, 0x406] {
            assert_eq!(clean_steps(state), [&update[..], &uninstall].concat());
        }
    }

    const TEST: u32 = 480;
    const OTHER: &str = "steamapps/appmanifest_10.acf";

    /// Signed in, with a library folder that holds one other game, and a core that knows the apps.
    fn rig(name: &str, test: ContentTest) -> Rig {
        let mut rig = Rig::signed_in_with(&format!("script-{name}"), Reach::Change);
        let root = rig.folder.join("lib");
        fs::create_dir_all(root.join("steamapps/common/T")).unwrap();
        let acf = r#""AppState" { "appid" "10" "StateFlags" "4" "installdir" "G" "buildid" "3"
            "InstalledDepots" { "1" { "manifest" "5" } } }"#;
        fs::write(root.join(OTHER), acf).unwrap();
        rig.core.path = Box::leak(
            root.join(r"steamapps\common\T")
                .to_str()
                .unwrap()
                .to_owned()
                .into_boxed_str(),
        );
        rig.core.folders = vec![Folder {
            index: 0,
            usable: true,
            free: 2 * LEAST_FREE,
            total: 3 * LEAST_FREE,
            path: root.to_str().unwrap().to_owned(),
        }];
        rig.core.signature = Some(1);
        rig.core.owned = vec![10, TEST];
        rig.core.test_app = Some(TEST);
        rig.core.state = Ok(1);
        let spec = hushwisp_core::MockSpec::parse("id=script").unwrap();
        let mut script = Script::new(test, &Mode::Mock(spec));
        script.note = Some(rig.folder.join(NOTE));
        script.settled = Duration::ZERO;
        rig.thread.content.script = Some(script);
        rig
    }

    fn script(rig: &mut Rig) -> &mut Script {
        rig.thread.content.script.as_mut().unwrap()
    }

    fn long_ago() -> Instant {
        Instant::now().checked_sub(OFFLINE_LIMIT * 2).unwrap()
    }

    /// Goes on with these steps, as if everything before them were over.
    fn go_on(rig: &mut Rig, steps: &[Do]) {
        let script = script(rig);
        assert!(script.started && script.stopped.is_none());
        script.steps = steps.iter().copied().collect();
        script.since = Instant::now();
    }

    /// The core works on this job of the test app.
    fn job(rig: &mut Rig, act: Act) {
        let path = match act {
            Act::Install => rig.core.folders[0].path.clone(),
            _ => rig.core.path.to_owned(),
        };
        rig.thread.content.queue.add(Job::new(act, TEST, 0, path));
        rig.core.state = Ok(if act == Act::Uninstall { 0x804 } else { 0x502 });
        rig.tick(vec![]);
        assert_eq!(rig.thread.content.queue.running(), Some((TEST, act)));
    }

    #[test]
    fn begins_when_the_core_knows_the_apps() {
        let mut rig = rig("early", ContentTest::Cycle);
        rig.core.owned.clear();
        rig.core.test_app = None;
        rig.tick(vec![]);
        assert!(!script(&mut rig).started && script(&mut rig).stopped.is_none());
        // Some are there, and more are on their way.
        rig.core.owned = vec![10];
        script(&mut rig).settled = Duration::from_secs(5);
        script(&mut rig).moved = long_ago();
        rig.tick(vec![CoreEvent::LibraryChanged]);
        assert!(!script(&mut rig).started);
        rig.core.test_app = Some(TEST);
        script(&mut rig).moved = long_ago();
        rig.tick(vec![]);
        assert!(script(&mut rig).started && script(&mut rig).stopped.is_none());

        for test in [ContentTest::Read, ContentTest::Clean] {
            let mut rig = self::rig(&format!("never-{test:?}"), test);
            rig.core.owned.clear();
            rig.tick(vec![]);
            script(&mut rig).online = Some(long_ago());
            rig.tick(vec![]);
            assert_eq!(script(&mut rig).stopped, Some("library"));
        }
        let mut rig = self::rig("gone", ContentTest::Read);
        script(&mut rig).started = true;
        rig.core.owned.clear();
        rig.tick(vec![]);
        assert_eq!(script(&mut rig).stopped, Some("library"));
    }

    #[test]
    fn a_connection_that_does_not_come_back_ends_the_wait() {
        let mut rig = rig("no-return", ContentTest::Hold);
        script(&mut rig).settled = Duration::from_secs(3600);
        rig.tick(vec![]);
        assert!(script(&mut rig).online.is_some() && script(&mut rig).stopped.is_none());
        rig.tick(vec![CoreEvent::Logon(Logon::Connecting)]);
        script(&mut rig).born = Instant::now()
            .checked_sub(SIGN_IN_LIMIT + LIBRARY_LIMIT * 2)
            .unwrap();
        rig.tick(vec![]);
        assert_eq!(script(&mut rig).stopped, Some("sign-in"));
    }

    #[test]
    fn our_file_is_removed_even_after_an_early_end() {
        let mut rig = rig("early-end", ContentTest::Cycle);
        rig.tick(vec![]);
        let dir = rig.folder.join("lib/steamapps/common/T");
        fs::write(dir.join(OUR_FILE), "").unwrap();
        let script = script(&mut rig);
        (script.dir, script.file_put) = (Some(dir.clone()), true);
        script.quit("sign-in");
        script.finish();
        assert!(!dir.exists());
    }

    #[test]
    fn an_old_folder_of_the_test_app_is_no_other_app() {
        let mut rig = rig("old-folder", ContentTest::Cycle);
        rig.tick(vec![]);
        go_on(&mut rig, &[Do::LookAtInstall, Do::Wait(Duration::MAX)]);
        rig.tick(vec![]);
        std::thread::sleep(Duration::from_millis(20));
        fs::write(rig.folder.join("lib/steamapps/common/T/new"), "").unwrap();
        let script = rig.thread.content.script.as_ref().unwrap();
        assert_eq!(others_moved(&rig.core, script), None);
    }

    #[test]
    fn the_note_about_another_test_app_is_kept() {
        for (state, off, why) in [
            (Ok(4), false, Some("clean-first")),
            (Ok(0x402), false, Some("clean-first")),
            (
                Err(CoreError::Os { op: "x", code: 1 }),
                false,
                Some("clean-first"),
            ),
            (Ok(1), true, Some("blocked")),
            (Ok(1), false, None),
        ] {
            let mut rig = rig("note", ContentTest::Cycle);
            let note = rig.folder.join(NOTE);
            fs::write(&note, "1007 0").unwrap();
            rig.core.state = state;
            rig.thread.content.off = off;
            rig.tick(vec![]);
            assert_eq!(script(&mut rig).stopped, why);
            script(&mut rig).finish();
            let left = fs::read_to_string(&note).ok();
            let kept = why.map(|_| "1007 0".to_owned());
            assert_eq!(left, kept, "{why:?}");
        }
        // It names another app than the one that is gone.
        let mut rig = rig("note", ContentTest::Cycle);
        rig.tick(vec![]);
        fs::write(rig.folder.join(NOTE), "1007 0").unwrap();
        script(&mut rig).finish();
        assert!(rig.folder.join(NOTE).exists());
    }

    #[test]
    fn no_second_round_after_a_change_of_another_app() {
        for (from, to, why) in [
            (
                r#""StateFlags" "4""#,
                r#""StateFlags" "6""#,
                Some("not-idle"),
            ),
            (
                r#""buildid" "3""#,
                r#""buildid" "4""#,
                Some("others-changed"),
            ),
            (r#""appid""#, "", Some("others-changed")),
            ("", "", None),
        ] {
            for act in [Act::Install, Act::Verify, Act::Update] {
                let mut rig = rig("round", ContentTest::Cycle);
                rig.tick(vec![]);
                let acf = rig.folder.join("lib").join(OTHER);
                let text = fs::read_to_string(&acf).unwrap().replacen(from, to, 1);
                fs::write(&acf, text).unwrap();
                rig.thread.content.queue.clear();
                rig.core.orders.clear();
                go_on(&mut rig, &[Do::Click(act), Do::Active]);
                rig.tick(vec![]);
                rig.tick(vec![]);
                assert_eq!(script(&mut rig).stopped, why);
                assert_eq!(rig.core.orders.is_empty(), why.is_some());
            }
        }
    }

    #[test]
    fn a_lost_sign_in_ends_every_script() {
        for step in [Do::Measure(OFFLINE_LIMIT), Do::End, Do::Percent(50)] {
            let mut rig = rig("kick", ContentTest::Hold);
            rig.tick(vec![]);
            go_on(&mut rig, &[step]);
            rig.tick(vec![CoreEvent::Disconnected(6)]);
            assert_eq!(script(&mut rig).stopped, Some("sign-in"));
        }
        // It comes back by itself, but nothing was measured meanwhile.
        for (step, why) in [
            (Do::Measure(OFFLINE_LIMIT), Some("offline")),
            (Do::End, None),
        ] {
            let mut rig = rig("offline", ContentTest::Hold);
            rig.tick(vec![]);
            go_on(&mut rig, &[step]);
            rig.tick(vec![CoreEvent::Logon(Logon::Connecting)]);
            assert_eq!(script(&mut rig).stopped, None);
            script(&mut rig).offline = Some(long_ago());
            rig.tick(vec![]);
            assert_eq!(script(&mut rig).stopped, why);
        }
    }

    #[test]
    fn without_a_job_everything_is_a_stranger() {
        for (with_job, app, stray) in [
            (false, 0, false),
            (false, 7, true),
            (false, REDIST, true),
            (false, TEST, true),
            (true, REDIST, false),
            (true, TEST, false),
            (true, 7, true),
        ] {
            let mut rig = rig("stray", ContentTest::Cycle);
            rig.tick(vec![]);
            go_on(&mut rig, &[Do::End]);
            if with_job {
                job(&mut rig, Act::Install);
            }
            rig.core.app = Ok(app);
            rig.tick(vec![]);
            // One that is in front of our job was stopped, and then there is no job either.
            let since = script(&mut rig).stray;
            assert_eq!(since.is_some(), stray, "{with_job} {app}");
        }
    }

    #[test]
    fn an_uninstall_needs_our_file() {
        let mut rig = rig("file", ContentTest::Cycle);
        rig.tick(vec![]);
        let file = Path::new(rig.core.path).join(OUR_FILE);
        fs::write(&file, "").unwrap();
        rig.core.state = Ok(4);
        go_on(&mut rig, &[Do::PutFile, Do::Click(Act::Uninstall)]);
        rig.tick(vec![]);
        assert_eq!(script(&mut rig).stopped, Some("file"));
        assert!(rig.thread.content.queue.current().is_none());

        // The next `clean` takes it away.
        let mut rig = self::rig("file-clean", ContentTest::Clean);
        let dir = PathBuf::from(rig.core.path);
        fs::write(dir.join(OUR_FILE), "").unwrap();
        fs::write(rig.folder.join(NOTE), format!("{TEST} 0")).unwrap();
        rig.core.state = Ok(4);
        for _ in 0..3 {
            rig.tick(vec![]);
        }
        assert!(rig.thread.content.queue.uninstalling() && dir.exists());
        rig.core.state = Ok(1);
        rig.tick(vec![]);
        assert_eq!(script(&mut rig).stopped, None);
        assert!(!dir.exists());
    }

    #[test]
    fn a_pause_needs_something_to_stop() {
        let mut rig = rig("pause", ContentTest::Cycle);
        rig.tick(vec![]);
        go_on(&mut rig, &[Do::Wait(OFFLINE_LIMIT)]);
        job(&mut rig, Act::Install);
        rig.core.state = Ok(0x402);
        go_on(&mut rig, &[Do::Pause, Do::Wait(OFFLINE_LIMIT)]);
        assert!(!rig.tick(vec![]).contains(&"hold"));
        assert_eq!(script(&mut rig).steps.len(), 2);
        rig.core.app = Ok(TEST);
        assert!(rig.tick(vec![]).contains(&"hold"));
        assert_eq!(script(&mut rig).steps.len(), 1);

        for (act, why) in [(Act::Install, Some("ended-early")), (Act::Verify, None)] {
            let mut rig = self::rig(&format!("pause-{}", act.code()), ContentTest::Cycle);
            rig.tick(vec![]);
            go_on(&mut rig, &[Do::Wait(OFFLINE_LIMIT)]);
            job(&mut rig, act);
            rig.tick(vec![]);
            rig.core.state = Ok(4);
            go_on(&mut rig, &[Do::Pause, Do::Wait(OFFLINE_LIMIT)]);
            rig.tick(vec![]);
            assert_eq!(script(&mut rig).stopped, why);
        }
    }

    #[test]
    fn the_job_stops_with_the_script() {
        for (act, holds) in [(Act::Install, true), (Act::Uninstall, false)] {
            let mut rig = rig("stop", ContentTest::Cycle);
            rig.tick(vec![]);
            go_on(&mut rig, &[Do::End]);
            job(&mut rig, act);
            script(&mut rig).since = Instant::now().checked_sub(STEP_LIMIT * 2).unwrap();
            assert_eq!(rig.tick(vec![]).contains(&"hold"), holds);
            assert_eq!(script(&mut rig).stopped, Some("too-long"));
            assert_eq!(rig.thread.content.queue.running().is_none(), holds);
        }
    }

    #[test]
    fn the_longest_step_of_an_uninstall_is_measured() {
        let mut rig = rig("longest", ContentTest::Cycle);
        rig.tick(vec![]);
        go_on(&mut rig, &[Do::Wait(OFFLINE_LIMIT)]);
        let ms = Duration::from_millis;
        let content = |rig: &mut Rig, took| {
            rig.thread.content.stepped(took, &Default::default());
            rig.thread.content.longest_step
        };
        assert_eq!(content(&mut rig, ms(900)), Duration::ZERO);
        job(&mut rig, Act::Uninstall);
        assert!(content(&mut rig, ms(800)) == ms(800) && content(&mut rig, ms(5)) == ms(800));
        rig.core.state = Ok(1);
        rig.tick(vec![]);
        assert_eq!(rig.thread.content.longest_step, Duration::ZERO);
    }

    #[test]
    fn our_file_goes_only_below_common() {
        let base = std::env::temp_dir().join(format!("hushwisp-ct-{}", std::process::id()));
        let game = base.join("common").join("G");
        fs::create_dir_all(&game).unwrap();
        assert!(is_game_folder(&game));
        assert!(!is_game_folder(&base) && !is_game_folder(&base.join("common")));
        assert!(!is_game_folder(&base.join("common").join("none")));
        assert!(!is_game_folder(Path::new("")) && !is_game_folder(Path::new("common/G")));
        fs::remove_dir_all(base).unwrap();
    }
}
