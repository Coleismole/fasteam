//! The live tests of friends and web views, as fixed scripts. Only with the feature `attended`.
//!
//! Nothing in here announces a state, sends a text, marks anything as read or loads a history. The
//! log gets yes or no, times, Valve's codes and percentages, never a number of friends or messages.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use hushwisp_core::{Core, CoreError, Mode, SocialProbe, SocialTest as Gate};
use hushwisp_ipc::{LinkState, Logon, Mood, Page, SocialReach, WebState};
use hushwisp_log::{log, Code, Count, EResult};

use super::{ms_since, to_ms, CoreAuth, CoreThread, FAST_MS, QUIT};
use crate::args::SocialTest;

/// Until the saved sign-in must have worked, and until the core must have a list or a link.
const PATIENCE: Duration = Duration::from_secs(120);
/// Between the two looks at the list.
const LIST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// With an open link in the tray.
const LINK_TIME: Duration = Duration::from_secs(10 * 60);
/// For the tester to start stock Steam.
const STEAM_LIMIT: Duration = Duration::from_secs(30 * 60);
/// A percentage of fewer entries than this could tell something about one person.
const LEAST_ENTRIES: usize = 6;
/// Where stock Steam listens for web pages.
const PORTS: [u16; 2] = [27060, 27062];

pub struct Script {
    test: SocialTest,
    /// A mock has nothing to wait for.
    is_mock: bool,
    since: Instant,
    stage: Stage,
    before: Option<Look>,
    /// Valve's number for what the core knows about the account itself.
    own_state: Option<i32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    SignIn,
    List,
    Pause,
    ListAgain,
    Link,
    Tray,
    Steam,
    Quit,
}

/// One look at the whole list. Stays in memory.
struct Look {
    moods: Vec<(u32, Mood)>,
    names: usize,
    pictures: usize,
    strange: bool,
}

impl Look {
    fn log(&self, took: Duration) {
        let count = self.moods.len();
        let online = self.moods.iter().filter(|(_, mood)| *mood != Mood::Offline);
        let online = online.count();
        log!(
            Info,
            "probe.social.list",
            ms = to_ms(took),
            strange_relation = self.strange
        );
        if count >= LEAST_ENTRIES {
            let pct = |part: usize| Count((part * 100 / count) as u32);
            log!(
                Info,
                "probe.social.shares",
                name = pct(self.names),
                picture = pct(self.pictures),
                state = pct(online)
            );
        }
    }

    /// Nobody has a name: these are not the calls that we took them for.
    fn is_implausible(&self) -> bool {
        self.moods.len() >= LEAST_ENTRIES && self.names * 2 < self.moods.len()
    }
}

/// The gates that this test needs. Called before anything else is asked.
pub fn open_gates(core: &mut dyn Core, test: Option<SocialTest>) {
    match test {
        Some(SocialTest::Link | SocialTest::Handover) => core.social_test(Gate::Link),
        Some(SocialTest::State) => core.social_test(Gate::State),
        Some(SocialTest::Chat) => core.social_test(Gate::Chat),
        Some(SocialTest::Friends | SocialTest::Web) | None => {}
    }
}

impl Script {
    /// `None` for the tests without a script, and for the one that runs on `fs-main`.
    pub fn new(test: SocialTest, mode: &Mode) -> Option<Self> {
        (test.is_script() && test != SocialTest::Web).then(|| Self {
            test,
            is_mock: matches!(mode, Mode::Mock(_)),
            since: Instant::now(),
            stage: Stage::SignIn,
            before: None,
            own_state: None,
        })
    }

    pub fn wait_ms(&self) -> u32 {
        match self.stage {
            Stage::List | Stage::Link => FAST_MS,
            _ => u32::MAX,
        }
    }

    fn time(&self, time: Duration) -> Duration {
        if self.is_mock {
            Duration::from_secs(1)
        } else {
            time
        }
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    fn stop(&mut self, why: &'static str) {
        log!(Warn, "probe.social.stopped", why = Code(why));
        self.go(Stage::Quit);
    }
}

impl CoreThread {
    pub(super) fn follow_social_script(&mut self, core: &mut dyn Core) {
        // Taken out, so that both can be used at once.
        let Some(mut script) = self.social_script.take() else {
            return;
        };
        if let Err(error) = self.play_social(core, &mut script) {
            log!(
                Error,
                "probe.social.error",
                op = Code(match error {
                    CoreError::Os { op, .. } => op,
                    _ => error.park().code(),
                })
            );
            script.stop("error");
        }
        self.social_script = Some(script);
    }

