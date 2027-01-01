//! A core that behaves like the real one towards the host but touches nothing of Steam.
//! It ships inside the product so that CI measures the exact release bytes.

use crate::active_process::{ActiveProcess, Saved, Witness};
use crate::guard::{Ask, Now};
use crate::mock_apps::{mock_app, mock_app_id, MAX_APPS};
use crate::mock_content::{MockContent, MockFail};
use crate::mock_extra::{MockExtra, Pages, MAX_DLC, MAX_GOALS};
use crate::mock_play::{Journal, MockPlay, PlaySpec};
use crate::mock_social::{
    MockChat, MockLink, MockSocial, MockSocialReach, MAX_FRIENDS, MAX_UNREAD,
};
use crate::play::{PlayCore, PlayEvent, PlayWhy};
use crate::stock::Stock;
use crate::{
    social, Answer, AppRead, CloseReport, Core, CoreError, CoreEvent, Dlc, ExtraCore, Facts, Goals,
    InstallLock, LaunchText, Licence, Login, Look, OpenError, Order, Progress, Refusal, Site,
};
use hushwisp_ipc::{
    Act, Folder, FriendRow, Logon, Presence, Reach, Row, Secret, Shown, SocialReach, Trust,
};
use std::marker::PhantomData;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_NOT_SUPPORTED, ERROR_REGISTRY_IO_FAILED};

/// How reading the library goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockLibrary {
    Ok,
    Fail,
    Slow,
}

/// A call that never returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockHang {
    None,
    LogOn,
    LogOff,
    Library,
    /// The one call inside `order`, after all checks.
    Content,
    /// Reading the friends list.
    Friends,
    /// Opening the connection for messages.
    Link,
    /// Sending a text. It counts as sent.
    Say,
    /// An order for the saves of a game, and the one that starts a game. Both are in the journal.
    Cloud,
    Launch,
    /// A change of a setting that is shared with stock Steam.
    Config,
}

/// Values of `signin`. `MockService::new` of `hushwisp-auth` knows the same names; this crate must
/// not depend on that one.
const SIGN_INS: [&str; 12] = [
    "ok",
    "qr-rotate",
    "declined",
    "expired",
    "bad-password",
    "email",
    "app-and-phone",
    "wrong-once",
    "limited",
    "agreement",
    "garbage",
    "offline",
];

#[derive(Clone)]
pub struct MockSpec {
    /// Isolates window, mutexes, logs and registry.
    pub id: String,
    /// Delay in `open`.
    pub open_ms: u32,
    /// `Refusal` number returned by `open`, or 0.
    pub refuse: u16,
    /// Value of `games_running`. A number in the file `games` in the folder of this instance comes
    /// first, so that a test can start and end a game.
    pub games: u32,
    /// The step, counted from 1, that never returns.
    pub step_hang_after: Option<u32>,
    pub close_hang: bool,
    pub ballast_mb: u32,
    /// Busy thread at this share of one core.
    pub spin_pct: u32,
    /// Overrides the idle tick of the host.
    pub tick_ms: Option<u32>,
    /// Image name treated as stock Steam, in lower case.
    pub stock: String,
    /// Store a made-up session at start if there is none.
    pub signed_in: bool,
    /// Scenario for `MockService::new`.
    pub signin: &'static str,
    /// EResult of the logon.
    pub logon: i32,
    /// Time until `In` or the failure.
    pub logon_ms: u32,
    /// EResult of a disconnect 2 s after `In`, or 0.
    pub kick: i32,
    /// Time that a log-off takes.
    pub log_off_ms: u32,
    /// The host hangs inside this call, so that a test can look at what it did before.
    pub hang: MockHang,
    /// `LogOff` clears `ActiveUser`, whoever owns the key.
    pub wipe_user: bool,
    /// Number of owned apps.
    pub apps: u32,
    pub lib: MockLibrary,
    /// `LibraryChanged` in every step.
    pub churn: bool,
    pub reach: Reach,
    /// How many times the core starts an update that nobody asked for.
    pub foreign: u32,
    /// Time from `hold` until nothing downloads any more.
    pub stop_ms: u32,
    /// Size of every job.
    pub size_mb: u32,
    /// Speed of downloads and checks, in Mbit/s.
    pub dl_mbps: u32,
    pub dl_fail: MockFail,
    /// Time that an uninstall takes.
    pub uninstall_ms: u32,
    /// The host queues an update of `mock_app_id(9)` after the sign-in.
    pub job: bool,
    pub social: MockSocialReach,
    /// The host starts the web program with `--selftest`.
    pub web_selftest: bool,
    /// Number of friends and open requests.
    pub friends: u32,
    /// How many of them change their state per second.
    pub friend_churn: u32,
    pub chat: MockChat,
    /// Time between new messages of the first friend, or 0 for none.
    pub chat_every_ms: u32,
    /// Unread messages of the first friend at the sign-in.
    pub offline_msgs: u32,
    pub link: MockLink,
    /// New messages are of low priority.
    pub quiet: bool,
    // The next three happen once, this long after the first sign-in. 0: never.
    /// Steam has other news.
    pub news_ms: u32,
    /// Another device of the user marks the chat with the first friend as read.
    pub read_ms: u32,
    /// Somebody asks to be a friend.
    pub request_ms: u32,
    /// The stored choice of the user, instead of the one in the file.
    pub presence: Option<Presence>,
    /// Starting games.
    pub play: Box<PlaySpec>,
    /// Achievements and DLC of every game.
    pub goals: u32,
    pub dlc: u32,
    /// The first page counts here, too. Without it a mock skips the page.
    pub welcome: bool,
    /// In a box, because `Mode::Real` is as large as this whole type.
    pub update: Box<MockUpdate>,
}

/// Updates of a mock. It never uses the network.
#[derive(Clone)]
pub struct MockUpdate {
    /// They come from the files in this folder. Without it there are none.
    pub folder: Option<PathBuf>,
    /// The only key that they may be signed with: x and y of the point.
    pub key: Option<[u8; 64]>,
    /// Time that each piece takes.
    pub ms: u32,
    /// Time from the start to the first look.
    pub after_ms: u32,
}

