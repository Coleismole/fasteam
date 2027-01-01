//! The run against the mock of the core, which has a model of the cloud and lists every order that
//! could cost a save.

use hushwisp_core::{mock_app_id, MockPlay, PlaySpec};

use super::*;

/// A note on a disk that can be full.
#[derive(Default)]
struct Paper {
    note: Note,
    full: bool,
    bad: bool,
    spoiled: bool,
    /// The stage of `app` each time something was written.
    stages: Vec<Option<Stage>>,
    app: u32,
}

impl Keep for Paper {
    fn trouble(&self) -> Trouble {
        if self.bad {
            Trouble::Bad
        } else {
            Trouble::None
        }
    }
    fn write(&mut self, note: &Note) -> bool {
        if !self.full {
            self.note = note.clone();
            self.spoiled = false;
            let stage = note.get(self.app).map(|entry| entry.stage);
            if self.stages.last() != Some(&stage) {
                self.stages.push(stage);
            }
        }
        !self.full
    }
    fn spoil(&mut self) {
        self.spoiled = true;
    }
    fn forget_bad(&mut self) -> bool {
        self.bad = false;
        true
    }
}

struct Desk {
    core: MockPlay,
    machine: Machine,
    paper: Paper,
    app: u32,
    now: u64,
    window: bool,
    own_account: bool,
    downloading: u32,
}

impl Desk {
    /// App n of the mock, with `key=value` for each part of `keys`.
    fn new(n: u32, keys: &str) -> Self {
        let mut spec = PlaySpec::default();
        for pair in keys.split(',').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap();
            assert_eq!(spec.set(key, value), Ok(true), "{pair}");
        }
        let app = mock_app_id(n);
        let paper = Paper {
            app,
            ..Paper::default()
        };
        Self {
            core: MockPlay::new(spec),
            machine: Machine::new(Note::default(), &paper),
            paper,
            app,
            now: 0,
            window: true,
            own_account: true,
            downloading: 0,
        }
    }

    fn seen<'a>(&self, events: &'a [PlayEvent]) -> Seen<'a> {
        Seen {
            now: self.now,
            events,
            games: Some(self.core.games_running()),
            online: self.core.is_online(),
            window: self.window,
            downloading: Some(self.downloading),
            other_work: false,
            own_account: self.own_account,
        }
    }

    fn start(&mut self) -> PlayWhy {
        self.start_option(0)
    }

    fn start_option(&mut self, option: u32) -> PlayWhy {
        let seen = self.seen(&[]);
        self.machine.start(self.app, option, &seen, &mut self.paper)
    }

    fn tick(&mut self) {
        let ms = self.machine.tick_ms();
        self.tick_ms(ms);
    }

    fn tick_ms(&mut self, ms: u32) {
        self.now += u64::from(ms);
        let events = self.core.step(ms);
        let seen = self.seen(&events);
        self.machine.tick(&seen, &mut self.core, &mut self.paper);
    }

    fn step(&self) -> RunStep {
        self.machine.view().step
    }

    fn until(&mut self, step: RunStep) {
        for _ in 0..20_000 {
            if self.step() == step {
                return;
            }
            self.tick();
        }
        panic!("never {step:?}, but {:?}", self.step());
    }

    /// The step and the reason at the end of the run.
    fn end(&mut self) -> (RunStep, PlayWhy) {
        for _ in 0..20_000 {
            if !self.machine.is_open() {
                let view = self.machine.view();
                return (view.step, view.why);
            }
            self.tick();
        }
        panic!("never at the end");
    }

    fn play(&mut self) -> (RunStep, PlayWhy) {
        assert_eq!(self.start(), PlayWhy::None);
        self.end()
    }

    fn entry(&self) -> Option<(Stage, PlayWhy)> {
        let entry = self.machine.note().get(self.app)?;
        assert!(self.paper.full || self.paper.note.get(self.app) == Some(entry));
        Some((entry.stage, entry.why))
    }

    /// Modes and flags of all orders for saves.
    fn orders(&self) -> Vec<String> {
        let journal = self.core.journal();
        let syncs = journal.iter().filter_map(|line| {
            let (_, form) = line.strip_prefix("SynchronizeApp ")?.split_once(' ')?;
            Some(form.replace("mode=", "").replace(" flags=", ","))
        });
        syncs.collect()
    }

    fn launches(&self) -> usize {
        let journal = self.core.journal();
        journal
            .iter()
            .filter(|line| line.starts_with("LaunchApp"))
            .count()
    }

    /// A kill of the host. Only what is on the disk is left.
    fn kill(&mut self) {
        self.core.restart();
        self.paper.bad |= std::mem::take(&mut self.paper.spoiled);
        if self.paper.bad {
            self.paper.note.no_more_tries();
        }
        self.machine = Machine::new(self.paper.note.clone(), &self.paper);
    }

    fn is_clean(&self) {
        assert_eq!(self.core.faults(), [""; 0], "{:?}", self.core.journal());
    }
}

const ENDED: (RunStep, PlayWhy) = (RunStep::Ended, PlayWhy::None);

fn idle(why: PlayWhy) -> (RunStep, PlayWhy) {
    (RunStep::Idle, why)
}

fn unsaved(why: PlayWhy) -> (RunStep, PlayWhy) {
    (RunStep::Unsaved, why)
}

#[test]
fn a_whole_run_with_a_cloud() {
    let mut desk = Desk::new(6, "");
    assert_eq!(desk.start(), PlayWhy::None);
    assert_eq!(desk.start(), PlayWhy::Busy);
    let mut steps = Vec::new();
    while desk.machine.is_open() {
        if steps.last() != Some(&desk.step()) {
            steps.push(desk.step());
        }
        desk.tick();
    }
    use RunStep::*;
    assert_eq!(steps, [Preparing, Cloud, Starting, Running, Saving]);
    assert_eq!((desk.step(), desk.machine.view().app), (Ended, desk.app));
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    assert_eq!(desk.launches(), 1);
    assert_eq!(desk.entry(), None);
    // Each stage was on the disk before the next step.
    let stages = [None, Some(Stage::Opened), Some(Stage::Started), None];
    assert_eq!(desk.paper.stages, stages);
    assert!(desk.core.is_backed_up(desk.app));
    desk.is_clean();
    // And once more.
    assert_eq!(desk.play(), ENDED);
    assert_eq!(desk.orders(), ["1,2", "2,4", "1,2", "2,4"]);
    desk.is_clean();
}

#[test]
fn games_without_a_cloud_and_with_the_cloud_off() {
    let mut desk = Desk::new(21, "");
    assert_eq!(desk.play(), ENDED);
    assert!(desk.orders().is_empty() && desk.entry().is_none() && desk.launches() == 1);
    desk.is_clean();
    let mut desk = Desk::new(22, "");
    assert_eq!(desk.play(), ENDED);
    assert_eq!(desk.orders(), ["4,2", "4,4"]);
    assert_eq!(desk.entry(), None);
    desk.is_clean();
}