    fn play_social(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        let age = script.since.elapsed();
        if script.stage == Stage::Quit {
            self.bits |= QUIT;
            return Ok(());
        }
        // Never a new sign-in.
        if matches!(self.shared.auth(), CoreAuth::Out(..) | CoreAuth::Held(..)) {
            script.stop("sign-in");
            return Ok(());
        }
        match script.stage {
            Stage::SignIn if self.logon() == Logon::In && self.is_free() => {
                self.begin_social_script(core, script)?;
            }
            Stage::List | Stage::ListAgain => {
                let Some(look) = self.look_at_list(core)? else {
                    if age > PATIENCE {
                        script.stop("no-list");
                    }
                    return Ok(());
                };
                let (look, took) = look;
                look.log(took);
                if script.stage == Stage::List {
                    log!(Info, "probe.social.list_there", ms = to_ms(age));
                }
                if look.is_implausible() {
                    script.stop("implausible");
                    return Ok(());
                }
                match script.before.take() {
                    None => {
                        script.before = Some(look);
                        script.go(Stage::Pause);
                    }
                    Some(before) => {
                        let changed = before.moods != look.moods;
                        log!(Info, "probe.social.states", changed = changed);
                        crate::probe::write(core, "friends", None);
                        script.go(Stage::Quit);
                    }
                }
            }
            Stage::Pause if age >= script.time(LIST_PAUSE) => script.go(Stage::ListAgain),
            Stage::Link => match self.friends.link_state() {
                LinkState::Ready if script.test == SocialTest::Handover => {
                    log!(Info, "probe.social.ready", ms = to_ms(age));
                    script.go(Stage::Steam);
                }
                LinkState::Ready => {
                    let probe = core.social_probe();
                    if let Some(result) = probe.sessions_result {
                        let read = probe.sessions_read == Some(true);
                        let result = EResult(result);
                        log!(Info, "probe.social.sessions", result = result, read = read);
                        script.go(Stage::Tray);
                        if result != EResult(1) || !read {
                            script.stop("sessions");
                        }
                    } else if age > PATIENCE {
                        script.stop("sessions");
                    }
                }
                LinkState::Failed => script.stop("link"),
                _ if age > PATIENCE => script.stop("link"),
                _ => {}
            },
            Stage::Tray => {
                if self.friends.link_state() != LinkState::Ready {
                    script.stop("link");
                } else if age >= script.time(LINK_TIME) {
                    let probe = core.social_probe();
                    let same = probe.own_state == script.own_state;
                    log_link(&probe);
                    log!(
                        Info,
                        "probe.social.link",
                        ms = to_ms(age),
                        own_state_same = same
                    );
                    // Another program of the owner may use one of them, so not with a mock.
                    if !script.is_mock {
                        let used = |port| TcpListener::bind(("127.0.0.1", port)).is_err();
                        log!(
                            Info,
                            "probe.social.ports",
                            in_use = PORTS.into_iter().any(used)
                        );
                    }
                    crate::probe::write(core, "link", None);
                    script.go(Stage::Quit);
                    if !same {
                        script.stop("own-state");
                    }
                }
            }
            // The takeover ends this run.
            Stage::Steam if age > STEAM_LIMIT => script.stop("no-steam"),
            Stage::SignIn if age > PATIENCE => script.stop("sign-in"),
            _ => {}
        }
        Ok(())
    }

    fn begin_social_script(
        &mut self,
        core: &mut dyn Core,
        script: &mut Script,
    ) -> Result<(), CoreError> {
        let reach = core.social_reach();
        log!(
            Info,
            "probe.social.start",
            reach = Code(reach.code()),
            signed_in_ms = ms_since(script.since)
        );
        let wanted = match script.test {
            SocialTest::Friends => SocialReach::Read,
            _ => SocialReach::Full,
        };
        if (reach as u8) < wanted as u8 {
            script.stop("reach");
            return Ok(());
        }
        if script.test == SocialTest::Friends {
            script.go(Stage::List);
        } else {
            script.own_state = core.social_probe().own_state;
            script.go(Stage::Link);
        }
        Ok(())
    }