impl MockSpec {
    /// Parses `key=value,key=value`. If a key is repeated, the last one counts.
    // The caller only needs to know that the arguments are bad.
    #[allow(clippy::result_unit_err)]
    pub fn parse(s: &str) -> Result<Self, ()> {
        let mut spec = MockSpec {
            id: String::new(),
            open_ms: 300,
            refuse: 0,
            games: 0,
            step_hang_after: None,
            close_hang: false,
            ballast_mb: 0,
            spin_pct: 0,
            tick_ms: None,
            stock: "hushwisp-fake-steam.exe".to_owned(),
            signed_in: false,
            signin: SIGN_INS[0],
            logon: 1,
            logon_ms: 200,
            kick: 0,
            log_off_ms: 0,
            hang: MockHang::None,
            wipe_user: true,
            apps: 0,
            lib: MockLibrary::Ok,
            churn: false,
            reach: Reach::Change,
            foreign: 0,
            stop_ms: 100,
            size_mb: 100,
            dl_mbps: 800,
            dl_fail: MockFail::None,
            uninstall_ms: 200,
            job: false,
            social: MockSocialReach::Full,
            web_selftest: false,
            friends: 0,
            friend_churn: 0,
            chat: MockChat::Ok,
            chat_every_ms: 0,
            offline_msgs: 0,
            link: MockLink::Ok,
            quiet: false,
            news_ms: 0,
            read_ms: 0,
            request_ms: 0,
            presence: None,
            play: Box::default(),
            goals: 20,
            dlc: 3,
            welcome: false,
            update: Box::new(MockUpdate {
                folder: None,
                key: None,
                ms: 0,
                after_ms: 10 * 60 * 1000,
            }),
        };
        for pair in s.split(',') {
            let (key, value) = pair.split_once('=').ok_or(())?;
            let number = |min: u32, max: u32| match value.parse::<u32>() {
                Ok(n) if (min..=max).contains(&n) => Ok(n),
                _ => Err(()),
            };
            match key {
                "id" => spec.id = value.to_owned(),
                "open_ms" => spec.open_ms = number(0, u32::MAX)?,
                "refuse" => spec.refuse = number(0, Refusal::Signature as u32)? as u16,
                "games" => spec.games = number(0, u32::MAX)?,
                "step_hang_after" => spec.step_hang_after = Some(number(1, u32::MAX)?),
                "close_hang" => spec.close_hang = number(0, 1)? == 1,
                "ballast_mb" => spec.ballast_mb = number(0, 4096)?,
                "spin_pct" => spec.spin_pct = number(0, 100)?,
                "tick_ms" => spec.tick_ms = Some(number(1, u32::MAX - 1)?), // MAX is INFINITE
                "stock" => spec.stock = stock_name(value)?,
                "signed_in" => spec.signed_in = number(0, 1)? == 1,
                "signin" => {
                    let known = SIGN_INS.into_iter().find(|name| *name == value);
                    spec.signin = known.ok_or(())?;
                }
                "logon" => spec.logon = number(0, i32::MAX as u32)? as i32,
                "logon_ms" => spec.logon_ms = number(0, u32::MAX)?,
                "kick" => spec.kick = number(0, i32::MAX as u32)? as i32,
                "log_off_ms" => spec.log_off_ms = number(0, u32::MAX)?,
                "hang" => {
                    spec.hang = match value {
                        "none" => MockHang::None,
                        "log-on" => MockHang::LogOn,
                        "log-off" => MockHang::LogOff,
                        "library" => MockHang::Library,
                        "content" => MockHang::Content,
                        "friends" => MockHang::Friends,
                        "link" => MockHang::Link,
                        "say" => MockHang::Say,
                        "cloud" => MockHang::Cloud,
                        "launch" => MockHang::Launch,
                        "config" => MockHang::Config,
                        _ => return Err(()),
                    }
                }
                "wipe_user" => spec.wipe_user = number(0, 1)? == 1,
                "apps" => spec.apps = number(0, MAX_APPS)?,
                "lib" => {
                    spec.lib = match value {
                        "ok" => MockLibrary::Ok,
                        "fail" => MockLibrary::Fail,
                        "slow" => MockLibrary::Slow,
                        _ => return Err(()),
                    }
                }
                "churn" => spec.churn = number(0, 1)? == 1,
                "reach" => {
                    spec.reach = match value {
                        "none" => Reach::None,
                        "hold" => Reach::Hold,
                        "change" => Reach::Change,
                        _ => return Err(()),
                    }
                }
                "foreign" => spec.foreign = number(0, u32::MAX)?,
                "stop_ms" => spec.stop_ms = number(0, u32::MAX)?,
                "size_mb" => spec.size_mb = number(1, 5_000_000)?,
                "dl_mbps" => spec.dl_mbps = number(1, 1_000_000)?,
                "dl_fail" => {
                    spec.dl_fail = match value {
                        "none" => MockFail::None,
                        "disk" => MockFail::Disk,
                        "net" => MockFail::Net,
                        "locked" => MockFail::Locked,
                        "silent" => MockFail::Silent,
                        "error" => MockFail::Error,
                        _ => return Err(()),
                    }
                }
                "uninstall_ms" => spec.uninstall_ms = number(0, u32::MAX)?,
                "job" => spec.job = number(0, 1)? == 1,
                "social" => {
                    spec.social = match value {
                        "none" => MockSocialReach::None,
                        "read" => MockSocialReach::Read,
                        "link" => MockSocialReach::Link,
                        "full" => MockSocialReach::Full,
                        _ => return Err(()),
                    }
                }
                "web" => {
                    spec.web_selftest = match value {
                        "window" => false,
                        "selftest" => true,
                        _ => return Err(()),
                    }
                }
                "friends" => spec.friends = number(0, MAX_FRIENDS)?,
                "friend_churn" => spec.friend_churn = number(0, 100_000)?,
                "chat" => {
                    spec.chat = match value {
                        "ok" => MockChat::Ok,
                        "limited" => MockChat::Limited,
                        "not-friend" => MockChat::NotFriend,
                        "fail" => MockChat::Fail,
                        "silent" => MockChat::Silent,
                        "changed" => MockChat::Changed,
                        _ => return Err(()),
                    }
                }
                "chat_every_ms" => spec.chat_every_ms = number(0, u32::MAX)?,
                "offline_msgs" => spec.offline_msgs = number(0, MAX_UNREAD)?,
                "link" => {
                    spec.link = match value {
                        "ok" => MockLink::Ok,
                        "fail" => MockLink::Fail,
                        "gap" => MockLink::Gap,
                        _ => return Err(()),
                    }
                }
                "quiet" => spec.quiet = number(0, 1)? == 1,
                "news_ms" => spec.news_ms = number(0, u32::MAX)?,
                "read_ms" => spec.read_ms = number(0, u32::MAX)?,
                "request_ms" => spec.request_ms = number(0, u32::MAX)?,
                "presence" => {
                    spec.presence = Some(match value {
                        "unset" => Presence::Unset,
                        "online" => Presence::Online,
                        "invisible" => Presence::Invisible,
                        "offline" => Presence::Offline,
                        _ => return Err(()),
                    })
                }
                "welcome" => spec.welcome = number(0, 1)? == 1,
                "update" => {
                    let folder = PathBuf::from(value);
                    spec.update.folder = Some(folder.is_absolute().then_some(folder).ok_or(())?);
                }
                "update_key" => spec.update.key = Some(key_bytes(value).ok_or(())?),
                "update_ms" => spec.update.ms = number(0, 60_000)?,
                "update_after_ms" => spec.update.after_ms = number(0, u32::MAX)?,
                "goals" => spec.goals = number(0, MAX_GOALS)?,
                "dlc" => spec.dlc = number(0, MAX_DLC)?,
                _ if spec.play.set(key, value)? => {}
                _ => return Err(()),
            }
        }
        let id_ok = (1..=24).contains(&spec.id.len())
            && spec
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        // There must be room for one more.
        let request_ok = spec.request_ms == 0 || spec.friends < MAX_FRIENDS;
        if id_ok && request_ok {
            Ok(spec)
        } else {
            Err(())
        }
    }

    /// The folder of this instance, as the host uses it.
    pub(crate) fn folder(&self) -> Option<PathBuf> {
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(base.join(format!("hushwisp/mock-{}", self.id)))
    }
}