#[test]
fn games_that_hushwisp_does_not_start() {
    for (n, why) in [
        (7, PlayWhy::Licence),
        (23, PlayWhy::CloudUnknown),
        (24, PlayWhy::Online),
        (25, PlayWhy::AntiCheat),
        (26, PlayWhy::Online),
        (28, PlayWhy::Online),
        (29, PlayWhy::CloudUnknown),
    ] {
        let mut desk = Desk::new(n, "");
        assert_eq!(desk.play(), idle(why), "{n}");
        assert!(desk.orders().is_empty() && desk.launches() == 0);
        assert_eq!(desk.entry(), None);
    }
    // The number of an option, not its place. The second one needs glasses.
    for (option, end) in [
        (0, ENDED),
        (1, idle(PlayWhy::Option)),
        (2, idle(PlayWhy::Option)),
        (7, ENDED),
    ] {
        let mut desk = Desk::new(27, "");
        assert_eq!(desk.start_option(option), PlayWhy::None);
        assert_eq!(desk.end(), end, "{option}");
        assert_eq!(desk.launches(), usize::from(end == ENDED));
        desk.is_clean();
    }
}

#[test]
fn what_stops_a_start_at_once() {
    let mut desk = Desk::new(6, "");
    desk.core.set_online(false);
    assert_eq!(desk.start(), PlayWhy::SignedOut);
    desk.core.set_online(true);
    desk.own_account = false;
    assert_eq!(desk.start(), PlayWhy::Account);
    desk.own_account = true;
    desk.paper.full = true;
    assert_eq!(desk.start(), PlayWhy::Disk);
    desk.paper.full = false;
    let app = desk.app;
    assert_eq!(
        desk.machine.set_always(app, true, &mut desk.paper),
        PlayWhy::None
    );
    assert_eq!(desk.start(), PlayWhy::Always);
    assert_eq!(
        desk.machine.set_always(app, false, &mut desk.paper),
        PlayWhy::None
    );
    desk.core.start_past_us(mock_app_id(21));
    desk.tick();
    assert_eq!(desk.start(), PlayWhy::GameRuns);

    let mut desk = Desk::new(6, "");
    for n in 100..132 {
        desk.machine.note.set(n, Stage::Closed, PlayWhy::Offline);
    }
    assert_eq!(desk.start(), PlayWhy::Disk);

    let mut desk = Desk::new(6, "");
    desk.paper.bad = true;
    desk.kill();
    assert_eq!(desk.start(), PlayWhy::Disk);
    // Nobody knows which save an uninstall would take.
    let app = desk.app;
    assert!(desk.machine.blocks_uninstall(app) && !desk.machine.blocks_work(app));
    assert_eq!(desk.machine.query(), 4);
    desk.machine.trouble = Trouble::Closed;
    assert!(desk.machine.blocks_uninstall(app) && desk.machine.query() == 4);
    let done = desk
        .machine
        .done_in_steam(0, &mut desk.core, &mut desk.paper);
    assert_eq!((done, desk.start()), (PlayWhy::None, PlayWhy::None));
}

#[test]
fn every_outcome_of_the_download() {
    for (down, why) in [
        ("conflict", PlayWhy::Conflict),
        ("other", PlayWhy::OtherDevice),
        ("fail", PlayWhy::CloudFailed),
        ("silent", PlayWhy::CloudFailed),
        ("wrong-app", PlayWhy::CloudFailed),
    ] {
        let mut desk = Desk::new(6, &format!("down={down}"));
        assert_eq!(desk.play(), idle(why), "{down}");
        // The record is closed, so the next start works.
        assert_eq!(desk.orders(), ["1,2", "4,4"], "{down}");
        assert_eq!((desk.launches(), desk.entry()), (0, None));
        desk.core.change(|spec| spec.down = "ok");
        assert_eq!(desk.play(), ENDED);
        desk.is_clean();
    }
    let mut desk = Desk::new(6, "down=twice");
    assert_eq!(desk.play(), ENDED);
    desk.is_clean();
}

#[test]
fn every_outcome_of_the_upload() {
    use PlayWhy::{CloudFailed, Conflict};
    for (up, end, entry) in [
        ("ok", ENDED, None),
        ("twice", ENDED, None),
        ("late", ENDED, None),
        (
            "conflict",
            unsaved(Conflict),
            Some((Stage::Closed, Conflict)),
        ),
        (
            "other",
            unsaved(CloudFailed),
            Some((Stage::Closed, CloudFailed)),
        ),
        (
            "fail",
            unsaved(CloudFailed),
            Some((Stage::Closed, CloudFailed)),
        ),
        // Nobody has told us that the look at the files is over.
        (
            "silent",
            unsaved(CloudFailed),
            Some((Stage::Started, CloudFailed)),
        ),
        (
            "wrong-app",
            unsaved(CloudFailed),
            Some((Stage::Started, CloudFailed)),
        ),
        (
            "state",
            unsaved(CloudFailed),
            Some((Stage::Closed, CloudFailed)),
        ),
    ] {
        let mut desk = Desk::new(6, &format!("up={up}"));
        assert_eq!(desk.play(), end, "{up}");
        assert_eq!(desk.entry(), entry, "{up}");
        // The save may be there without anybody having told us.
        let there = entry.is_none() || matches!(up, "silent" | "wrong-app");
        assert_eq!(desk.core.is_backed_up(desk.app), there, "{up}");
        assert_eq!(
            desk.machine.can_try(desk.app),
            entry == Some((Stage::Closed, CloudFailed))
        );
        if let Some((_, why)) = entry {
            assert_eq!(desk.start(), why);
        }
        desk.is_clean();
    }
}

#[test]
fn every_outcome_of_the_start() {
    for (launch, end, orders) in [
        ("ok", ENDED, 2),
        ("no-notice", ENDED, 2),
        ("no-result", ENDED, 2),
        ("error", idle(PlayWhy::Steam), 2),
        ("zero", idle(PlayWhy::Steam), 2),
        ("silent", idle(PlayWhy::NotStarted), 2),
    ] {
        // Longer than the time that a start may take.
        let mut desk = Desk::new(6, &format!("launch={launch},play_ms=60000"));
        assert_eq!(desk.play(), end, "{launch}");
        assert_eq!(
            (desk.orders().len(), desk.launches()),
            (orders, 1),
            "{launch}"
        );
        assert_eq!(desk.entry(), None, "{launch}");
        let code = if launch == "error" { 46 } else { 0 };
        assert_eq!(desk.machine.view().code, code);
        desk.is_clean();
    }
}

#[test]
fn install_scripts() {
    let mut desk = Desk::new(6, "script=run");
    assert_eq!(desk.play(), ENDED);
    let mut desk = Desk::new(6, "script=never");
    assert_eq!(desk.play(), idle(PlayWhy::Script));
    assert!(desk.now > 600_000 && desk.orders().is_empty());

    // It is not broken off, and nothing comes after it.
    let mut desk = Desk::new(6, "script=run");
    desk.start();
    while !matches!(
        desk.machine.run.as_ref().unwrap().phase,
        Phase::Preparing { at: 5, asked: true }
    ) {
        desk.tick();
    }
    assert_eq!(desk.machine.quit(desk.now, false), Err(Deny::NotNow));
    assert!(desk.machine.is_open());
    assert_eq!(desk.end(), idle(PlayWhy::Cancelled));
    assert!(desk.orders().is_empty());
}

#[test]
fn missing_folders_and_lost_notices_at_the_end() {
    for lose in ["install", "save", "empty"] {
        let mut desk = Desk::new(6, &format!("lose={lose}"));
        assert_eq!(desk.play(), unsaved(PlayWhy::Folder), "{lose}");
        assert_eq!(desk.orders(), ["1,2"]);
        assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Folder)));
        // Not later either, even if the folder is back.
        desk.core.repair(desk.app);
        for _ in 0..5000 {
            desk.tick();
        }
        assert_eq!(desk.orders(), ["1,2"]);
        assert_eq!(desk.start(), PlayWhy::Folder);
        desk.is_clean();
    }
    let mut desk = Desk::new(6, "lose=notice");
    assert_eq!(desk.play(), ENDED);
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    desk.is_clean();
}

