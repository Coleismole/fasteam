//! Starting a game: what its page and the strips show, and what a click sends to the host.
//!
//! All decisions are those of the host: this only shows what it says.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::{Rc, Weak};
use std::time::Duration;

use slint::{Model, ModelRc, Timer, VecModel};

use crate::{
    fonts, library, text, App, AskPlace, DlcItem, ExtraView, Fold, GoalItem, LicenceItem, Main,
    PlayAsk, PlayView, RunView, UnsavedItem, WayItem,
};
use hushwisp_ipc::{
    Cloud, DlcRow, GoalRow, LicenceRow, LicenceState, PlayMsg, PlayOption, PlayOrder, PlayWhy,
    RunAct, RunStep, See, TextState, UnsavedApp, CAN_ACCEPT, CAN_EDIT, CAN_IN_STEAM, CAN_PLAY,
    MAX_LAUNCH_TEXT, PART_FAILED, PART_FIRST, PART_LAST,
};
use hushwisp_ipc::{Secret, UiMsg, Why};
use slint::ComponentHandle;

const NO_REACTION: &str = "The game does not react. Close it in its own window.";
/// A game can ask its player something before it closes.
const PATIENCE: Duration = Duration::from_secs(30);
/// Characters on a button.
const MAX_WAY: usize = 40;
/// The question before the last trace of it goes.
const CHECKED_IN_STEAM: &str =
    "Have you checked in Steam that the saves of your last games are in the \
                                cloud? hushwisp cannot tell which ones were on the list.";
const CHECK_IN_STEAM: &str = "Check your last games in Steam.";
const NOT_YET_SAVED: &str = "Steam does not say yet that this save is in the cloud.";
const NO_GOALS: &str = "Steam has no achievements for this game, or did not answer.";
const NO_DLC: &str = "Steam knows no DLC for this game, or did not answer.";
const ASKING: &str = "Asking Steam...";
const IN_STEAM_ONLY: &str = "Accept it in Steam.";
const NO_FOLDER: &str = "The folder of this game could not be opened.";

pub fn cloud(cloud: Cloud) -> &'static str {
    match cloud {
        Cloud::Unknown => "Cloud: unknown",
        Cloud::None => "Cloud: this game has none",
        Cloud::Off => "Cloud: off for this game",
        Cloud::Same => "Cloud: up to date",
        Cloud::Here => "Cloud: newer files on this PC",
        Cloud::There => "Cloud: newer files in the cloud",
        Cloud::Conflict => "Cloud: conflict",
        Cloud::Busy => "Cloud: busy",
    }
}

/// Why a game was not started. `code` counts only for `Steam`, `clash` only for `Conflict`: the
/// times of the save here and of the one in the cloud.
pub fn why(why: PlayWhy, code: u8, clash: Option<[String; 2]>) -> String {
    let text = match why {
        PlayWhy::None => "",
        PlayWhy::Gate => "hushwisp does not start games yet. Steam does it.",
        PlayWhy::SignedOut | PlayWhy::Offline => {
            "Not connected to Steam. hushwisp starts games only when it can check your saves."
        }
        PlayWhy::GameRuns => "Close the running game first.",
        PlayWhy::Busy => "Something else has to finish first.",
        PlayWhy::Update => "Update this game first.",
        PlayWhy::NotInstalled => "This game is not completely installed.",
        PlayWhy::AntiCheat => {
            "This game uses, or may use, anti-cheat software. Start it in Steam."
        }
        PlayWhy::Online => {
            "This game can be played with others, or hushwisp cannot tell. Start it in Steam."
        }
        PlayWhy::Kind | PlayWhy::Option => {
            "This needs parts of Steam that hushwisp does not have. Start it in Steam."
        }
        PlayWhy::Licence => "Accept the licence of this game first.",
        PlayWhy::CloudUnknown => {
            "hushwisp does not know the cloud saves of this game on this PC yet. Start and close it \
             once in Steam. If this stays, always start it there."
        }
        PlayWhy::Conflict => {
            let times = clash.map_or(String::new(), |[here, there]| {
                format!(" This PC: {here}. Cloud: {there}.")
            });
            return format!(
                "Your saves here and in the cloud differ.{times} Nothing was changed. Choose in \
                 Steam."
            );
        }
        PlayWhy::OtherDevice => {
            "Another device has not finished saving this game. Let it finish, or start the game in \
             Steam."
        }
        PlayWhy::CloudFailed => "The cloud did not answer as it should. Nothing was started.",
        PlayWhy::Folder => {
            "A folder of this game is missing, empty, or on a drive that can be unplugged. Nothing \
             was sent, so that nothing is deleted in the cloud. Connect the drive or put the folder \
             back before you start the game in Steam."
        }
        PlayWhy::Script | PlayWhy::Prepare => {
            "This game needs a setup step. Start it once in Steam."
        }
        PlayWhy::OtherSession => "Your account is playing on another PC.",
        PlayWhy::NotStarted => "Steam did not start the game.",
        PlayWhy::Steam => return steam_error(code),
        PlayWhy::Blocked => {
            "Something went wrong while starting a game. Quit hushwisp and start it again."
        }
        PlayWhy::Cancelled => "Cancelled.",
        PlayWhy::Disk => {
            "hushwisp could not write its note about your saves, so it starts nothing."
        }
        PlayWhy::Foreign => {
            "This game was not started by hushwisp, so its save was not backed up. Start and close \
             it once in Steam."
        }
        PlayWhy::Crashed => {
            "hushwisp stopped while this game was open. Start and close it once in Steam."
        }
        PlayWhy::Always => "You chose Steam for this game.",
        PlayWhy::Account => {
            "More than one Steam account has been used on this PC. Start games in Steam."
        }
        PlayWhy::Unsupported => "This does not work with this Steam version yet.",
        PlayWhy::Failed => "Steam did not take the change.",
    };
    text.to_owned()
}

