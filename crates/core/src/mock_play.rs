//! Games and cloud saves of the mock: a small model of what the real core does with them.
//!
//! It has the decisions of `play.rs` in front of it, and it is their judge: `faults` lists every
//! order that could cost a save. Its clock only moves with `pass`, so a test can play an hour in
//! no time.

use crate::cloud::{Disk, FolderId, Item, Listing, Order, Root};
use crate::content::{STATE_INSTALLED, STATE_UPDATE};
use crate::mock::{hang, MockHang};
use crate::mock_apps::{mock_app, mock_app_id};
use crate::play::{
    Again, Closed, CloudKind, Down, Gates, Known, Launch, OpenRun, Play, PlayCore, PlayEvent,
    PlayFacts, Prepare, Ready, Saved, Steam, Valve,
};
use crate::CoreError;
use hushwisp_ipc::{Kind as AppKind, PlayReach, PlayWhy, INSTALLED, UPDATE_NEEDED};
use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::CStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::ERROR_GEN_FAILURE;

/// The keys of the mock for all this, with their defaults.
#[derive(Clone)]
pub struct PlaySpec {
    /// How a sync before and after a game ends.
    pub down: &'static str,
    pub up: &'static str,
    pub launch: &'static str,
    pub script: &'static str,
    pub play_ms: u32,
    pub sync_ms: u32,
    /// What is gone when a game ends.
    pub lose: &'static str,
    /// Length of a sync that the core itself makes when a game ends.
    pub own_sync: u32,
    /// The same, but of another game.
    pub other_sync: u32,
    /// From `LaunchApp` to the start of the game.
    pub start_ms: u32,
    /// How many steps the number of games is behind the notices.
    pub late_number: u32,
    /// An exit step without an upload finds no new files.
    pub deaf_look: bool,
    pub processes: u32,
    /// The cloud gets a newer file from another PC after each game.
    pub elsewhere: bool,
    /// For the host: made-up account folders, and whether a takeover throws us out.
    pub accounts: u32,
    pub kicked: bool,
    /// A game starts past us, 5 s after the start.
    pub foreign_game: bool,
}

const DOWN: [&str; 7] = [
    "ok",
    "conflict",
    "other",
    "fail",
    "silent",
    "wrong-app",
    "twice",
];
const UP: [&str; 9] = [
    "ok",
    "conflict",
    "other",
    "fail",
    "silent",
    "wrong-app",
    "twice",
    "late",
    "state",
];
const LAUNCH: [&str; 6] = ["ok", "error", "silent", "no-notice", "no-result", "zero"];
const SCRIPT: [&str; 3] = ["none", "run", "never"];
const LOSE: [&str; 5] = ["none", "install", "save", "empty", "notice"];

impl Default for PlaySpec {
    fn default() -> Self {
        Self {
            down: "ok",
            up: "ok",
            launch: "ok",
            script: "none",
            play_ms: 3000,
            sync_ms: 200,
            lose: "none",
            own_sync: 0,
            other_sync: 0,
            start_ms: 100,
            late_number: 0,
            deaf_look: false,
            processes: 1,
            elsewhere: false,
            accounts: 1,
            kicked: false,
            foreign_game: false,
        }
    }
}