#[test]
fn a_game_of_two_processes_and_a_sync_of_the_core_itself() {
    for keys in ["processes=2", "own_sync=5000", "processes=2,own_sync=700"] {
        let mut desk = Desk::new(6, keys);
        assert_eq!(desk.play(), ENDED, "{keys}");
        assert_eq!(desk.orders(), ["1,2", "2,4"]);
        desk.is_clean();
    }
    let mut desk = Desk::new(6, "own_sync=700000");
    assert_eq!(desk.play(), unsaved(PlayWhy::CloudFailed));
    assert_eq!(desk.orders(), ["1,2"]);
    desk.is_clean();
}

#[test]
fn a_cancel_closes_the_record() {
    for window in [false, true] {
        let mut desk = Desk::new(6, "sync_ms=5000");
        desk.start();
        desk.until(RunStep::Cloud);
        if window {
            desk.window = false;
        } else {
            assert!(desk.machine.cancel());
        }
        desk.tick();
        assert_eq!(desk.step(), RunStep::Saving);
        assert_eq!(desk.orders(), ["1,2"]);
        assert_eq!(desk.end(), idle(PlayWhy::Cancelled));
        assert_eq!(
            (desk.orders(), desk.entry()),
            (vec!["1,2".into(), "4,4".into()], None)
        );
        desk.window = true;
        assert_eq!(desk.play(), ENDED);
        desk.is_clean();
    }
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.window = false;
    assert!(!desk.machine.cancel());
    assert_eq!(desk.end(), ENDED);
}

#[test]
fn downloads_have_to_stop_first() {
    let mut desk = Desk::new(6, "");
    desk.downloading = 5;
    assert_eq!(desk.play(), idle(PlayWhy::Busy));
    assert!(desk.orders().is_empty());
    desk.start();
    desk.tick_ms(250);
    assert!(desk.machine.holds_downloads() && desk.machine.blocks_work(1));
    desk.downloading = 0;
    assert_eq!(desk.end(), ENDED);
    assert!(!desk.machine.holds_downloads() && !desk.machine.blocks_work(1));
}

#[test]
fn without_a_connection_the_save_waits() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.set_online(false);
    assert_eq!(desk.end(), unsaved(PlayWhy::Offline));
    assert_eq!(desk.orders(), ["1,2", "4,4"]);
    assert_eq!(desk.entry(), Some((Stage::Closed, PlayWhy::Offline)));
    assert!(desk.machine.blocks_work(desk.app) && !desk.machine.blocks_work(1));
    for _ in 0..100 {
        desk.tick();
    }
    assert_eq!(desk.orders().len(), 2);
    desk.core.set_online(true);
    for _ in 0..10 {
        desk.tick();
    }
    assert_eq!(desk.orders(), ["1,2", "4,4", "2,0"]);
    assert_eq!((desk.entry(), desk.step()), (None, RunStep::Idle));
    assert!(desk.core.is_backed_up(desk.app));
    desk.is_clean();
}

#[test]
fn later_tries_have_their_times_and_an_end() {
    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    let mut times = Vec::new();
    let ended = desk.now;
    while desk.now < ended + 3 * 60 * MINUTE {
        let before = desk.orders().len();
        desk.tick();
        if desk.orders().len() > before {
            times.push((desk.now - ended) / MINUTE);
        }
    }
    assert_eq!(times, [1, 6, 36]);
    assert_eq!(desk.orders(), ["1,2", "2,4", "2,0", "2,0", "2,0"]);
    // From now on only the button.
    desk.core.change(|spec| spec.up = "ok");
    let seen = desk.seen(&[]);
    let app = desk.app;
    assert_eq!(
        desk.machine.try_again(app, &seen, &mut desk.core),
        PlayWhy::None
    );
    assert_eq!(desk.machine.quit(desk.now, true), Err(Deny::Saving));
    assert_eq!(desk.machine.quit(desk.now, false), Ok(()));
    assert_eq!(desk.start(), PlayWhy::Busy);
    for _ in 0..10 {
        desk.tick();
    }
    assert!(desk.entry().is_none() && desk.core.is_backed_up(app));
    desk.is_clean();
}

#[test]
fn a_new_process_and_another_account_do_not_try_by_themselves() {
    let hour = |desk: &mut Desk| {
        for _ in 0..4000 {
            desk.tick();
        }
        desk.orders()
    };
    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    desk.kill();
    assert_eq!(hour(&mut desk).len(), 2);
    assert!(desk.machine.can_try(desk.app));

    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    desk.machine.signed_out(&mut desk.paper);
    assert_eq!(hour(&mut desk).len(), 2);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::CloudFailed)));
    let seen = desk.seen(&[]);
    let app = desk.app;
    assert_eq!(
        desk.machine.try_again(app, &seen, &mut desk.core),
        PlayWhy::Failed
    );
}

#[test]
fn a_sign_out_in_each_step_ends_the_run() {
    for (step, stage) in [
        (RunStep::Preparing, None),
        (RunStep::Cloud, Some(Stage::Opened)),
        (RunStep::Starting, Some(Stage::Started)),
        (RunStep::Running, Some(Stage::Started)),
        (RunStep::Saving, Some(Stage::Started)),
    ] {
        let mut desk = Desk::new(6, "sync_ms=100000");
        desk.start();
        desk.until(step);
        if step == RunStep::Saving {
            desk.tick_ms(61_000);
            assert_eq!(desk.machine.quit(desk.now, false), Ok(()));
        }
        let before = desk.orders().len();
        assert!(desk.machine.signed_out(&mut desk.paper) && !desk.machine.is_open());
        assert_eq!(desk.entry().map(|entry| entry.0), stage, "{step:?}");
        // The upload fails, and then the next account is there. Its folder can be the only one.
        desk.core.set_online(false);
        for _ in 0..200 {
            desk.tick();
        }
        desk.core.set_online(true);
        for _ in 0..4000 {
            desk.tick();
        }
        assert_eq!(desk.orders().len(), before, "{step:?}");
        assert_eq!(desk.entry().map(|entry| entry.0), stage, "{step:?}");
        desk.is_clean();
    }
}

#[test]
fn a_sign_out_that_the_disk_does_not_know() {
    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    desk.paper.full = true;
    assert!(!desk.machine.signed_out(&mut desk.paper));
    desk.kill();
    let app = desk.app;
    // The next process does not trust the file.
    assert!(!desk.machine.can_try(app) && desk.machine.trouble() == Trouble::Bad);
    desk.paper.full = false;
    let seen = desk.seen(&[]);
    let why = desk.machine.try_again(app, &seen, &mut desk.core);
    assert_eq!((why, desk.orders().len()), (PlayWhy::Failed, 2));
    // Also not once the user has looked after his games.
    let done = desk
        .machine
        .done_in_steam(0, &mut desk.core, &mut desk.paper);
    desk.kill();
    assert!(done == PlayWhy::None && !desk.machine.can_try(app));
    assert!(desk.machine.trouble() == Trouble::None && desk.entry().is_some());
}