    /// All at once, because its duration is wanted. `None`: no list yet.
    fn look_at_list(&mut self, core: &mut dyn Core) -> Result<Option<(Look, Duration)>, CoreError> {
        let mut ids = Vec::new();
        if !self.may_read_friends() || core.friends(&mut ids)?.is_none() {
            return Ok(None);
        }
        let start = Instant::now();
        let mut look = Look {
            moods: Vec::with_capacity(ids.len()),
            names: 0,
            pictures: 0,
            strange: false,
        };
        for id in ids {
            core.friend(id, &mut |row| {
                look.moods.push((row.id, row.mood));
                look.names += usize::from(!row.name.is_empty());
                look.pictures += usize::from(row.avatar != [0; 20]);
            })?;
        }
        look.strange = core.social_probe().other_relation;
        Ok(Some((look, start.elapsed())))
    }
}

fn log_link(probe: &SocialProbe) {
    let answer = |value: Option<bool>| {
        Code(match value {
            None => "unknown",
            Some(true) => "yes",
            Some(false) => "no",
        })
    };
    log!(
        Info,
        "probe.social.connection",
        allocated = answer(probe.allocated),
        first_was_5501 = answer(probe.first_was_5501),
        buffer_intact = answer(probe.buffer_intact),
        pushed = !probe.pushed.is_empty()
    );
    for (ours, kinds) in [(true, &probe.pushed), (false, &probe.others)] {
        for kind in kinds {
            let kind = Count(*kind);
            log!(Info, "probe.social.message", kind = kind, ours = ours);
        }
    }
}

// --- The test of web pages, on `fs-main` ---

/// How long each page stays open.
const PAGE_TIME: Duration = Duration::from_secs(30);
/// Until every process of a view and its folder must be gone.
const END_LIMIT: Duration = Duration::from_secs(5);
/// A page that everybody can see.
const PUBLIC_APP: u32 = 570;
const PAGES: [(Page, u32); 6] = [
    (Page::Store, 0),
    (Page::StoreApp, PUBLIC_APP),
    (Page::Community, 0),
    (Page::Market, 0),
    (Page::Chat, 0),
    (Page::Support, 0),
];
const ROUNDS: u32 = 3;

/// What `fs-main` has to do next.
pub enum WebStep {
    Nothing,
    Open(Page, u32),
    /// Write down what the view uses.
    Measure,
    End,
    /// The host dies with the view open. The next start has to clean up.
    Kill,
    Quit,
}

pub struct WebScript {
    is_mock: bool,
    round: u32,
    page: usize,
    /// When the current page was opened, or the view was ended.
    since: Option<Instant>,
    measured: bool,
    ending: bool,
}

impl WebScript {
    pub fn new(is_mock: bool) -> Self {
        Self {
            is_mock,
            round: 1,
            page: 0,
            since: None,
            measured: false,
            ending: false,
        }
    }

    /// Asked twice per second. `is_there`: a process or the folder.
    pub fn next(&mut self, state: WebState, is_there: bool) -> WebStep {
        let Some(since) = self.since else {
            self.since = Some(Instant::now());
            let (page, id) = PAGES[self.page];
            return WebStep::Open(page, id);
        };
        let age = since.elapsed();
        if self.ending {
            if is_there {
                if age <= END_LIMIT + Duration::from_secs(2) {
                    return WebStep::Nothing;
                }
                log!(Warn, "probe.social.stopped", why = Code("left-over"));
                return WebStep::Quit;
            }
            log!(Info, "probe.social.web_gone", ms = to_ms(age));
            (self.round, self.page) = (self.round + 1, 0);
            (self.since, self.ending) = (None, false);
            return WebStep::Nothing;
        }
        let time = match self.is_mock {
            true => Duration::from_secs(1),
            false => PAGE_TIME,
        };
        if state == WebState::Failed {
            log!(Warn, "probe.social.stopped", why = Code("web-failed"));
            return WebStep::Quit;
        }
        if age < time {
            return WebStep::Nothing;
        }
        if !std::mem::replace(&mut self.measured, true) {
            log!(
                Info,
                "probe.social.web_page",
                round = Count(self.round),
                step = Count(self.page as u32 + 1),
                expected = state == WebState::Open
            );
            return WebStep::Measure;
        }
        self.measured = false;
        self.since = None;
        self.page += 1;
        if self.page < PAGES.len() {
            return WebStep::Nothing;
        }
        if self.round == ROUNDS {
            log!(Info, "probe.social.web_kill");
            return WebStep::Kill;
        }
        (self.since, self.ending) = (Some(Instant::now()), true);
        WebStep::End
    }
}