/// Why a save is not in the cloud.
pub fn why_unsaved(reason: PlayWhy, clash: Option<[String; 2]>) -> String {
    let text = match reason {
        PlayWhy::SignedOut | PlayWhy::Offline => {
            "The connection was lost. This save is only on this PC."
        }
        PlayWhy::CloudFailed => "This save is only on this PC.",
        _ => return why(reason, 0, clash),
    };
    text.to_owned()
}

/// The numbers that only a start can give. All others have their text already.
fn steam_error(code: u8) -> String {
    let text = match code {
        17 => "Files that this game shares are missing.",
        28 => "The program of this game is missing. Verify it.",
        33 => "Somebody in your family is playing this.",
        35 => "Your account is playing on another PC.",
        46 => "Windows could not start this game.",
        48 | 56 => "The time for this game is used up.",
        _ => return text::why(Why::Steam, code),
    };
    format!("{text} (code {code})")
}

/// `stays`: nothing of the saves comes from the cloud or goes there.
fn strip(step: RunStep, stays: bool, name: &str) -> String {
    match step {
        RunStep::Cloud | RunStep::Saving if stays => "Saves stay on this PC".to_owned(),
        RunStep::Preparing => format!("Preparing {name}"),
        RunStep::Cloud => "Loading saves from the cloud".to_owned(),
        RunStep::Starting => format!("Starting {name}"),
        RunStep::Running => format!("{name} is running"),
        RunStep::Saving => "Saving to the cloud. Keep the PC on.".to_owned(),
        RunStep::Idle | RunStep::Ended | RunStep::Unsaved => String::new(),
    }
}

/// What the rest of the window does for this part.
pub struct Hooks {
    pub send: Box<dyn Fn(PlayOrder)>,
    /// Empty if the library does not have the app.
    pub name: Box<dyn Fn(u32) -> String>,
    /// Date and time of Unix seconds, as the user writes them.
    pub time: Box<dyn Fn(u32) -> String>,
    /// Something that can be clicked has come, gone or moved.
    pub moved: Box<dyn Fn()>,
}

/// What `PlayMsg::Play` says.
struct Facts {
    can: u8,
    why: PlayWhy,
    cloud: Cloud,
    always: bool,
    options: Vec<PlayOption>,
}

struct Run {
    app: u32,
    step: RunStep,
    why: PlayWhy,
    code: u8,
    foreign: bool,
    stays: bool,
    /// "Stop" or "Cancel" was sent for this step.
    asked: bool,
    /// The game still runs, long after "Stop".
    deaf: bool,
    /// The user has read how it ended.
    read: bool,
}

#[derive(Clone, Copy, PartialEq, Hash)]
enum Question {
    /// Which of the ways to start it?
    Way(u32),
    Stop(u32),
    InSteam {
        app: u32,
        strip: bool,
    },
    Again(u32),
    /// Before a save leaves the list. 0 for the list itself.
    Done(u32),
}

/// An order without an answer.
struct Waiting {
    request: u32,
    app: u32,
    /// It came from a strip, not from the page.
    strip: bool,
    act: Option<RunAct>,
    /// The launch options that it saves.
    text: Option<Secret>,
}

/// A list that comes in parts.
struct Loaded<T> {
    rows: Vec<T>,
    /// The last part has not come yet.
    waits: bool,
    failed: bool,
}

impl<T> Loaded<T> {
    fn asked() -> Self {
        Self {
            rows: Vec::new(),
            waits: true,
            failed: false,
        }
    }

    fn take(&mut self, flags: u8, rows: Vec<T>) {
        if flags & PART_FIRST != 0 {
            self.rows.clear();
        }
        self.rows.extend(rows);
        self.failed = flags & PART_FAILED != 0;
        self.waits = flags & (PART_LAST | PART_FAILED) == 0;
    }

    fn note(&self, nothing: &'static str) -> &'static str {
        if self.waits {
            ASKING
        } else if self.failed || self.rows.is_empty() {
            nothing
        } else {
            ""
        }
    }
}

/// The open page of a game.
struct Page {
    app: u32,
    facts: Option<Facts>,
    /// The launch options as Steam has them.
    text: Option<(TextState, Secret)>,
    /// What the user has made of them.
    edited: Option<Secret>,
    /// How the last save of them went.
    text_note: String,
    licences: Vec<LicenceRow>,
    /// `None` until the user has opened them.
    goals: Option<Loaded<GoalRow>>,
    dlc: Option<Loaded<DlcRow>>,
    open: [bool; 4],
}

impl Page {
    fn can(&self, bit: u8) -> bool {
        self.facts
            .as_ref()
            .is_some_and(|facts| facts.can & bit != 0)
    }

    fn known_text(&self) -> Option<&Secret> {
        match &self.text {
            Some((TextState::Known, text)) => Some(text),
            _ => None,
        }
    }

    fn is_changed(&self) -> bool {
        self.edited.is_some() && self.edited.as_ref() != self.known_text()
    }

    fn launch_note(&self) -> String {
        let edited = self.edited.as_ref().map_or(0, |text| text.as_bytes().len());
        if edited > MAX_LAUNCH_TEXT {
            return format!("Too long: {edited} of {MAX_LAUNCH_TEXT} bytes.");
        }
        match &self.text {
            None | Some((TextState::Unknown, _)) => "Steam did not tell the launch options.".into(),
            Some((TextState::OnlyShown, _)) => "This text can only be changed in Steam.".into(),
            Some((TextState::Known, _)) => self.text_note.clone(),
        }
    }
}

#[derive(Default)]
struct State {
    page: Option<Page>,
    run: Option<Run>,
    unsaved: Vec<UnsavedApp>,
    /// Times of the save here and of the one in the cloud.
    clashes: HashMap<u32, (u32, u32)>,
    question: Option<Question>,
    waiting: Vec<Waiting>,
    last_request: u32,
    /// The last "no" for the page, and for a strip.
    refused: String,
    strip_refused: String,
}

impl State {
    fn page(&mut self, app: u32) -> Option<&mut Page> {
        self.page.as_mut().filter(|page| page.app == app)
    }