#[test]
fn no_try_by_itself_while_the_account_is_not_known() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.set_online(false);
    assert_eq!(desk.end(), unsaved(PlayWhy::Offline));
    desk.core.set_online(true);
    desk.own_account = false;
    for _ in 0..10 {
        desk.tick();
    }
    assert_eq!(desk.orders(), ["1,2", "4,4"]);
    desk.own_account = true;
    desk.tick();
    assert_eq!(desk.orders(), ["1,2", "4,4", "2,0"]);
}

#[test]
fn a_number_that_is_many_steps_behind_ends_no_game() {
    for late in 1..=6 {
        for sync in [1, 200, 1000] {
            let keys = format!("late_number={late},sync_ms={sync},play_ms=60000");
            let mut desk = Desk::new(6, &keys);
            desk.start();
            assert_eq!(desk.end(), ENDED, "{keys}");
            assert!(!desk.core.is_running(desk.app), "{keys}");
            assert!(desk.core.is_backed_up(desk.app), "{keys}");
            desk.is_clean();
        }
    }
}

#[test]
fn a_few_wrong_zeros_end_no_game() {
    let mut desk = Desk::new(6, "play_ms=60000");
    desk.start();
    desk.until(RunStep::Running);
    for games in [1, 0, 0, 0, 1, 0, 0] {
        desk.now += 1100;
        let events = desk.core.step(1100);
        let mut seen = desk.seen(&events);
        seen.games = Some(games);
        desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        assert_eq!(desk.step(), RunStep::Running);
    }
    assert_eq!(desk.end(), ENDED);
    desk.is_clean();
}

#[test]
fn the_exit_step_goes_out_in_the_step_of_the_end() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    while desk.core.is_running(desk.app) {
        desk.tick();
    }
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
}

#[test]
fn notices_and_number_that_do_not_agree_cost_only_time() {
    let played = |keys: &str| {
        let mut desk = Desk::new(6, &format!("{keys},play_ms=5000"));
        desk.start();
        desk.until(RunStep::Starting);
        while !desk.core.is_running(desk.app) {
            desk.tick();
        }
        while desk.core.is_running(desk.app) {
            desk.tick();
        }
        (desk.now, desk)
    };
    // The end is not reported, or the start is not, or the number has never shown the game.
    for (keys, wait) in [
        ("lose=notice", LAG),
        ("launch=no-notice", LAG),
        ("late_number=100", NEVER_SHOWN),
    ] {
        let (ended, mut desk) = played(keys);
        desk.until(RunStep::Saving);
        assert!(desk.now - ended <= wait + 1100, "{keys}");
        assert_eq!(desk.orders(), ["1,2", "2,4"], "{keys}");
        desk.core.change(|spec| spec.late_number = 0);
        assert_eq!(desk.end(), ENDED, "{keys}");
        desk.is_clean();
    }
}

#[test]
fn a_start_that_nothing_else_confirms_gets_no_exit_step() {
    // The number is of no use, and the game still runs.
    let mut desk = Desk::new(6, "late_number=100,play_ms=60000");
    desk.start();
    while desk.machine.is_open() {
        desk.now += u64::from(desk.machine.tick_ms());
        let events = desk.core.step(desk.machine.tick_ms());
        let mut seen = desk.seen(&events);
        seen.games = Some(0);
        desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
    }
    assert!(desk.core.is_running(desk.app));
    assert_eq!(desk.orders(), ["1,2"]);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Crashed)));
    desk.is_clean();
}

#[test]
fn a_number_that_is_behind_the_notices_ends_no_game() {
    for start_ms in [0, 100, 300, 600, 2100] {
        for keys in ["", ",processes=2", ",lose=notice", ",launch=no-notice"] {
            let keys = format!("late_number=1,start_ms={start_ms},play_ms=60000{keys}");
            let mut desk = Desk::new(6, &keys);
            desk.start();
            desk.until(RunStep::Running);
            for _ in 0..20 {
                desk.tick();
                assert_eq!(desk.step(), RunStep::Running, "{keys}");
            }
            assert_eq!(desk.orders(), ["1,2"]);
            assert_eq!(desk.end(), ENDED, "{keys}");
            assert!(desk.core.is_backed_up(desk.app));
            desk.is_clean();
        }
    }
}

#[test]
fn the_late_end_of_an_earlier_run_does_not_end_the_next_one() {
    let mut desk = Desk::new(6, "play_ms=60000");
    desk.start();
    desk.until(RunStep::Starting);
    let app = desk.app;
    let mut late = vec![PlayEvent::Game { app, ended: true }];
    for _ in 0..8 {
        desk.now += 250;
        late.extend(desk.core.step(250));
        // Without a number only the notices count.
        let mut seen = desk.seen(&late);
        seen.games = None;
        desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        late.clear();
    }
    assert_eq!(desk.orders(), ["1,2"]);
    assert_eq!(desk.end(), ENDED);
    assert!(desk.core.is_backed_up(app));
    desk.is_clean();
}

#[test]
fn the_late_end_after_the_start_of_the_next_one_does_not_end_it() {
    for late in [0, 1, 3] {
        let keys = format!("late_number={late},sync_ms=1,play_ms=60000");
        let mut desk = Desk::new(6, &keys);
        desk.start();
        desk.until(RunStep::Starting);
        let app = desk.app;
        let mut told = false;
        while !told {
            desk.now += 250;
            let mut events = desk.core.step(250);
            told = !events.is_empty();
            if told {
                events.push(PlayEvent::Game { app, ended: true });
            }
            let seen = desk.seen(&events);
            desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        }
        assert_eq!(desk.end(), ENDED, "{late}");
        assert!(desk.core.is_backed_up(app) && !desk.core.is_running(app));
        desk.is_clean();
    }
}

#[test]
fn an_exit_step_that_has_found_nothing_leaves_the_save_on_the_list() {
    let mut desk = Desk::new(6, "deaf_look=1");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.set_online(false);
    assert_eq!(desk.end(), unsaved(PlayWhy::Offline));
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Offline)));
    desk.core.set_online(true);
    for _ in 0..4000 {
        desk.tick();
    }
    assert!(desk.core.is_only_here(desk.app) && desk.entry().is_some());
    assert_eq!(desk.orders(), ["1,2", "4,4"]);

    // Another process cannot know it either.
    desk.machine
        .note
        .set(desk.app, Stage::Closed, PlayWhy::Offline);
    desk.paper.note = desk.machine.note.clone();
    desk.kill();
    let (app, seen) = (desk.app, desk.seen(&[]));
    let why = desk.machine.try_again(app, &seen, &mut desk.core);
    assert_eq!(why, PlayWhy::CloudFailed);
    assert!(desk.machine.note().get(app).is_some());
}

#[test]
fn a_full_disk_and_a_kill_do_not_hide_a_save() {
    let mut desk = Desk::new(6, "");
    desk.paper.full = true;
    desk.core.start_past_us(desk.app);
    for _ in 0..10 {
        desk.tick();
    }
    assert!(desk.entry().is_some() && desk.paper.spoiled);
    desk.kill();
    assert!(desk.core.is_only_here(desk.app) && desk.entry().is_none());
    assert_eq!(desk.machine.trouble(), Trouble::Bad);
    assert_eq!((desk.start(), desk.machine.query()), (PlayWhy::Disk, 4));

    // With room again, the file is right again.
    let mut desk = Desk::new(6, "");
    desk.paper.full = true;
    desk.core.start_past_us(desk.app);
    desk.tick();
    desk.paper.full = false;
    desk.tick();
    desk.kill();
    assert!(desk.machine.trouble() == Trouble::None && desk.entry().is_some());

    // An entry that is only too careful is no reason.
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.paper.full = true;
    assert_eq!(desk.end(), ENDED);
    assert!(desk.machine.dirty && !desk.paper.spoiled);
}

