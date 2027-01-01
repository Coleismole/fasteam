//! Downloads, library folders and the page of one game: what the host has said about them, which
//! clicks it has not answered yet, and the question that is open.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    Act, AppInfo, Downloads as Picture, Entry, Folder, Page as WebPage, Part, Reach, Run, Step,
    UiMsg, Watch, Why, CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, INSTALLED,
    LIMIT_OF_STEAM, MINUTES_KNOWN, PARTLY, PLAYED_KNOWN,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::library::Unfinished;
use crate::{
    fonts, text, Aim, App, Ask, Downloads, Game, Job, Line, LineKind, Main, MenuChoice, Page, Tab,
};

/// Shortest time between two pictures that differ in numbers only.
const REDRAW: Duration = Duration::from_millis(900);

/// So long after something has moved, a click of the mouse may have been meant for what stood there
/// before. The second click of a double click comes within this time.
pub const SETTLE: Duration = Duration::from_millis(500);

#[cfg(test)]
pub use crate::tests::Clock;
#[cfg(not(test))]
pub use std::time::Instant as Clock;

/// Mbit/s of the choices after "As set in Steam".
const LIMITS: [u32; 6] = [5, 10, 25, 50, 100, 250];

/// A click that the host has not answered yet.
struct Open {
    request: u32,
    act: Act,
    app: u32,
}

/// How long the host has to describe a game before a choice from its menu is forgotten.
const WISH: Duration = Duration::from_secs(2);

/// What has to be confirmed. No `Debug`: a path says what somebody owns.
struct Question {
    act: Act,
    app: u32,
    /// What the question was asked about. It closes when this changes.
    flags: u8,
    path: String,
    /// The flags of its row, which can change before a new description comes.
    row: u8,
    /// To install into, the one with the most free space first.
    folders: Vec<Folder>,
    chosen: usize,
}

#[derive(Default)]
pub struct Content {
    picture: Option<Picture>,
    /// When the numbers of the picture were last drawn.
    drawn: Option<Instant>,
    folders: Vec<Folder>,
    /// App whose page is open.
    page: Option<u32>,
    info: Option<AppInfo>,
    question: Option<Question>,
    /// Chosen in the menu of the list. It is asked once the host has described the game.
    wish: Option<(Act, Instant)>,
    /// The game that the open menu is about, wherever its row has gone.
    menu: Option<u32>,
    open: Vec<Open>,
    last_request: u32,
    /// App and text of the last "no". 0 for what is not about an app.
    refused: Option<(u32, String)>,
    /// Left to do for "Update all", and the request that it waits for.
    rest: VecDeque<u32>,
    awaited: Option<u32>,
    /// What "Update all" was refused so far.
    refusals: Vec<(u32, String)>,
    /// A speed limit that was chosen while the one before had no answer.
    next_limit: Option<u32>,
    watched: Option<Watch>,
    said: String,
    /// When something that can be clicked has last moved, come or gone.
    moved: Option<Instant>,
    /// When the mouse button went down on a button of ours.
    pressed: Option<Instant>,
}

impl Content {
    pub fn moved_now(&mut self) {
        self.moved = Some(Clock::now());
    }

    #[cfg(test)]
    pub fn take_moved(&mut self) -> bool {
        self.moved.take().is_some()
    }

    /// Whether the click that ends now was meant for what it hits.
    fn steady(&mut self) -> bool {
        let at = self.pressed.take().unwrap_or_else(Clock::now);
        let after = |moved| at.saturating_duration_since(moved) >= SETTLE;
        self.moved.is_none_or(after)
    }

    /// When the mouse button went down for the click that ends now.
    pub fn press(&self) -> Instant {
        self.pressed.unwrap_or_else(Clock::now)
    }

    /// Whether nothing that can be clicked has moved shortly before `press`.
    pub fn calm(&self) -> bool {
        let moved = |at| self.press().saturating_duration_since(at) < SETTLE;
        !self.moved.is_some_and(moved)
    }

    /// App whose page is open.
    pub fn page(&self) -> Option<u32> {
        self.page
    }

    #[cfg(test)]
    pub fn last_request(&self) -> u32 {
        self.last_request
    }

    fn entries(&self) -> &[Entry] {
        self.picture.as_ref().map_or(&[], |p| &p.entries)
    }

    fn run(&self) -> Run {
        self.picture.as_ref().map_or(Run::Idle, |p| p.run)
    }

    fn reach(&self) -> Option<Reach> {
        self.picture.as_ref().map(|p| p.reach)
    }

    /// The job of an app. One that has ended may stand beside a new one, which counts more.
    fn job(&self, app: u32) -> Option<&Entry> {
        let any = || self.entries().iter().find(|job| job.id == app);
        self.active(app).or_else(any)
    }

    fn running(&self) -> Option<&Entry> {
        self.entries().iter().find(|job| job.step == Step::Running)
    }

    /// The job of an app that has not ended.
    fn active(&self, app: u32) -> Option<&Entry> {
        let mut jobs = self.entries().iter();
        jobs.find(|job| job.id == app && !ended(job))
    }