    fn busy(&self, app: u32) -> bool {
        self.waiting.iter().any(|open| open.app == app)
    }

    /// The number for an order. `None` while the last one for this app has no answer: then this was
    /// the second click of a double click.
    fn request(&mut self, app: u32, strip: bool, text: Option<Secret>) -> Option<u32> {
        if self.busy(app) {
            return None;
        }
        self.last_request = self.last_request.wrapping_add(1);
        let request = self.last_request;
        self.waiting.push(Waiting {
            request,
            app,
            strip,
            act: None,
            text,
        });
        match strip {
            true => self.strip_refused.clear(),
            false => self.refused.clear(),
        }
        Some(request)
    }

    /// Opens or closes a part of the page.
    fn toggle(&mut self, fold: Fold) -> Option<PlayOrder> {
        let page = self.page.as_mut()?;
        let open = &mut page.open[fold as usize];
        *open = !*open;
        let app = page.app;
        let what = match fold {
            // Loaded when somebody wants to see them, and then again only if that has failed.
            Fold::Achievements if *open => {
                let again = page.goals.as_ref().is_none_or(|list| list.failed);
                again.then(|| page.goals = Some(Loaded::asked()))?;
                See::Goals
            }
            Fold::Dlc if *open => {
                let again = page.dlc.as_ref().is_none_or(|list| list.failed);
                again.then(|| page.dlc = Some(Loaded::asked()))?;
                See::Dlc
            }
            _ => return None,
        };
        Some(PlayOrder::See { what, app })
    }

    fn drop_page_question(&mut self) {
        if matches!(
            self.question,
            Some(Question::Way(_) | Question::InSteam { strip: false, .. })
        ) {
            self.question = None;
        }
    }

    fn act(&mut self, app: u32, what: RunAct, strip: bool) -> Option<PlayOrder> {
        let request = self.request(app, strip, None)?;
        self.waiting.last_mut()?.act = Some(what);
        Some(PlayOrder::Act { request, app, what })
    }

    fn start(&mut self, app: u32, option: u32) -> Option<PlayOrder> {
        let request = self.request(app, false, None)?;
        Some(PlayOrder::Start {
            request,
            app,
            option,
        })
    }

    /// "Start" on the page.
    fn start_page(&mut self) -> Option<PlayOrder> {
        let page = self.page.as_ref().filter(|page| page.can(CAN_PLAY))?;
        let (app, options) = (page.app, &page.facts.as_ref()?.options);
        match options[..] {
            [] => None,
            [ref only] => {
                let number = only.number;
                self.start(app, number)
            }
            _ => {
                self.question = Some(Question::Way(app));
                None
            }
        }
    }

    /// One of the ways was chosen.
    fn choose(&mut self, index: usize) -> Option<PlayOrder> {
        let Some(Question::Way(app)) = self.question.take() else {
            return None;
        };
        let facts = self.page(app)?.facts.as_ref()?;
        let number = facts.options.get(index)?.number;
        self.start(app, number)
    }

    fn yes(&mut self) -> Option<PlayOrder> {
        match self.question.take()? {
            Question::Way(_) => None,
            Question::Stop(app) => {
                let order = self.act(app, RunAct::Stop, true)?;
                let run = self.run.as_mut()?;
                run.asked = true;
                Some(order)
            }
            Question::InSteam { app, strip } => self.act(app, RunAct::InSteam, strip),
            Question::Again(app) => self.act(app, RunAct::SaveAgain, true),
            Question::Done(app) => self.act(app, RunAct::DoneInSteam, true),
        }
    }

    /// The button of the strip about the run.
    fn press_run(&mut self) -> Option<PlayOrder> {
        let run = self.run.as_mut()?;
        let app = run.app;
        match run.step {
            _ if run.asked => None,
            RunStep::Preparing | RunStep::Cloud => {
                let order = self.act(app, RunAct::Cancel, true)?;
                self.run.as_mut()?.asked = true;
                Some(order)
            }
            RunStep::Running if !run.foreign => {
                self.question = Some(Question::Stop(app));
                None
            }
            RunStep::Idle | RunStep::Ended => {
                run.read = true;
                None
            }
            _ => None,
        }
    }

    /// A question ends when what it asks about has changed.
    fn check_question(&mut self) {
        let unsaved = |app: u32| self.unsaved.iter().find(|one| one.app == app);
        let on_page = |app: u32, bit: u8| {
            let page = self.page.as_ref().filter(|page| page.app == app);
            page.is_some_and(|page| page.can(bit))
        };
        let keep = match self.question {
            None => true,
            Some(Question::Way(app)) => on_page(app, CAN_PLAY),
            Some(Question::Stop(app)) => {
                let run = self.run.as_ref().filter(|run| run.app == app);
                run.is_some_and(|run| run.step == RunStep::Running)
            }
            Some(Question::InSteam { app, strip: true }) => {
                unsaved(app).is_some_and(|one| one.in_steam)
            }
            Some(Question::Done(app)) => unsaved(app).is_some(),
            Some(Question::InSteam { app, strip: false }) => on_page(app, CAN_IN_STEAM),
            Some(Question::Again(app)) => unsaved(app).is_some_and(|one| one.again),
        };
        if !keep {
            self.question = None;
        }
    }