#[test]
fn a_game_that_only_the_number_shows_during_a_later_try() {
    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    desk.core.change(|spec| {
        (spec.up, spec.launch) = ("ok", "no-notice");
        (spec.sync_ms, spec.play_ms) = (3000, 4000);
    });
    while desk.orders().len() < 3 {
        desk.tick();
    }
    desk.core.start_past_us(desk.app);
    for _ in 0..40 {
        desk.tick();
    }
    assert!(desk.core.is_only_here(desk.app));
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Foreign)));
    desk.is_clean();
}

#[test]
fn saves_that_have_another_place_at_the_end_get_no_order() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.move_saves();
    assert_eq!(desk.end(), unsaved(PlayWhy::Folder));
    assert_eq!(desk.orders(), ["1,2"]);
    desk.is_clean();
}

#[test]
fn a_sync_notice_that_we_cannot_read_makes_no_save_safe() {
    for retry in [false, true] {
        let mut desk = Desk::new(6, if retry { "up=fail" } else { "sync_ms=2000" });
        desk.start();
        if retry {
            desk.end();
            desk.core
                .change(|spec| (spec.up, spec.sync_ms) = ("ok", 2000));
            while desk.machine.retry.is_none() {
                desk.tick();
            }
        } else {
            desk.until(RunStep::Saving);
        }
        desk.now += 250;
        let mut events = desk.core.step(250);
        events.push(PlayEvent::Strange { cloud: true });
        let seen = desk.seen(&events);
        desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        for _ in 0..20 {
            desk.tick();
        }
        assert_eq!(desk.entry().map(|entry| entry.1), Some(PlayWhy::Crashed));
        assert!(!desk.machine.can_try(desk.app));
    }
}

#[test]
fn our_result_can_come_one_step_after_that_of_an_earlier_job() {
    for retry in [false, true] {
        let mut desk = Desk::new(6, if retry { "up=fail" } else { "" });
        desk.start();
        if retry {
            desk.end();
            desk.core.change(|spec| spec.up = "ok");
            while desk.machine.retry.is_none() {
                desk.tick();
            }
        } else {
            desk.until(RunStep::Saving);
        }
        let app = desk.app;
        let mut results = vec![1, 2].into_iter();
        while desk.machine.is_open() || desk.machine.retry.is_some() {
            desk.now += 250;
            let mut events = desk.core.step(250);
            events.clear();
            if !desk.core.saved(app).unwrap().busy {
                events.extend(results.next().map(|result| PlayEvent::Synced {
                    app,
                    up: true,
                    result,
                }));
            }
            let seen = desk.seen(&events);
            desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        }
        let why = desk.entry().map(|entry| entry.1);
        assert_eq!(why, Some(PlayWhy::CloudFailed), "{retry}");
    }
}

#[test]
fn a_game_past_us_lowers_an_old_entry_at_its_start() {
    let mut desk = Desk::new(22, "");
    let app = desk.app;
    desk.machine.note.set(app, Stage::Closed, PlayWhy::Offline);
    desk.core.start_past_us(app);
    desk.tick();
    assert_eq!(desk.step(), RunStep::Running);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Foreign)));
}

#[test]
fn a_game_that_only_the_number_shows_while_its_save_is_on_its_way() {
    let mut desk = Desk::new(
        6,
        "launch=no-notice,start_ms=31000,sync_ms=1500,play_ms=60000",
    );
    desk.play();
    assert!(desk.core.is_running(desk.app) && desk.machine.view().foreign);
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Foreign)));
    desk.is_clean();

    // One wrong number is nothing.
    let mut desk = Desk::new(6, "sync_ms=2000");
    desk.start();
    desk.until(RunStep::Saving);
    desk.tick();
    desk.now += 250;
    let events = desk.core.step(250);
    let mut seen = desk.seen(&events);
    seen.games = Some(1);
    desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
    assert_eq!(desk.end(), ENDED);
}

#[test]
fn another_game_that_ends_before_ours_has_started_is_not_ours() {
    for late in [0, 1] {
        let keys = format!("late_number={late},start_ms=5000,play_ms=500");
        let mut desk = Desk::new(6, &keys);
        desk.start();
        desk.until(RunStep::Starting);
        desk.core.start_past_us(mock_app_id(21));
        for _ in 0..12 {
            desk.tick();
            assert_eq!(desk.step(), RunStep::Starting);
        }
        assert_eq!(desk.end(), ENDED);
        assert!(desk.core.is_backed_up(desk.app) && !desk.core.is_running(desk.app));
        desk.is_clean();
    }
}

#[test]
fn the_exit_step_waits_for_a_sync_of_another_game() {
    let mut desk = Desk::new(6, "other_sync=5000");
    desk.start();
    desk.until(RunStep::Saving);
    assert_eq!(desk.orders(), ["1,2"]);
    assert_eq!(desk.end(), ENDED);
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    desk.is_clean();
}

#[test]
fn the_upload_has_its_own_time_and_the_tries_count_from_the_game() {
    let mut desk = Desk::new(6, "own_sync=300000");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.change(|spec| spec.sync_ms = 400_000);
    desk.until(RunStep::Saving);
    let ended = desk.now;
    assert_eq!(desk.end(), ENDED);
    assert!(desk.now > ended + UP_LIMIT);

    let mut desk = Desk::new(6, "own_sync=400000,up=fail");
    desk.start();
    desk.until(RunStep::Saving);
    let ended = desk.now;
    desk.end();
    assert_eq!(desk.machine.tries[0].ended, ended);
}

#[test]
fn the_note_has_no_room_for_a_game_that_came_since_the_click() {
    let mut desk = Desk::new(6, "");
    for n in 100..131 {
        desk.machine.note.set(n, Stage::Closed, PlayWhy::Offline);
    }
    assert_eq!(desk.start(), PlayWhy::None);
    let app = mock_app_id(27);
    let events = [false, true].map(|ended| PlayEvent::Game { app, ended });
    desk.now += 250;
    let seen = desk.seen(&events);
    desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
    assert_eq!(desk.end(), idle(PlayWhy::Disk));
    assert!(desk.orders().is_empty() && desk.entry().is_none());
}

#[test]
fn a_newer_save_of_another_pc_is_never_written_over() {
    let mut desk = Desk::new(6, "elsewhere=1");
    assert_eq!(desk.play(), unsaved(PlayWhy::Conflict));
    assert!(!desk.machine.can_try(desk.app));
    desk.is_clean();
}

#[test]
fn a_kill_in_each_step_leaves_the_right_note() {
    use PlayWhy::{CloudFailed, Crashed};
    for (step, up, entry) in [
        (RunStep::Preparing, "ok", None),
        (RunStep::Cloud, "ok", Some((Stage::Opened, Crashed))),
        (RunStep::Running, "ok", Some((Stage::Started, Crashed))),
        // The order is out, but nobody has said that the files are registered.
        (RunStep::Saving, "ok", Some((Stage::Started, Crashed))),
        (RunStep::Unsaved, "fail", Some((Stage::Closed, CloudFailed))),
    ] {
        let mut desk = Desk::new(6, &format!("sync_ms=2000,up={up}"));
        desk.start();
        desk.until(step);
        let before = desk.orders().len();
        desk.kill();
        assert_eq!(desk.entry(), entry, "{step:?}");
        for _ in 0..20 {
            desk.tick();
        }
        assert_eq!(desk.orders().len(), before, "{step:?}");
        if let Some((_, why)) = entry {
            assert_eq!(desk.start(), why);
        }
        desk.is_clean();
    }
}

