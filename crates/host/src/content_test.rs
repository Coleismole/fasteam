//! The live tests of downloads, as fixed scripts. Only with the feature `attended`.
//!
//! A script clicks where a user would click: its jobs go through the same queue, checks and calls.
//! The core crate refuses every app but the one test app meanwhile. The log gets yes or no, times,
//! Valve's codes and percentages, and rate and memory for the test app.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fasteam_core::{Core, CoreError, Installed, Mode};
use fasteam_ipc::{Act, Folder, Part, Step, LIMIT_OF_STEAM};
use fasteam_log::{data_dir, log, Code, Count, EResult};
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
/// For any single step. The largest test app needs 14 minutes at 5 Mbit/s.
const STEP_LIMIT: Duration = Duration::from_secs(30 * 60);
const LEAST_FREE: u64 = 10_000_000_000;
const SLICE: Duration = Duration::from_millis(8);
const SLOW_KBPS: u32 = 5_000;
const FAST_KBPS: u32 = 50_000;

const OUR_FILE: &str = "fasteam-content-test.txt";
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
    Pause,
    /// Until nothing downloads. This is what everything else depends on.
    Quiet,
    Resume,
    Percent(u8),
    /// Until the job has finished.
    End,
    LookAtInstall,
    PutFile,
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
        steps.extend([Do::Click(Act::Uninstall), Do::End]);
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
            Some(Do::Quiet | Do::Active) => FAST_MS,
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
        // Without this note `clean` does nothing, so it stays as long as there is something.
        if changes.readable && !changes.test_app && self.app.is_some() {
            let _ = self.note.as_ref().map(fs::remove_file);
        }
    }
}

impl CoreThread {
    pub(super) fn follow_script(&mut self, core: &mut dyn Core) {
        // Taken out, so that both can be used at once.
        let Some(mut script) = self.content.script.take() else {
            return;
        };
        if let Err(error) = self.play(core, &mut script) {
            self.give_up(core, error);
            script.quit("error");
        }
        self.content.script = Some(script);
    }

    fn play(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        let quits = script.steps.front() == Some(&Do::Quit);
        if !script.started && !quits {
            // Never a new sign-in.
            let refused = matches!(self.shared.auth(), CoreAuth::Out(..) | CoreAuth::Held(..));
            if refused || script.born.elapsed() > SIGN_IN_LIMIT {
                script.quit("sign-in");
            } else if self.is_online() && self.is_free() {
                script.started = true;
                self.start_script(core, script)?;
                script.since = Instant::now();
            }
            return Ok(());
        }
        if !quits {
            if self.content.off {
                script.quit("blocked");
            } else if self.is_stray(script) {
                script.quit("stray");
            } else if script.since.elapsed() > STEP_LIMIT
                && !matches!(script.steps.front(), Some(Do::Measure(_)))
            {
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

    /// Something that nobody asked for runs for too long.
    fn is_stray(&self, script: &mut Script) -> bool {
        let ours = |app: u32| app == 0 || Some(app) == script.app || app == REDIST;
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
        // A mock has no folders on the disk that could be read.
        if !(idle && room) && self.idle_is_known(core) {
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

    fn idle_is_known(&self, core: &dyn Core) -> bool {
        core.signature_ms().is_some()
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
                if self.content.queue.pause() {
                    self.hold(core);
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
                true
            }
            Do::LookForFile => {
                if let Some(dir) = script.dir.take().filter(|_| script.file_put) {
                    let kept = dir.join(OUR_FILE).is_file();
                    log!(Info, "probe.content.file", kept = kept);
                    let _ = fs::remove_file(dir.join(OUR_FILE));
                    // Fails if anything else is left in there, and that is intended.
                    let _ = fs::remove_dir(&dir);
                    if !kept {
                        script.quit("file-gone");
                    }
                }
                script.file_put = false;
                true
            }
            Do::Read => {
                if script.owned.is_none() {
                    let mut ids = Vec::new();
                    core.owned(&mut ids)?;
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
    /// What an install said that it needs, in percent of what it takes.
    fn needed_pct(&self, on_disk: u64) -> u32 {
        let pct = u128::from(self.test_size) * 100 / u128::from(on_disk.max(1));
        pct.try_into().unwrap_or(u32::MAX)
    }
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
    use super::*;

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
        let uninstall = [Do::Click(Act::Uninstall), Do::End, Do::Quit];
        for state in [0, 1] {
            assert_eq!(clean_steps(state), [Do::Quit]);
        }
        assert_eq!(clean_steps(4), uninstall);
        for state in [0x402, 6, 0x406] {
            assert_eq!(clean_steps(state), [&update[..], &uninstall].concat());
        }
    }

    #[test]
    fn our_file_goes_only_below_common() {
        let base = std::env::temp_dir().join(format!("fasteam-ct-{}", std::process::id()));
        let game = base.join("common").join("G");
        fs::create_dir_all(&game).unwrap();
        assert!(is_game_folder(&game));
        assert!(!is_game_folder(&base) && !is_game_folder(&base.join("common")));
        assert!(!is_game_folder(&base.join("common").join("none")));
        assert!(!is_game_folder(Path::new("")) && !is_game_folder(Path::new("common/G")));
        fs::remove_dir_all(base).unwrap();
    }
}