    fn take(&mut self, msg: PlayMsg, clash: &dyn Fn(u32, &State) -> Option<[String; 2]>) {
        match msg {
            PlayMsg::Play {
                app,
                can,
                why,
                cloud,
                always,
                options,
            } => {
                let Some(page) = self.page(app) else {
                    return;
                };
                let facts = Facts {
                    can,
                    why,
                    cloud,
                    always,
                    options,
                };
                let old = page.facts.replace(facts);
                let same = old.is_some_and(|old| {
                    page.facts
                        .as_ref()
                        .is_some_and(|new| new.options == old.options)
                });
                // The list under the mouse is another one now.
                if !same && self.question == Some(Question::Way(app)) {
                    self.question = None;
                }
            }
            PlayMsg::Run {
                app,
                step,
                why,
                code,
                foreign,
                stays,
            } => {
                // The times of this one, if there are any, come after it.
                self.clashes.remove(&app);
                let old = self.run.take();
                let old = old.filter(|old| (old.app, old.step) == (app, step));
                let (asked, deaf) = old
                    .as_ref()
                    .map_or((false, false), |old| (old.asked, old.deaf));
                // The host says it again whenever the list changes.
                let read = old.is_some_and(|old| old.read && (old.why, old.code) == (why, code));
                self.run = Some(Run {
                    app,
                    step,
                    why,
                    code,
                    foreign,
                    stays,
                    asked,
                    deaf,
                    read,
                });
                self.strip_refused.clear();
            }
            PlayMsg::Unsaved(unsaved) => {
                self.clashes.retain(|app, _| {
                    let run = self.run.as_ref().is_some_and(|run| run.app == *app);
                    match unsaved.iter().find(|one| one.app == *app) {
                        // As for `Run`.
                        Some(one) => one.why != PlayWhy::Conflict,
                        None => run,
                    }
                });
                self.unsaved = unsaved;
            }
            PlayMsg::Clash { app, here, cloud } => {
                self.clashes.insert(app, (here, cloud));
            }
            PlayMsg::LaunchText { app, state, text } => {
                if let Some(page) = self.page(app) {
                    page.text = Some((state, text));
                    // What the user is typing stays, unless it is no news any more.
                    if !page.is_changed() {
                        page.edited = None;
                    }
                }
            }
            PlayMsg::Licences { app, licences } => {
                if let Some(page) = self.page(app) {
                    page.licences = licences;
                }
            }
            PlayMsg::Goals { app, flags, goals } => {
                if let Some(list) = self.page(app).and_then(|page| page.goals.as_mut()) {
                    list.take(flags, goals);
                }
            }
            PlayMsg::Extras { app, flags, dlc } => {
                if let Some(list) = self.page(app).and_then(|page| page.dlc.as_mut()) {
                    list.take(flags, dlc);
                }
            }
            // The collections belong to the list of games.
            PlayMsg::Groups { .. } => {}
            PlayMsg::Answer {
                request,
                app,
                why: reason,
                code,
            } => {
                let Some(at) = self.waiting.iter().position(|one| one.request == request) else {
                    return;
                };
                let open = self.waiting.swap_remove(at);
                let clash = clash(app, self);
                let no = match open.act {
                    Some(RunAct::DoneInSteam) if reason == PlayWhy::CloudFailed => {
                        NOT_YET_SAVED.to_owned()
                    }
                    Some(RunAct::DoneInSteam | RunAct::SaveAgain) => why_unsaved(reason, clash),
                    Some(RunAct::OpenFolder)
                        if !matches!(reason, PlayWhy::None | PlayWhy::NotInstalled) =>
                    {
                        NO_FOLDER.to_owned()
                    }
                    _ => why(reason, code, clash),
                };
                if open.strip {
                    if reason != PlayWhy::None {
                        if let Some(run) = self.run.as_mut().filter(|run| run.app == open.app) {
                            run.asked = false;
                        }
                    }
                    self.strip_refused = no;
                } else if let Some(text) = open.text {
                    if let Some(page) = self.page(open.app) {
                        if reason == PlayWhy::None {
                            page.text = Some((TextState::Known, text));
                            page.text_note = "Saved.".to_owned();
                            if !page.is_changed() {
                                page.edited = None;
                            }
                        } else {
                            page.text_note = no;
                        }
                    }
                } else if self.page(open.app).is_some() {
                    self.refused = no;
                }
            }
        }
    }
}

/// The lists that the window shows. They stay, so that a list keeps its place.
#[derive(Default)]
struct Models {
    ways: Rc<VecModel<WayItem>>,
    unsaved: Rc<VecModel<UnsavedItem>>,
    goals: Rc<VecModel<GoalItem>>,
    dlc: Rc<VecModel<DlcItem>>,
    licences: Rc<VecModel<LicenceItem>>,
}

/// Changes only the rows that are different.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    while model.row_count() > new.len() {
        model.remove(model.row_count() - 1);
    }
    for (row, item) in new.into_iter().enumerate() {
        match model.row_data(row) {
            None => model.push(item),
            Some(old) if old != item => model.set_row_data(row, item),
            Some(_) => {}
        }
    }
}

/// The parts of the window that belong to this.
pub struct Views<'a> {
    pub ask: PlayAsk<'a>,
    pub play: PlayView<'a>,
    pub run: RunView<'a>,
    pub extra: ExtraView<'a>,
}

pub struct Games {
    state: RefCell<State>,
    hooks: Hooks,
    models: Models,
    /// Of everything that takes room, as it was shown last.
    shape: Cell<u64>,
    /// The same for the strips alone.
    strips: Cell<u64>,
}

impl Games {
    pub fn new(hooks: Hooks) -> Rc<Self> {
        Rc::new(Self {
            state: RefCell::default(),
            hooks,
            models: Models::default(),
            shape: Cell::new(0),
            strips: Cell::new(0),
        })
    }