#[test]
fn a_note_that_cannot_be_written_stops_the_start_before_each_order() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.paper.full = true;
    assert_eq!(desk.end(), idle(PlayWhy::Disk));
    assert!(desk.orders().is_empty() && desk.entry().is_none());

    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Cloud);
    desk.paper.full = true;
    assert_eq!(desk.end(), idle(PlayWhy::Disk));
    assert_eq!((desk.orders().len(), desk.launches()), (2, 0));
    // Once there is room, the disk is told.
    desk.paper.full = false;
    desk.tick();
    assert!(desk.paper.note.get(desk.app).is_none());

    // The exit step does not wait for it.
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.paper.full = true;
    assert_eq!(desk.end(), ENDED);
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    desk.is_clean();
}

#[test]
fn quit_in_each_step() {
    let at = |step, keys: &str| {
        let mut desk = Desk::new(6, keys);
        desk.start();
        desk.until(step);
        desk
    };
    let mut desk = at(RunStep::Preparing, "");
    assert_eq!(desk.machine.quit(desk.now, true), Ok(()));
    assert!(!desk.machine.is_open() && desk.orders().is_empty());

    for setup in [false, true] {
        let mut desk = at(RunStep::Cloud, "");
        assert_eq!(desk.machine.quit(desk.now, setup), Err(Deny::Saving));
        assert_eq!(desk.end(), idle(PlayWhy::Cancelled));
        assert_eq!(desk.machine.quit(desk.now, setup), Ok(()));

        let mut desk = at(RunStep::Running, "");
        assert_eq!(desk.machine.quit(desk.now, setup), Err(Deny::GamesRunning));

        let mut desk = at(RunStep::Running, "");
        desk.core.change(|spec| spec.sync_ms = 300_000);
        desk.until(RunStep::Saving);
        let begun = desk.now;
        assert_eq!(
            desk.machine.quit(begun + MINUTE - 1, setup),
            Err(Deny::Saving)
        );
        let late = desk.machine.quit(begun + MINUTE, setup);
        assert_eq!(late, if setup { Err(Deny::Saving) } else { Ok(()) });
        desk.machine.core_ends(&mut desk.paper);
        assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::CloudFailed)));
        assert_eq!(desk.machine.query(), 4);
        desk.is_clean();
    }
}

#[test]
fn a_takeover_in_each_step() {
    let mut desk = Desk::new(6, "");
    desk.machine.take_over(100);
    assert_eq!(desk.machine.leave(100, Some(0)), Leave::Now);
    assert_eq!(desk.machine.watchdog(Some(0)), Some(5100));
    assert_eq!(desk.start(), PlayWhy::Busy);

    let mut desk = Desk::new(6, "sync_ms=20000");
    desk.start();
    desk.until(RunStep::Cloud);
    let at = desk.now;
    desk.machine.take_over(at);
    assert_eq!(desk.machine.leave(at, Some(0)), Leave::At(at + 5000));
    assert_eq!(desk.machine.watchdog(Some(0)), Some(at + 35_000));
    assert_eq!(desk.machine.leave(at + 5000, Some(0)), Leave::Now);
    desk.machine.core_ends(&mut desk.paper);
    assert_eq!(desk.entry(), Some((Stage::Opened, PlayWhy::Crashed)));

    let mut desk = Desk::new(6, "sync_ms=20000");
    desk.start();
    desk.until(RunStep::Running);
    let at = desk.now;
    desk.machine.take_over(at);
    assert_eq!(desk.machine.leave(at, Some(1)), Leave::AfterGame);
    assert_eq!(desk.machine.watchdog(Some(1)), None);
    assert_eq!(desk.machine.leave(at, None), Leave::Now);
    desk.until(RunStep::Saving);
    let ended = desk.now;
    assert_eq!(
        desk.machine.leave(ended, Some(0)),
        Leave::At(ended + 30_000)
    );
    assert_eq!(desk.machine.watchdog(Some(0)), Some(ended + 35_000));
    assert_eq!(desk.end(), ENDED);
    assert_eq!(desk.machine.leave(desk.now, Some(0)), Leave::Now);
    desk.is_clean();

    // While it saves, the time counts from the takeover.
    let mut desk = Desk::new(6, "sync_ms=60000");
    desk.start();
    desk.until(RunStep::Saving);
    desk.tick_ms(9000);
    desk.machine.take_over(desk.now);
    assert_eq!(
        desk.machine.leave(desk.now, Some(0)),
        Leave::At(desk.now + 30_000)
    );

    // Thrown out by stock Steam: it owns the files by now.
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.machine.take_over(desk.now);
    desk.core.set_online(false);
    assert_eq!(desk.end(), unsaved(PlayWhy::Offline));
    assert_eq!(desk.orders(), ["1,2"]);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Offline)));
    assert!(!desk.machine.can_try(desk.app));
    desk.is_clean();

    // The same while the exit step waits for a sync of the core. A connection that comes back
    // changes nothing.
    for back in [false, true] {
        let mut desk = Desk::new(6, "own_sync=3000");
        desk.start();
        desk.until(RunStep::Saving);
        desk.machine.take_over(desk.now);
        desk.core.set_online(false);
        desk.tick();
        desk.core.set_online(back);
        assert_eq!(desk.end(), unsaved(PlayWhy::Offline));
        assert_eq!(desk.orders(), ["1,2"]);
        assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Offline)));
        desk.is_clean();
    }

    // This process starts nothing any more.
    let mut desk = Desk::new(6, "");
    desk.machine.take_over(0);
    desk.machine.core_ends(&mut desk.paper);
    assert_eq!(desk.start(), PlayWhy::Busy);
}

#[test]
fn the_end_of_the_windows_session() {
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    assert!(desk.machine.blocks_session_end());
    desk.machine.end_session(desk.now);
    assert_eq!(desk.machine.leave(desk.now, Some(1)), Leave::Now);
    desk.machine.core_ends(&mut desk.paper);
    assert_eq!(desk.orders(), ["1,2"]);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Crashed)));

    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Saving);
    desk.machine.end_session(desk.now);
    assert_eq!(
        desk.machine.leave(desk.now, Some(0)),
        Leave::At(desk.now + 4000)
    );
    assert_eq!(desk.end(), ENDED);
}