    /// Quit and Sign out would stop them. An uninstall is not stopped, the host refuses them then.
    pub fn unfinished_downloads(&self) -> bool {
        let mut jobs = self.entries().iter();
        jobs.any(|job| job.act != Act::Uninstall && !ended(job))
    }

    /// Not on a line that has ended while the same app has a new job: the host knows only the app.
    fn can_remove(&self, job: &Entry) -> bool {
        can_remove(job) && !(ended(job) && self.active(job.id).is_some())
    }

    /// False if only numbers have changed and the last ones were drawn a moment ago.
    fn set_picture(&mut self, new: Picture, now: Instant) -> bool {
        let same = |old: &Picture| {
            let still = |(a, b): (&Entry, &Entry)| {
                let b = Entry {
                    done: a.done,
                    total: a.total,
                    ..*b
                };
                *a == b
            };
            (old.reach, old.run, old.held, old.limit_kbps)
                == (new.reach, new.run, new.held, new.limit_kbps)
                && old.entries.len() == new.entries.len()
                && old.entries.iter().zip(&new.entries).all(still)
        };
        let recent = |at: Instant| now.saturating_duration_since(at) < REDRAW;
        let skip = self.picture.as_ref().is_some_and(same) && self.drawn.is_some_and(recent);
        self.picture = Some(new);
        if !skip {
            self.drawn = Some(now);
        }
        !skip
    }

    /// The first job of `new` that is new or stands somewhere else than before.
    fn moved(&self, new: &Picture) -> Option<Entry> {
        // What was there before this window is no news.
        let old = self.picture.as_ref()?;
        let moved = |job: &&Entry| {
            let before = old.entries.iter().find(|old| old.id == job.id);
            before.is_none_or(|old| (old.step, old.act, old.part) != (job.step, job.act, job.part))
        };
        // What runs or has failed says more than what waits.
        let mut jobs: Vec<&Entry> = new.entries.iter().filter(moved).collect();
        jobs.sort_by_key(|job| match job.step {
            Step::Failed => 0,
            Step::Running => 1,
            Step::Finished | Step::Paused => 2,
            Step::Waiting => 3,
        });
        jobs.first().map(|job| **job)
    }

    fn busy(&self, app: u32) -> bool {
        self.open.iter().any(|open| open.app == app)
    }

    /// The message for a click. `None` while the same click has no answer yet.
    fn start(&mut self, act: Act, app: u32, arg: u32) -> Option<UiMsg> {
        let twice = |open: &Open| open.app == app && (app != 0 || open.act == act);
        if self.open.iter().any(twice) {
            return None;
        }
        self.last_request = self.last_request.wrapping_add(1);
        let request = self.last_request;
        self.open.push(Open { request, act, app });
        Some(UiMsg::Change {
            request,
            act,
            app,
            arg,
        })
    }

    /// The host has answered. Returns what has waited for that.
    fn done(&mut self, request: u32, why: Why, code: u8) -> Option<UiMsg> {
        let at = self.open.iter().position(|open| open.request == request)?;
        let open = self.open.swap_remove(at);
        let refusal = (why != Why::None).then(|| (open.app, text::why(why, code)));
        if self.awaited == Some(request) {
            self.awaited = None;
            self.refusals.extend(refusal);
            // The next one would get the same answer.
            if matches!(why, Why::QueueFull | Why::SignedOut | Why::Blocked) {
                self.rest.clear();
            }
            let next = self.next_of_all();
            if next.is_none() {
                self.tell_refusals();
            }
            return next;
        }
        if refusal.is_some() {
            self.refused = refusal;
        }
        if open.act == Act::Limit {
            let kbps = self.next_limit.take()?;
            return self.start(Act::Limit, 0, kbps);
        }
        None
    }

    /// "Update all" is through.
    fn tell_refusals(&mut self) {
        let mut all = std::mem::take(&mut self.refusals);
        if all.len() > 1 {
            let reasons: Vec<&str> = all.iter().map(|(_, text)| text.as_str()).collect();
            all = vec![(0, text::refused(&reasons))];
        }
        if let Some(refusal) = all.pop() {
            self.refused = Some(refusal);
        }
    }

    fn next_of_all(&mut self) -> Option<UiMsg> {
        while let Some(app) = self.rest.pop_front() {
            if self.active(app).is_some() {
                continue;
            }
            if let Some(msg) = self.start(Act::Update, app, 0) {
                self.awaited = Some(self.last_request);
                return Some(msg);
            }
        }
        None
    }

    fn close_page(&mut self) {
        self.page = None;
        self.info = None;
        self.question = None;
        self.wish = None;
        self.refused = None;
    }

    /// Nothing of this user may be left. The folders and what the core allows belong to the PC.
    pub fn sign_in_ended(&mut self) {
        self.close_page();
        self.menu = None;
        self.open.clear();
        self.rest.clear();
        self.awaited = None;
        self.refusals.clear();
        self.next_limit = None;
        self.said.clear();
        if let Some(picture) = &mut self.picture {
            picture.entries.clear();
            picture.run = Run::Idle;
            picture.rate = 0;
        }
    }