    /// Once. `refresh` has to call `show` with the views of the window.
    pub fn connect(self: &Rc<Self>, views: &Views, refresh: Rc<dyn Fn()>) {
        let Views {
            ask,
            play,
            run,
            extra,
        } = views;
        ask.set_ways(ModelRc::from(self.models.ways.clone()));
        run.set_unsaved(ModelRc::from(self.models.unsaved.clone()));
        extra.set_goals(ModelRc::from(self.models.goals.clone()));
        extra.set_dlc(ModelRc::from(self.models.dlc.clone()));
        extra.set_licences(ModelRc::from(self.models.licences.clone()));

        // Runs `f`, sends the order that it returns, and shows what has changed.
        let weak = Rc::downgrade(self);
        let click = move |f: &dyn Fn(&mut State) -> Option<PlayOrder>| {
            let Some(games) = weak.upgrade() else {
                return;
            };
            let order = f(&mut games.state.borrow_mut());
            if let Some(order) = order {
                let stops = matches!(
                    order,
                    PlayOrder::Act {
                        what: RunAct::Stop,
                        ..
                    }
                );
                (games.hooks.send)(order);
                // The second click of a double click was not meant for what comes next.
                (games.hooks.moved)();
                if stops {
                    let (games, refresh) = (Rc::downgrade(&games), refresh.clone());
                    Timer::single_shot(PATIENCE, move || {
                        if let Some(games) = games.upgrade() {
                            if let Some(run) = &mut games.state.borrow_mut().run {
                                run.deaf = run.asked && run.step == RunStep::Running;
                            }
                        }
                        refresh();
                    });
                }
            }
            refresh();
        };
        let click = Rc::new(click);
        macro_rules! on {
            (|$state:ident $(, $arg:ident)*| $body:expr) => {{
                let click = click.clone();
                move |$($arg),*| click(&|$state: &mut State| $body)
            }};
        }

        ask.on_yes(on!(|state| state.yes()));
        ask.on_way(on!(|state, index| state.choose(index as usize)));
        ask.on_no(on!(|state| {
            state.question = None;
            None
        }));
        play.on_start(on!(|state| state.start_page()));
        play.on_in_steam(on!(|state| {
            let page = state.page.as_ref().filter(|page| page.can(CAN_IN_STEAM))?;
            let (app, strip) = (page.app, false);
            state.question = Some(Question::InSteam { app, strip });
            None
        }));
        play.on_set_always(on!(|state, on| {
            let app = state.page.as_ref()?.app;
            let what = if on {
                RunAct::AlwaysOn
            } else {
                RunAct::AlwaysOff
            };
            state.act(app, what, false)
        }));
        run.on_press(on!(|state| state.press_run()));
        run.on_again(on!(|state, app| {
            state.question = Some(Question::Again(app as u32));
            None
        }));
        run.on_in_steam(on!(|state, app| {
            let (app, strip) = (app as u32, true);
            state.question = Some(Question::InSteam { app, strip });
            None
        }));
        run.on_done(on!(|state, app| {
            state.question = Some(Question::Done(app as u32));
            None
        }));
        extra.on_toggle(on!(|state, fold| state.toggle(fold)));
        extra.on_launch_edited(on!(|state, text| {
            let page = state.page.as_mut()?;
            page.edited = Some(Secret::from_vec(str::as_bytes(&text).to_vec()));
            page.text_note.clear();
            None
        }));
        extra.on_save_launch(on!(|state| {
            let page = state.page.as_ref()?;
            let text = page.edited.as_ref().filter(|_| page.is_changed())?;
            if text.as_bytes().len() > MAX_LAUNCH_TEXT {
                return None;
            }
            let copy = || Secret::from_vec(text.as_bytes().to_vec());
            let (app, text, sent) = (page.app, copy(), copy());
            let request = state.request(app, false, Some(sent))?;
            Some(PlayOrder::SetText { request, app, text })
        }));
        extra.on_read_licence(on!(|state, index| {
            let page = state.page.as_ref()?;
            let id = page.licences.get(index as usize)?.id.clone();
            let app = page.app;
            Some(PlayOrder::ReadLicence { app, id })
        }));
        extra.on_accept_licence(on!(|state, index| {
            let page = state.page.as_ref()?;
            let licence = page.licences.get(index as usize)?;
            if licence.state != LicenceState::PageOpen {
                return None;
            }
            let (app, version, id) = (page.app, licence.version, licence.id.clone());
            let request = state.request(app, false, None)?;
            Some(PlayOrder::Accept {
                request,
                app,
                version,
                id,
            })
        }));
    }

    /// The page of this app is open now, or none is.
    pub fn open_page(&self, app: Option<u32>) {
        let mut state = self.state.borrow_mut();
        state.refused.clear();
        state.page = app.map(|app| Page {
            app,
            facts: None,
            text: None,
            edited: None,
            text_note: String::new(),
            licences: Vec::new(),
            goals: None,
            dlc: None,
            open: [false; 4],
        });
        state.check_question();
    }

    /// App of the open page.
    fn page(&self) -> Option<u32> {
        self.state.borrow().page.as_ref().map(|page| page.app)
    }

    /// Another tab is shown, and the host stops what it was reading for the page.
    pub fn tab_changed(&self) {
        let state = &mut *self.state.borrow_mut();
        state.drop_page_question();
        state.strip_refused.clear();
        let Some(page) = &mut state.page else { return };
        if page.goals.as_ref().is_some_and(|list| list.waits) {
            page.goals = None;
            page.open[Fold::Achievements as usize] = false;
        }
        if page.dlc.as_ref().is_some_and(|list| list.waits) {
            page.dlc = None;
            page.open[Fold::Dlc as usize] = false;
        }
    }

    /// The page asks something else now.
    pub fn drop_page_question(&self) {
        self.state.borrow_mut().drop_page_question();
    }

    /// Nothing of this user may be left. The host says itself what stays of the runs and saves.
    pub fn sign_in_ended(&self) {
        let state = &mut *self.state.borrow_mut();
        state.page = None;
        state.question = None;
        state.waiting.clear();
        state.refused.clear();
        state.strip_refused.clear();
    }

    /// The host is gone, so nothing of this is known any more.
    pub fn lost(&self) {
        *self.state.borrow_mut() = State::default();
    }