#[test]
fn a_foreign_game_gets_no_order_and_an_entry() {
    let mut desk = Desk::new(6, "foreign_game=1");
    desk.until(RunStep::Running);
    let view = desk.machine.view();
    assert!(view.foreign && view.app == desk.app && !desk.machine.is_open());
    assert_eq!(desk.machine.quit(desk.now, false), Err(Deny::GamesRunning));
    desk.until(RunStep::Unsaved);
    assert_eq!(desk.entry(), Some((Stage::Started, PlayWhy::Foreign)));
    assert!(desk.orders().is_empty() && !desk.machine.can_try(desk.app));
    desk.is_clean();

    // One without a cloud has nothing to lose.
    let mut desk = Desk::new(21, "");
    desk.core.start_past_us(desk.app);
    desk.tick();
    assert_eq!(desk.step(), RunStep::Running);
    for _ in 0..10 {
        desk.tick();
    }
    assert!(desk.step() == RunStep::Idle && desk.entry().is_none());

    // A live test that only reads leaves nothing that a later build could not take away again.
    let mut desk = Desk::new(6, "foreign_game=1");
    desk.machine.only_reads = true;
    desk.until(RunStep::Running);
    assert!(desk.entry().is_none());
    for _ in 0..20_000 {
        if desk.step() == RunStep::Idle {
            break;
        }
        desk.tick();
    }
    let view = desk.machine.view();
    assert!(view.step == RunStep::Idle && view.why == PlayWhy::Foreign);
    assert!(desk.entry().is_none() && desk.orders().is_empty());
    desk.is_clean();
}

#[test]
fn with_the_gates_shut_only_an_old_entry_changes() {
    for old in [None, Some((Stage::Closed, PlayWhy::Offline))] {
        let mut desk = Desk::new(6, "");
        desk.core.shut_gates();
        let app = desk.app;
        if let Some((stage, why)) = old {
            desk.machine.note.set(app, stage, why);
        }
        desk.core.start_past_us(app);
        desk.tick();
        assert_eq!(desk.step(), RunStep::Running);
        for _ in 0..10 {
            desk.tick();
        }
        let new = old.map(|_| (Stage::Started, PlayWhy::Foreign));
        assert_eq!(desk.entry(), new);
        // The user hears of it in both cases.
        let view = desk.machine.view();
        assert!(view.app == app && view.why == PlayWhy::Foreign);
        assert_eq!(view.foreign, old.is_none());
    }
}

#[test]
fn the_same_game_past_us_in_each_step() {
    for step in [RunStep::Preparing, RunStep::Cloud, RunStep::Saving] {
        let mut desk = Desk::new(6, "sync_ms=3000");
        desk.start();
        desk.until(step);
        let before = desk.orders().len();
        desk.core.start_past_us(desk.app);
        for _ in 0..200 {
            desk.tick();
        }
        assert_eq!(desk.orders().len(), before, "{step:?}");
        assert_eq!(
            desk.entry(),
            Some((Stage::Started, PlayWhy::Foreign)),
            "{step:?}"
        );
        desk.is_clean();
    }
    // Another game does not hold up the exit step.
    let mut desk = Desk::new(6, "");
    desk.start();
    desk.until(RunStep::Running);
    desk.core.change(|spec| spec.play_ms = 60_000);
    desk.core.start_past_us(mock_app_id(21));
    desk.until(RunStep::Saving);
    assert_eq!(desk.orders(), ["1,2", "2,4"]);
    while desk.machine.is_open() {
        desk.tick();
    }
    assert!(desk.machine.view().foreign && desk.entry().is_none());
    desk.is_clean();
}

#[test]
fn done_in_steam_needs_a_state_that_says_so() {
    let mut desk = Desk::new(6, "up=fail");
    desk.play();
    let app = desk.app;
    let done = desk
        .machine
        .done_in_steam(app, &mut desk.core, &mut desk.paper);
    assert_eq!(done, PlayWhy::CloudFailed);
    assert!(desk.entry().is_some());
    desk.core.change(|spec| spec.up = "ok");
    for _ in 0..200 {
        desk.tick();
    }
    desk.machine.note.set(app, Stage::Started, PlayWhy::Crashed);
    let done = desk
        .machine
        .done_in_steam(app, &mut desk.core, &mut desk.paper);
    assert_eq!((done, desk.entry()), (PlayWhy::None, None));
}

#[test]
fn after_an_error_of_the_cloud_there_is_no_order_and_no_start() {
    for step in [RunStep::Cloud, RunStep::Running, RunStep::Saving] {
        let mut desk = Desk::new(6, "sync_ms=2000");
        desk.start();
        desk.until(step);
        let before = desk.orders().len();
        desk.core.break_cloud();
        assert_eq!(desk.end(), unsaved(PlayWhy::Crashed), "{step:?}");
        assert_eq!(desk.orders().len(), before);
        assert_eq!(desk.start(), PlayWhy::Failed);
        desk.is_clean();
    }
}

#[test]
fn notices_that_we_cannot_read() {
    for (cloud, orders) in [(false, 1), (true, 1)] {
        let mut desk = Desk::new(6, "");
        desk.start();
        desk.until(RunStep::Running);
        let seen_events = [PlayEvent::Strange { cloud }];
        let seen = desk.seen(&seen_events);
        desk.machine.tick(&seen, &mut desk.core, &mut desk.paper);
        assert_eq!(desk.end(), unsaved(PlayWhy::Crashed));
        assert_eq!(desk.orders().len(), orders);
    }
}

#[test]
fn stop_asks_once_and_only_for_our_game() {
    let mut desk = Desk::new(6, "play_ms=600000");
    let app = desk.app;
    assert!(!desk.machine.stop(app, &mut desk.core));
    desk.start();
    desk.until(RunStep::Running);
    desk.tick();
    assert!(!desk.machine.stop(app + 1, &mut desk.core));
    assert!(desk.machine.can_stop(app) && desk.machine.stop(app, &mut desk.core));
    assert!(!desk.machine.can_stop(app) && !desk.machine.stop(app, &mut desk.core));
    assert_eq!(desk.end(), ENDED);
    assert!(desk.now < 60_000);
    desk.is_clean();
}

// ---- the property test ----