impl PlaySpec {
    /// `Ok(false)` for a key of somebody else. `Err`: this value is not one of ours, as in
    /// `MockSpec::parse`.
    #[allow(clippy::result_unit_err)]
    pub fn set(&mut self, key: &str, value: &str) -> Result<bool, ()> {
        let one_of = |list: &[&'static str]| list.iter().copied().find(|v| *v == value).ok_or(());
        let number = |max: u32| value.parse().ok().filter(|n| *n <= max).ok_or(());
        match key {
            "down" => self.down = one_of(&DOWN)?,
            "up" => self.up = one_of(&UP)?,
            "launch" => self.launch = one_of(&LAUNCH)?,
            "script" => self.script = one_of(&SCRIPT)?,
            "lose" => self.lose = one_of(&LOSE)?,
            "play_ms" => self.play_ms = number(86_400_000)?,
            "sync_ms" => self.sync_ms = number(86_400_000)?,
            "own_sync" => self.own_sync = number(86_400_000)?,
            "other_sync" => self.other_sync = number(86_400_000)?,
            "start_ms" => self.start_ms = number(86_400_000)?,
            "late_number" => self.late_number = number(100)?,
            "deaf_look" => self.deaf_look = number(1)? == 1,
            "processes" => self.processes = number(2)?.max(1),
            "accounts" => self.accounts = number(9)?,
            "elsewhere" => self.elsewhere = number(1)? == 1,
            "kicked" => self.kicked = number(1)? == 1,
            "foreign_game" => self.foreign_game = number(1)? == 1,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

// Apps that are special, by their index.
const CLOUD_ON: u32 = 6;
const WITH_LICENCE: u32 = 7;
const NO_CLOUD: u32 = 21;
const CLOUD_OFF: u32 = 22;
const CLOUD_UNKNOWN: u32 = 23;
const VAC: u32 = 24;
const PROTECTED: u32 = 25;
const MULTIPLAYER: u32 = 26;
const THREE_OPTIONS: u32 = 27;
const UNKNOWN_CATEGORY: u32 = 28;
const NEVER_SYNCED: u32 = 29;

fn index(app: u32) -> u32 {
    app.wrapping_sub(mock_app_id(0)) / (mock_app_id(1) - mock_app_id(0))
}

fn is_special(n: u32) -> bool {
    n == CLOUD_ON || n == WITH_LICENCE || (NO_CLOUD..=NEVER_SYNCED).contains(&n)
}

/// A game of the mock has saves in the cloud.
fn has_cloud(n: u32) -> bool {
    is_special(n) && n != NO_CLOUD && n != WITH_LICENCE
}

/// Files by name, each with the number of its content.
type Files = BTreeMap<String, u64>;

struct Saves {
    here: Files,
    there: Files,
    /// The cloud as this PC has seen it last.
    known: Files,
    /// The newest content that each file ever had in the cloud.
    ever: Files,
    /// What the core has found changed and not uploaded. `None`: deleted.
    changed: BTreeMap<String, Option<u64>>,
    conflict: bool,
    /// The files at the start of a game. Only in the memory of the core.
    record: Option<Files>,
    /// The order before the start has ended well.
    ready: bool,
    folder: bool,
    /// Another number is another folder at the same place.
    install: Option<u8>,
}

impl Saves {
    fn new() -> Self {
        let files = Files::from([("slot1".to_owned(), 1), ("slot2".to_owned(), 2)]);
        Self {
            here: files.clone(),
            there: files.clone(),
            known: files.clone(),
            ever: files,
            changed: BTreeMap::new(),
            conflict: false,
            record: None,
            ready: false,
            folder: true,
            install: Some(1),
        }
    }
}

struct Job {
    app: u32,
    /// `None`: a sync of the core itself.
    order: Option<Order>,
    ends: Option<u64>,
}

struct Game {
    app: u32,
    starts: u64,
    ends: u64,
    running: bool,
    /// The second process has reported, and the first one has ended.
    second: [bool; 2],
    saved: bool,
    notices: bool,
    processes: u32,
    /// The core that has started it is gone.
    hidden: bool,
}

/// The orders, for a test in another process. Without a file they are only kept in memory.
#[derive(Clone, Default)]
pub(crate) struct Journal {
    file: Option<PathBuf>,
}

impl Journal {
    /// Only an existing folder gets the file.
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            file: folder.map(|folder| folder.join("journal")),
        }
    }

    /// Before the order is carried out. A test that cannot read it fails, so errors are ignored.
    pub fn order(&self, call: &str, app: u32, rest: &str) {
        self.line(&format!("{call} n={}{rest}", index(app)));
    }

    fn line(&self, line: &str) {
        let Some(path) = &self.file else {
            return;
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        let _ = file.and_then(|mut file| writeln!(file, "{line}"));
    }
}

struct State {
    spec: PlaySpec,
    now: u64,
    online: bool,
    events: Vec<PlayEvent>,
    jobs: VecDeque<Job>,
    games: Vec<Game>,
    /// How many of them ran at the end of each step before, the last one first.
    before: VecDeque<u32>,
    apps: HashMap<u32, Saves>,
    /// App, error and time of the answers to `launch`.
    results: Vec<(u32, i32, u64)>,
    script: Option<(u32, u64)>,
    /// The content that each content was made from.
    parents: Vec<u64>,
    foreign_at: Option<u64>,
    /// The next call that returns more than a number fails.
    broken: bool,
    no_more_orders: bool,
    /// The user has given the folder for saved games another place.
    moved: bool,
    journal: Vec<String>,
    faults: Vec<&'static str>,
    // Only for a mock that is a whole core.
    file: Journal,
    hang: MockHang,
    /// Games that are not ours, from the file `games`.
    outside: u32,
    /// Install states, as far as downloads have changed them.
    states: HashMap<u32, u32>,
    pages: &'static str,
    licence_accepted: bool,
    /// `foreign_game` counts from the first sign-in.
    foreign_waits: bool,
}

struct Model(RefCell<State>);

const SAVES: &str = "M:\\saves";
const INSTALLS: &str = "M:\\steamapps\\common";

impl State {
    fn saves(&mut self, app: u32) -> &mut Saves {
        self.apps.entry(app).or_insert_with(Saves::new)
    }

    fn fault(&mut self, what: &'static str) {
        self.file.line(&format!("fault: {what}"));
        self.faults.push(what);
    }

    fn new_content(&mut self, parent: u64) -> u64 {
        self.parents.push(parent);
        self.parents.len() as u64 - 1
    }

    /// Was `new` made from `old`?
    fn follows(&self, mut new: u64, old: u64) -> bool {
        while new > old {
            new = self.parents[new as usize];
        }
        new == old
    }

    fn runs(&self, app: u32) -> bool {
        // Of a game that nobody was told about before our core has died, nobody can know. One with
        // the cloud off is on no list: its saves never leave this PC.
        let listed = index(app) != CLOUD_OFF;
        self.games
            .iter()
            .filter(|game| game.app == app && game.running)
            .any(|game| !game.hidden || game.notices && listed)
    }

    fn count(&self) -> u32 {
        let games = self.games.iter();
        games.filter(|game| game.running && !game.hidden).count() as u32
    }

    fn syncing(&self, app: u32) -> bool {
        self.jobs.iter().any(|job| app == 0 || job.app == app)
    }

    /// The next moment at which something happens.
    fn next(&self) -> Option<u64> {
        let games = self.games.iter().flat_map(|game| {
            let half = game.starts + (game.ends - game.starts) / 2;
            [
                (!game.running).then_some(game.starts),
                (game.running && !game.saved).then_some(half),
                (game.running && game.saved).then_some(game.ends),
            ]
        });
        let job = self.jobs.front().map(|job| job.ends);
        // A job that has not begun does so at once.
        let job = job.map(|ends| ends.unwrap_or(self.now));
        games
            .chain([job, self.foreign_at])
            .flatten()
            .min()
            .map(|at| at.max(self.now))
    }

    fn pass(&mut self, ms: u64) {
        self.before.push_front(self.count());
        self.before.truncate(100);
        let end = self.now + ms;
        while let Some(at) = self.next().filter(|at| *at <= end) {
            self.now = at;
            self.happen();
        }
        self.now = end;
    }

    fn happen(&mut self) {
        let now = self.now;
        if self.foreign_at.is_some_and(|at| at <= now) {
            self.foreign_at = None;
            self.begin_game(mock_app_id(CLOUD_ON), 0);
        }
        self.work();
        for n in 0..self.games.len() {
            self.play(n);
        }
        self.games.retain(|game| !game.running || game.ends > now);
        // The end of a game may have begun a sync.
        self.work();
    }

    fn begin_game(&mut self, app: u32, wait: u64) {
        let starts = self.now + wait;
        self.games.push(Game {
            app,
            starts,
            ends: starts + u64::from(self.spec.play_ms).max(4),
            running: false,
            second: [false; 2],
            saved: false,
            notices: self.spec.launch != "no-notice",
            processes: self.spec.processes,
            hidden: false,
        });
    }

    fn play(&mut self, n: usize) {
        let now = self.now;
        let game = &mut self.games[n];
        let (app, notices) = (game.app, game.notices && !game.hidden);
        let mut events = Vec::new();
        let half = game.starts + (game.ends - game.starts) / 2;
        let mut save = false;
        let mut end = false;
        if !game.running && now >= game.starts {
            game.running = true;
            events.push(false);
            if game.processes == 2 && !game.second[0] {
                game.second[0] = true;
                events.push(false);
            }
        }
        if game.running && !game.saved && now >= half {
            game.saved = true;
            save = true;
            if game.processes == 2 && !game.second[1] {
                game.second[1] = true;
                events.push(true);
            }
        }
        if game.running && now >= game.ends {
            end = true;
            if self.spec.lose != "notice" {
                events.push(true);
            }
        }
        if notices {
            let events = events.into_iter();
            self.events
                .extend(events.map(|ended| PlayEvent::Game { app, ended }));
        }
        if save {
            let saves = self.saves(app);
            // A game that finds nothing makes a new save. If hushwisp has started it like that, the
            // start itself was the fault.
            let old = saves.here.get("slot1").or(saves.known.get("slot1"));
            let old = old.copied().unwrap_or(0);
            let next = self.new_content(old);
            let new = self.new_content(0);
            let saves = self.saves(app);
            saves.folder = true;
            saves.here.insert("slot1".to_owned(), next);
            saves.here.insert(format!("new{new}"), new);
        }
        if end {
            self.end_game(app);
        }
    }

    fn end_game(&mut self, app: u32) {
        let now = self.now;
        let lose = self.spec.lose;
        let elsewhere = self.spec.elsewhere.then(|| {
            let old = self.saves(app).there.get("slot2").copied().unwrap_or(0);
            self.new_content(old)
        });
        let saves = self.saves(app);
        saves.ready = false;
        if let Some(newer) = elsewhere {
            for files in [&mut saves.there, &mut saves.ever] {
                files.insert("slot2".to_owned(), newer);
            }
        }
        match lose {
            "install" => saves.install = None,
            "save" | "empty" => {
                saves.folder = lose == "empty";
                saves.here.clear();
            }
            _ => {}
        }
        for (app, ms) in [
            (app, self.spec.own_sync),
            (mock_app_id(THREE_OPTIONS), self.spec.other_sync),
        ] {
            if ms > 0 {
                self.jobs.push_back(Job {
                    app,
                    order: None,
                    ends: Some(now + u64::from(ms)),
                });
            }
        }
    }

    /// One job runs at a time.
    fn work(&mut self) {
        let now = self.now;
        while let Some(job) = self.jobs.front() {
            let (app, order) = (job.app, job.order);
            match job.ends {
                None => {
                    self.begin_job(app, order);
                    let length = u64::from(self.spec.sync_ms).max(1);
                    self.jobs[0].ends = Some(now + length);
                }
                Some(ends) if ends <= now => {
                    self.jobs.pop_front();
                    self.end_job(app, order);
                }
                Some(_) => break,
            }
        }
    }

    /// The steps on this PC come before the network.
    fn begin_job(&mut self, app: u32, order: Option<Order>) {
        let deaf = self.spec.deaf_look;
        let saves = self.saves(app);
        match order {
            Some(Order::Down | Order::Note) => {
                // Whether the core sees at this moment what it has missed before is not settled.
                // Here it does.
                let changed = saves.here.iter().filter(|(name, now)| {
                    saves.known.get(*name) != Some(now) && !saves.changed.contains_key(*name)
                });
                let changed: Vec<_> = changed
                    .map(|(name, now)| (name.clone(), Some(*now)))
                    .collect();
                saves.changed.extend(changed);
                if saves.record.is_none() {
                    saves.record = Some(saves.here.clone());
                }
            }
            Some(Order::Up | Order::Look) => {
                let Some(record) = saves.record.take() else {
                    return;
                };
                if deaf && order == Some(Order::Look) {
                    return;
                }
                for name in record.keys().filter(|name| !saves.here.contains_key(*name)) {
                    saves.changed.insert(name.clone(), None);
                }
                for (name, now) in &saves.here {
                    if saves.known.get(name) != Some(now) {
                        saves.changed.insert(name.clone(), Some(*now));
                    }
                }
            }
            Some(Order::Again) | None => {}
        }
    }

    fn end_job(&mut self, app: u32, order: Option<Order>) {
        let how = match order {
            Some(Order::Down) => self.spec.down,
            Some(Order::Up | Order::Again) => self.spec.up,
            Some(Order::Note) => {
                self.saves(app).ready = true;
                return;
            }
            Some(Order::Look) | None => return,
        };
        let up = order != Some(Order::Down);
        let result = match how {
            _ if !self.online => 3,
            "conflict" => 60,
            "other" => 108,
            "fail" => 2,
            _ if up => self.upload(app, how == "state"),
            _ => self.download(app),
        };
        let count = match how {
            "silent" => 0,
            "twice" => 2,
            _ => 1,
        };
        let app = if how == "wrong-app" { app + 10 } else { app };
        for _ in 0..count {
            self.events.push(PlayEvent::Synced { app, up, result });
        }
    }

    fn download(&mut self, app: u32) -> i32 {
        let saves = self.saves(app);
        if saves
            .record
            .as_ref()
            .is_some_and(|record| *record != saves.here)
        {
            // A game has saved in the meantime. No order of ours can prevent that.
            saves.conflict = true;
            return 60;
        }
        if !saves.changed.is_empty() && saves.there != saves.known {
            saves.conflict = true;
            return 60;
        }
        let there = saves.there.clone();
        for (name, new) in &there {
            let saves = self.saves(app);
            if saves.changed.contains_key(name) {
                continue;
            }
            let old = saves.here.insert(name.clone(), *new);
            saves.folder = true;
            if old.is_some_and(|old| !self.follows(*new, old)) {
                self.fault("a download has replaced a newer save");
            }
        }
        let saves = self.saves(app);
        saves.known = there;
        saves.record = Some(saves.here.clone());
        saves.ready = true;
        1
    }

    fn upload(&mut self, app: u32, only_say_so: bool) -> i32 {
        let saves = self.saves(app);
        if only_say_so {
            return 1;
        }
        if saves.changed.is_empty() {
            return 1;
        }
        if saves.there != saves.known {
            // What the real core does here can only be tested with a second PC.
            saves.conflict = true;
            return 60;
        }
        for (name, new) in std::mem::take(&mut saves.changed) {
            let saves = self.saves(app);
            let old = match new {
                Some(new) => {
                    saves.ever.insert(name.clone(), new);
                    saves.there.insert(name, new)
                }
                None => saves.there.remove(&name),
            };
            match (old, new) {
                (Some(_), None) => self.fault("a save was deleted in the cloud"),
                (Some(old), Some(new)) if !self.follows(new, old) => {
                    self.fault("an upload has replaced a newer save");
                }
                _ => {}
            }
        }
        let saves = self.saves(app);
        saves.known = saves.there.clone();
        1
    }

    fn note(&mut self, app: u32, line: String) {
        let state = self.state_of(app);
        self.file.line(&format!("{line} state={state}"));
        self.journal.push(line);
    }

    /// As `GetRemoteStorageSyncState` says it.
    fn state_of(&mut self, app: u32) -> i32 {
        if !has_cloud(index(app)) {
            return 0;
        }
        if self.syncing(app) {
            return 3;
        }
        let saves = self.saves(app);
        match (saves.conflict, saves.changed.is_empty()) {
            (true, _) => 7,
            (false, true) => 2,
            (false, false) => 5,
        }
    }

    fn sync(&mut self, app: u32, order: Order) -> bool {
        let (mode, flags) = order.form();
        let n = index(app);
        self.note(
            app,
            format!("SynchronizeApp n={n} mode={mode} flags={flags}"),
        );
        hang_if(self.hang == MockHang::Cloud);
        if app == 0 {
            self.fault("an order for app 0");
            return false;
        }
        if !has_cloud(n) {
            self.fault("an order for a game without a cloud");
            return false;
        }
        if self.no_more_orders {
            self.fault("an order after an error of the cloud");
        }
        if self.runs(app) {
            self.fault("an order for a game that runs");
        }
        if self.syncing(0) {
            self.fault("an order behind another one");
        }
        let moved = self.moved;
        let saves = self.saves(app);
        let mut faults = Vec::new();
        match order {
            Order::Down | Order::Note if saves.record.is_some() => {
                faults.push("a start over a record that is still open");
            }
            Order::Up | Order::Look => {
                match &saves.record {
                    None => faults.push("an exit step without a record"),
                    Some(record) => {
                        if !record.is_empty() && (saves.here.is_empty() || !saves.folder || moved) {
                            faults.push("an exit step with a missing folder");
                        }
                    }
                }
                if saves.install != Some(1) {
                    faults.push("an exit step without the install folder");
                }
            }
            _ => {}
        }
        for fault in faults {
            self.fault(fault);
        }
        if order == Order::Up && self.spec.up == "late" {
            // Of a job from before.
            let result = 1;
            self.events.push(PlayEvent::Synced {
                app,
                up: true,
                result,
            });
        }
        self.jobs.push_back(Job {
            app,
            order: Some(order),
            ends: None,
        });
        self.work();
        true
    }

    fn launch(&mut self, app: u32, option: u32) -> u64 {
        let n = index(app);
        self.note(app, format!("LaunchApp n={n} option={option}"));
        hang_if(self.hang == MockHang::Launch);
        if self.games.iter().any(|game| !game.hidden) {
            self.fault("a second game");
        }
        let saves = self.saves(app);
        if has_cloud(n) && (!saves.ready || saves.record.is_none()) {
            self.fault("a start without a good download");
        }
        if self.spec.launch == "zero" {
            return 0;
        }
        let (now, how) = (self.now, self.spec.launch);
        let error = if how == "error" { 46 } else { 0 };
        let there = match how {
            "silent" | "no-result" => u64::MAX,
            _ => now + 50,
        };
        self.results.push((app, error, there));
        if matches!(how, "ok" | "no-notice" | "no-result") {
            self.begin_game(app, self.spec.start_ms.into());
        }
        self.results.len() as u64
    }

    fn strange(&mut self) -> Result<(), CoreError> {
        if std::mem::take(&mut self.broken) {
            self.no_more_orders = true;
            return Err(CoreError::Os {
                op: "overrun",
                code: ERROR_GEN_FAILURE,
            });
        }
        Ok(())
    }

    fn text(&self, app: u32, key: &str) -> String {
        let n = index(app);
        let cloud = has_cloud(n);
        let yes = |ok: bool, text: &str| if ok { text.to_owned() } else { String::new() };
        if let Some(category) = key.strip_prefix("common/category/category_") {
            let there = match category {
                "2" | "22" => true,
                "23" => cloud && n != CLOUD_UNKNOWN,
                "8" => n == VAC,
                "1" => n == MULTIPLAYER,
                "200" => n == UNKNOWN_CATEGORY,
                _ => false,
            };
            return yes(there, "1");
        }
        match key {
            "common/type" => {
                let mut kind = "";
                mock_app(app, &mut |row| {
                    kind = match row.kind {
                        AppKind::Game => "game",
                        _ => "tool",
                    };
                });
                kind.to_owned()
            }
            "ufs/quota" => yes(cloud, "1000000"),
            "ufs/savefiles/0/root" => yes(cloud, "WinSavedGames"),
            "ufs/savefiles/0/path" => yes(cloud, &format!("Sample{n}/{{64BitSteamID}}")),
            "common/eulas/0/id" => yes(n == WITH_LICENCE, &format!("{app}_eula_0")),
            "common/eulas/0/url" => yes(
                n == WITH_LICENCE,
                &format!("https://{}{app}_eula_0", self.pages),
            ),
            "common/eulas/0/version" => yes(n == WITH_LICENCE, "1"),
            "config/launch/2/type" => yes(n == THREE_OPTIONS, "vr"),
            _ if key.starts_with("config/launch/") && key.ends_with("/executable") => {
                "sample.exe".to_owned()
            }
            _ if key.starts_with("config/launch/") && key.ends_with("/description") => {
                "Sample".to_owned()
            }
            _ => String::new(),
        }
    }
}

impl Model {
    fn state(&self) -> RefMut<'_, State> {
        self.0.borrow_mut()
    }
}

impl Valve for Model {
    fn options(&self, app: u32) -> Result<Option<Vec<u32>>, CoreError> {
        let three = index(app) == THREE_OPTIONS;
        Ok(Some(if three { vec![0, 2, 7] } else { vec![0] }))
    }
    fn up_to_date(&self, app: u32) -> bool {
        self.install_state(app)
            .is_ok_and(|state| state == Some(STATE_INSTALLED))
    }
    fn launch(&self, app: u32, option: u32) -> u64 {
        self.state().launch(app, option)
    }
    fn launch_result(&self, app: u32, handle: u64) -> Result<Launch, CoreError> {
        let state = self.state();
        let (of, error, at) = state.results[handle as usize - 1];
        Ok(match error {
            _ if at > state.now => Launch::Wait,
            0 if of == app => Launch::Started,
            _ => Launch::Failed(PlayWhy::Steam, error as u8),
        })
    }
    fn shut_down(&self, app: u32) -> bool {
        let mut state = self.state();
        let now = state.now;
        let games = state.games.iter_mut();
        let mut mine = games.filter(|game| game.app == app && game.running);
        mine.next().map(|game| game.ends = now + 50).is_some()
    }
    fn ticket(&self, _app: u32) -> bool {
        true
    }
    fn binaries(&self, _app: u32) -> Result<bool, CoreError> {
        Ok(true)
    }
    fn script(&self, app: u32) -> bool {
        let mut state = self.state();
        let end = match state.spec.script {
            "none" => return false,
            "run" => state.now + 300,
            _ => u64::MAX,
        };
        state.script = Some((app, end));
        true
    }
    fn script_running(&self) -> u32 {
        let state = self.state();
        state
            .script
            .filter(|(_, end)| *end > state.now)
            .map_or(0, |(app, _)| app)
    }
    fn other_session(&self) -> Result<bool, CoreError> {
        Ok(false)
    }
    fn cloud_on(&self, app: u32) -> (bool, bool) {
        (true, index(app) != CLOUD_OFF)
    }
    fn quota(&self, app: u32) -> Result<Option<(u64, u64)>, CoreError> {
        self.state().strange()?;
        Ok(has_cloud(index(app)).then_some((1_000_000, 900_000)))
    }
    fn last_state(&self, app: u32) -> i32 {
        if index(app) == NEVER_SYNCED {
            return 0;
        }
        Valve::state(self, app)
    }
    fn state(&self, app: u32) -> i32 {
        self.state().state_of(app)
    }
    fn syncing(&self, app: u32) -> bool {
        self.state().syncing(app)
    }
    fn times(&self, _app: u32) -> Result<Option<(u32, u32)>, CoreError> {
        Ok(Some((1_700_000_000, 1_700_000_100)))
    }
    fn sync(&self, app: u32, order: Order) -> bool {
        self.state().sync(app, order)
    }
}

impl Known for Model {
    fn signed_in(&self) -> bool {
        self.state().online
    }
    fn games(&self) -> Option<u32> {
        let state = self.state();
        let ours = match state.spec.late_number as usize {
            0 => state.count(),
            late => state.before.get(late - 1).copied().unwrap_or(0),
        };
        Some(ours.saturating_add(state.outside))
    }
    fn text(&self, app: u32, key: &CStr) -> Result<String, CoreError> {
        Ok(self.state().text(app, &key.to_string_lossy()))
    }
    fn install_state(&self, app: u32) -> Result<Option<u32>, CoreError> {
        if let Some(state) = self.state().states.get(&app) {
            return Ok(Some(*state));
        }
        let mut state = 0;
        mock_app(app, &mut |row| {
            if row.flags & INSTALLED != 0 {
                state |= STATE_INSTALLED;
            }
            if row.flags & UPDATE_NEEDED != 0 {
                state |= STATE_UPDATE;
            }
        });
        if is_special(index(app)) {
            state = STATE_INSTALLED;
        }
        Ok(Some(state))
    }
    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError> {
        let state = self.state().states.get(&app).copied();
        let there = state.is_none_or(|state| state & STATE_INSTALLED != 0);
        Ok(there.then(|| format!("{INSTALLS}\\{app}")))
    }
    fn may_remove(&self, app: u32) -> Result<bool, CoreError> {
        Ok(self.state().saves(app).install.is_some())
    }
    fn licences_accepted(&self, app: u32) -> Result<bool, CoreError> {
        Ok(index(app) != WITH_LICENCE || self.state().licence_accepted)
    }
    fn last_played(&self, _app: u32) -> Result<Option<u32>, CoreError> {
        Ok(Some(1_700_000_000))
    }
}

impl Disk for Model {
    fn list(&self, folder: &Path) -> Result<Listing, bool> {
        let item = |name: String, folder| {
            Some(Item {
                name,
                folder,
                link: false,
            })
        };
        let mut items = Vec::new();
        if let Ok(rest) = folder.strip_prefix(INSTALLS) {
            let app = rest.to_string_lossy().parse().map_err(|_| true)?;
            if self.state().saves(app).install.is_none() {
                return Err(true);
            }
            items.push(item("sample.exe".to_owned(), false));
            if index(app) == PROTECTED {
                items.push(item("EasyAntiCheat.dll".to_owned(), false));
            }
        } else {
            let name = folder
                .strip_prefix(SAVES)
                .map_err(|_| true)?
                .to_string_lossy();
            let n = name.strip_prefix("Sample").and_then(|n| n.parse().ok());
            let mut state = self.state();
            let saves = state.saves(mock_app_id(n.ok_or(true)?));
            if !saves.folder {
                return Err(true);
            }
            items.extend(saves.here.keys().map(|name| item(name.clone(), false)));
        }
        Ok(Box::new(items.into_iter()))
    }
    fn id(&self, folder: &Path) -> Option<FolderId> {
        let app = folder.file_name()?.to_string_lossy().parse().ok()?;
        let file = [self.state().saves(app).install?; 16];
        Some(FolderId { volume: 1, file })
    }
    fn is_fixed(&self, _folder: &Path) -> bool {
        true
    }
    fn made(&self, _folder: &Path) -> Option<u64> {
        Some(1_600_000_000)
    }
    fn known(&self, _root: Root) -> Option<PathBuf> {
        let moved = self.state().moved;
        Some(if moved { "M:\\moved" } else { SAVES }.into())
    }
}

/// The made-up core for `PlayCore`.
pub struct MockPlay {
    play: Play,
    model: Model,
}

const GONE: &str = "a save is gone";
const FOREIGN_AFTER: u64 = 5000;

fn hang_if(yes: bool) {
    if yes {
        hang();
    }
}

const OPEN: Gates = Gates {
    play: true,
    read: true,
};

impl MockPlay {
    pub fn new(spec: PlaySpec) -> Self {
        let foreign_at = spec.foreign_game.then_some(FOREIGN_AFTER);
        Self {
            play: Play::with(OPEN),
            model: Model(RefCell::new(State {
                spec,
                now: 0,
                online: true,
                events: Vec::new(),
                jobs: VecDeque::new(),
                games: Vec::new(),
                before: VecDeque::new(),
                apps: HashMap::new(),
                results: Vec::new(),
                script: None,
                // 0 stands for no content, 1 and 2 are the first files.
                parents: vec![0, 0, 0],
                foreign_at,
                broken: false,
                no_more_orders: false,
                moved: false,
                journal: Vec::new(),
                faults: Vec::new(),
                file: Journal::default(),
                hang: MockHang::None,
                outside: 0,
                states: HashMap::new(),
                pages: "",
                licence_accepted: false,
                foreign_waits: false,
            })),
        }
    }

    /// The part of a whole core, which nobody has signed in yet.
    pub(crate) fn of_core(spec: PlaySpec, hang: MockHang, file: Journal) -> Self {
        let core = Self::new(spec);
        let mut state = core.model.state();
        state.online = false;
        state.foreign_waits = state.foreign_at.take().is_some();
        (state.hang, state.file) = (hang, file);
        drop(state);
        core
    }

    pub(crate) fn set_outside(&self, games: u32) {
        self.model.state().outside = games;
    }

    /// A download or an uninstall has changed the files of a game.
    pub(crate) fn set_install(&mut self, app: u32, install: u32) {
        let mut state = self.model.state();
        state.states.insert(app, install);
        let installed = install & STATE_INSTALLED != 0;
        state.saves(app).install = installed.then_some(1);
    }

    /// What the page of a game has changed or asks for.
    pub(crate) fn set_licence(&mut self, pages: &'static str, accepted: bool) {
        let mut state = self.model.state();
        state.pages = pages;
        state.licence_accepted |= accepted;
    }

    pub(crate) fn known(&self) -> &dyn Known {
        &self.model
    }

    /// The last words of the judge.
    pub(crate) fn close(&self) {
        if self.faults().contains(&GONE) {
            self.model.state().file.line(&format!("fault: {GONE}"));
        }
    }

    /// One frame of the core, `ms` after the last one.
    pub fn step(&mut self, ms: u32) -> Vec<PlayEvent> {
        let mut state = self.model.state();
        state.pass(ms.into());
        let events = std::mem::take(&mut state.events);
        drop(state);
        for event in &events {
            self.play.notice(*event);
        }
        events
    }

    /// For other results from now on.
    pub fn change(&mut self, change: impl FnOnce(&mut PlaySpec)) {
        change(&mut self.model.state().spec);
    }

    pub fn games_running(&self) -> u32 {
        self.model.games().unwrap_or(0)
    }

    pub fn set_online(&mut self, online: bool) {
        let mut state = self.model.state();
        state.online = online;
        if online && std::mem::take(&mut state.foreign_waits) {
            state.foreign_at = Some(state.now + FOREIGN_AFTER);
        }
    }

    pub fn is_online(&self) -> bool {
        self.model.signed_in()
    }

    /// Also a game that a core has left behind.
    pub fn is_running(&self, app: u32) -> bool {
        self.model.state().runs(app)
    }

    /// A game that nobody has ordered here.
    pub fn start_past_us(&mut self, app: u32) {
        self.model.state().begin_game(app, 0);
    }

    /// The core does something that it must not, in the next call that can show it.
    pub fn break_cloud(&mut self) {
        self.model.state().broken = true;
    }

    /// The core looks at another place for the saves from now on. The old one stays as it is.
    pub fn move_saves(&mut self) {
        self.model.state().moved = true;
    }

    /// What the shipped program has until the live tests have passed.
    pub fn shut_gates(&mut self) {
        self.play = Play::with(Gates {
            play: false,
            read: false,
        });
    }

    /// The process has died, and a new one has its own core. The files stay as they are, and a game
    /// that runs goes on without anybody who knows of it.
    pub fn restart(&mut self) {
        self.play = Play::with(OPEN);
        let mut state = self.model.state();
        state.jobs.clear();
        state.events.clear();
        state.results.clear();
        state.script = None;
        state.before.clear();
        (state.broken, state.no_more_orders) = (false, false);
        let State { games, apps, .. } = &mut *state;
        games.retain(|game| game.running);
        games.iter_mut().for_each(|game| game.hidden = true);
        for saves in apps.values_mut() {
            saves.record = None;
            saves.ready = false;
        }
    }

    /// Puts back the folders that `lose` has taken.
    pub fn repair(&mut self, app: u32) {
        let mut state = self.model.state();
        let saves = state.saves(app);
        saves.install = Some(1);
        saves.folder = true;
    }

    /// Every order, with its arguments. The apps go by their index.
    pub fn journal(&self) -> Vec<String> {
        self.journal_from(0)
    }

    pub fn journal_from(&self, start: usize) -> Vec<String> {
        self.model.state().journal[start..].to_vec()
    }

    pub fn journal_len(&self) -> usize {
        self.model.state().journal.len()
    }

    /// What must never happen, and has. Empty if every save is still somewhere.
    pub fn faults(&self) -> Vec<&'static str> {
        let state = self.model.state();
        let mut faults = state.faults.clone();
        for saves in state.apps.values() {
            for (name, content) in &saves.ever {
                let there = |files: &Files| {
                    files
                        .get(name)
                        .is_some_and(|now| state.follows(*now, *content))
                };
                if !there(&saves.here) && !there(&saves.there) {
                    faults.push(GONE);
                }
            }
        }
        faults
    }

    /// Something on this PC is newer than in the cloud.
    pub fn is_only_here(&self, app: u32) -> bool {
        let mut state = self.model.state();
        let saves = state.saves(app);
        let files = saves.here.iter();
        let pairs: Vec<_> = files
            .map(|(name, now)| (*now, saves.there.get(name).copied()))
            .collect();
        pairs
            .iter()
            .any(|(now, there)| there.is_none_or(|there| !state.follows(there, *now)))
    }

    /// The cloud has everything that is on this PC.
    pub fn is_backed_up(&self, app: u32) -> bool {
        let mut state = self.model.state();
        let saves = state.saves(app);
        saves
            .here
            .iter()
            .all(|(name, now)| saves.there.get(name) == Some(now))
    }
}

/// `Play` and what it asks, borrowed apart from each other.
macro_rules! parts {
    ($self:ident) => {{
        let MockPlay { play, model } = $self;
        let steam = Steam {
            valve: &*model,
            known: &*model,
            disk: &*model,
        };
        (play, steam)
    }};
}

impl PlayCore for MockPlay {
    fn watches_saves(&self) -> bool {
        self.play.watches_saves()
    }
    fn play_reach(&self) -> PlayReach {
        self.play.reach(true)
    }
    fn play_facts(&mut self, app: u32) -> Result<PlayFacts, CoreError> {
        let (play, steam) = parts!(self);
        play.facts(steam, app)
    }
    fn prepare(&mut self, app: u32, step: Prepare) -> Result<Ready, CoreError> {
        let (play, steam) = parts!(self);
        play.prepare(steam, app, step)
    }
    fn run_open(&mut self, app: u32, option: u32) -> Result<Result<OpenRun, PlayWhy>, CoreError> {
        let (play, steam) = parts!(self);
        play.run_open(steam, app, option)
    }
    fn run_down(&mut self, run: &mut OpenRun, seen: Option<i32>) -> Result<Down, CoreError> {
        self.model.state().strange()?;
        let (play, steam) = parts!(self);
        play.run_down(steam, run, seen)
    }
    fn run_start(&mut self, run: &mut OpenRun) -> Result<(), CoreError> {
        let (play, steam) = parts!(self);
        play.run_start(steam, run)
    }
    fn run_started(&mut self, run: &OpenRun) -> Result<Launch, CoreError> {
        let (play, steam) = parts!(self);
        play.run_started(steam, run)
    }
    fn run_close(&mut self, run: OpenRun, online: bool) -> Result<Closed, CoreError> {
        self.model.state().strange()?;
        let (play, steam) = parts!(self);
        play.run_close(steam, run, online)
    }
    fn saved(&mut self, app: u32) -> Result<Saved, CoreError> {
        self.model.state().strange()?;
        let (play, steam) = parts!(self);
        Ok(play.saved(steam, app))
    }
    fn save_again(&mut self, app: u32) -> Result<Again, CoreError> {
        let (play, steam) = parts!(self);
        play.save_again(steam, app)
    }
    fn stop_game(&mut self, app: u32) -> Result<bool, CoreError> {
        let (play, steam) = parts!(self);
        Ok(play.stop_game(steam, app))
    }
    fn cloud_kind(&mut self, app: u32) -> Result<Option<CloudKind>, CoreError> {
        let (play, steam) = parts!(self);
        play.cloud_kind(steam, app)
    }
    fn settled(&mut self, app: u32) -> Result<bool, CoreError> {
        let (play, steam) = parts!(self);
        play.settled(steam, app)
    }
    fn folders_there(&mut self, app: u32) -> Result<bool, CoreError> {
        let (play, steam) = parts!(self);
        play.folders_there(steam, app)
    }
    fn clash(&mut self, app: u32) -> Result<Option<(u32, u32)>, CoreError> {
        let (play, steam) = parts!(self);
        play.clash(steam, app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_their_values() {
        let mut spec = PlaySpec::default();
        for (key, value) in [
            ("down", "conflict"),
            ("up", "late"),
            ("launch", "zero"),
            ("script", "never"),
            ("lose", "empty"),
            ("play_ms", "10"),
            ("sync_ms", "0"),
            ("own_sync", "5"),
            ("other_sync", "5"),
            ("start_ms", "5"),
            ("late_number", "6"),
            ("deaf_look", "1"),
            ("processes", "2"),
            ("accounts", "0"),
            ("elsewhere", "1"),
            ("kicked", "1"),
            ("foreign_game", "0"),
        ] {
            assert_eq!(spec.set(key, value), Ok(true), "{key}");
            for bad in ["", "OK", "-1", "99999999999"] {
                assert_eq!(spec.set(key, bad), Err(()), "{key}={bad}");
            }
        }
        assert!(spec.down == "conflict" && spec.elsewhere && spec.processes == 2);
        assert_eq!(spec.set("apps", "5"), Ok(false));
        assert_eq!(spec.set("down", "late"), Err(()));
    }

    /// The judge is only worth something if it sees what is wrong.
    #[test]
    fn the_model_notices_bad_orders() {
        let app = mock_app_id(CLOUD_ON);
        let faults = |orders: &[(Order, u64)], play: bool| {
            let core = MockPlay::new(PlaySpec::default());
            for (order, ms) in orders {
                Valve::sync(&core.model, app, *order);
                core.model.state().pass(*ms);
            }
            if play {
                core.model.state().begin_game(app, 0);
                core.model.state().pass(4000);
                // The folder is gone, and with it all files.
                core.model.state().saves(app).here.clear();
                Valve::sync(&core.model, app, Order::Up);
                core.model.state().pass(4000);
            }
            core.faults()
        };
        assert!(faults(&[(Order::Down, 500), (Order::Up, 500)], false).is_empty());
        let late = faults(&[(Order::Up, 500)], false);
        assert_eq!(late, ["an exit step without a record"]);
        let twice = faults(&[(Order::Down, 0), (Order::Up, 500)], false);
        assert_eq!(twice, ["an order behind another one"]);
        let gone = faults(&[(Order::Down, 500)], true);
        assert!(gone.contains(&"an exit step with a missing folder"));
        assert!(gone.contains(&"a save was deleted in the cloud"));
        assert!(gone.contains(&"a save is gone"));
    }

    #[test]
    fn facts_of_the_special_games() {
        let mut core = MockPlay::new(PlaySpec::default());
        for (n, why, cloud) in [
            (CLOUD_ON, PlayWhy::None, 3),
            (WITH_LICENCE, PlayWhy::Licence, 1),
            (NO_CLOUD, PlayWhy::None, 1),
            (CLOUD_OFF, PlayWhy::None, 2),
            (CLOUD_UNKNOWN, PlayWhy::CloudUnknown, 0),
            (VAC, PlayWhy::Online, 3),
            (PROTECTED, PlayWhy::AntiCheat, 3),
            (MULTIPLAYER, PlayWhy::Online, 3),
            (THREE_OPTIONS, PlayWhy::None, 3),
            (UNKNOWN_CATEGORY, PlayWhy::Online, 3),
            (NEVER_SYNCED, PlayWhy::CloudUnknown, 0),
        ] {
            let facts = core.play_facts(mock_app_id(n)).unwrap();
            assert_eq!((facts.why, facts.cloud as u8), (why, cloud), "{n}");
            assert_eq!(facts.can, why == PlayWhy::None);
            if n == THREE_OPTIONS {
                assert!(facts.options.iter().map(|o| o.number).eq([0, 7]));
            }
        }
        assert!(core.journal().is_empty());
    }
}