    pub fn open_folder(&self, app: u32) {
        let order = self.state.borrow_mut().act(app, RunAct::OpenFolder, true);
        if let Some(order) = order {
            (self.hooks.send)(order);
        }
    }

    pub fn open_goals(&self) {
        let order = {
            let mut state = self.state.borrow_mut();
            let fold = Fold::Achievements;
            match &state.page {
                Some(page) if !page.open[fold as usize] => state.toggle(fold),
                _ => None,
            }
        };
        if let Some(order) = order {
            (self.hooks.send)(order);
        }
    }

    /// What `Denial::Saving` means now.
    pub fn why_saving(&self) -> &'static str {
        match self.state.borrow().run.as_ref().map(|r| (r.step, r.stays)) {
            Some((RunStep::Preparing | RunStep::Cloud | RunStep::Starting, _)) => {
                text::STILL_STARTING
            }
            Some((_, true)) => text::STILL_BUSY,
            _ => text::STILL_SAVING,
        }
    }

    pub fn take(&self, msg: PlayMsg) {
        let mut state = self.state.borrow_mut();
        state.take(msg, &|app, state| self.clash(app, state));
        state.check_question();
    }

    /// For the question before a Quit.
    pub fn saves(&self) -> text::Saves {
        let state = self.state.borrow();
        text::Saves {
            only_here: state.unsaved.iter().filter(|one| one.app != 0).count(),
            damaged: state.unsaved.iter().any(|one| one.app == 0),
            on_its_way: state
                .run
                .as_ref()
                .is_some_and(|run| run.step == RunStep::Saving && !run.stays),
        }
    }

    fn clash(&self, app: u32, state: &State) -> Option<[String; 2]> {
        let (here, cloud) = state.clashes.get(&app)?;
        Some([(self.hooks.time)(*here), (self.hooks.time)(*cloud)])
    }

    fn name(&self, app: u32) -> String {
        let name = (self.hooks.name)(app);
        match name.is_empty() {
            true => "a game".to_owned(),
            false => name,
        }
    }

    /// Shows everything.
    pub fn show(&self, views: &Views) {
        let state = self.state.borrow();
        let mut shape = DefaultHasher::new();
        self.show_ask(&state, &views.ask, &mut shape);
        self.show_page(&state, &views.play, &mut shape);
        self.show_run(&state, &views.run, &mut shape);
        self.show_extras(&state, &views.extra, &mut shape);
        if self.shape.replace(shape.finish()) != shape.finish() {
            (self.hooks.moved)();
        }
    }

    fn show_ask(&self, state: &State, view: &PlayAsk, shape: &mut impl Hasher) {
        let (mut ways, mut confirm) = (Vec::new(), "");
        let (app, text) = match state.question {
            None => (0, String::new()),
            Some(Question::Way(app)) => {
                let facts = state.page.as_ref().and_then(|page| page.facts.as_ref());
                let options = facts.map_or(&[][..], |facts| &facts.options);
                ways = way_items(options);
                let name = self.name(app);
                (app, format!("How do you want to start {name}?"))
            }
            Some(Question::Stop(app)) => {
                confirm = "Stop";
                let name = self.name(app);
                let text = format!("Stop {name}? Progress that the game has not saved is lost.");
                (app, text)
            }
            Some(Question::InSteam { app, .. }) => {
                confirm = "Start in Steam";
                let name = self.name(app);
                let text = format!(
                    "hushwisp closes its connection, and Steam starts {name}. Downloads here stop."
                );
                (app, text)
            }
            Some(Question::Again(app)) => {
                confirm = "Try again";
                let name = self.name(app);
                let text = format!(
                    "Did you play {name} on another PC or device since then? If so, start it in \
                     Steam instead."
                );
                (app, text)
            }
            Some(Question::Done(0)) => {
                confirm = "Done in Steam";
                (0, CHECKED_IN_STEAM.to_owned())
            }
            Some(Question::Done(app)) => {
                confirm = "Done in Steam";
                let name = self.name(app);
                let text = format!(
                    "Did you start and close {name} in Steam, and did Steam show the cloud as up \
                     to date?"
                );
                (app, text)
            }
        };
        text.hash(shape);
        for way in &ways {
            way.text.as_str().hash(shape);
        }
        view.set_font(fonts::family(&self.name(app)).into());
        view.set_text(text.into());
        view.set_confirm(confirm.into());
        sync(&self.models.ways, ways);
        // Last, because the question appears with it.
        view.set_place(match state.question {
            None => AskPlace::Nowhere,
            Some(Question::Way(_) | Question::InSteam { strip: false, .. }) => AskPlace::Page,
            Some(_) => AskPlace::Strip,
        });
    }

    fn show_page(&self, state: &State, view: &PlayView, shape: &mut impl Hasher) {
        let page = state.page.as_ref();
        let facts = page.and_then(|page| page.facts.as_ref());
        let can = |bit| page.is_some_and(|page| page.can(bit));
        let why = facts.map_or(String::new(), |facts| {
            why(
                facts.why,
                0,
                page.and_then(|page| self.clash(page.app, state)),
            )
        });
        // With the gate shut nobody has asked the core, so "unknown" would be wrong. Of a save that
        // is only here, the strip says more: what the core remembers can be from before the game.
        let only_here = page.is_some_and(|page| state.unsaved.iter().any(|o| o.app == page.app));
        let plays = page.is_some_and(|page| {
            use RunStep::{Running, Saving, Starting};
            let run = state.run.as_ref().filter(|run| run.app == page.app);
            run.is_some_and(|run| matches!(run.step, Starting | Running | Saving))
        });
        let cloud = match facts {
            _ if only_here || plays => "",
            Some(facts) if facts.why != PlayWhy::Gate || facts.cloud != Cloud::Unknown => {
                cloud(facts.cloud)
            }
            _ => "",
        };
        (
            &why,
            cloud,
            &state.refused,
            can(CAN_PLAY),
            can(CAN_IN_STEAM),
            facts.map(|facts| facts.always),
        )
            .hash(shape);
        view.set_known(facts.is_some());
        view.set_can_start(can(CAN_PLAY));
        view.set_start_text(if can(CAN_PLAY) { "Play" } else { "" }.into());
        view.set_can_in_steam(can(CAN_IN_STEAM));
        view.set_why(why.into());
        view.set_cloud(cloud.into());
        view.set_always(facts.is_some_and(|facts| facts.always));
        view.set_busy(page.is_some_and(|page| state.busy(page.app)));
        view.set_refused(state.refused.as_str().into());
    }

    fn show_run(&self, state: &State, view: &RunView, shape: &mut impl Hasher) {
        let mut strips = DefaultHasher::new();
        let (mut text, mut button, mut font) = (String::new(), "", "");
        if let Some(run) = state.run.as_ref().filter(|run| !run.read) {
            let name = self.name(run.app);
            font = fonts::family(&name);
            text = upper(strip(run.step, run.stays, &name));
            match run.step {
                RunStep::Running if run.deaf => text = NO_REACTION.to_owned(),
                RunStep::Running if run.asked => text = "Stopping".to_owned(),
                RunStep::Running if !run.foreign => button = "Stop",
                RunStep::Preparing | RunStep::Cloud if !run.asked => button = "Cancel",
                RunStep::Idle | RunStep::Ended
                    if !matches!(run.why, PlayWhy::None | PlayWhy::Cancelled) =>
                {
                    let why = why(run.why, run.code, self.clash(run.app, state));
                    text = format!("{}: {why}", upper(name));
                    button = "OK";
                }
                _ => {}
            }
        }
        let item = |one: &UnsavedApp| {
            let list = one.app == 0;
            let (text, why) = match list {
                true => (text::LIST_DAMAGED.to_owned(), CHECK_IN_STEAM.to_owned()),
                false => (
                    upper(self.name(one.app)),
                    why_unsaved(one.why, self.clash(one.app, state)),
                ),
            };
            UnsavedItem {
                app: one.app as i32,
                font: fonts::family(&text).into(),
                text: text.into(),
                why: why.into(),
                can_again: one.again && !list,
                can_in_steam: one.in_steam && !list,
                busy: state.busy(one.app),
            }
        };
        let items: Vec<_> = state.unsaved.iter().map(item).collect();
        let title = match state.unsaved.iter().filter(|one| one.app != 0).count() {
            0 if items.is_empty() => String::new(),
            0 => "A save may not be in the cloud".to_owned(),
            1 => "1 save is not in the cloud".to_owned(),
            n => format!("{n} saves are not in the cloud"),
        };
        (&text, button, &state.strip_refused, &title).hash(&mut strips);
        for item in &items {
            let can = (item.can_again, item.can_in_steam);
            (item.text.as_str(), item.why.as_str(), can).hash(&mut strips);
        }
        let strips = strips.finish();
        strips.hash(shape);
        view.set_text(text.into());
        view.set_font(font.into());
        view.set_button(button.into());
        view.set_busy(state.run.as_ref().is_some_and(|run| state.busy(run.app)));
        view.set_refused(state.strip_refused.as_str().into());
        view.set_unsaved_title(title.into());
        sync(&self.models.unsaved, items);
        if self.strips.replace(strips) != strips {
            view.set_changes(view.get_changes().wrapping_add(1));
        }
    }

    fn show_extras(&self, state: &State, view: &ExtraView, shape: &mut impl Hasher) {
        let page = state.page.as_ref();
        let open = page.map_or([false; 4], |page| page.open);
        view.set_launch_open(open[Fold::LaunchOptions as usize]);
        view.set_goals_open(open[Fold::Achievements as usize]);
        view.set_dlc_open(open[Fold::Dlc as usize]);
        view.set_busy(page.is_some_and(|page| state.busy(page.app)));

        let text = page.and_then(|page| {
            let stored = page.text.as_ref().map(|(_, text)| text);
            page.edited.as_ref().or(stored)
        });
        let text = text.and_then(|text| str::from_utf8(text.as_bytes()).ok());
        let text = text.unwrap_or_default();
        if view.get_launch_text() != text {
            view.set_launch_text(text.into());
        }
        let runs = state.run.as_ref().is_some_and(|run| {
            use RunStep::*;
            matches!(run.step, Preparing | Cloud | Starting | Running | Saving)
        });
        let editable =
            page.is_some_and(|page| page.can(CAN_EDIT) && page.known_text().is_some()) && !runs;
        view.set_launch_editable(editable);
        let changed = page.is_some_and(|page| {
            let edited = page.edited.as_ref();
            page.is_changed() && edited.is_some_and(|t| t.as_bytes().len() <= MAX_LAUNCH_TEXT)
        });
        view.set_launch_changed(editable && changed);
        let launch_note = page.map_or(String::new(), Page::launch_note);

        let goals = page.and_then(|page| page.goals.as_ref());
        let dlc = page.and_then(|page| page.dlc.as_ref());
        let goals_note = goals.map_or("", |list| list.note(NO_GOALS));
        let dlc_note = dlc.map_or("", |list| list.note(NO_DLC));
        let goal_rows = goals.map_or(&[][..], |list| &list.rows);
        let dlc_rows = dlc.map_or(&[][..], |list| &list.rows);
        let licences = page.map_or(&[][..], |page| &page.licences);
        let can_accept = page.is_some_and(|page| page.can(CAN_ACCEPT));
        let licences: Vec<_> = licences
            .iter()
            .map(|licence| licence_item(licence, can_accept))
            .collect();
        (open, &launch_note, goals_note, dlc_note).hash(shape);
        (goal_rows.is_empty(), dlc_rows.is_empty()).hash(shape);
        for licence in &licences {
            (licence.text.as_str(), licence.can_read).hash(shape);
        }
        view.set_launch_note(launch_note.into());
        view.set_goals_note(goals_note.into());
        view.set_dlc_note(dlc_note.into());
        view.set_has_licence(!licences.is_empty());
        view.set_licence_open(open[Fold::Licence as usize] && !licences.is_empty());
        sync(&self.models.licences, licences);
        let goals = goal_rows.iter().map(|goal| self.goal_item(goal));
        sync(&self.models.goals, goals.collect());
        sync(&self.models.dlc, dlc_rows.iter().map(dlc_item).collect());
    }

    fn goal_item(&self, goal: &GoalRow) -> GoalItem {
        let name = match &goal.name {
            _ if goal.hidden && !goal.achieved => "Hidden achievement",
            name if name.is_empty() => "Achievement without a name",
            name => name,
        };
        let state = match (goal.achieved, goal.time) {
            (false, _) => "Not achieved".to_owned(),
            (true, 0) => "Achieved".to_owned(),
            (true, time) => format!("Achieved {}", (self.hooks.time)(time)),
        };
        let dot = if goal.text.is_empty() { "" } else { ". " };
        GoalItem {
            label: format!("{name}{dot}{}. {state}", goal.text).into(),
            font: fonts::family(name).into(),
            name: name.into(),
            text: goal.text.as_str().into(),
            state: state.into(),
        }
    }
}