/// A small generator, so that a failure can be repeated from its number.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        (x ^ x >> 31) % sides
    }
    fn pick(&mut self, from: &[&'static str]) -> &'static str {
        // Most of the time everything is fine, or no run would get far.
        match self.roll(3) {
            0 => from[self.roll(from.len() as u64) as usize],
            _ => from[0],
        }
    }
}

fn random_spec(dice: &mut Dice, spec: &mut PlaySpec) {
    spec.down = dice.pick(&[
        "ok",
        "conflict",
        "other",
        "fail",
        "silent",
        "wrong-app",
        "twice",
    ]);
    spec.up = dice.pick(&[
        "ok",
        "conflict",
        "other",
        "fail",
        "silent",
        "wrong-app",
        "twice",
        "late",
        "state",
    ]);
    spec.launch = dice.pick(&["ok", "error", "silent", "no-notice", "no-result", "zero"]);
    spec.script = dice.pick(&["none", "run"]);
    spec.lose = dice.pick(&["none", "install", "save", "empty", "notice"]);
    spec.play_ms = [300, 3000, 40_000][dice.roll(3) as usize];
    spec.sync_ms = [1, 200, 4000, 130_000][dice.roll(4) as usize];
    spec.own_sync = [0, 0, 0, 900, 700_000][dice.roll(5) as usize];
    spec.other_sync = [0, 0, 0, 900][dice.roll(4) as usize];
    spec.start_ms = [100, 100, 700, 5000][dice.roll(4) as usize];
    spec.deaf_look = dice.roll(4) == 0;
    // With neither a notice nor the right number nobody can know that a game runs.
    if spec.late_number > 0 && spec.launch == "no-notice" {
        spec.launch = "ok";
    }
    spec.processes = 1 + dice.roll(2) as u32;
    spec.elsewhere = dice.roll(6) == 0;
}

/// What each exit step and each later try has to keep to, beside the model of the mock.
fn check_orders(desk: &Desk, before: usize, stage: Option<Stage>, seed: u64) {
    if desk.core.journal_len() == before {
        return;
    }
    // Whether the run of the last order before the start came as far as the start.
    let journal = desk.core.journal();
    let mut lines = journal.iter().rev();
    let first = lines.find(|line| line.starts_with("LaunchApp") || line.ends_with("flags=2"));
    let launched = first.is_some_and(|line| line.starts_with("LaunchApp"));
    for line in desk.core.journal_from(before) {
        if let Some((_, form)) = line.split_once(" mode=") {
            let forms = [
                "1 flags=2",
                "4 flags=2",
                "2 flags=4",
                "4 flags=4",
                "2 flags=0",
            ];
            assert!(forms.contains(&form), "seed {seed}: {line}");
            let now = desk.machine.note().get(desk.app).map(|entry| entry.stage);
            let ready = [stage, now].contains(&Some(Stage::Closed));
            assert!(form != "2 flags=0" || ready, "seed {seed}: no stage 3");
            let own = desk.own_account || form != "2 flags=0";
            assert!(own, "seed {seed}: a try for another account");
            let thrown_out = desk.machine.takeover.is_some() && !desk.core.is_online();
            assert!(
                !thrown_out || !form.ends_with("flags=4") || !launched,
                "seed {seed}: an exit step beside stock Steam"
            );
        }
    }
}

fn one_life(seed: u64) -> (usize, usize) {
    let mut dice = Dice(seed);
    let mut desk = Desk::new([6, 6, 6, 22, 21][dice.roll(5) as usize], "");
    let late_number = [0, 0, 1, 2, 4, 6][dice.roll(6) as usize];
    desk.core.change(|spec| spec.late_number = late_number);
    let mut last = Vec::new();
    // Whether the machine goes on after a takeover does not matter to the cloud: the core is gone.
    let mut leaving = false;
    for _ in 0..120 {
        let before = desk.core.journal_len();
        let stage = desk.machine.note().get(desk.app).map(|entry| entry.stage);
        let action = dice.roll(24);
        last.push(action);
        match action {
            0..=5 => {
                desk.start();
            }
            6 => {
                desk.machine.cancel();
            }
            7 => desk.core.set_online(dice.roll(3) != 0),
            8 => {
                let mut roll = Dice(dice.roll(u64::MAX));
                desk.core.change(|spec| random_spec(&mut roll, spec));
            }
            9 if dice.roll(3) == 0 => {
                desk.kill();
                desk.own_account = true;
                leaving = false;
            }
            10 => {
                if desk.machine.quit(desk.now, dice.roll(2) == 0).is_ok() && dice.roll(2) == 0 {
                    desk.machine.core_ends(&mut desk.paper);
                    desk.kill();
                    leaving = false;
                }
            }
            11 if dice.roll(3) == 0 => {
                if dice.roll(3) == 0 {
                    desk.machine.end_session(desk.now);
                } else {
                    desk.machine.take_over(desk.now);
                }
                leaving = true;
            }
            12 if dice.roll(3) == 0 => {
                // Without a notice nobody can know which game it is.
                desk.core.change(|spec| {
                    if spec.launch == "no-notice" {
                        spec.launch = "ok";
                    }
                });
                // And while we wait for ours, the notices of the same game count for it.
                let own = dice.roll(2) == 0 && desk.step() != RunStep::Starting;
                let other = [21, 22].map(mock_app_id);
                let other = other.into_iter().find(|app| *app != desk.app);
                let app = if own { desk.app } else { other.unwrap() };
                desk.core.start_past_us(app);
            }
            13 => desk.window = dice.roll(4) != 0,
            14 => desk.paper.full = dice.roll(4) == 0,
            15 => desk.core.repair(desk.app),
            16 => {
                let seen = desk.seen(&[]);
                let app = desk.app;
                desk.machine.try_again(app, &seen, &mut desk.core);
            }
            // The user has said that he has closed it, and that Steam has the save.
            17 if !desk.core.is_running(desk.app) && !desk.core.is_only_here(desk.app) => {
                let app = desk.app;
                desk.machine
                    .done_in_steam(app, &mut desk.core, &mut desk.paper);
            }
            18 => {
                desk.machine.stop(desk.app, &mut desk.core);
            }
            19 if dice.roll(6) == 0 => desk.core.break_cloud(),
            20 if dice.roll(4) == 0 => {
                desk.machine.signed_out(&mut desk.paper);
                let note = desk.machine.note();
                let tries = note
                    .unsaved()
                    .iter()
                    .any(|entry| entry.stage == Stage::Closed);
                assert!(!desk.machine.is_open() && !tries, "seed {seed}");
                desk.own_account = dice.roll(2) == 0;
            }
            21 => desk.own_account = true,
            // The list was lost, and he has looked after all of them.
            22 if desk.machine.trouble() == Trouble::Bad
                && !desk.core.is_running(desk.app)
                && !desk.core.is_only_here(desk.app) =>
            {
                desk.machine
                    .done_in_steam(0, &mut desk.core, &mut desk.paper);
            }
            _ => {}
        }
        check_orders(&desk, before, stage, seed);
        for _ in 0..1 + dice.roll(12) {
            let before = desk.core.journal_len();
            let stage = desk.machine.note().get(desk.app).map(|entry| entry.stage);
            if dice.roll(40) == 0 {
                desk.tick_ms(60_000);
            } else {
                desk.tick();
            }
            check_orders(&desk, before, stage, seed);
            if leaving {
                let games = Some(desk.core.games_running());
                if desk.machine.leave(desk.now, games) == Leave::Now {
                    desk.machine.core_ends(&mut desk.paper);
                    desk.kill();
                    leaving = false;
                }
            }
        }
        let faults = desk.core.faults();
        assert!(
            faults.is_empty(),
            "seed {seed}: {faults:?} {last:?} {:?}",
            desk.core.journal()
        );
        // A save that is only on this PC is on the list, unless something still happens to it.
        let settled = !desk.machine.is_open() && !desk.core.is_running(desk.app);
        let listed =
            desk.machine.note().get(desk.app).is_some() || desk.machine.trouble() == Trouble::Bad;
        if settled && desk.app == mock_app_id(6) && !listed {
            assert!(
                !desk.core.is_only_here(desk.app),
                "seed {seed}: a save that nobody knows of {last:?} {:?}",
                desk.core.journal()
            );
        }
        // The disk never says that a save is better than we know.
        if let Some(entry) = desk.machine.note().get(desk.app) {
            let kept = desk.paper.note.get(desk.app);
            let kept = kept.map(|kept| kept.stage);
            assert!(
                desk.paper.spoiled || desk.paper.bad || kept <= Some(entry.stage) && kept.is_some(),
                "seed {seed}"
            );
        }
    }
    (desk.launches(), desk.orders().len())
}

#[test]
fn no_save_is_lost_in_ten_thousand_lives() {
    const THREADS: u64 = 4;
    let sums = std::thread::scope(|scope| {
        let part = |n: u64| {
            let seeds = (n..10_000).step_by(THREADS as usize);
            seeds
                .map(one_life)
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        };
        let threads: Vec<_> = (0..THREADS).map(|n| scope.spawn(move || part(n))).collect();
        let parts = threads.into_iter().map(|thread| thread.join().unwrap());
        parts.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    });
    // Lives in which nothing happens would prove nothing. Some lose their list and start no more.
    assert!(sums.0 > 20_000 && sums.1 > 40_000, "{sums:?}");
}