/// 128 hex digits.
fn key_bytes(text: &str) -> Option<[u8; 64]> {
    let mut key = [0; 64];
    if text.len() != 128 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// A plain file name, and never the real Steam: a mock must not react to it.
fn stock_name(value: &str) -> Result<String, ()> {
    let name = value.to_ascii_lowercase();
    let plain = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    let real = ["steam.exe", "steamwebhelper.exe"].contains(&name.as_str());
    if plain && !real && name.len() > ".exe".len() && name.ends_with(".exe") {
        Ok(name)
    } else {
        Err(())
    }
}

fn refusal(number: u16) -> Option<Refusal> {
    [
        Refusal::NotX64,
        Refusal::NoExport,
        Refusal::EngineClass,
        Refusal::EngineSlots,
        Refusal::Anchor,
        Refusal::IfaceClass,
        Refusal::MethodMissing,
        Refusal::NoUser,
        Refusal::Signature,
    ]
    .into_iter()
    .find(|&r| r as u16 == number)
}

pub(crate) fn site(spec: &MockSpec) -> Result<Site, CoreError> {
    let key = ActiveProcess::new(format!(
        "Software\\hushwisp-mock\\{}\\ActiveProcess",
        spec.id
    ));
    key.create()?;
    Ok(Site {
        dir: None,
        lock: format!("Global\\hushwisp-core-mock-{}", spec.id),
        key,
        stock: Stock {
            main: spec.stock.clone(),
            helper: None,
        },
    })
}

/// Same order as the real `open`, so that the host sees the same errors at the same points.
pub(crate) fn open(site: &Site, spec: &MockSpec) -> Result<Box<dyn Core>, OpenError> {
    let clean = |error| OpenError {
        error,
        dirty: false,
    };
    let dirty = |error| OpenError { error, dirty: true };

    let lock = InstallLock::take(&site.lock).map_err(clean)?;
    if site.stock.running().map_err(clean)? {
        return Err(clean(CoreError::StockRunning));
    }
    let saved = site.key.save().map_err(clean)?;
    std::thread::sleep(Duration::from_millis(spec.open_ms.into()));

    if let Some(refusal) = refusal(spec.refuse) {
        return Err(dirty(CoreError::Refused(refusal)));
    }
    if site.stock.running().map_err(dirty)? {
        return Err(dirty(CoreError::StockRunning));
    }
    if !site.key.write_pid(std::process::id()) {
        return Err(dirty(CoreError::Os {
            op: "mock_pid",
            code: ERROR_REGISTRY_IO_FAILED,
        }));
    }
    let content = MockContent::new(spec);
    Ok(Box::new(MockCore {
        spec: spec.clone(),
        site: site.clone(),
        saved,
        witness: Witness::default(),
        steps: 0,
        session: Session::Out,
        goodbye: None,
        logon: Logon::Out,
        logging_off: false,
        social: MockSocial::new(spec),
        extra: MockExtra::new(
            spec.goals,
            spec.dlc,
            spec.hang == MockHang::Config,
            Journal::new(spec.folder()),
        ),
        play: {
            let journal = Journal::new(spec.folder());
            let mut play = MockPlay::of_core((*spec.play).clone(), spec.hang, journal);
            // For this one alone the rest of the mock does not say what the row says.
            play.set_install(content.licensed(), content.state_of(content.licensed()));
            play
        },
        play_events: Vec::new(),
        played_at: Instant::now(),
        content,
        // Not zero, so that every page is really written.
        _ballast: std::hint::black_box(vec![1; spec.ballast_mb as usize * 1024 * 1024]),
        _spinner: (spec.spin_pct > 0).then(|| Spinner::start(spec.spin_pct)),
        _lock: lock,
        _one_thread: PhantomData,
    }))
}

/// How long a signed-in mock stays connected with the key `kick`.
const KICK_AFTER: Duration = Duration::from_secs(2);
/// Time per app with `lib=slow`.
const SLOW_READ: Duration = Duration::from_millis(5);

/// The test app of a mock, `mock_app_id(1)`: it can be installed.
#[cfg(feature = "attended")]
pub(crate) const TEST_APP: u32 = 2_000_000_010;

/// What the pretended sign-in does next.
#[derive(Clone, Copy)]
enum Session {
    Out,
    Connecting {
        until: Instant,
        account: u32,
    },
    In {
        kick: Option<Instant>,
    },
    /// Reported at least once before `Out`, as the real core does.
    Leaving,
}

struct MockCore {
    spec: MockSpec,
    site: Site,
    saved: Saved,
    witness: Witness,
    steps: u32,
    session: Session,
    /// When the log-off is over. It is reported even if a new sign-in has begun by then.
    goodbye: Option<Instant>,
    /// The state reported last.
    logon: Logon,
    logging_off: bool,
    content: MockContent,
    social: MockSocial,
    play: MockPlay,
    /// Of the last step.
    play_events: Vec<PlayEvent>,
    played_at: Instant,
    extra: MockExtra,
    _ballast: Vec<u8>,
    _spinner: Option<Spinner>,
    _lock: InstallLock,
    /// `!Send`, like the real core.
    _one_thread: PhantomData<*const ()>,
}

impl MockCore {
    /// Those of the file or the key, and those that we have started.
    fn games(&self) -> u32 {
        self.play.set_outside(self.outside_games());
        self.play.games_running()
    }

    fn outside_games(&self) -> u32 {
        self.spec
            .folder()
            .and_then(|folder| std::fs::read_to_string(folder.join("games")).ok())
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(self.spec.games)
    }

    fn stock_runs(&self) -> bool {
        self.site.stock.running().unwrap_or(false)
    }

    fn now(&self) -> Now {
        Now {
            reach: self.content.reach(),
            signed_in: matches!(self.session, Session::In { .. }),
            games: Some(self.games()),
        }
    }

    /// Moves the sign-in on and returns the state to report.
    fn advance(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Logon {
        let now = Instant::now();
        // The real core reports the end of our own log-off as a disconnect with "OK".
        let gone = match self.session {
            Session::Leaving => self.logon == Logon::Leaving,
            _ => true,
        };
        if gone && self.goodbye.is_some_and(|at| now >= at) {
            self.goodbye = None;
            on(CoreEvent::Disconnected(1));
            if matches!(self.session, Session::Leaving) {
                self.session = Session::Out;
            }
        }
        match self.session {
            Session::Out => Logon::Out,
            Session::Connecting { until, .. } if now < until => Logon::Connecting,
            Session::Connecting { account, .. } if self.spec.logon == 1 => {
                let kick = (self.spec.kick != 0).then(|| now + KICK_AFTER);
                self.session = Session::In { kick };
                let key = &self.site.key;
                if key.read().is_some_and(|r| r.pid == std::process::id()) {
                    key.write_user(account);
                }
                on(CoreEvent::Connected);
                Logon::In
            }
            Session::Connecting { .. } => {
                self.session = Session::Out;
                on(CoreEvent::ConnectFailed {
                    result: self.spec.logon,
                    retrying: Some(false),
                });
                Logon::Out
            }
            Session::In { kick: Some(at) } if now >= at => {
                self.session = Session::Out;
                on(CoreEvent::Disconnected(self.spec.kick));
                Logon::Out
            }
            Session::In { .. } if self.spec.play.kicked && self.stock_runs() => {
                self.session = Session::Out;
                // LogonSessionReplaced
                on(CoreEvent::Disconnected(34));
                Logon::Out
            }
            Session::In { .. } => Logon::In,
            Session::Leaving => Logon::Leaving,
        }
    }
}

impl Core for MockCore {
    /// This is no build of Valve's core.
    fn trust(&self) -> Trust {
        Trust::Unknown
    }

    fn signature_ms(&self) -> Option<u32> {
        None
    }

    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
        self.steps = self.steps.saturating_add(1);
        if self.spec.step_hang_after == Some(self.steps) {
            hang();
        }
        if self.logging_off {
            self.witness.look(&self.site.key);
        }
        if self.steps == 1 {
            on(CoreEvent::Connected);
        }
        if self.spec.churn {
            on(CoreEvent::LibraryChanged);
        }
        let logon = self.advance(on);
        if logon != self.logon {
            self.logon = logon;
            on(CoreEvent::Logon(logon));
        }
        self.content.step(logon, &mut |event| {
            if let CoreEvent::AppState { app, state, .. } = event {
                self.play.set_install(app, state);
            }
            on(event);
        });
        self.play.set_online(logon == Logon::In);
        let now = Instant::now();
        let time = now - std::mem::replace(&mut self.played_at, now);
        self.play_events = self
            .play
            .step(time.as_millis().try_into().unwrap_or(u32::MAX));
        self.social.step(logon == Logon::In, on);
        Ok(())
    }

    fn games_running(&mut self) -> Result<u32, CoreError> {
        Ok(self.games())
    }

    fn begin_log_off(&mut self) -> Result<(), CoreError> {
        if self.spec.hang == MockHang::LogOff {
            hang();
        }
        self.social.signed_out();
        self.witness.look(&self.site.key);
        if !matches!(self.session, Session::Out) {
            self.session = Session::Leaving;
            let time = Duration::from_millis(self.spec.log_off_ms.into());
            self.goodbye = Some(Instant::now() + time);
        }
        if self.spec.wipe_user {
            self.site.key.write_user(0);
        }
        self.witness.look(&self.site.key);
        self.logging_off = true;
        Ok(())
    }

    fn can_sign_in(&self) -> bool {
        true
    }

    fn log_on(&mut self, login: &Login) -> Result<i32, CoreError> {
        if self.spec.hang == MockHang::LogOn {
            hang();
        }
        self.witness = Witness::default();
        self.logging_off = false;
        self.session = Session::Connecting {
            until: Instant::now() + Duration::from_millis(self.spec.logon_ms.into()),
            account: login.steam_id as u32,
        };
        Ok(1)
    }

    fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError> {
        out.clear();
        if self.spec.hang == MockHang::Library {
            hang();
        }
        if self.spec.lib == MockLibrary::Fail {
            return Err(CoreError::Os {
                op: "library",
                code: ERROR_NOT_SUPPORTED,
            });
        }
        if matches!(self.session, Session::In { .. }) {
            out.extend((0..self.spec.apps).map(mock_app_id));
        }
        Ok(())
    }

    fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError> {
        if self.spec.lib == MockLibrary::Slow {
            std::thread::sleep(SLOW_READ);
        }
        Ok(mock_app(id, &mut |row| {
            with(&Row {
                flags: self.content.row_flags(id, row.flags),
                ..*row
            });
        }))
    }

    fn reach(&self) -> Reach {
        self.content.reach()
    }

    fn hold(&mut self) -> Result<(), CoreError> {
        self.content.hold()
    }

    fn downloading(&mut self) -> Result<u32, CoreError> {
        self.content.downloading()
    }

    fn app_state(&mut self, app: u32) -> Result<u32, CoreError> {
        Ok(self.content.state_of(app))
    }

    fn progress(&mut self, app: u32, act: Act) -> Result<Option<Progress>, CoreError> {
        Ok(self.content.progress(app, act))
    }

    fn rate(&mut self) -> Result<u32, CoreError> {
        Ok(self.content.rate())
    }

    fn folders(&mut self, out: &mut Vec<Folder>) -> Result<(), CoreError> {
        *out = self.content.folders()?;
        Ok(())
    }

    fn facts(&mut self, app: u32) -> Result<Facts, CoreError> {
        self.content.facts(app, self.now())
    }

    fn order(&mut self, order: &Order) -> Result<Answer, CoreError> {
        let now = self.now();
        let hangs = self.spec.hang == MockHang::Content;
        self.content.order(order, now, &|| {
            if hangs {
                hang();
            }
        })
    }

    fn social_reach(&self) -> SocialReach {
        self.social.reach()
    }

    fn social_can(&self) -> u8 {
        self.social.can()
    }

    fn friends(&mut self, out: &mut Vec<u32>) -> Result<Option<()>, CoreError> {
        hang_if(self.spec.hang == MockHang::Friends);
        self.social.friends(out)
    }

    fn friend(&mut self, id: u32, with: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError> {
        self.social.friend(id, with)
    }

    fn link_open(&mut self) -> Result<bool, CoreError> {
        let hang = self.spec.hang;
        self.social.link_open(&|| hang_if(hang == MockHang::Link))
    }

    fn link_close(&mut self) {
        self.social.link_close();
    }

    fn announce(&mut self, state: Shown, _first: bool) -> Result<bool, CoreError> {
        self.social.announce(state)
    }

    fn ask(&mut self, ask: social::Ask) -> Result<Option<social::Ticket>, CoreError> {
        let hang = self.spec.hang;
        self.social.ask(ask, &|| hang_if(hang == MockHang::Say))
    }

    fn answer(&mut self, ticket: &social::Ticket) -> Result<Option<social::Reply>, CoreError> {
        self.social.answer(ticket)
    }

    fn forget(&mut self, ticket: social::Ticket) {
        self.social.forget(&ticket);
    }

    fn mark_read(&mut self, friend: u32, time: u32) -> Result<(), CoreError> {
        self.social.mark_read(friend, time)
    }

    fn pushes(&mut self, on: &mut dyn FnMut(social::Push)) -> Result<(), CoreError> {
        self.social.pushes(on)
    }

    fn play(&mut self) -> Option<&mut dyn PlayCore> {
        self.play.set_outside(self.outside_games());
        Some(&mut self.play)
    }

    fn extras(&mut self) -> Option<&mut dyn ExtraCore> {
        self.play.set_outside(self.outside_games());
        Some(self)
    }

    fn play_events(&mut self) -> Vec<PlayEvent> {
        std::mem::take(&mut self.play_events)
    }

    #[cfg(feature = "attended")]
    fn social_probe(&mut self) -> crate::SocialProbe {
        self.social.probe()
    }

    #[cfg(feature = "attended")]
    fn content_test(&mut self, app: Option<u32>, ours: bool) -> Result<bool, CoreError> {
        Ok(self.content.content_test(app, ours))
    }

    #[cfg(feature = "attended")]
    fn find_test_app(&mut self) -> Result<Option<u32>, CoreError> {
        Ok(Some(TEST_APP).filter(|&app| self.content.state_of(app) & 4 == 0))
    }

    #[cfg(feature = "attended")]
    fn read_content(&mut self, _app: u32) -> Result<(), CoreError> {
        Ok(())
    }

    #[cfg(feature = "attended")]
    fn stored_limit(&mut self) -> Result<Option<i32>, CoreError> {
        Ok(Some(0))
    }

    #[cfg(feature = "attended")]
    fn check_modules(&self) -> Result<(), CoreError> {
        Ok(())
    }

    #[cfg(feature = "attended")]
    fn probe(&mut self, _account: Option<&std::ffi::CStr>) -> crate::Probe {
        crate::Probe::default()
    }

    fn close(mut self: Box<Self>) -> CloseReport {
        if self.spec.close_hang {
            hang();
        }
        self.play.close();
        self.witness.look(&self.site.key);
        // The real core does this even when another Steam owns the key by now.
        self.site.key.write_user(0);
        let site = &self.site;
        let user_restored = site.key.repair(&self.witness, &self.saved, &site.stock);
        CloseReport {
            pipe_released: true,
            shut_down: true,
            user_restored,
        }
    }
}

impl MockCore {
    fn pages(&mut self) -> Pages<'_> {
        self.extra.with(self.play.known())
    }
}

/// The downloads and the start of games have to know what was accepted here.
impl ExtraCore for MockCore {
    fn licence_pages(&mut self, pages: &'static str) {
        self.pages().licence_pages(pages);
        self.play.set_licence(self.extra.pages(), false);
    }
    fn licences(&mut self, app: u32) -> Result<Vec<Licence>, CoreError> {
        self.pages().licences(app)
    }
    fn accept(
        &mut self,
        app: u32,
        id: &str,
        version: i32,
    ) -> Result<Result<(), PlayWhy>, CoreError> {
        let result = self.pages().accept(app, id, version)?;
        if result.is_ok() {
            self.play.set_licence(self.extra.pages(), true);
            self.content.accept_licence();
        }
        Ok(result)
    }
    fn launch_text(&mut self, app: u32) -> LaunchText {
        self.pages().launch_text(app)
    }
    fn can_set_launch_text(&self) -> bool {
        true
    }
    fn set_launch_text(&mut self, app: u32, text: &Secret, run_open: bool) -> Result<(), PlayWhy> {
        self.pages().set_launch_text(app, text, run_open)
    }
    fn goals(&mut self, app: u32, now: Instant) -> Option<Goals> {
        self.pages().goals(app, now)
    }
    fn look(&mut self, goals: &mut Goals, now: Instant) -> Result<Look, CoreError> {
        self.pages().look(goals, now)
    }
    fn dlc(&mut self, app: u32) -> Result<Option<Vec<Dlc>>, CoreError> {
        self.pages().dlc(app)
    }
}

fn hang_if(yes: bool) {
    if yes {
        hang();
    }
}

pub(crate) fn hang() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Keeps one core busy for a share of every 100 ms.
struct Spinner {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Spinner {
    fn start(pct: u32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut next = Instant::now();
            while !flag.load(Ordering::Relaxed) {
                let busy_until = Instant::now() + Duration::from_millis(pct.into());
                while Instant::now() < busy_until {
                    std::hint::spin_loop();
                }
                next += Duration::from_millis(100);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::{Closed, Down, OpenRun, Prepare, Ready};
    use crate::testing::{unique_id, FakeProcess, KeyCleanup};
    use crate::{KeyWatch, Mode};

    #[test]
    fn parse_defaults() {
        let s = MockSpec::parse("id=a1").unwrap();
        assert!(!s.welcome && s.update.folder.is_none() && s.update.key.is_none());
        assert_eq!((s.update.ms, s.update.after_ms), (0, 600_000));
        assert_eq!((s.id.as_str(), s.open_ms, s.refuse), ("a1", 300, 0));
        assert_eq!((s.games, s.step_hang_after, s.close_hang), (0, None, false));
        assert_eq!((s.ballast_mb, s.spin_pct, s.tick_ms), (0, 0, None));
        assert_eq!(s.stock, "hushwisp-fake-steam.exe");
        assert_eq!((s.signed_in, s.signin), (false, "ok"));
        assert_eq!((s.logon, s.logon_ms, s.kick), (1, 200, 0));
        assert_eq!((s.log_off_ms, s.hang), (0, MockHang::None));
        assert_eq!((s.wipe_user, s.apps, s.churn), (true, 0, false));
        assert_eq!(s.lib, MockLibrary::Ok);
        assert_eq!((s.reach, s.foreign, s.stop_ms), (Reach::Change, 0, 100));
        assert_eq!(
            (s.size_mb, s.dl_mbps, s.dl_fail),
            (100, 800, MockFail::None)
        );
        assert_eq!((s.uninstall_ms, s.job), (200, false));
        assert_eq!((s.social, s.link), (MockSocialReach::Full, MockLink::Ok));
        assert_eq!((s.friends, s.friend_churn, s.offline_msgs), (0, 0, 0));
        assert_eq!((s.chat, s.chat_every_ms), (MockChat::Ok, 0));
        assert!(!s.web_selftest && s.presence.is_none());
        assert_eq!((s.quiet, s.news_ms), (false, 0));
        assert_eq!((s.read_ms, s.request_ms), (0, 0));
        assert_eq!((s.goals, s.dlc), (20, 3));
        assert_eq!((s.play.play_ms, s.play.accounts), (3000, 1));
        assert_eq!(Mode::Mock(s).instance().as_deref(), Some("mock-a1"));
        assert_eq!(Mode::Real.instance(), None);
    }

    #[test]
    fn parse_every_key() {
        let s = MockSpec::parse(
            "open_ms=1,refuse=5,games=2,step_hang_after=3,close_hang=1,ballast_mb=64,\
             spin_pct=6,tick_ms=50,stock=Fake-2.exe,id=0z,signed_in=1,signin=wrong-once,\
             logon=84,logon_ms=7,kick=6,wipe_user=0,apps=20000,lib=slow,churn=1,\
             log_off_ms=8,hang=log-on,reach=hold,foreign=9,stop_ms=5,size_mb=1000000,\
             dl_mbps=7,dl_fail=disk,uninstall_ms=6,job=1,social=read,web=selftest,\
             friends=2500,friend_churn=2000,chat=silent,chat_every_ms=5000,offline_msgs=999,\
             link=gap,presence=online,quiet=1,news_ms=1,read_ms=2",
        )
        .unwrap();
        assert_eq!((s.id.as_str(), s.open_ms, s.refuse), ("0z", 1, 5));
        assert_eq!((s.games, s.step_hang_after), (2, Some(3)));
        assert_eq!((s.close_hang, s.ballast_mb), (true, 64));
        assert_eq!((s.spin_pct, s.tick_ms), (6, Some(50)));
        assert_eq!(s.stock, "fake-2.exe");
        assert_eq!((s.signed_in, s.signin), (true, "wrong-once"));
        assert_eq!((s.logon, s.logon_ms, s.kick), (84, 7, 6));
        assert_eq!((s.wipe_user, s.apps, s.churn), (false, 20_000, true));
        assert_eq!(s.lib, MockLibrary::Slow);
        assert_eq!((s.log_off_ms, s.hang), (8, MockHang::LogOn));
        assert_eq!((s.reach, s.foreign, s.stop_ms), (Reach::Hold, 9, 5));
        assert_eq!((s.size_mb, s.dl_mbps), (1_000_000, 7));
        assert_eq!((s.uninstall_ms, s.job), (6, true));
        assert_eq!(s.dl_fail, MockFail::Disk);
        assert_eq!((s.social, s.link), (MockSocialReach::Read, MockLink::Gap));
        assert_eq!((s.friends, s.friend_churn), (2500, 2000));
        assert_eq!((s.chat_every_ms, s.offline_msgs), (5000, 999));
        assert!(s.web_selftest && s.presence == Some(Presence::Online));
        assert_eq!((s.quiet, s.news_ms, s.read_ms), (true, 1, 2));
        let s = MockSpec::parse("id=a,down=conflict,play_ms=5,goals=1000,dlc=512").unwrap();
        assert_eq!((s.play.down, s.play.play_ms), ("conflict", 5));
        assert_eq!((s.goals, s.dlc), (1000, 512));
        let key = "0a".repeat(64);
        let s = MockSpec::parse(&format!(
            "id=a,welcome=1,update=C:\\x y,update_key={key},update_ms=5,update_after_ms=6"
        ))
        .unwrap();
        assert!(s.welcome && s.update.folder == Some(PathBuf::from("C:\\x y")));
        assert_eq!(s.update.key, Some([10; 64]));
        assert_eq!((s.update.ms, s.update.after_ms), (5, 6));
        let s = MockSpec::parse("id=a,friends=2499,request_ms=3").unwrap();
        assert_eq!(s.request_ms, 3);
        for (name, chat) in [
            ("ok", MockChat::Ok),
            ("limited", MockChat::Limited),
            ("not-friend", MockChat::NotFriend),
            ("fail", MockChat::Fail),
            ("silent", MockChat::Silent),
            ("changed", MockChat::Changed),
        ] {
            let s = MockSpec::parse(&format!("id=a,chat={name}")).unwrap();
            assert_eq!(s.chat, chat);
        }
        for (name, social) in [
            ("none", MockSocialReach::None),
            ("link", MockSocialReach::Link),
            ("full", MockSocialReach::Full),
        ] {
            let s = MockSpec::parse(&format!("id=a,social={name}")).unwrap();
            assert_eq!(s.social, social);
        }
        for (name, presence) in [
            ("unset", Presence::Unset),
            ("invisible", Presence::Invisible),
            ("offline", Presence::Offline),
        ] {
            let s = MockSpec::parse(&format!("id=a,presence={name}")).unwrap();
            assert!(s.presence == Some(presence));
        }
        let s = MockSpec::parse("id=a,link=fail,web=window").unwrap();
        assert_eq!((s.link, s.web_selftest), (MockLink::Fail, false));
        for (name, fail) in [
            ("none", MockFail::None),
            ("disk", MockFail::Disk),
            ("net", MockFail::Net),
            ("locked", MockFail::Locked),
            ("silent", MockFail::Silent),
            ("error", MockFail::Error),
        ] {
            let s = MockSpec::parse(&format!("id=a,dl_fail={name}")).unwrap();
            assert_eq!(s.dl_fail, fail);
        }
        for reach in [Reach::None, Reach::Hold, Reach::Change] {
            let s = MockSpec::parse(&format!("id=a,reach={}", reach.code())).unwrap();
            assert_eq!(s.reach, reach);
        }

        for name in SIGN_INS {
            let s = MockSpec::parse(&format!("id=a,signin={name}")).unwrap();
            assert_eq!(s.signin, name);
        }
        for (name, hang) in [
            ("none", MockHang::None),
            ("log-off", MockHang::LogOff),
            ("library", MockHang::Library),
            ("content", MockHang::Content),
            ("friends", MockHang::Friends),
            ("link", MockHang::Link),
            ("say", MockHang::Say),
            ("cloud", MockHang::Cloud),
            ("launch", MockHang::Launch),
            ("config", MockHang::Config),
        ] {
            let s = MockSpec::parse(&format!("id=a,hang=log-on,hang={name}")).unwrap();
            assert_eq!(s.hang, hang, "the last one counts");
        }
        let s = MockSpec::parse("id=a,lib=fail,refuse=9").unwrap();
        assert_eq!((s.lib, s.refuse), (MockLibrary::Fail, 9));
    }

    #[test]
    fn parse_rejects() {
        let long_id = format!("id={}", "a".repeat(25));
        for bad in [
            "",
            "open_ms=1",
            "id",
            "id=",
            "id=A",
            "id=a-b",
            "id=a\\b",
            "id=\u{e9}",
            long_id.as_str(),
            "id=a,",
            "id=a,colour=red",
            "id=a, games=1",
            "id=a,games",
            "id=a,games=",
            "id=a,games=-1",
            "id=a,games=4294967296",
            "id=a,refuse=10",
            "id=a,signed_in=2",
            "id=a,signin=",
            "id=a,signin=Ok",
            "id=a,logon=-1",
            "id=a,logon=2147483648",
            "id=a,kick=x",
            "id=a,wipe_user=2",
            "id=a,apps=20001",
            "id=a,lib=no",
            "id=a,churn=2",
            "id=a,reach=",
            "id=a,reach=all",
            "id=a,foreign=-1",
            "id=a,stop_ms=x",
            "id=a,size_mb=0",
            "id=a,size_mb=5000001",
            "id=a,dl_mbps=0",
            "id=a,dl_fail=",
            "id=a,dl_fail=Disk",
            "id=a,uninstall_ms=-1",
            "id=a,job=2",
            "id=a,social=all",
            "id=a,web=1",
            "id=a,friends=2501",
            "id=a,friends=2500,request_ms=1",
            "id=a,quiet=2",
            "id=a,welcome=2",
            "id=a,update=",
            "id=a,update=folder",
            "id=a,update_key=00",
            "id=a,update_ms=60001",
            "id=a,news_ms=-1",
            "id=a,friend_churn=100001",
            "id=a,chat=",
            "id=a,chat_every_ms=-1",
            "id=a,offline_msgs=1000",
            "id=a,link=no",
            "id=a,presence=away",
            "id=a,down=",
            "id=a,processes=3",
            "id=a,goals=1001",
            "id=a,dlc=513",
            "id=a,log_off_ms=x",
            "id=a,hang=1",
            "id=a,close_hang=2",
            "id=a,spin_pct=101",
            "id=a,ballast_mb=4097",
            "id=a,tick_ms=0",
            "id=a,step_hang_after=0",
            "id=a,stock=",
            "id=a,stock=.exe",
            "id=a,stock=x",
            "id=a,stock=c:\\x.exe",
            "id=a,stock=steam.exe",
            "id=a,stock=Steam.EXE",
            "id=a,stock=steamwebhelper.exe",
        ] {
            assert!(MockSpec::parse(bad).is_err(), "accepted {bad:?}");
        }
        assert!(MockSpec::parse(&format!("id={}", "a".repeat(24))).is_ok());
    }

    /// Own id and own fake Steam name, so tests do not see each other.
    fn setup(extra: &str) -> (Mode, Site, String, KeyCleanup) {
        let id = unique_id();
        let stock = format!("hushwisp-fake-{id}.exe");
        let spec = format!("id={id},open_ms=0,stock={stock}{extra}");
        let mode = Mode::Mock(MockSpec::parse(&spec).unwrap());
        let site = Site::new(&mode).unwrap();
        (mode, site, stock, KeyCleanup(id))
    }

    #[test]
    fn full_life() {
        let (mode, site, _, _cleanup) = setup(",games=3,ballast_mb=1,spin_pct=1");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        assert!(site.key.read().unwrap().pid == std::process::id());
        assert_eq!(core.trust(), Trust::Unknown);
        let second = crate::open(&site, &mode).err().unwrap();
        assert_eq!((second.error, second.dirty), (CoreError::Busy, false));

        let mut connected = 0;
        for _ in 0..3 {
            core.step(&mut |e| connected += u32::from(matches!(e, CoreEvent::Connected)))
                .unwrap();
        }
        assert_eq!(connected, 1);
        assert_eq!(core.games_running(), Ok(3));
        core.begin_log_off().unwrap();
        let report = core.close();
        assert!(report.pipe_released && report.shut_down && !report.user_restored);
        assert!(site.key.read().unwrap().pid == 0);

        // Resume in the same process works for a mock.
        assert!(crate::open(&site, &mode).is_ok());
    }

    #[test]
    fn refusal_is_dirty_and_leaves_nothing_behind() {
        for number in 1..=9u16 {
            let (mode, site, _, _cleanup) = setup(&format!(",refuse={number}"));
            for _ in 0..2 {
                let e = crate::open(&site, &mode).err().unwrap();
                assert!(e.dirty && matches!(e.error, CoreError::Refused(_)));
                assert_eq!(e.error.detail(), number);
            }
            assert!(site.key.read().unwrap().pid == 0);
        }
    }

    #[test]
    fn stock_steam_first() {
        let (mode, site, stock, _cleanup) = setup("");
        let steam = FakeProcess::start(&stock);
        let e = crate::open(&site, &mode).err().unwrap();
        assert_eq!((e.error, e.dirty), (CoreError::StockRunning, false));
        drop(steam);
        assert!(crate::open(&site, &mode).is_ok());
    }

    #[test]
    fn takeover_gives_the_user_back() {
        let (mode, site, stock, _cleanup) = setup("");
        let core = crate::open(&site, &mode).ok().unwrap();
        let mut watch = KeyWatch::new(&site).ok().unwrap();
        assert!(!watch.check(), "our own pid");
        let steam = FakeProcess::start(&stock);
        assert!(site.key.write_pid(steam.pid()) && site.key.write_user(42));
        assert!(watch.check());
        assert!(core.close().user_restored);
        let after = site.key.read().unwrap();
        assert!(after.pid == steam.pid() && after.user == 42);
    }

    const ACCOUNT: u32 = 7;

    fn log_on(core: &mut dyn Core) {
        let login = Login {
            steam_id: 0x0110_0001 << 32 | u64::from(ACCOUNT),
            account: c"ab",
            token: c"a.b.c",
        };
        assert!(core.can_sign_in());
        assert_eq!(core.log_on(&login), Ok(1));
    }

    /// Steps until the state is `want` and returns everything reported on the way.
    fn step_until(core: &mut dyn Core, want: Logon) -> Vec<String> {
        let mut seen = Vec::new();
        let start = Instant::now();
        loop {
            let mut state = None;
            core.step(&mut |e| {
                seen.push(match e {
                    CoreEvent::Connected => "connected".to_owned(),
                    CoreEvent::ConnectFailed { result, retrying } => {
                        format!("failed {result} {retrying:?}")
                    }
                    CoreEvent::Disconnected(r) => format!("disconnected {r}"),
                    CoreEvent::Logon(l) => {
                        state = Some(l);
                        l.code().to_owned()
                    }
                    CoreEvent::LibraryChanged => "library".to_owned(),
                    CoreEvent::AppState { old, state, .. } => format!("state {old:x} {state:x}"),
                    CoreEvent::Transfers { on } => format!("transfers {on}"),
                    CoreEvent::FriendChanged(id) => format!("friend {id}"),
                    CoreEvent::FriendsChanged => "friends".to_owned(),
                    CoreEvent::LinkMessage => "link".to_owned(),
                    CoreEvent::News => "news".to_owned(),
                });
            })
            .unwrap();
            if state == Some(want) {
                return seen;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "stuck: {seen:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn sign_in_library_and_sign_out() {
        let (mode, site, _, _cleanup) = setup(",logon_ms=50,apps=60");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        let mut ids = vec![1];
        core.owned(&mut ids).unwrap();
        assert!(ids.is_empty(), "nothing before the sign-in");

        log_on(core.as_mut());
        let seen = step_until(core.as_mut(), Logon::In);
        assert_eq!(
            seen,
            ["connected", "connecting", "connected", "in", "friends"]
        );
        assert!(site.key.read().unwrap().user == ACCOUNT);

        core.owned(&mut ids).unwrap();
        assert_eq!(ids.len(), 60);
        let mut rows = 0;
        for &id in &ids {
            let read = core.read_app(id, &mut |row| {
                assert!(row.id == id);
                rows += 1;
            });
            assert!(read.is_ok());
        }
        assert_eq!(rows, 58);

        core.begin_log_off().unwrap();
        assert!(site.key.read().unwrap().user == 0);
        let seen = step_until(core.as_mut(), Logon::Out);
        assert_eq!(seen, ["leaving", "disconnected 1", "out"]);

        // Again in the same process.
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        core.close();
        let after = site.key.read().unwrap();
        assert!(after.pid == 0 && after.user == 0);
    }

    #[test]
    fn refused_and_kicked() {
        let (mode, site, _, _cleanup) = setup(",logon_ms=0,logon=84");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        core.step(&mut |_| {}).unwrap();
        log_on(core.as_mut());
        let mut seen = Vec::new();
        core.step(&mut |e| {
            if let CoreEvent::ConnectFailed { result, retrying } = e {
                seen.push((result, retrying));
            }
        })
        .unwrap();
        assert_eq!(seen, [(84, Some(false))]);
        assert!(site.key.read().unwrap().user == 0);

        let (mode, site, _, _cleanup) = setup(",logon_ms=0,kick=6");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        log_on(core.as_mut());
        let start = Instant::now();
        step_until(core.as_mut(), Logon::In);
        let seen = step_until(core.as_mut(), Logon::Out);
        assert_eq!(seen, ["disconnected 6", "out"]);
        assert!(start.elapsed() >= KICK_AFTER);
    }

    #[test]
    fn a_slow_log_off_reports_its_end_into_the_next_sign_in() {
        let (mode, site, _, _cleanup) = setup(",logon_ms=0,log_off_ms=300");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        let start = Instant::now();
        core.begin_log_off().unwrap();
        step_until(core.as_mut(), Logon::Out);
        assert!(start.elapsed() >= Duration::from_millis(300));

        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        core.begin_log_off().unwrap();
        step_until(core.as_mut(), Logon::Leaving);
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        std::thread::sleep(Duration::from_millis(300));
        let mut late = Vec::new();
        core.step(&mut |e| {
            if let CoreEvent::Disconnected(result) = e {
                late.push(result);
            }
        })
        .unwrap();
        assert_eq!(late, [1]);
    }

    #[test]
    fn churn_and_broken_libraries() {
        let (mode, site, _, _cleanup) = setup(",logon_ms=0,churn=1,lib=fail,apps=5");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        for _ in 0..3 {
            let mut changed = 0;
            core.step(&mut |e| changed += u32::from(matches!(e, CoreEvent::LibraryChanged)))
                .unwrap();
            assert_eq!(changed, 1);
        }
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        assert!(core.owned(&mut Vec::new()).is_err());

        let (mode, site, _, _cleanup) = setup(",lib=slow");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        let start = Instant::now();
        assert_eq!(core.read_app(0, &mut |_| {}), Ok(AppRead::NoInfo));
        assert!(start.elapsed() >= SLOW_READ);
    }

    /// Steps until `downloading` changes from 0 to an app or back.
    fn step_until_running(core: &mut dyn Core, want: bool) -> (Vec<String>, Duration) {
        let start = Instant::now();
        let mut seen = Vec::new();
        while (core.downloading().unwrap() != 0) != want {
            assert!(start.elapsed() < Duration::from_secs(20), "stuck: {seen:?}");
            std::thread::sleep(Duration::from_millis(5));
            core.step(&mut |e| match e {
                CoreEvent::AppState {
                    app,
                    old,
                    state,
                    error,
                } => {
                    assert_eq!((app, error), (mock_app_id(18), 0));
                    seen.push(format!("state {old:x} {state:x}"));
                }
                CoreEvent::Transfers { on } => seen.push(format!("transfers {on}")),
                _ => {}
            })
            .unwrap();
        }
        (seen, start.elapsed())
    }

    #[test]
    fn a_foreign_download_runs_until_it_is_held() {
        let (mode, site, _, _cleanup) = setup(",logon_ms=0,foreign=2,stop_ms=200");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        assert_eq!(core.reach(), Reach::Change);
        // Nothing to stop. That is no error.
        core.hold().unwrap();
        assert_eq!(core.downloading(), Ok(0));
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);

        let (seen, took) = step_until_running(core.as_mut(), true);
        assert_eq!(seen, ["state 6 506", "transfers true"]);
        assert!(took >= Duration::from_millis(1900), "{took:?}");
        assert_eq!(core.downloading(), Ok(mock_app_id(18)));

        let held = Instant::now();
        core.hold().unwrap();
        assert_ne!(core.downloading(), Ok(0), "takes a moment");
        // A second one does not make it longer.
        std::thread::sleep(Duration::from_millis(100));
        core.hold().unwrap();
        let (seen, _) = step_until_running(core.as_mut(), false);
        assert_eq!(seen, ["state 506 406", "transfers false"]);
        assert!(held.elapsed() >= Duration::from_millis(200));

        let (seen, took) = step_until_running(core.as_mut(), true);
        assert_eq!(seen, ["state 406 506", "transfers true"]);
        assert!(took >= Duration::from_millis(900), "{took:?}");
        // A log-off stops it as well, and nothing starts without a sign-in.
        core.begin_log_off().unwrap();
        step_until_running(core.as_mut(), false);
    }

    #[test]
    fn without_reach_nothing_can_be_held() {
        let (mode, site, _, _cleanup) = setup(",reach=none");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        assert_eq!(core.reach(), Reach::None);
        assert!(core.hold().is_err() && core.downloading().is_err());

        let (mode, site, _, _cleanup) = setup(",reach=hold");
        let mut core = crate::open(&site, &mode).ok().unwrap();
        assert_eq!(core.reach(), Reach::Hold);
        assert_eq!((core.hold(), core.downloading()), (Ok(()), Ok(0)));
    }

    /// A signed-in core. Keep the other two as long as it.
    fn content_core(extra: &str) -> (Box<dyn Core>, Site, KeyCleanup) {
        let (mode, site, _, cleanup) = setup(&format!(",logon_ms=0,stop_ms=20{extra}"));
        let mut core = crate::open(&site, &mode).ok().unwrap();
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        (core, site, cleanup)
    }

    /// Steps until `done` and returns every change of a state on the way: index of the app, or 0
    /// for the redistributables, the new state and the error.
    fn run_until(
        core: &mut dyn Core,
        done: impl Fn(&mut dyn Core) -> bool,
    ) -> Vec<(u32, u32, u32)> {
        let start = Instant::now();
        let mut seen = Vec::new();
        while !done(core) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "stuck: {seen:x?}"
            );
            std::thread::sleep(Duration::from_millis(2));
            core.step(&mut |e| {
                if let CoreEvent::AppState {
                    app, state, error, ..
                } = e
                {
                    let n = app.saturating_sub(mock_app_id(0)) / 10;
                    seen.push((n, state, error));
                }
            })
            .unwrap();
        }
        seen
    }

    fn quiet(core: &mut dyn Core) -> bool {
        core.downloading() == Ok(0)
    }

    fn state_is(n: u32, want: u32) -> impl Fn(&mut dyn Core) -> bool {
        move |core| core.app_state(mock_app_id(n)) == Ok(want)
    }

    fn install(n: u32) -> Order {
        Order::Install {
            app: mock_app_id(n),
            folder: 0,
        }
    }

    fn flags(core: &mut dyn Core, n: u32) -> u8 {
        let mut flags = 0;
        core.read_app(mock_app_id(n), &mut |row| flags = row.flags)
            .unwrap();
        flags
    }

    #[test]
    fn facts_of_the_special_apps() {
        use hushwisp_ipc::{Why, CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY};
        let (mut core, _site, _cleanup) = content_core("");
        let both = CAN_VERIFY | CAN_UNINSTALL;
        for (n, can, why) in [
            (1, CAN_INSTALL, Why::None),
            (3, CAN_VERIFY, Why::Files),
            (6, both, Why::None),
            (7, 0, Why::Eula),
            (8, 0, Why::NoSize),
            (9, CAN_VERIFY | CAN_UPDATE, Why::State),
            (12, both, Why::None),
            (49, 0, Why::State),
        ] {
            let facts = core.facts(mock_app_id(n)).ok().unwrap();
            assert_eq!((facts.can, facts.why), (can, why), "{n}");
        }
        let facts = core.facts(mock_app_id(6)).ok().unwrap();
        assert_eq!((facts.on_disk, facts.needed), (100_000_000, 0));
        assert_eq!(facts.path, r"X:\Mock\steamapps\common\Sample 6");
        let mut folders = Vec::new();
        core.folders(&mut folders).unwrap();
        let paths: Vec<_> = folders.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [r"X:\Mock", r"Y:\Mock"]);
        let small = Order::Install {
            app: mock_app_id(1),
            folder: folders[1].index,
        };
        assert_eq!(core.order(&small), Ok(Answer::No(Why::Space, 0)));
        assert_eq!(core.order(&install(7)), Ok(Answer::No(Why::Eula, 0)));

        // Largest job of the benchmark.
        let (mut core, _site, _cleanup) = content_core(",size_mb=1000000");
        assert_eq!(core.order(&install(1)), Ok(Answer::Sent));
    }

    #[test]
    fn an_install_from_start_to_end() {
        use hushwisp_ipc::{Part, UPDATE_NEEDED};
        let (mut core, _site, _cleanup) = content_core(",size_mb=20");
        let app = mock_app_id(1);
        assert_eq!(core.order(&install(1)), Ok(Answer::Sent));
        assert_eq!(core.app_state(app), Ok(0x402));
        let seen = run_until(core.as_mut(), |c| c.downloading() == Ok(app));
        assert_eq!(
            seen,
            [(1, 0x402, 0), (0, 0x500, 0), (0, 4, 0), (1, 0x502, 0)]
        );
        assert_eq!(core.rate(), Ok(100_000_000));
        run_until(core.as_mut(), |c| {
            let p = c.progress(app, Act::Install).ok().flatten();
            p.is_some_and(|p| p.part == Part::Download && p.done > 0 && p.done < p.total)
        });
        run_until(core.as_mut(), |c| {
            let p = c.progress(app, Act::Install).ok().flatten();
            p.is_some_and(|p| p.part == Part::Finish && p.done == p.total)
        });
        assert_eq!(run_until(core.as_mut(), quiet), [(1, 4, 0)]);
        assert_eq!(core.rate(), Ok(0));
        let want = hushwisp_ipc::INSTALLED | hushwisp_ipc::INSTALL_KNOWN;
        assert_eq!(flags(core.as_mut(), 1) & (want | UPDATE_NEEDED), want);

        // The redistributables are there now.
        assert_eq!(core.order(&install(2)), Ok(Answer::Sent));
        let seen = run_until(core.as_mut(), |c| !quiet(c));
        assert_eq!(seen, [(2, 0x402, 0), (2, 0x502, 0)]);
    }

    #[test]
    fn pause_keeps_what_was_done() {
        let (mut core, _site, _cleanup) = content_core(",size_mb=200");
        let app = mock_app_id(9);
        assert_eq!(core.order(&Order::Go(app)), Ok(Answer::Sent));
        let done = |core: &mut dyn Core| {
            let p = core.progress(app, Act::Update).ok().flatten();
            p.map_or(0, |p| p.done)
        };
        run_until(core.as_mut(), |c| done(c) > 5_000_000);
        core.hold().unwrap();
        run_until(core.as_mut(), quiet);
        assert_eq!(core.app_state(app), Ok(0x406));
        let before = done(core.as_mut());
        std::thread::sleep(Duration::from_millis(50));
        core.step(&mut |_| {}).unwrap();
        assert_eq!(done(core.as_mut()), before);
        // Slower from here on.
        assert_eq!(core.order(&Order::Limit(8_000)), Ok(Answer::Sent));
        assert_eq!(core.order(&Order::Go(app)), Ok(Answer::Sent));
        run_until(core.as_mut(), |c| !quiet(c));
        assert!(done(core.as_mut()) >= before);
        assert_eq!(core.rate(), Ok(1_000_000));
        let steam = Order::Limit(hushwisp_ipc::LIMIT_OF_STEAM);
        assert_eq!(core.order(&steam), Ok(Answer::Sent));
        run_until(core.as_mut(), state_is(9, 4));

        // An order that is taken back before it starts.
        assert_eq!(core.order(&install(1)), Ok(Answer::Sent));
        core.hold().unwrap();
        run_until(core.as_mut(), state_is(1, 0x402));
        assert!(quiet(core.as_mut()));
        let partly = flags(core.as_mut(), 1) & hushwisp_ipc::PARTLY;
        assert_ne!(partly, 0);
    }

    #[test]
    fn verify_and_uninstall() {
        use hushwisp_ipc::{Part, Why};
        let (mut core, _site, _cleanup) = content_core(",size_mb=5,uninstall_ms=60");
        let app = mock_app_id(6);
        assert_eq!(core.order(&Order::Verify(app)), Ok(Answer::Sent));
        run_until(core.as_mut(), |c| !quiet(c));
        let p = core.progress(app, Act::Verify).ok().flatten().unwrap();
        assert!(p.part == Part::Check && p.total == 5_000_000);
        let no = Ok(Answer::No(Why::State, 0));
        assert_eq!(core.order(&Order::Uninstall(app)), no, "busy");
        run_until(core.as_mut(), quiet);
        assert_eq!(core.app_state(app), Ok(4));

        for (n, left) in [(6, 1), (12, 0x44)] {
            let start = Instant::now();
            assert_eq!(
                core.order(&Order::Uninstall(mock_app_id(n))),
                Ok(Answer::Sent)
            );
            // Nothing stops this one.
            core.hold().unwrap();
            let seen = run_until(core.as_mut(), state_is(n, left));
            assert_eq!(seen, [(n, 0x804, 0), (n, left, 0)]);
            assert!(start.elapsed() >= Duration::from_millis(60));
        }
        let no = Ok(Answer::No(Why::Files, 0));
        assert_eq!(core.order(&Order::Uninstall(mock_app_id(3))), no);
    }

    #[test]
    fn every_kind_of_failure() {
        for (name, code, done) in [
            ("disk", 12, 2_500_000),
            ("net", 21, 0),
            ("locked", 39, 5_000_000),
        ] {
            let (mut core, _site, _cleanup) = content_core(&format!(",size_mb=5,dl_fail={name}"));
            let app = mock_app_id(9);
            for _ in 0..2 {
                assert_eq!(core.order(&Order::Go(app)), Ok(Answer::Sent));
                run_until(core.as_mut(), |c| !quiet(c));
                assert_eq!(run_until(core.as_mut(), quiet), [(9, 0x406, code)]);
                let p = core.progress(app, Act::Update).ok().flatten().unwrap();
                assert!(p.done >= done && u32::from(p.error) == code, "{name}");
            }
        }
        let (mut core, _site, _cleanup) = content_core(",dl_fail=silent");
        for order in [Order::Go(mock_app_id(9)), Order::Uninstall(mock_app_id(6))] {
            assert_eq!(core.order(&order), Ok(Answer::Sent));
        }
        core.step(&mut |e| assert!(!matches!(e, CoreEvent::AppState { .. })))
            .unwrap();
        assert!(quiet(core.as_mut()));
        let (mut core, _site, _cleanup) = content_core(",dl_fail=error");
        assert!(core.order(&Order::Go(mock_app_id(9))).is_err());
        // A no is still a no.
        assert!(matches!(core.order(&install(6)), Ok(Answer::No(..))));
        assert_eq!(core.games_running(), Ok(0));
    }

    #[test]
    fn a_foreign_app_gets_in_front_of_our_job() {
        let (mut core, _site, _cleanup) = content_core(",foreign=2,size_mb=1000000");
        let app = mock_app_id(9);
        let foreign = |c: &mut dyn Core| c.downloading() == Ok(mock_app_id(18));
        for _ in 0..2 {
            assert_eq!(core.order(&Order::Go(app)), Ok(Answer::Sent));
            run_until(core.as_mut(), |c| c.downloading() == Ok(app));
            run_until(core.as_mut(), foreign);
            assert_eq!(core.app_state(app), Ok(0x406));
            core.hold().unwrap();
            run_until(core.as_mut(), quiet);
            assert_eq!(
                core.app_state(app),
                Ok(0x406),
                "our job does not come back alone"
            );
        }
        // The user asks for that app: now it is a job like any other.
        assert_eq!(core.order(&Order::Go(mock_app_id(18))), Ok(Answer::Sent));
        run_until(core.as_mut(), foreign);
        run_until(core.as_mut(), |c| {
            let p = c.progress(mock_app_id(18), Act::Update).ok().flatten();
            p.is_some_and(|p| p.done > 0)
        });
    }

    #[test]
    fn a_job_survives_a_lost_connection_but_no_log_off() {
        let (mut core, _site, _cleanup) = content_core(",kick=3,size_mb=1000000");
        let app = mock_app_id(9);
        assert_eq!(core.order(&Order::Go(app)), Ok(Answer::Sent));
        run_until(core.as_mut(), |c| !quiet(c));
        step_until(core.as_mut(), Logon::Out);
        assert_eq!((core.downloading(), core.rate()), (Ok(app), Ok(0)));
        let no = Ok(Answer::No(hushwisp_ipc::Why::SignedOut, 0));
        assert_eq!(core.order(&install(1)), no);
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        assert_eq!(core.downloading(), Ok(app));
        assert_ne!(core.rate(), Ok(0));
        core.begin_log_off().unwrap();
        run_until(core.as_mut(), quiet);
        assert_eq!(core.app_state(app), Ok(0x406));
    }

    #[test]
    fn games_come_from_the_file_if_there_is_one() {
        use hushwisp_ipc::Why;
        let (mut core, site, _cleanup) = content_core(",games=1");
        let go = Order::Go(mock_app_id(9));
        assert_eq!(core.order(&go), Ok(Answer::No(Why::GameRuns, 0)));
        // `%LOCALAPPDATA%\hushwisp\mock-<id>`, as the host uses it.
        let id = site.lock.rsplit('-').next().unwrap();
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let dir = base.join("hushwisp").join(format!("mock-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let read = ["0\r\n", "3", "x"].map(|text| {
            std::fs::write(dir.join("games"), text).unwrap();
            core.games_running()
        });
        std::fs::write(dir.join("games"), "0").unwrap();
        let sent = core.order(&go);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read, [Ok(0), Ok(3), Ok(1)]);
        assert_eq!(sent, Ok(Answer::Sent));
    }

    type Try<'a, T> = dyn FnMut(&mut dyn PlayCore, &[PlayEvent]) -> Option<T> + 'a;

    /// Steps the core until `ready` gives something.
    fn step_for<T>(core: &mut dyn Core, ready: &mut Try<T>) -> T {
        let start = Instant::now();
        loop {
            core.step(&mut |_| {}).unwrap();
            let events = core.play_events();
            if let Some(found) = ready(core.play().unwrap(), &events) {
                return found;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "stuck");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Everything up to the order before the start.
    fn open_run(core: &mut dyn Core, n: u32) -> OpenRun {
        let app = mock_app_id(n);
        step_for(core, &mut |play, _| {
            let ready = play.prepare(app, Prepare::Rules).unwrap();
            assert!(!matches!(ready, Ready::No(_)), "{ready:?}");
            (ready == Ready::Done).then_some(())
        });
        let run = core.play().unwrap().run_open(app, 0).unwrap();
        run.ok().unwrap()
    }

    fn until_good(core: &mut dyn Core, run: &mut OpenRun) {
        let mut seen = None;
        step_for(core, &mut |play, events| {
            for event in events {
                if let PlayEvent::Synced { result, .. } = event {
                    seen = Some(*result);
                }
            }
            let down = play.run_down(run, seen).unwrap();
            assert!(!matches!(down, Down::Bad(_)), "{down:?}");
            (down == Down::Good).then_some(())
        });
    }

    #[test]
    fn a_whole_run_with_its_journal() {
        use hushwisp_ipc::Why;
        let (mut core, site, _cleanup) = content_core(",play_ms=100,sync_ms=20,start_ms=10");
        let id = site.lock.rsplit('-').next().unwrap();
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let dir = base.join("hushwisp").join(format!("mock-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let app = mock_app_id(6);
        let core = core.as_mut();
        assert!(core.play().unwrap().watches_saves());
        let mut run = open_run(core, 6);
        until_good(core, &mut run);
        core.play().unwrap().run_start(&mut run).unwrap();
        let game = |ended| {
            move |_: &mut dyn PlayCore, events: &[PlayEvent]| {
                events
                    .contains(&PlayEvent::Game { app, ended })
                    .then_some(())
            }
        };
        step_for(core, &mut game(false));
        // It counts for everything else, too.
        assert_eq!(core.games_running(), Ok(1));
        let go = core.order(&Order::Go(mock_app_id(9)));
        assert_eq!(go, Ok(Answer::No(Why::GameRuns, 0)));
        step_for(core, &mut game(true));
        assert_eq!(core.games_running(), Ok(0));
        let closed = core.play().unwrap().run_close(run, true).unwrap();
        assert!(matches!(closed, Closed::Upload));
        step_for(core, &mut |play, _| {
            let saved = play.saved(app).unwrap();
            (!saved.busy && saved.state == 2).then_some(())
        });
        let journal = std::fs::read_to_string(dir.join("journal")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let lines: Vec<_> = journal.lines().collect();
        assert_eq!(
            lines,
            [
                "SynchronizeApp n=6 mode=1 flags=2 state=2",
                "LaunchApp n=6 option=0 state=2",
                "SynchronizeApp n=6 mode=2 flags=4 state=2",
            ]
        );
    }

    #[test]
    fn a_game_from_outside_and_an_uninstall_count_for_a_start() {
        let (mut core, _site, _cleanup) = content_core(",games=1,uninstall_ms=1");
        let app = mock_app_id(6);
        let core = core.as_mut();
        step_for(core, &mut |play, _| {
            (play.prepare(app, Prepare::Rules).unwrap() == Ready::Done).then_some(())
        });
        let open = core.play().unwrap().run_open(app, 0).unwrap();
        assert_eq!(open.err(), Some(PlayWhy::GameRuns));

        let (mut core, _site, _cleanup) = content_core(",uninstall_ms=1");
        let core = core.as_mut();
        assert_eq!(core.order(&Order::Uninstall(app)), Ok(Answer::Sent));
        step_for(core, &mut |play, _| {
            (play.play_facts(app).unwrap().why == PlayWhy::NotInstalled).then_some(())
        });
    }

    #[test]
    fn the_page_of_a_game() {
        use crate::LicenceState::{Accepted, InSteam, Open};
        use hushwisp_ipc::Why;
        let (mut core, _site, _cleanup) = content_core(",goals=120,dlc=2");
        let core = core.as_mut();
        let app = mock_app_id(7);
        let id = format!("{app}_eula_0");
        let install = Order::Install { app, folder: 0 };
        assert_eq!(core.order(&install), Ok(Answer::No(Why::Eula, 0)));
        assert!(core.play().unwrap().play_facts(app).unwrap().why == PlayWhy::Licence);
        let page = core.extras().unwrap();
        let state = |page: &mut dyn ExtraCore| page.licences(app).unwrap()[0].state;
        assert_eq!(state(page), InSteam, "nobody has said where its page is");
        page.licence_pages("pages.example/");
        assert_eq!(state(page), Open);
        assert_eq!(page.accept(app, &id, 2).unwrap(), Err(PlayWhy::Failed));
        assert_eq!(page.accept(app, &id, 1).unwrap(), Ok(()));
        assert_eq!(state(page), Accepted);
        assert!(page.licences(mock_app_id(6)).unwrap().is_empty());

        let text = |text: &str| Secret::from_vec(text.as_bytes().to_vec());
        assert!(page.launch_text(app) == LaunchText::Known(text("")));
        let long = "a".repeat(1025);
        for (new, open, want) in [
            ("-w", true, Err(PlayWhy::Busy)),
            (long.as_str(), false, Err(PlayWhy::Failed)),
            (&long[1..], false, Ok(())),
            ("-w", false, Ok(())),
        ] {
            assert_eq!(page.set_launch_text(app, &text(new), open), want);
        }
        assert!(page.launch_text(app) == LaunchText::Known(text("-w")));
        assert!(page.launch_text(mock_app_id(6)) == LaunchText::Known(text("")));

        let now = Instant::now();
        let mut goals = page.goals(app, now).unwrap();
        let mut all = Vec::new();
        loop {
            let Look::Some { goals, last } = page.look(&mut goals, now).unwrap() else {
                panic!("nothing");
            };
            all.extend(goals);
            if last {
                break;
            }
        }
        assert_eq!(all.len(), 120);
        assert!(all
            .iter()
            .all(|g| g.name.is_empty() == (g.hidden && !g.achieved)));
        assert!(all.iter().any(|g| g.name.is_empty()));
        assert_eq!(page.dlc(app).unwrap().unwrap().len(), 2);

        // Now it can be installed, and then it can be started.
        assert!(core.play().unwrap().play_facts(app).unwrap().why == PlayWhy::NotInstalled);
        assert_eq!(core.order(&install), Ok(Answer::Sent));
    }

    #[test]
    fn hanging_orders_for_a_game() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        for name in ["cloud", "launch", "config"] {
            let (tx, rx) = channel();
            // Left hanging on purpose; it ends with the test process.
            std::thread::spawn(move || {
                let spec = format!(",sync_ms=5,hang={name}");
                let (mut core, _site, _cleanup) = content_core(&spec);
                let core = core.as_mut();
                match name {
                    "config" => {
                        tx.send(()).unwrap();
                        let text = Secret::from_vec(b"-w".to_vec());
                        let page = core.extras().unwrap();
                        let _ = page.set_launch_text(mock_app_id(6), &text, false);
                    }
                    "cloud" => {
                        tx.send(()).unwrap();
                        open_run(core, 6);
                    }
                    _ => {
                        let mut run = open_run(core, 6);
                        until_good(core, &mut run);
                        tx.send(()).unwrap();
                        core.play().unwrap().run_start(&mut run).unwrap();
                    }
                }
                drop(tx);
            });
            rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let next = rx.recv_timeout(Duration::from_millis(500));
            assert_eq!(next, Err(RecvTimeoutError::Timeout), "{name}");
        }
    }

    #[test]
    fn a_hanging_order_hangs_after_the_checks() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        let (tx, rx) = channel();
        // Left hanging on purpose; it ends with the test process.
        std::thread::spawn(move || {
            let (mut core, _site, _cleanup) = content_core(",hang=content");
            tx.send(core.order(&install(7)).is_ok()).unwrap();
            let _ = core.order(&install(1));
            drop(tx);
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(20)), Ok(true));
        let next = rx.recv_timeout(Duration::from_millis(300));
        assert_eq!(next, Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn less_reach_means_no_orders() {
        for reach in ["none", "hold"] {
            let (mut core, _site, _cleanup) = content_core(&format!(",reach={reach}"));
            let no = Ok(Answer::No(hushwisp_ipc::Why::Unsupported, 0));
            assert_eq!(core.order(&Order::Go(mock_app_id(9))), no);
            let facts = core.facts(mock_app_id(9)).ok().unwrap();
            assert_eq!((facts.can, facts.state), (0, 6));
            assert_eq!(core.rate(), Ok(0));
        }
    }

    #[cfg(feature = "attended")]
    #[test]
    fn a_content_test_of_the_mock_has_one_app() {
        let (mut core, _site, _cleanup) = content_core("");
        assert_eq!(core.content_test(None, true), Ok(false));
        let no = Ok(Answer::No(hushwisp_ipc::Why::Unsupported, 0));
        assert_eq!(core.order(&install(1)), no);
        let app = core.find_test_app().unwrap();
        assert_eq!(app, Some(mock_app_id(1)));
        assert_eq!(core.content_test(app, false), Ok(true));
        assert_eq!(core.order(&Order::Go(mock_app_id(9))), no);
        assert_eq!(core.order(&install(1)), Ok(Answer::Sent));
        assert_eq!(core.content_test(Some(mock_app_id(6)), true), Ok(false));
    }

    #[test]
    fn log_off_wipes_the_user_of_a_foreign_steam_and_close_gives_it_back() {
        for (extra, wiped) in [("", true), (",wipe_user=0", false)] {
            let (mode, site, stock, _cleanup) = setup(&format!(",logon_ms=0{extra}"));
            let mut core = crate::open(&site, &mode).ok().unwrap();
            log_on(core.as_mut());
            step_until(core.as_mut(), Logon::In);
            let steam = FakeProcess::start(&stock);
            assert!(site.key.write_pid(steam.pid()) && site.key.write_user(42));
            core.begin_log_off().unwrap();
            assert_eq!(site.key.read().unwrap().user == 0, wiped);
            step_until(core.as_mut(), Logon::Out);
            assert!(core.close().user_restored);
            let after = site.key.read().unwrap();
            assert!(after.pid == steam.pid() && after.user == 42);
        }
    }

    #[test]
    fn a_log_off_ends_link_and_requests() {
        use social::{Ask, Reply};
        let (mut core, _site, _cleanup) = content_core(",friends=3");
        assert!(core.social_reach() == SocialReach::Full);
        assert_eq!(core.social_can(), 3);
        assert_eq!(core.link_open(), Ok(true));
        assert_eq!(core.announce(Shown::Online, true), Ok(true));
        let ticket = core.ask(Ask::Sessions).ok().flatten().unwrap();
        core.begin_log_off().unwrap();
        assert!(matches!(core.answer(&ticket), Ok(Some(Reply::Lost))));
        assert_eq!(core.link_open(), Ok(false));
        assert_eq!(core.announce(Shown::Online, false), Ok(false));
        assert!(matches!(core.ask(Ask::Sessions), Ok(None)));
        assert_eq!(core.friends(&mut Vec::new()), Ok(None));
        step_until(core.as_mut(), Logon::Out);
        log_on(core.as_mut());
        step_until(core.as_mut(), Logon::In);
        assert_eq!(core.friends(&mut Vec::new()), Ok(Some(())));
        assert_eq!(core.link_open(), Ok(true));
    }

    #[test]
    fn hanging_calls_for_friends_and_chat() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        for name in ["friends", "link", "say"] {
            let (tx, rx) = channel();
            // Left hanging on purpose; it ends with the test process.
            std::thread::spawn(move || {
                let (mut core, _site, _cleanup) = content_core(&format!(",friends=3,hang={name}"));
                tx.send(()).unwrap();
                match name {
                    "friends" => drop(core.friends(&mut Vec::new())),
                    "link" => drop(core.link_open()),
                    _ => drop(core.ask(social::Ask::Say {
                        friend: crate::mock_friend_id(1),
                        text: hushwisp_ipc::Secret::from_vec(b"Hi".to_vec()),
                    })),
                }
                drop(tx);
            });
            rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let next = rx.recv_timeout(Duration::from_millis(300));
            assert_eq!(next, Err(RecvTimeoutError::Timeout), "{name}");
        }
    }

    #[test]
    fn hanging_step_and_close_never_return() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        for extra in [",step_hang_after=2", ",close_hang=1"] {
            let (mode, site, _, _cleanup) = setup(extra);
            let (tx, rx) = channel();
            // Left hanging on purpose; it ends with the test process.
            std::thread::spawn(move || {
                let mut core = crate::open(&site, &mode).ok().unwrap();
                core.step(&mut |_| {}).unwrap();
                tx.send(()).unwrap();
                let _ = core.step(&mut |_| {});
                core.close();
                drop(tx);
            });
            rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let next = rx.recv_timeout(Duration::from_millis(500));
            assert_eq!(next, Err(RecvTimeoutError::Timeout));
        }
    }
}