/// Ways that look the same get a number in front.
fn way_items(options: &[PlayOption]) -> Vec<WayItem> {
    let full = |option: &PlayOption| match option.text.as_str() {
        "" => format!("Way {}", option.number),
        text => text.to_owned(),
    };
    let shown: Vec<_> = options
        .iter()
        .map(|option| shorten(&full(option)))
        .collect();
    let item = |(at, option): (usize, &PlayOption)| {
        let twins = shown.iter().filter(|other| **other == shown[at]).count();
        let number = match twins {
            1 => String::new(),
            _ => format!("{}. ", at + 1),
        };
        WayItem {
            text: format!("{number}{}", shown[at]).into(),
            label: format!("{number}{}", full(option)).into(),
        }
    };
    options.iter().enumerate().map(item).collect()
}

/// A button cannot break its text, and the window can be narrow. Ways often differ only at the end,
/// so the middle goes.
fn shorten(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_WAY {
        return text.to_owned();
    }
    let half = MAX_WAY / 2;
    let start: String = chars[..half].iter().collect();
    let end: String = chars[chars.len() - half..].iter().collect();
    format!("{start}...{end}")
}

fn dlc_item(dlc: &DlcRow) -> DlcItem {
    let name = match dlc.name.as_str() {
        "" => format!("DLC {}", dlc.id),
        name => name.to_owned(),
    };
    let state = if dlc.installed {
        "Installed"
    } else {
        "Not installed"
    };
    DlcItem {
        label: format!("{name}. {state}").into(),
        font: fonts::family(&name).into(),
        name: name.into(),
        state: state.into(),
    }
}