    fn usable_folders(&self) -> Vec<Folder> {
        let mut folders: Vec<Folder> = self.folders.iter().filter(|f| f.usable).cloned().collect();
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.free));
        folders
    }

    /// The description of the app whose page is open.
    fn page_info(&self) -> Option<&AppInfo> {
        self.info.as_ref().filter(|info| Some(info.id) == self.page)
    }

    /// Whether the page offers this for its app.
    fn offers(&self, act: Act, named: bool) -> bool {
        let Some(info) = self.page_info() else {
            return false;
        };
        let can = |flag| info.can & flag != 0 && self.active(info.id).is_none();
        match act {
            Act::Install => can(CAN_INSTALL),
            Act::Update => can(CAN_UPDATE),
            Act::Verify => can(CAN_VERIFY),
            // The question must name the game and the whole folder.
            Act::Uninstall => can(CAN_UNINSTALL) && named && whole(&info.path),
            _ => false,
        }
    }

    /// Opens a question about the game on the page, or about a job that runs.
    fn ask(&mut self, act: Act, app: u32, (named, row): (bool, u8)) {
        self.refused = None;
        self.wish = None;
        let mut question = Question {
            act,
            app,
            flags: 0,
            path: String::new(),
            row,
            folders: Vec::new(),
            chosen: 0,
        };
        if act != Act::Remove {
            if self.page != Some(app) || !self.offers(act, named) {
                return;
            }
            let Some(info) = self.page_info() else { return };
            (question.flags, question.path) = (info.flags, info.path.clone());
        }
        if act == Act::Install {
            question.folders = self.usable_folders();
            if question.folders.is_empty() {
                self.refused = Some((app, text::why(Why::Folder, 0)));
                return;
            }
        }
        self.question = Some(question);
    }

    /// Closes the question if it is about something that is no longer so.
    fn check_question(&mut self, row: impl Fn(u32) -> (bool, u8)) {
        let Some(mut question) = self.question.take() else {
            return;
        };
        let app = question.app;
        let still = match question.act {
            Act::Remove => self.job(app).is_some_and(|job| job.step == Step::Running),
            act => {
                let (named, flags) = row(app);
                self.page == Some(app)
                    && self.offers(act, named)
                    && flags == question.row
                    && self.page_info().is_some_and(|info| {
                        info.flags == question.flags && info.path == question.path
                    })
            }
        };
        // Free space may change, but the choice must not move to another folder.
        let mut there = true;
        for folder in &mut question.folders {
            let same = |f: &&Folder| f.usable && (f.index, &f.path) == (folder.index, &folder.path);
            match self.folders.iter().find(same) {
                Some(now) => folder.free = now.free,
                None => there = false,
            }
        }
        if still && there {
            self.question = Some(question);
        }
    }

    /// "Yes" to the question.
    fn confirm(&mut self) -> Option<UiMsg> {
        let question = self.question.take()?;
        let folder = question.folders.get(question.chosen);
        let arg = folder.map_or(0, |folder| folder.index.into());
        self.start(question.act, question.app, arg)
    }

    /// The new watch, if the host does not have it yet.
    fn watch(&mut self, wanted: Option<Watch>) -> Option<UiMsg> {
        // The host forgets it when the sign-in ends, and starts with nothing.
        let before = match wanted {
            Some(_) => self.watched.unwrap_or(Watch::Nothing),
            None => {
                self.watched = None;
                return None;
            }
        };
        self.watched = wanted;
        wanted.filter(|w| *w != before).map(UiMsg::Watch)
    }

    fn status(&self) -> String {
        match (self.run(), self.running()) {
            (Run::Idle, _) => text::NO_DOWNLOAD.to_owned(),
            (Run::Paused, _) => text::PAUSED.to_owned(),
            (Run::GameRuns, _) => text::GAME_RUNS.to_owned(),
            (Run::Running, Some(job)) if job.part != Part::Download => sentence(text::step(job)),
            (Run::Running, Some(_)) => {
                text::downloading_at(self.picture.as_ref().map_or(0, |picture| picture.rate))
            }
            (Run::Running, None) => text::JOBS_WAIT.to_owned(),
        }
    }

    fn can_pause(&self) -> bool {
        let uninstalls = self.running().is_some_and(|j| j.act == Act::Uninstall);
        self.run() != Run::Idle && !uninstalls
    }

    fn pause_text(&self) -> &'static str {
        match self.run() {
            Run::Paused => text::RESUME,
            _ => text::PAUSE_ALL,
        }
    }

    /// The one behind the running one is next already.
    fn can_go_first(&self, job: &Entry) -> bool {
        let mut waiting = self.entries().iter().filter(|j| j.step == Step::Waiting);
        job.step == Step::Waiting && waiting.next().is_some_and(|next| next.id != job.id)
    }
}

/// The host cuts long paths in front.
fn whole(path: &str) -> bool {
    !path.is_empty() && !path.starts_with("...")
}

fn ended(job: &Entry) -> bool {
    matches!(job.step, Step::Finished | Step::Failed)
}

fn can_remove(job: &Entry) -> bool {
    (job.act, job.step) != (Act::Uninstall, Step::Running)
}

/// With a capital in front.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