/// `can_accept`: this build may do it at all.
fn licence_item(licence: &LicenceRow, can_accept: bool) -> LicenceItem {
    let version = licence.version;
    let here = can_accept && matches!(licence.state, LicenceState::Open | LicenceState::PageOpen);
    let text = match licence.state {
        LicenceState::Accepted => format!("Version {version} of the licence is accepted."),
        _ if here => format!("Version {version} of the licence is not accepted."),
        _ => IN_STEAM_ONLY.to_owned(),
    };
    let accept_text = format!(
        "This accepts version {version} of the licence for your Steam account. Steam will not ask \
         again."
    );
    LicenceItem {
        text: text.into(),
        accept_text: if here { accept_text } else { String::new() }.into(),
        can_read: here,
        can_accept: here && licence.state == LicenceState::PageOpen,
    }
}

/// "a game" can stand at the beginning.
fn upper(text: String) -> String {
    match text.strip_prefix("a game") {
        Some(rest) => format!("A game{rest}"),
        None => text,
    }
}

impl App {
    fn play_views(&self) -> Views<'_> {
        Views {
            ask: self.window.global::<PlayAsk>(),
            play: self.window.global::<PlayView>(),
            run: self.window.global::<RunView>(),
            extra: self.window.global::<ExtraView>(),
        }
    }

    /// For the one `Games` of the window.
    pub fn play_hooks(app: &Weak<App>) -> Hooks {
        let with = |app: &Weak<App>| {
            let app = app.clone();
            move || app.upgrade()
        };
        let (send, name, time, moved) = (with(app), with(app), with(app), with(app));
        Hooks {
            send: Box::new(move |order| {
                if let Some(app) = send() {
                    app.link.send(&UiMsg::Play(order));
                }
            }),
            name: Box::new(move |id| {
                let app = name();
                app.and_then(|app| app.games.name(id)).unwrap_or_default()
            }),
            time: Box::new(move |seconds| {
                let offset = time().map_or(0, |app| app.utc_offset());
                library::time_text(seconds, offset)
            }),
            moved: Box::new(move || {
                if let Some(app) = moved() {
                    app.content.borrow_mut().moved_now();
                }
            }),
        }
    }

    pub fn connect_play(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        let refresh = move || {
            if let Some(app) = app.upgrade() {
                app.refresh_play();
            }
        };
        self.play.connect(&self.play_views(), Rc::new(refresh));
    }

    /// The host has said something about a game.
    pub fn set_play(&self, msg: PlayMsg) {
        self.play.take(msg);
        self.refresh_play();
    }

    pub fn refresh_play(&self) {
        let (page, downloads) = {
            let content = self.content.borrow();
            (content.page(), content.unfinished_downloads())
        };
        if self.play.page() != page {
            self.play.open_page(page);
        }
        let leaving = text::leaving(downloads, self.play.saves());
        self.window.global::<Main>().set_leaving(leaving.into());
        self.play.show(&self.play_views());
    }
}