fn job_text(name: &str, job: &Entry) -> Job {
    let known = job.total > 0 && matches!(job.step, Step::Running | Step::Paused);
    let done = job.done.min(job.total);
    let step = text::step(job);
    let (state, label) = match job.step {
        Step::Failed => {
            // A job never fails without a reason, but the message could say so.
            let why = match job.why {
                Why::None => sentence(step),
                why => text::why(why, job.code),
            };
            (
                format!("{}: {why}", text::act(job.act)),
                format!("{name}. {why}"),
            )
        }
        _ => {
            let state = format!("{}: {step}", text::act(job.act));
            let percent = match known {
                true => format!(
                    ", {} percent",
                    u128::from(done) * 100 / u128::from(job.total)
                ),
                false => String::new(),
            };
            (state, format!("{name}, {step}{percent}"))
        }
    };
    Job {
        state: state.into(),
        amount: match known {
            true => text::amount(done, job.total).into(),
            false => SharedString::new(),
        },
        progress: match known {
            true => (done as f64 / job.total as f64) as f32,
            false => -1.0,
        },
        label: label.into(),
    }
}

fn line(kind: LineKind, key: String, text: &str) -> Line {
    Line {
        key: key.into(),
        kind,
        text: text.into(),
        font: fonts::family(text).into(),
        label: text.into(),
        ..Line::default()
    }
}

/// Everything under the head of the tab, from top to bottom.
fn lines(
    content: &Content,
    unfinished: &[Unfinished],
    name: impl Fn(u32) -> Option<String>,
) -> Vec<Line> {
    let mut out = Vec::new();
    let mut note = |text: &str| {
        let key = format!("note {}", out.len());
        out.push(line(LineKind::Note, key, text));
    };
    if content.picture.as_ref().is_some_and(|p| p.held) {
        note(text::HELD);
    }
    match content.reach() {
        None | Some(Reach::Change) => {}
        Some(Reach::Hold) => note(text::NO_CHANGE),
        Some(Reach::None) => {
            note(text::NO_CHANGE);
            note(text::NO_BRAKE);
        }
    }

    for job in content.entries() {
        let name = name(job.id).unwrap_or_else(|| text::OTHER_CONTENT.to_owned());
        let shown = job_text(&name, job);
        out.push(Line {
            id: job.id as i32,
            label: shown.label.clone(),
            job: shown,
            busy: content.busy(job.id),
            can_first: content.can_go_first(job),
            can_remove: content.can_remove(job),
            ..line(LineKind::Job, format!("job {}", job.id), &name)
        });
    }

    let can_change = content.reach() == Some(Reach::Change);
    out.push(Line {
        detail: text::MAY_BE_OLD.into(),
        button: match can_change && !unfinished.is_empty() {
            true => text::UPDATE_ALL.into(),
            false => SharedString::new(),
        },
        busy: content.awaited.is_some(),
        label: format!("{}. {}", text::UNFINISHED, text::MAY_BE_OLD).into(),
        ..line(LineKind::Heading, "updates".to_owned(), text::UNFINISHED)
    });
    if unfinished.is_empty() {
        let key = "no updates".to_owned();
        out.push(line(LineKind::Note, key, text::NOTHING_UNFINISHED));
    }
    for app in unfinished {
        out.push(Line {
            id: app.id as i32,
            detail: app.state.into(),
            button: match (can_change, app.partly) {
                (false, _) => SharedString::new(),
                (true, false) => text::UPDATE.into(),
                (true, true) => text::CONTINUE.into(),
            },
            busy: content.busy(app.id),
            label: format!("{}. {}", app.name, app.state).into(),
            ..line(LineKind::Update, format!("update {}", app.id), &app.name)
        });
    }

    out.push(Line {
        detail: text::FOLDERS_IN_STEAM.into(),
        label: format!("{}. {}", text::FOLDERS, text::FOLDERS_IN_STEAM).into(),
        ..line(LineKind::Heading, "folders".to_owned(), text::FOLDERS)
    });
    for folder in &content.folders {
        let detail = match folder.usable {
            true => text::free_space(folder.free, folder.total),
            false => text::why(Why::Folder, 0),
        };
        out.push(Line {
            label: format!("{}. {detail}", folder.path).into(),
            detail: detail.into(),
            ..line(
                LineKind::Folder,
                format!("folder {}", folder.index),
                &folder.path,
            )
        });
    }
    out
}

/// Changes only what is different. A line that stays keeps its place on the screen and the focus,
/// so a key never reaches the button of another game. Returns whether a button has moved, come or
/// gone, or may have.
fn sync(model: &VecModel<Line>, new: Vec<Line>) -> bool {
    let mut moved = false;
    let count = new.len();
    let keys: std::collections::HashSet<&str> = new.iter().map(|line| line.key.as_str()).collect();
    let mut old: Vec<SharedString> = model.iter().map(|line| line.key).collect();
    for at in (0..old.len()).rev() {
        if !keys.contains(old[at].as_str()) {
            old.remove(at);
            model.remove(at);
            moved = true;
        }
    }
    drop(keys);
    for (at, line) in new.into_iter().enumerate() {
        if old.get(at) == Some(&line.key) {
            let before = model.row_data(at);
            if before.as_ref() != Some(&line) {
                moved |= before.is_none_or(|before| shape(&before) != shape(&line));
                model.set_row_data(at, line);
            }
            continue;
        }
        moved = true;
        // What stands before is in its place already.
        let rest = old.get(at..).unwrap_or_default();
        if let Some(from) = rest.iter().position(|key| *key == line.key) {
            old.remove(at + from);
            model.remove(at + from);
        }
        old.insert(at, line.key.clone());
        model.insert(at, line);
    }
    // Only if a key was there twice.
    while model.row_count() > count {
        model.remove(model.row_count() - 1);
        moved = true;
    }
    moved
}

/// What the height of a line and its buttons depend on. Not `detail`: it changes only for the
/// folders, and there are no buttons below them.
fn shape(line: &Line) -> impl PartialEq + '_ {
    (
        &line.button,
        line.can_first,
        line.can_remove,
        &line.job.state,
        line.job.progress >= 0.0,
    )
}

/// Whether the button with the focus is still there.
fn has_button(lines: &[Line], focused: &str) -> bool {
    let Some((key, button)) = focused.split_once('/') else {
        return false;
    };
    lines.iter().any(|line| {
        line.key == key
            && match button {
                "first" => line.can_first,
                "remove" => line.can_remove,
                _ => !line.button.is_empty(),
            }
    })
}

impl App {
    pub fn connect_content(self: &Rc<Self>) {
        let on = |f: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            }
        };
        let on_id = |f: fn(&App, u32)| {
            let app = Rc::downgrade(self);
            move |id: i32| {
                if let Some(app) = app.upgrade() {
                    f(&app, id as u32);
                }
            }
        };

        let main = self.window.global::<Main>();
        main.on_tab_changed(on(|app| {
            {
                let mut content = app.content.borrow_mut();
                content.question = None;
                content.wish = None;
                content.refused = None;
            }
            app.play.tab_changed();
            // The line that had the focus is gone with its tab.
            app.window.global::<Downloads>().set_focused("".into());
            app.refresh_content();
            if app.window.global::<Main>().get_tab() == Tab::Friends {
                app.chat_tab_opened();
            }
        }));
        let library = self.window.global::<crate::Library>();
        library.on_open(on(App::open_page));
        let app = Rc::downgrade(self);
        library.on_menu(move |row, mouse| {
            let app = app.upgrade();
            app.is_some_and(|app| app.open_menu(row as usize, mouse))
        });
        let app = Rc::downgrade(self);
        library.on_choose(move |choice| {
            if let Some(app) = app.upgrade() {
                app.choose_from_menu(choice);
            }
        });

        let aim = self.window.global::<Aim>();
        aim.on_pressed(on(|app| {
            app.content.borrow_mut().pressed = Some(Clock::now());
        }));
        let app = Rc::downgrade(self);
        aim.on_steady(move || {
            let app = app.upgrade();
            app.is_some_and(|app| app.content.borrow_mut().steady())
        });

        let game = self.window.global::<Game>();
        game.on_back(on(|app| {
            app.content.borrow_mut().close_page();
            app.refresh_content();
        }));
        game.on_install(on(|app| app.ask_page(Act::Install)));
        game.on_verify(on(|app| app.ask_page(Act::Verify)));
        game.on_uninstall(on(|app| app.ask_page(Act::Uninstall)));
        game.on_update(on(|app| {
            let page = app.content.borrow().page;
            if let Some(id) = page {
                app.change(Act::Update, id, 0);
            }
        }));
        game.on_remove(on(|app| {
            let page = app.content.borrow().page;
            if let Some(id) = page {
                app.remove(id);
            }
        }));

        let downloads = self.window.global::<Downloads>();
        let limits = LIMITS.iter().map(|mbit| format!("{mbit} Mbit/s").into());
        let limits: Vec<SharedString> = std::iter::once(text::LIMIT_OF_STEAM.into())
            .chain(limits)
            .collect();
        downloads.set_limits(ModelRc::new(VecModel::from(limits)));
        downloads.set_lines(ModelRc::from(self.downloads.clone()));
        downloads.on_pause(on(|app| {
            let act = match app.content.borrow().run() {
                Run::Paused => Act::Resume,
                _ => Act::Pause,
            };
            app.change(act, 0, 0);
        }));
        downloads.on_limit_chosen(on(App::choose_limit));
        downloads.on_first(on_id(|app, id| app.change(Act::First, id, 0)));
        downloads.on_remove(on_id(App::remove));
        downloads.on_update(on_id(|app, id| app.change(Act::Update, id, 0)));
        downloads.on_update_all(on(App::update_all));

        let ask = self.window.global::<Ask>();
        ask.on_yes(on(|app| {
            let msg = app.content.borrow_mut().confirm();
            app.send_change(msg);
        }));
        ask.on_no(on(|app| {
            app.content.borrow_mut().question = None;
            app.refresh_content();
        }));
        ask.on_folder_chosen(on(|app| {
            let chosen = app.window.global::<Ask>().get_folder();
            if let Some(question) = &mut app.content.borrow_mut().question {
                question.chosen = chosen.max(0) as usize;
            }
            app.refresh_content();
        }));
    }

    /// The host has sent something about downloads.
    pub fn set_picture(&self, picture: Picture) {
        let mut content = self.content.borrow_mut();
        if let Some(job) = content.moved(&picture) {
            let name = self.games.name(job.id);
            let name = name.unwrap_or_else(|| text::OTHER_CONTENT.to_owned());
            content.said = match job.step {
                Step::Failed => job_text(&name, &job).label.into(),
                // Without the percentage.
                _ => format!("{name}, {}", text::step(&job)),
            };
        }
        if !content.set_picture(picture, Instant::now()) {
            return;
        }
        let state = |job: &Entry| text::row_state(job).map(|state| (job.id, state));
        let jobs = content.entries().iter().filter_map(state).collect();
        drop(content);
        self.games.set_jobs(jobs);
        self.refresh_content();
    }

    pub fn set_folders(&self, folders: Vec<Folder>) {
        self.content.borrow_mut().folders = folders;
        self.refresh_content();
    }

    pub fn set_info(&self, info: AppInfo) {
        self.set_flags(info.id, info.flags);
        {
            let mut content = self.content.borrow_mut();
            let id = info.id;
            content.info = Some(info);
            if content.page == Some(id) {
                let wish = content.wish.take();
                let wish = wish.filter(|(_, at)| Clock::now().duration_since(*at) < WISH);
                if let Some((act, _)) = wish {
                    self.play.drop_page_question();
                    content.ask(act, id, self.row(id));
                }
            }
        }
        self.refresh_content();
    }

    pub fn set_row_state(&self, id: u32, flags: u8) {
        self.set_flags(id, flags);
        self.refresh_content();
    }

    fn set_flags(&self, id: u32, flags: u8) {
        if self.games.set_state(id, flags, &self.filter()) {
            self.content.borrow_mut().moved_now();
        }
        self.refresh_library();
    }

    pub fn set_done(&self, request: u32, why: Why, code: u8) {
        let next = self.content.borrow_mut().done(request, why, code);
        if let Some(msg) = next {
            self.link.send(&msg);
        }
        self.refresh_content();
    }

    fn open_page(&self) {
        if let Some(id) = self.games.selected_id() {
            self.open_game(id);
        }
    }

    /// `mouse`: the row was clicked, so it has to be the one that stood there before.
    fn open_menu(&self, row: usize, mouse: bool) -> bool {
        let mut content = self.content.borrow_mut();
        if mouse && !content.calm() {
            return false;
        }
        self.games.select(row);
        content.menu = self.games.selected_id();
        drop(content);
        self.refresh_library();
        let id = self.content.borrow().menu;
        let flags = id.and_then(|id| self.games.flags(id)).unwrap_or(0);
        let library = self.window.global::<crate::Library>();
        library.set_menu_installed(flags & INSTALLED != 0);
        id.is_some()
    }

    fn choose_from_menu(&self, choice: MenuChoice) {
        let id = self.content.borrow_mut().menu.take();
        let Some(id) = id.filter(|id| self.games.flags(*id).is_some()) else {
            return;
        };
        match choice {
            MenuChoice::Details => self.open_game(id),
            MenuChoice::OpenFolder => {
                self.play.open_folder(id);
                self.refresh_play();
            }
            MenuChoice::StorePage if id != 0 => self.open_web(WebPage::StoreApp, id),
            MenuChoice::Workshop if id != 0 => self.open_web(WebPage::Workshop, id),
            MenuChoice::StorePage | MenuChoice::Workshop => {}
            MenuChoice::Achievements => {
                self.open_game(id);
                self.play.open_goals();
                self.refresh_play();
            }
            MenuChoice::Verify => self.open_and_ask(id, Act::Verify),
            MenuChoice::Uninstall => self.open_and_ask(id, Act::Uninstall),
        }
    }

    fn open_and_ask(&self, id: u32, act: Act) {
        self.open_game(id);
        self.content.borrow_mut().wish = Some((act, Clock::now()));
    }

    /// Shows the page of an app, or the list if it is not in the library.
    pub fn open_game(&self, id: u32) {
        {
            let mut content = self.content.borrow_mut();
            content.close_page();
            content.page = Some(id);
        }
        self.refresh_content();
    }

    /// A click that changes something. Not through `act`: that waits for a new view, which does not
    /// come here, and would lock Sign out.
    fn change(&self, act: Act, app: u32, arg: u32) {
        let msg = self.content.borrow_mut().start(act, app, arg);
        self.send_change(msg);
    }

    fn send_change(&self, msg: Option<UiMsg>) {
        if let Some(msg) = msg {
            self.content.borrow_mut().refused = None;
            self.link.send(&msg);
        }
        self.refresh_content();
    }

    fn ask_page(&self, act: Act) {
        {
            self.play.drop_page_question();
            let mut content = self.content.borrow_mut();
            if let Some(id) = content.page {
                content.ask(act, id, self.row(id));
            }
        }
        self.refresh_content();
    }

    /// Whether an app has a name, and its flags without those about the playtime.
    fn row(&self, id: u32) -> (bool, u8) {
        let flags = self.games.flags(id).unwrap_or(0);
        let named = self.games.name(id).is_some();
        (named, flags & !(MINUTES_KNOWN | PLAYED_KNOWN))
    }

    fn remove(&self, id: u32) {
        let runs = |job: &Entry| job.step == Step::Running;
        if !self.content.borrow().job(id).is_some_and(runs) {
            return self.change(Act::Remove, id, 0);
        }
        self.content.borrow_mut().ask(Act::Remove, id, self.row(id));
        self.refresh_content();
    }

    fn update_all(&self) {
        let ids = self.unfinished().iter().map(|app| app.id).collect();
        let msg = {
            let mut content = self.content.borrow_mut();
            if content.awaited.is_some() {
                return;
            }
            content.rest = ids;
            content.refusals.clear();
            content.next_of_all()
        };
        self.send_change(msg);
    }

    fn choose_limit(&self) {
        let chosen = self.window.global::<Downloads>().get_limit();
        let mbit = usize::try_from(chosen - 1)
            .ok()
            .and_then(|at| LIMITS.get(at));
        let kbps = mbit.map_or(LIMIT_OF_STEAM, |mbit| mbit * 1000);
        let mut content = self.content.borrow_mut();
        if content.open.iter().any(|open| open.act == Act::Limit) {
            content.next_limit = Some(kbps);
            return;
        }
        drop(content);
        self.change(Act::Limit, 0, kbps);
    }

    /// What has a job already stands above.
    fn unfinished(&self) -> Vec<Unfinished> {
        let mut apps = self.games.unfinished();
        let content = self.content.borrow();
        apps.retain(|app| content.active(app.id).is_none());
        apps
    }

    /// Shows everything of this file, and tells the host what it should keep us informed about.
    pub fn refresh_content(&self) {
        {
            let mut content = self.content.borrow_mut();
            // The page of a game that is no longer in the library.
            if content
                .page
                .is_some_and(|id| self.games.flags(id).is_none())
            {
                content.close_page();
            }
            content.check_question(|id| self.row(id));
        }
        self.refresh_watch();
        self.refresh_look();
        self.show_friends();
        self.refresh_updates();

        let main = self.window.global::<Main>();
        let tab = main.get_tab();
        let before = self.shape();
        let content = self.content.borrow();
        main.set_said(content.said.as_str().into());
        self.show_question(&content);
        // Before a list appears it has its content, and no work is done for one that nobody sees.
        self.show_page(&content);
        self.show_head(&content);
        let moved = match tab {
            Tab::Downloads => self.show_lines(&content),
            _ => {
                self.downloads.clear();
                false
            }
        };
        drop(content);
        if moved || self.shape() != before {
            self.content.borrow_mut().moved_now();
        }
        self.refresh_play();
    }

    /// Everything outside the lines that has buttons, moves them, or says what they do.
    fn shape(&self) -> impl PartialEq {
        let (ask, downloads) = (
            self.window.global::<Ask>(),
            self.window.global::<Downloads>(),
        );
        let game = self.window.global::<Game>();
        let job = game.get_job();
        (
            (ask.get_open(), ask.get_text()),
            (downloads.get_refused(), downloads.get_pause_text()),
            (game.get_open(), game.get_row().name, game.get_buttons()),
            (game.get_refused(), game.get_why()),
            (game.get_folder(), game.get_size().is_empty()),
            (game.get_has_job(), job.state, job.progress >= 0.0),
        )
    }

    fn refresh_watch(&self) {
        let tab = self.window.global::<Main>().get_tab();
        let state = self.state.borrow();
        let mut content = self.content.borrow_mut();
        let wanted = state.listening().then(|| match (tab, content.page) {
            (Tab::Downloads, _) => Watch::Downloads,
            (Tab::Games, Some(id)) if state.page() == Page::Library => Watch::App(id),
            _ => Watch::Nothing,
        });
        if let Some(msg) = content.watch(wanted) {
            self.link.send(&msg);
        }
    }

    fn show_question(&self, content: &Content) {
        let ask = self.window.global::<Ask>();
        let Some(question) = &content.question else {
            ask.set_open(false);
            return;
        };
        let name = self.games.name(question.app);
        let name = name.as_deref().unwrap_or(text::OTHER_CONTENT);
        let (text, confirm) = match question.act {
            Act::Install => (text::ask_install(name), text::act(Act::Install)),
            Act::Verify => (text::ask_verify(name), text::act(Act::Verify)),
            Act::Uninstall => (
                text::ask_uninstall(name, &question.path),
                text::act(Act::Uninstall),
            ),
            _ => (text::ask_stop(name), text::STOP),
        };
        ask.set_font(fonts::family(&text).into());
        ask.set_text(text.into());
        ask.set_confirm(confirm.into());
        let needed = content.page_info().map_or(0, |info| info.needed);
        let space = question.folders.get(question.chosen);
        ask.set_space(space.map_or(SharedString::new(), |folder| {
            text::needs(needed, folder.free).into()
        }));
        if !ask.get_open() {
            let folders = question.folders.iter().map(|f| f.path.as_str().into());
            let folders: Vec<SharedString> = folders.collect();
            ask.set_folders(ModelRc::new(VecModel::from(folders)));
            ask.set_folder(0);
            ask.set_open(true);
        }
    }

    fn show_page(&self, content: &Content) {
        let game = self.window.global::<Game>();
        let row = content
            .page
            .and_then(|id| Some((id, self.games.entry(id)?)));
        let Some((id, row)) = row else {
            game.set_open(false);
            return;
        };
        let name = self.games.name(id);
        let flags = self.games.flags(id).unwrap_or(0);
        let installed = flags & INSTALLED != 0;
        let info = content.page_info();
        let refused = content
            .refused
            .as_ref()
            .filter(|(app, _)| [0, id].contains(app));

        game.set_size_title(match installed {
            true => "Size on disk".into(),
            false => "Size needed".into(),
        });
        let known = |bytes: u64| match bytes {
            0 => text::UNKNOWN.to_owned(),
            _ => text::size(bytes),
        };
        let size = info.map(|info| known(if installed { info.on_disk } else { info.needed }));
        game.set_size(size.unwrap_or_default().into());
        let folder = match info {
            Some(info) if info.path.is_empty() && installed => text::UNKNOWN,
            Some(info) => &info.path,
            None => "",
        };
        game.set_folder(folder.into());
        game.set_folder_font(fonts::family(folder).into());
        game.set_refused(refused.map_or("", |(_, text)| text).into());
        game.set_busy(content.busy(id));

        let offers = |act| content.offers(act, name.is_some());
        let job = content.job(id);
        let active = content.active(id);
        let moves = |job: &Entry| matches!(job.step, Step::Running | Step::Paused);
        let buttons = [
            offers(Act::Install),
            offers(Act::Update),
            offers(Act::Verify),
            offers(Act::Uninstall),
            active.is_some_and(moves) && content.can_pause(),
            active.is_some_and(can_remove),
        ];
        game.set_can_install(buttons[0]);
        game.set_can_update(buttons[1]);
        game.set_can_verify(buttons[2]);
        game.set_can_uninstall(buttons[3]);
        game.set_can_pause(buttons[4]);
        game.set_can_remove(buttons[5]);
        game.set_update_text(match flags & PARTLY {
            0 => text::UPDATE.into(),
            _ => text::CONTINUE.into(),
        });
        let mask = (0..).zip(buttons).map(|(bit, on)| i32::from(on) << bit);
        let mask = mask.sum::<i32>();
        game.set_buttons(mask);
        let focused = game.get_focused();
        if focused != 0 && focused & mask == 0 {
            game.set_focused(0);
            game.set_focus_lost(game.get_focus_lost().wrapping_add(1));
        }

        // A job says itself what goes on.
        let why = info
            .filter(|_| active.is_none())
            .map(|info| match info.why {
                // A folder that cannot be named cannot be asked about.
                Why::None if info.can & CAN_UNINSTALL != 0 && !buttons[3] => Why::Folder,
                Why::None if info.can == 0 => Why::State,
                // Means only what has no button now, such as an uninstall before an update.
                Why::State if info.can != 0 => Why::None,
                why => why,
            });
        game.set_why(why.map_or(String::new(), |why| text::why(why, 0)).into());
        game.set_has_job(job.is_some());
        game.set_job(job.map_or(Job::default(), |job| job_text(&row.name, job)));
        game.set_row(row);
        game.set_open(true);
    }

    fn show_head(&self, content: &Content) {
        let downloads = self.window.global::<Downloads>();
        downloads.set_status(content.status().into());
        downloads.set_can_pause(content.can_pause());
        downloads.set_pause_text(content.pause_text().into());
        downloads.set_can_limit(content.reach() == Some(Reach::Change));
        if !content.open.iter().any(|open| open.act == Act::Limit) {
            let kbps = content
                .picture
                .as_ref()
                .map_or(LIMIT_OF_STEAM, |p| p.limit_kbps);
            let at = LIMITS.iter().position(|mbit| mbit * 1000 == kbps);
            downloads.set_limit(at.map_or(0, |at| at as i32 + 1));
        }
        let refused = content.refused.as_ref().map(|(app, text)| {
            let name = self.games.name(*app).filter(|_| *app != 0);
            name.map_or(text.clone(), |name| format!("{name}: {text}"))
        });
        downloads.set_refused(refused.unwrap_or_default().into());
    }

    /// Returns whether a button may have moved.
    fn show_lines(&self, content: &Content) -> bool {
        let downloads = self.window.global::<Downloads>();
        let mut unfinished = self.games.unfinished();
        unfinished.retain(|app| content.active(app.id).is_none());
        let lines = lines(content, &unfinished, |id| self.games.name(id));
        let focused = downloads.get_focused();
        let lost = !focused.is_empty() && !has_button(&lines, &focused);
        let moved = sync(&self.downloads, lines);
        if lost {
            downloads.set_focused("".into());
            downloads.set_focus_lost(downloads.get_focus_lost().wrapping_add(1));
        }
        moved
    }
}
