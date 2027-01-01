//! Starting a game, and its saves before and after it (docs/phase5/SPEC.md, sections 4 to 7).
//!
//! `Calls` are the methods of the core, `Play` decides what is asked of them and when. The mock has
//! its own model behind the same `Valve`, so its tests are tests of the decisions made here.

use crate::cloud::{self, after_down, Disk, Kind, Order, Places, Sources, MAX_SAVES};
use crate::content::{of, Method, STATE_INSTALLED, STATE_UNINSTALLING};
use crate::library::Buffer;
use crate::pe::Image;
use crate::play_rules::{judge, offered, Entry, Found, LaunchOption, Scan, Scanned, MAX_OPTIONS};
use crate::real::{function, Obj};
use crate::{CoreError, PROVEN_READ};
use hushwisp_ipc::Trust;
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

pub use crate::cloud::{Down, Kind as CloudKind, Saved};
pub(crate) use hushwisp_ipc::{Cloud, PlayReach, PlayWhy};

/// Opens after R-1 and G-1 to G-8 of the live tests, all of them. Until then the real core gets no
/// order for a save and no order to start a game. The mock does not care.
const PROVEN_PLAY: bool = false;

// Slots of the engine. Read out of the DLL of the tested build: the getter returns the field of
// the user, or of the pipe, into which its constructor puts an object of the class below.
pub(crate) const GET_STORAGE_IFACE: usize = 24;
/// This one takes only the pipe.
pub(crate) const GET_UTILS_IFACE: usize = 14;
pub(crate) const STORAGE_CLASS: &str = "IClientRemoteStorageMap";
pub(crate) const UTILS_CLASS: &str = "IClientUtilsMap";

// All methods of section 4.1. Nothing else is ever looked up for this.
pub(crate) const APPS: [Method; 1] = [of("GetAvailableLaunchOptions", 0xFB47_8CD5, 0xFD55_8026)];
pub(crate) const MANAGER: [Method; 3] = [
    of("BIsAppUpToDate", 0x5016_B41B, 0x5251_B59A),
    of("LaunchApp", 0x0F24_8F73, 0x1142_C57D),
    of("ShutdownApp", 0x056C_CDDD, 0x078B_42E8),
];
pub(crate) const USER: [Method; 5] = [
    of("BUpdateAppOwnershipTicket", 0xCEDD_4F18, 0xCF1B_1592),
    of("RequestCustomBinaries", 0x0871_1E2C, 0x08B1_5AB0),
    of("RunInstallScript", 0x269F_7B82, 0x26F4_E25C),
    of("IsInstallScriptRunning", 0x1603_FB11, 0x1659_A0EC),
    of("BIsOtherSessionPlaying", 0x7787_0812, 0x783B_AD6F),
];
pub(crate) const UTILS: [Method; 1] = [of("GetAPICallResult", 0x2D3D_397B, 0x2EE0_5B1E)];
pub(crate) const STORAGE: [Method; 8] = [
    of("IsCloudEnabledForAccount", 0x8694_E9A5, 0x89D1_573E),
    of("IsCloudEnabledForApp", 0x88A7_27BE, 0x8BE4_1359),
    of("GetQuota", 0xC2E7_346C, 0xC61B_C1E5),
    of("GetLastKnownSyncState", 0x9272_10A5, 0x95BF_3A82),
    of("GetRemoteStorageSyncState", 0x0A03_3094, 0x0D50_9972),
    of("IsAppSyncInProgress", 0xD3E0_0EF9, 0xD72C_F9D5),
    of("GetConflictingFileTimestamps", 0xA7FA_C644, 0xAB45_3B16),
    of("SynchronizeApp", 0x7B22_F652, 0x7E6B_731C),
];

type GetOptions = unsafe extern "system" fn(Obj, u32, *mut u32, u32) -> u32;
type OfApp = unsafe extern "system" fn(Obj, u32) -> u8;
type NumberOfApp = unsafe extern "system" fn(Obj, u32) -> i32;
type LaunchApp = unsafe extern "system" fn(Obj, *const u64, u32, u32, *const c_char) -> u64;
type WithFlag = unsafe extern "system" fn(Obj, u32, u8) -> u8;
type RequestBinaries = unsafe extern "system" fn(Obj, u32, u8, u8, *mut u32) -> i32;
type ScriptRunning = unsafe extern "system" fn(Obj) -> u32;
type OtherSession = unsafe extern "system" fn(Obj, *mut u32) -> u8;
type GetResult = unsafe extern "system" fn(Obj, u64, *mut u8, u32, i32, *mut u8) -> u8;
type CloudOfAccount = unsafe extern "system" fn(Obj) -> u8;
type GetQuota = unsafe extern "system" fn(Obj, u32, *mut u64, *mut u64) -> u8;
type GetTimes = unsafe extern "system" fn(Obj, u32, *mut u32, *mut u32) -> u8;
type Synchronize = unsafe extern "system" fn(Obj, u32, u32, u64) -> u8;

/// The answer to `LaunchApp`: a game id, an error, and a text that we do not read.
const LAUNCH_RESULT: i32 = 1_270_027;
const LAUNCH_RESULT_SIZE: usize = 524;

/// The methods of the core for all this, in the form that we know.
pub(crate) struct Calls {
    apps: Obj,
    manager: Obj,
    user: Obj,
    utils: Obj,
    storage: Obj,
    options: GetOptions,
    up_to_date: OfApp,
    launch: LaunchApp,
    shutdown: WithFlag,
    ticket: WithFlag,
    binaries: RequestBinaries,
    script: WithFlag,
    script_running: ScriptRunning,
    other_session: OtherSession,
    result: GetResult,
    cloud_of_account: CloudOfAccount,
    cloud_of_app: OfApp,
    quota: GetQuota,
    last_state: NumberOfApp,
    state: NumberOfApp,
    syncing: OfApp,
    times: GetTimes,
    sync: Synchronize,
}

/// An object of the core and its methods.
pub(crate) type Object<'a> = (Obj, &'a HashMap<String, usize>);

impl Calls {
    /// `None` if this build is not one that we have run, or if a single method is missing or has
    /// another form. `storage` and `utils` are what the engine returned for their slots.
    ///
    /// # Safety
    /// As for `Library::new`.
    pub unsafe fn new(
        image: &Image,
        trust: Trust,
        apps: Object,
        manager: Object,
        user: Object,
        storage: Obj,
        utils: Obj,
    ) -> Option<Self> {
        if trust != Trust::Tested {
            return None;
        }
        let in_storage = image.methods_of(storage, STORAGE_CLASS);
        let in_utils = image.methods_of(utils, UTILS_CLASS);
        let [options] = find(image, apps.1, &APPS)?;
        let [up_to_date, launch, shutdown] = find(image, manager.1, &MANAGER)?;
        let [ticket, binaries, script, script_running, other_session] = find(image, user.1, &USER)?;
        let [result] = find(image, &in_utils, &UTILS)?;
        let [cloud_of_account, cloud_of_app, quota, last_state, state, syncing, times, sync] =
            find(image, &in_storage, &STORAGE)?;
        Some(Self {
            apps: apps.0,
            manager: manager.0,
            user: user.0,
            utils,
            storage,
            options: function(options),
            up_to_date: function(up_to_date),
            launch: function(launch),
            shutdown: function(shutdown),
            ticket: function(ticket),
            binaries: function(binaries),
            script: function(script),
            script_running: function(script_running),
            other_session: function(other_session),
            result: function(result),
            cloud_of_account: function(cloud_of_account),
            cloud_of_app: function(cloud_of_app),
            quota: function(quota),
            last_state: function(last_state),
            state: function(state),
            syncing: function(syncing),
            times: function(times),
            sync: function(sync),
        })
    }
}

unsafe fn find<const N: usize>(
    image: &Image,
    methods: &HashMap<String, usize>,
    wanted: &[Method; N],
) -> Option<[usize; N]> {
    let mut found = [0; N];
    for (place, method) in found.iter_mut().zip(wanted) {
        *place = method.find(image, methods)?;
    }
    Some(found)
}

/// How a start went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Wait,
    /// Taken by the core. The game itself reports with a `PlayEvent::Game`.
    Started,
    /// With the number of Valve, or 0.
    Failed(PlayWhy, u8),
}

/// The calls of section 4.1. An `Err` means that the core did something that it must not.
///
/// The implementation for the real core promises that it is used on the thread that owns the core,
/// while its user exists.
pub(crate) trait Valve {
    /// Numbers of the launch options. `None` if there are more than `MAX_OPTIONS`.
    fn options(&self, app: u32) -> Result<Option<Vec<u32>>, CoreError>;
    fn up_to_date(&self, app: u32) -> bool;
    /// A number for `launch_result`, or 0.
    fn launch(&self, app: u32, option: u32) -> u64;
    fn launch_result(&self, app: u32, handle: u64) -> Result<Launch, CoreError>;
    fn shut_down(&self, app: u32) -> bool;
    fn ticket(&self, app: u32) -> bool;
    /// True if nothing is left to wait for.
    fn binaries(&self, app: u32) -> Result<bool, CoreError>;
    fn script(&self, app: u32) -> bool;
    fn script_running(&self) -> u32;
    fn other_session(&self) -> Result<bool, CoreError>;
    fn cloud_on(&self, app: u32) -> (bool, bool);
    fn quota(&self, app: u32) -> Result<Option<(u64, u64)>, CoreError>;
    fn last_state(&self, app: u32) -> i32;
    fn state(&self, app: u32) -> i32;
    /// 0 stands for any app.
    fn syncing(&self, app: u32) -> bool;
    fn times(&self, app: u32) -> Result<Option<(u32, u32)>, CoreError>;
    fn sync(&self, app: u32, order: Order) -> bool;
}

impl Valve for Calls {
    fn options(&self, app: u32) -> Result<Option<Vec<u32>>, CoreError> {
        let mut numbers = Buffer::<u32>::new(MAX_OPTIONS);
        // SAFETY: see `Valve`. The same holds for all calls below.
        let count =
            unsafe { (self.options)(self.apps, app, numbers.as_mut_ptr(), MAX_OPTIONS as u32) };
        let numbers = numbers.checked()?;
        // The core returns how many there are, not how many it wrote.
        Ok(numbers.get(..count as usize).map(<[u32]>::to_vec))
    }

    fn up_to_date(&self, app: u32) -> bool {
        // SAFETY: as above.
        unsafe { (self.up_to_date)(self.manager, app) != 0 }
    }

    fn launch(&self, app: u32, option: u32) -> u64 {
        // The id of a plain app is its number. The core adds the user's own options by itself, so
        // from us they would count twice.
        let game = u64::from(app);
        // SAFETY: as above, with a live number and an empty text.
        unsafe { (self.launch)(self.manager, &game, option, 0, c"".as_ptr()) }
    }

    fn launch_result(&self, app: u32, handle: u64) -> Result<Launch, CoreError> {
        let mut data = Buffer::<u8>::new(LAUNCH_RESULT_SIZE);
        let mut failed = Buffer::<u8>::new(1);
        // SAFETY: as above.
        let there = unsafe {
            (self.result)(
                self.utils,
                handle,
                data.as_mut_ptr(),
                LAUNCH_RESULT_SIZE as u32,
                LAUNCH_RESULT,
                failed.as_mut_ptr(),
            )
        } != 0;
        let failed = failed.checked()?[0] != 0;
        let data = data.checked()?;
        if !there {
            return Ok(Launch::Wait);
        }
        let game = u64::from_le_bytes(std::array::from_fn(|n| data[n]));
        let error = i32::from_le_bytes(std::array::from_fn(|n| data[8 + n]));
        Ok(match u8::try_from(error) {
            Ok(0) if !failed && game == u64::from(app) => Launch::Started,
            code => Launch::Failed(PlayWhy::Steam, code.unwrap_or(0)),
        })
    }

    fn shut_down(&self, app: u32) -> bool {
        // SAFETY: as above. Never with force: that would end the game in the middle of a save.
        unsafe { (self.shutdown)(self.manager, app, 0) != 0 }
    }

    fn ticket(&self, app: u32) -> bool {
        // SAFETY: as above.
        unsafe { (self.ticket)(self.user, app, 1) != 0 }
    }

    fn binaries(&self, app: u32) -> Result<bool, CoreError> {
        let mut left = Buffer::<u32>::new(1);
        // If the core does not write to it, there is something left.
        // SAFETY: the buffer has room for one number.
        unsafe { left.as_mut_ptr().write(u32::MAX) };
        // SAFETY: as above.
        unsafe { (self.binaries)(self.user, app, 0, 1, left.as_mut_ptr()) };
        Ok(left.checked()?[0] == 0)
    }

    fn script(&self, app: u32) -> bool {
        // SAFETY: as above. The 0 says that this is no uninstall.
        unsafe { (self.script)(self.user, app, 0) != 0 }
    }

    fn script_running(&self) -> u32 {
        // SAFETY: as above.
        unsafe { (self.script_running)(self.user) }
    }

    fn other_session(&self) -> Result<bool, CoreError> {
        let mut app = Buffer::<u32>::new(1);
        // SAFETY: as above.
        let playing = unsafe { (self.other_session)(self.user, app.as_mut_ptr()) } != 0;
        app.checked()?;
        Ok(playing)
    }

    fn cloud_on(&self, app: u32) -> (bool, bool) {
        // SAFETY: as above.
        unsafe {
            (
                (self.cloud_of_account)(self.storage) != 0,
                (self.cloud_of_app)(self.storage, app) != 0,
            )
        }
    }

    fn quota(&self, app: u32) -> Result<Option<(u64, u64)>, CoreError> {
        let [mut a, mut b] = [1, 1].map(Buffer::<u64>::new);
        // SAFETY: as above.
        let known = unsafe { (self.quota)(self.storage, app, a.as_mut_ptr(), b.as_mut_ptr()) } != 0;
        let numbers = (a.checked()?[0], b.checked()?[0]);
        Ok(known.then_some(numbers))
    }

    fn last_state(&self, app: u32) -> i32 {
        // SAFETY: as above.
        unsafe { (self.last_state)(self.storage, app) }
    }

    fn state(&self, app: u32) -> i32 {
        // SAFETY: as above.
        unsafe { (self.state)(self.storage, app) }
    }

    fn syncing(&self, app: u32) -> bool {
        // SAFETY: as above.
        unsafe { (self.syncing)(self.storage, app) != 0 }
    }

    fn times(&self, app: u32) -> Result<Option<(u32, u32)>, CoreError> {
        let [mut here, mut there] = [1, 1].map(Buffer::<u32>::new);
        // SAFETY: as above.
        let known =
            unsafe { (self.times)(self.storage, app, here.as_mut_ptr(), there.as_mut_ptr()) } != 0;
        let times = (here.checked()?[0], there.checked()?[0]);
        Ok(known.then_some(times))
    }

    fn sync(&self, app: u32, order: Order) -> bool {
        let (mode, flags) = order.form();
        // SAFETY: as above.
        unsafe { (self.sync)(self.storage, app, mode, flags) != 0 }
    }
}

/// What the other parts of the core know about an app. An `Err` as for `Valve`.
pub(crate) trait Known {
    fn signed_in(&self) -> bool;
    /// `None` if the core gives no believable number.
    fn games(&self) -> Option<u32>;
    /// An entry of the app data. Empty if it is missing.
    fn text(&self, app: u32, key: &CStr) -> Result<String, CoreError>;
    fn install_state(&self, app: u32) -> Result<Option<u32>, CoreError>;
    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError>;
    /// The checks for an uninstall, without the search for damage.
    fn may_remove(&self, app: u32) -> Result<bool, CoreError>;
    fn licences_accepted(&self, app: u32) -> Result<bool, CoreError>;
    /// When it was last played, on any PC, in seconds since 1970.
    fn last_played(&self, app: u32) -> Result<Option<u32>, CoreError>;
}

/// Everything that `Play` asks.
#[derive(Clone, Copy)]
pub(crate) struct Steam<'a> {
    pub valve: &'a dyn Valve,
    pub known: &'a dyn Known,
    pub disk: &'a dyn Disk,
}

/// What came out of the core while it ran a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayEvent {
    Game {
        app: u32,
        ended: bool,
    },
    Synced {
        app: u32,
        up: bool,
        /// EResult.
        result: i32,
    },
    /// Ask again whether the files of a game are ready.
    Binaries,
    /// A notice in a form that we do not know. `cloud`: one about a sync.
    Strange {
        cloud: bool,
    },
}

const GAME: i32 = 1_020_030;
const SYNCED_DOWN: i32 = 1_250_001;
const SYNCED_UP: i32 = 1_250_002;
const BINARIES: i32 = 1_020_025;

/// `data` is the whole payload.
pub(crate) fn event(id: i32, data: &[u8]) -> Option<PlayEvent> {
    let word = |at: usize| u32::from_le_bytes(std::array::from_fn(|n| data[at + n]));
    match (id, data.len()) {
        (GAME, 20) => {
            // The id of the game is 64 bits at byte 5. For a plain app, bits 24 to 31 are 0.
            let game = word(5);
            let ended = match data[4] {
                0 => false,
                1 => true,
                _ => return Some(PlayEvent::Strange { cloud: false }),
            };
            // Anything else is no app, such as a program that the user has added to Steam.
            (game != 0 && game >> 24 == 0).then_some(PlayEvent::Game { app: game, ended })
        }
        (SYNCED_DOWN | SYNCED_UP, 12) => Some(PlayEvent::Synced {
            app: word(0),
            up: id == SYNCED_UP,
            result: word(4) as i32,
        }),
        (BINARIES, _) => Some(PlayEvent::Binaries),
        (GAME, _) => Some(PlayEvent::Strange { cloud: false }),
        (SYNCED_DOWN | SYNCED_UP, _) => Some(PlayEvent::Strange { cloud: true }),
        _ => None,
    }
}

/// What the page of a game shows. No `Debug`: a text can tell which game it is.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayFacts {
    pub can: bool,
    /// `Busy`: we are still looking at its files, ask again.
    pub why: PlayWhy,
    pub cloud: Cloud,
    pub options: Vec<LaunchOption>,
}

/// The steps before `run_open`, in this order. `Rules` comes once more at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prepare {
    /// Section 5, with a new look at all files.
    Rules,
    OtherSession,
    Ticket,
    /// After a `Wait` ask again only once `PlayEvent::Binaries` has come.
    Binaries,
    Script,
    /// No sync of any game runs.
    Quiet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Wait,
    Done,
    No(PlayWhy),
}

/// One start of one game. No `Clone`: `run_close` uses it up, so an exit step cannot be sent twice.
/// If it is dropped instead, nothing is sent. No `Debug`: it holds paths.
pub struct OpenRun {
    app: u32,
    option: u32,
    kind: Kind,
    places: Places,
    /// The core has accepted the order before the start.
    accepted: bool,
    /// That order has ended well, seen in two steps in a row: the result of an earlier job can
    /// come first, and ours one step later.
    good: bool,
    good_once: bool,
    /// The core knew of files that were only here before the game was started.
    had_new: bool,
    launch: Option<Tried>,
    _alive: Rc<()>,
}

enum Tried {
    Sent(u64),
    No(PlayWhy),
}

impl OpenRun {
    pub fn app(&self) -> u32 {
        self.app
    }

    pub fn kind(&self) -> CloudKind {
        self.kind
    }

    /// `LaunchApp` was called, so the game may run.
    pub fn is_launched(&self) -> bool {
        matches!(self.launch, Some(Tried::Sent(_)))
    }
}

/// What became of the exit step.
pub enum Closed {
    /// A sync still runs. Nothing was sent, ask again.
    Wait(OpenRun),
    /// Sent, with an upload.
    Upload,
    /// Sent. The saves stay on this PC.
    Local,
    /// This game has no cloud.
    Nothing,
    /// Nothing was registered, and nothing may be sent later.
    Refused(PlayWhy),
}

/// What became of a later try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    Sent,
    /// There is nothing left to upload.
    Done,
    No(PlayWhy),
}

/// The calls for the host, see `Core::play`.
pub trait PlayCore {
    /// False as long as the gates are shut: then no game is started, and nothing is known about
    /// any save.
    fn watches_saves(&self) -> bool;
    fn play_reach(&self) -> PlayReach;
    fn play_facts(&mut self, app: u32) -> Result<PlayFacts, CoreError>;
    /// One step before a start, at most one call each time.
    fn prepare(&mut self, app: u32, step: Prepare) -> Result<Ready, CoreError>;
    /// All checks again, then the order before the start. Directly after `Prepare::Rules`. With
    /// `Err(why)` nothing was sent.
    fn run_open(&mut self, app: u32, option: u32) -> Result<Result<OpenRun, PlayWhy>, CoreError>;
    /// `seen` is the result of the download, once it has come.
    fn run_down(&mut self, run: &mut OpenRun, seen: Option<i32>) -> Result<Down, CoreError>;
    /// Starts the game, once. `run_started` tells how it went, also if it was not even tried.
    fn run_start(&mut self, run: &mut OpenRun) -> Result<(), CoreError>;
    fn run_started(&mut self, run: &OpenRun) -> Result<Launch, CoreError>;
    /// The exit step, at once.
    fn run_close(&mut self, run: OpenRun, online: bool) -> Result<Closed, CoreError>;
    fn saved(&mut self, app: u32) -> Result<Saved, CoreError>;
    fn save_again(&mut self, app: u32) -> Result<Again, CoreError>;
    fn stop_game(&mut self, app: u32) -> Result<bool, CoreError>;
    /// `None` if it is unknown.
    fn cloud_kind(&mut self, app: u32) -> Result<Option<CloudKind>, CoreError>;
    /// Is the save of a game safe after it was started in Steam?
    fn settled(&mut self, app: u32) -> Result<bool, CoreError>;
    /// Are the folders of this game back, after a `Folder`? Stock Steam would delete in the cloud
    /// what it does not find.
    fn folders_there(&mut self, app: u32) -> Result<bool, CoreError>;
    /// When the save here and the one in the cloud were made, after a conflict.
    fn clash(&mut self, app: u32) -> Result<Option<(u32, u32)>, CoreError>;
}

/// How long the look at the files of a game may take each time.
const SLICE: Duration = Duration::from_millis(8);
/// 2001. A save that is older has no time.
const FIRST_TIME: u32 = 1_000_000_000;

#[derive(Clone, Copy)]
pub(crate) struct Gates {
    pub play: bool,
    pub read: bool,
}

/// Once the core has done something that it must not, it is asked less.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Broken {
    No,
    /// No game is started any more.
    Play,
    /// And no order for a save is sent: we do not know what it would do.
    Cloud,
}

pub(crate) struct Play {
    gates: Gates,
    broken: Broken,
    /// The look at the files of an app, for its page and for a start. Apart, so that a page of
    /// another game does not hold up the start.
    page_scan: Option<(u32, Scan)>,
    scan: Option<(u32, Scan)>,
    /// The app that has just passed all rules.
    passed: Option<u32>,
    script: Option<u32>,
    /// The run that is open, and the apps whose record was never closed in the core.
    open: Option<(u32, Weak<()>)>,
    lost: Vec<u32>,
    /// Where the saves of earlier runs of this process were.
    places: HashMap<u32, Places>,
    /// The apps of which the core has shown since their last run that it has found new files. Only
    /// then does "same" mean that they are in the cloud. It could be the state from before.
    found: Vec<u32>,
    /// The apps that had new files already before their last run, so nothing can show it.
    unclear: Vec<u32>,
}

impl Play {
    pub fn new() -> Self {
        Self::with(Gates {
            play: PROVEN_PLAY,
            read: PROVEN_READ,
        })
    }

    pub fn with(gates: Gates) -> Self {
        Self {
            gates: Gates {
                // Without the other one nothing could ever tell whether a save is safe.
                play: gates.play && gates.read,
                ..gates
            },
            broken: Broken::No,
            page_scan: None,
            scan: None,
            passed: None,
            script: None,
            open: None,
            lost: Vec::new(),
            places: HashMap::new(),
            found: Vec::new(),
            unclear: Vec::new(),
        }
    }

    pub fn watches_saves(&self) -> bool {
        self.gates.read
    }

    /// `complete`: there are `Calls`.
    pub fn reach(&self, complete: bool) -> PlayReach {
        if complete && self.broken == Broken::No {
            PlayReach::Full
        } else {
            PlayReach::None
        }
    }

    /// Has to see every event before the host does.
    pub fn notice(&mut self, event: PlayEvent) {
        match event {
            PlayEvent::Strange { cloud: true } => self.broken = Broken::Cloud,
            PlayEvent::Strange { cloud: false } => self.broken = self.broken.max(Broken::Play),
            _ => {}
        }
    }

    fn keep<T>(&mut self, result: Result<T, CoreError>, how: Broken) -> Result<T, CoreError> {
        if result.is_err() {
            self.broken = self.broken.max(how);
        }
        result
    }

    /// Why no order may go out at all.
    fn shut(&self) -> Option<PlayWhy> {
        if !self.gates.play {
            Some(PlayWhy::Gate)
        } else if self.broken != Broken::No {
            Some(PlayWhy::Failed)
        } else {
            None
        }
    }

    pub fn facts(&mut self, steam: Steam, app: u32) -> Result<PlayFacts, CoreError> {
        let mut facts = PlayFacts {
            can: false,
            why: self.shut().unwrap_or(PlayWhy::None),
            cloud: Cloud::Unknown,
            options: Vec::new(),
        };
        if self.broken != Broken::No {
            return Ok(facts);
        }
        if self.gates.read {
            let kind = self.kind(steam, app)?;
            facts.cloud = cloud::shown(kind, steam.valve.last_state(app));
        }
        if self.gates.play {
            let result = self.rules(steam, app, true);
            let (why, options) = self.keep(result, Broken::Play)?;
            facts.can = why == PlayWhy::None;
            facts.why = why;
            facts.options = options;
        }
        Ok(facts)
    }

    /// `Busy` as long as the look at the files goes on.
    fn rules(
        &mut self,
        steam: Steam,
        app: u32,
        page: bool,
    ) -> Result<(PlayWhy, Vec<LaunchOption>), CoreError> {
        let scan = if page {
            &mut self.page_scan
        } else {
            &mut self.scan
        };
        let scanned = look(steam, app, scan)?;
        // What needs no look at all files counts at once, so most games have their answer soon.
        let (mut found, ..) = self.find(steam, app)?;
        found.clean = scanned != Scanned::Hit;
        let options = offered(&found);
        let why = match judge(&found) {
            PlayWhy::None if scanned == Scanned::NotYet => PlayWhy::Busy,
            why => why,
        };
        Ok((why, options))
    }

    /// Everything of section 5 but the look at the files.
    fn find(
        &mut self,
        steam: Steam,
        app: u32,
    ) -> Result<(Found, Sources, Option<Places>), CoreError> {
        let Steam { valve, known, disk } = steam;
        let sources = self.sources(steam, app)?;
        let kind = cloud::kind(&sources);
        let places = self.places_of(steam, app, &sources)?;
        let found = Found {
            app,
            kind: known.text(app, c"common/type")?,
            categories: sources.categories.clone(),
            entries: entries(steam, app)?,
            clean: false,
            licences_accepted: known.licences_accepted(app)?,
            state: known.install_state(app)?,
            up_to_date: valve.up_to_date(app),
            folders_ok: known.may_remove(app)?
                && places.as_ref().is_some_and(|places| places.all_fixed(disk)),
            cloud: kind,
            last_state: valve.last_state(app),
        };
        Ok((found, sources, places))
    }

    fn sources(&mut self, steam: Steam, app: u32) -> Result<Sources, CoreError> {
        let Steam { valve, known, .. } = steam;
        let text = |key: String| {
            // No key of ours holds a zero.
            let key = CString::new(key).unwrap_or_default();
            known.text(app, &key)
        };
        let mut categories = Vec::new();
        for n in 0..=255 {
            // For "single-player" only a clear yes counts, for all others anything.
            match text(format!("common/category/category_{n}"))?.as_str() {
                "" => {}
                "1" => categories.push(n),
                _ if n == 2 => {}
                _ => categories.push(n),
            }
        }
        let mut saves = Vec::new();
        for n in 0..=MAX_SAVES {
            let [root, path] = [
                text(format!("ufs/savefiles/{n}/root"))?,
                text(format!("ufs/savefiles/{n}/path"))?,
            ];
            if !(root.is_empty() && path.is_empty()) {
                saves.push((root, path));
            }
        }
        let mut strange = saves.len() > MAX_SAVES as usize
            || !text(format!("ufs/savefiles/{MAX_SAVES}/root"))?.is_empty();
        for n in 0..MAX_SAVES {
            for name in ["root", "os", "useinstead", "addpath"] {
                strange |= !text(format!("ufs/rootoverrides/{n}/{name}"))?.is_empty();
            }
        }
        let stored = valve.quota(app);
        let stored = self.keep(stored, Broken::Cloud)?;
        let (account_on, app_on) = valve.cloud_on(app);
        Ok(Sources {
            loaded: !known.text(app, c"common/type")?.is_empty(),
            quota: text("ufs/quota".to_owned())?,
            stored,
            categories,
            saves,
            strange,
            account_on,
            app_on,
        })
    }

    fn kind(&mut self, steam: Steam, app: u32) -> Result<Option<Kind>, CoreError> {
        let sources = self.sources(steam, app);
        Ok(cloud::kind(&self.keep(sources, Broken::Play)?))
    }

    /// `None` if one of the folders is not known or cannot be read.
    fn places_of(
        &self,
        steam: Steam,
        app: u32,
        sources: &Sources,
    ) -> Result<Option<Places>, CoreError> {
        let Some(install) = steam.known.install_dir(app)? else {
            return Ok(None);
        };
        let install = std::path::PathBuf::from(install);
        let saves = cloud::folders(&sources.saves, &install, steam.disk);
        Ok(saves.and_then(|saves| Places::new(install, saves, steam.disk)))
    }

    pub fn prepare(&mut self, steam: Steam, app: u32, step: Prepare) -> Result<Ready, CoreError> {
        if let Some(why) = self.shut() {
            return Ok(Ready::No(why));
        }
        let how = match step {
            Prepare::Quiet => Broken::Cloud,
            _ => Broken::Play,
        };
        let result = self.step(steam, app, step);
        self.keep(result, how)
    }

    fn step(&mut self, steam: Steam, app: u32, step: Prepare) -> Result<Ready, CoreError> {
        let valve = steam.valve;
        let done = |ok: bool, why| if ok { Ready::Done } else { Ready::No(why) };
        Ok(match step {
            Prepare::Rules => {
                // What an earlier look has found may be old by now.
                let used = self.passed.take().is_some();
                if used
                    || self
                        .scan
                        .as_ref()
                        .is_some_and(|(_, s)| s.result() != Scanned::NotYet)
                {
                    self.scan = None;
                }
                match self.rules(steam, app, false)?.0 {
                    PlayWhy::Busy => Ready::Wait,
                    PlayWhy::None => {
                        self.passed = Some(app);
                        Ready::Done
                    }
                    why => Ready::No(why),
                }
            }
            Prepare::OtherSession => done(!valve.other_session()?, PlayWhy::OtherSession),
            Prepare::Ticket => done(valve.ticket(app), PlayWhy::Steam),
            Prepare::Binaries => {
                if valve.binaries(app)? {
                    Ready::Done
                } else {
                    Ready::Wait
                }
            }
            Prepare::Script if self.script == Some(app) => {
                if valve.script_running() == app {
                    return Ok(Ready::Wait);
                }
                self.script = None;
                Ready::Done
            }
            Prepare::Script => {
                if valve.script(app) {
                    self.script = Some(app);
                    return Ok(Ready::Wait);
                }
                // This can mean "nothing to do" or "failed". It has worked before if the game was
                // played after it was installed here.
                let dir = steam.known.install_dir(app)?;
                let made = dir.and_then(|dir| steam.disk.made(dir.as_ref()));
                let played = steam.known.last_played(app)?;
                let worked = made
                    .zip(played)
                    .is_some_and(|(made, played)| u64::from(played) > made);
                done(worked, PlayWhy::Script)
            }
            Prepare::Quiet if valve.syncing(0) => Ready::Wait,
            Prepare::Quiet => Ready::Done,
        })
    }

    pub fn run_open(
        &mut self,
        steam: Steam,
        app: u32,
        option: u32,
    ) -> Result<Result<OpenRun, PlayWhy>, CoreError> {
        let passed = self.passed.take() == Some(app);
        self.scan = None;
        if let Some(why) = self.shut() {
            return Ok(Err(why));
        }
        self.settle();
        if self.open.is_some() {
            return Ok(Err(PlayWhy::Busy));
        }
        if self.lost.contains(&app) {
            // The core still has the record of an earlier run and would not make a new one.
            return Ok(Err(PlayWhy::Crashed));
        }
        // 0 means "the app of this pipe".
        if app == 0 || !passed {
            return Ok(Err(PlayWhy::Failed));
        }
        if !steam.known.signed_in() {
            return Ok(Err(PlayWhy::SignedOut));
        }
        if steam.known.games() != Some(0) {
            return Ok(Err(PlayWhy::GameRuns));
        }
        let found = self.find(steam, app);
        let (mut found, _, places) = self.keep(found, Broken::Play)?;
        found.clean = true;
        match judge(&found) {
            PlayWhy::None => {}
            why => return Ok(Err(why)),
        }
        if !offered(&found).iter().any(|known| known.number == option) {
            return Ok(Err(PlayWhy::Option));
        }
        let (Some(kind), Some(places)) = (found.cloud, places) else {
            return Ok(Err(PlayWhy::CloudUnknown));
        };
        if steam.valve.syncing(0) {
            return Ok(Err(PlayWhy::Busy));
        }
        let alive = Rc::new(());
        self.open = Some((app, Rc::downgrade(&alive)));
        for list in [&mut self.found, &mut self.unclear] {
            list.retain(|other| *other != app);
        }
        let accepted = match kind {
            Kind::None => true,
            Kind::Off => steam.valve.sync(app, Order::Note),
            Kind::On => steam.valve.sync(app, Order::Down),
        };
        Ok(Ok(OpenRun {
            app,
            option,
            kind,
            places,
            accepted,
            good: false,
            good_once: false,
            had_new: false,
            launch: None,
            _alive: alive,
        }))
    }

    /// Notices a run that was dropped.
    fn settle(&mut self) {
        if let Some((app, alive)) = &self.open {
            if alive.strong_count() == 0 {
                self.lost.push(*app);
                self.open = None;
            }
        }
    }

    pub fn run_down(
        &mut self,
        steam: Steam,
        run: &mut OpenRun,
        seen: Option<i32>,
    ) -> Result<Down, CoreError> {
        if self.broken == Broken::Cloud || !run.accepted {
            return Ok(Down::Bad(PlayWhy::CloudFailed));
        }
        let busy = run.kind != Kind::None && steam.valve.syncing(run.app);
        let state = match run.kind {
            Kind::On => steam.valve.state(run.app),
            _ => cloud::state::SAME,
        };
        let down = after_down(run.kind, seen, busy, state);
        if down != Down::Good {
            // A later result can take back an earlier one.
            (run.good, run.good_once) = (false, false);
        } else if !run.good_once {
            run.good_once = true;
            return Ok(Down::Wait);
        } else if !run.good {
            // The download can have made folders that were not there before.
            if !run.places.note(steam.disk) {
                return Ok(Down::Bad(PlayWhy::Folder));
            }
            run.good = true;
            run.had_new = state == cloud::state::HERE;
        }
        Ok(down)
    }

    pub fn run_start(&mut self, steam: Steam, run: &mut OpenRun) -> Result<(), CoreError> {
        if run.launch.is_some() {
            return Ok(());
        }
        let no = if let Some(why) = self.shut() {
            Some(why)
        } else if !run.good {
            Some(PlayWhy::CloudFailed)
        } else if !steam.known.signed_in() {
            Some(PlayWhy::SignedOut)
        } else if steam.known.games() != Some(0) {
            Some(PlayWhy::GameRuns)
        } else if run.kind != Kind::None && steam.valve.syncing(run.app) {
            Some(PlayWhy::Busy)
        } else {
            let other = steam.valve.other_session();
            self.keep(other, Broken::Play)?
                .then_some(PlayWhy::OtherSession)
        };
        run.launch = Some(match no {
            Some(why) => Tried::No(why),
            None => Tried::Sent(steam.valve.launch(run.app, run.option)),
        });
        Ok(())
    }

    pub fn run_started(&mut self, steam: Steam, run: &OpenRun) -> Result<Launch, CoreError> {
        match run.launch {
            None => Ok(Launch::Wait),
            Some(Tried::No(why)) => Ok(Launch::Failed(why, 0)),
            Some(Tried::Sent(0)) => Ok(Launch::Failed(PlayWhy::Steam, 0)),
            Some(Tried::Sent(handle)) => {
                let result = steam.valve.launch_result(run.app, handle);
                self.keep(result, Broken::Play)
            }
        }
    }

    pub fn run_close(
        &mut self,
        steam: Steam,
        run: OpenRun,
        online: bool,
    ) -> Result<Closed, CoreError> {
        if self.broken == Broken::Cloud {
            return Ok(Closed::Refused(PlayWhy::Crashed));
        }
        if run.kind == Kind::None {
            self.open = None;
            return Ok(Closed::Nothing);
        }
        // The core does one job at a time. Behind that of any game ours would be queued, and its
        // look at the files would come long after ours.
        if steam.valve.syncing(0) {
            return Ok(Closed::Wait(run));
        }
        let state = steam.known.install_state(run.app);
        let there = self.keep(state, Broken::Play).is_ok_and(|state| {
            state.is_some_and(|state| {
                state & STATE_INSTALLED != 0 && state & STATE_UNINSTALLING == 0
            })
        });
        // Whatever is missing now would be deleted in the cloud and on the other PCs. The same if the
        // core looks at other places than we do, because the rules or the folders have changed.
        if !there || !self.same_places(steam, &run)? || !run.places.complete(steam.disk) {
            return Ok(Closed::Refused(PlayWhy::Folder));
        }
        let upload = run.kind == Kind::On && run.good && online && steam.known.signed_in();
        let order = if upload { Order::Up } else { Order::Look };
        if !steam.valve.sync(run.app, order) {
            return Ok(Closed::Refused(PlayWhy::CloudFailed));
        }
        self.open = None;
        if run.had_new {
            self.unclear.push(run.app);
        }
        let mut places = run.places;
        // What the game has made has to be there for a later try as well.
        if places.note(steam.disk) {
            self.places.insert(run.app, places);
        }
        Ok(if upload {
            Closed::Upload
        } else {
            Closed::Local
        })
    }

    /// Are the cloud and the folders of this game still those from before its start?
    fn same_places(&mut self, steam: Steam, run: &OpenRun) -> Result<bool, CoreError> {
        let sources = self.sources(steam, run.app);
        let places = sources.and_then(|sources| {
            let kind = cloud::kind(&sources);
            let places = self.places_of(steam, run.app, &sources)?;
            Ok(places.filter(|_| kind == Some(run.kind)))
        });
        match self.keep(places, Broken::Play) {
            Ok(places) => Ok(places.is_some_and(|places| places.same_as(&run.places))),
            Err(e) if self.broken == Broken::Cloud => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// The state of the saves. Remembers whether new files were found.
    fn state(&mut self, steam: Steam, app: u32) -> i32 {
        let state = steam.valve.state(app);
        let clear = !self.unclear.contains(&app) && !self.found.contains(&app);
        if state == cloud::state::HERE && clear {
            self.found.push(app);
        }
        state
    }

    /// Only after the exit step: before it, the state says nothing about the last run.
    pub fn saved(&mut self, steam: Steam, app: u32) -> Saved {
        // Then there was no order either.
        if !self.gates.play {
            return Saved {
                busy: true,
                any: true,
                state: 0,
                found: false,
            };
        }
        let state = self.state(steam, app);
        Saved {
            busy: steam.valve.syncing(app),
            any: steam.valve.syncing(0),
            state,
            found: self.found.contains(&app),
        }
    }

    pub fn save_again(&mut self, steam: Steam, app: u32) -> Result<Again, CoreError> {
        let no = |why| Ok(Again::No(why));
        if let Some(why) = self.shut() {
            return no(why);
        }
        self.settle();
        if self.open.is_some() {
            return no(PlayWhy::Busy);
        }
        if app == 0 {
            return no(PlayWhy::Failed);
        }
        if !steam.known.signed_in() {
            return no(PlayWhy::SignedOut);
        }
        if steam.known.games() != Some(0) {
            return no(PlayWhy::GameRuns);
        }
        if steam.valve.syncing(0) {
            return no(PlayWhy::Busy);
        }
        let sources = self.sources(steam, app);
        let sources = self.keep(sources, Broken::Play)?;
        if cloud::kind(&sources) != Some(Kind::On) {
            return no(PlayWhy::CloudUnknown);
        }
        match self.state(steam, app) {
            cloud::state::SAME if self.found.contains(&app) => return Ok(Again::Done),
            cloud::state::HERE => {}
            cloud::state::BOTH | cloud::state::CONFLICT => return no(PlayWhy::Conflict),
            _ => return no(PlayWhy::CloudFailed),
        }
        if !self.are_there(steam, app, &sources)? {
            return no(PlayWhy::Folder);
        }
        Ok(if steam.valve.sync(app, Order::Again) {
            Again::Sent
        } else {
            Again::No(PlayWhy::CloudFailed)
        })
    }

    /// Are the install folder and all folders with saves of this game where they belong?
    fn are_there(&self, steam: Steam, app: u32, sources: &Sources) -> Result<bool, CoreError> {
        let there = match self.places.get(&app) {
            Some(places) => places.complete(steam.disk),
            None => self
                .places_of(steam, app, sources)?
                .is_some_and(|places| places.all_hold_files()),
        };
        let state = steam.known.install_state(app)?;
        Ok(there && state.is_some_and(|state| state & STATE_INSTALLED != 0))
    }

    pub fn folders_there(&mut self, steam: Steam, app: u32) -> Result<bool, CoreError> {
        if !self.gates.read || app == 0 {
            return Ok(false);
        }
        let sources = self.sources(steam, app);
        let there = sources.and_then(|sources| self.are_there(steam, app, &sources));
        self.keep(there, Broken::Play)
    }

    pub fn stop_game(&mut self, steam: Steam, app: u32) -> bool {
        app != 0 && self.gates.play && steam.valve.shut_down(app)
    }

    pub fn cloud_kind(&mut self, steam: Steam, app: u32) -> Result<Option<Kind>, CoreError> {
        if self.broken == Broken::Cloud || !self.gates.read {
            return Ok(None);
        }
        self.kind(steam, app)
    }

    pub fn settled(&mut self, steam: Steam, app: u32) -> Result<bool, CoreError> {
        if !self.gates.read {
            return Ok(false);
        }
        // A game without a cloud never gets a state, and it has nothing to lose there.
        Ok(match self.cloud_kind(steam, app)? {
            Some(Kind::Off | Kind::None) => true,
            _ => steam.valve.last_state(app) == cloud::state::SAME,
        })
    }

    pub fn clash(&mut self, steam: Steam, app: u32) -> Result<Option<(u32, u32)>, CoreError> {
        if !self.gates.read {
            return Ok(None);
        }
        let times = steam.valve.times(app);
        let times = self.keep(times, Broken::Cloud)?;
        Ok(times.filter(|(here, there)| *here > FIRST_TIME && *there > FIRST_TIME))
    }
}

#[cfg(feature = "attended")]
impl Play {
    /// For the live test R-1. Only calls that read.
    pub fn probe(
        &mut self,
        steam: Steam,
        app: u32,
        out: &mut crate::play_probe::PlayProbe,
    ) -> Result<(), CoreError> {
        const KINDS: [&str; 7] = [
            "", "none", "default", "safemode", "option1", "option2", "option3",
        ];
        const ROOTS: [&str; 6] = [
            "gameinstall",
            "winmydocuments",
            "winsavedgames",
            "winappdataroaming",
            "winappdatalocal",
            "winappdatalocallow",
        ];
        let sources = self.sources(steam, app)?;
        out.games += 1;
        out.loaded += u32::from(sources.loaded);
        out.with_categories += u32::from(!sources.categories.is_empty());
        let entries = entries(steam, app)?.unwrap_or_default();
        let is_known = |kind: &str| KINDS.contains(&kind.to_ascii_lowercase().as_str());
        out.with_options += u32::from(entries.iter().any(|entry| !entry.program.is_empty()));
        out.strange_option |= entries.iter().any(|entry| !is_known(&entry.kind));

        let quota: u64 = sources.quota.trim().parse().unwrap_or(0);
        let (first, second) = sources.stored.unwrap_or_default();
        let says = [
            quota != 0,
            first != 0 || second != 0,
            sources.categories.contains(&crate::play_rules::HAS_CLOUD),
        ];
        if says.contains(&true) {
            out.with_cloud += 1;
            out.cloud_agrees += u32::from(!says.contains(&false));
            out.first_is_total += u32::from(quota != 0 && first == quota);
            out.second_is_total += u32::from(quota != 0 && second == quota);
            let state = steam.valve.last_state(app);
            out.strange_state |= !(0..=8).contains(&state);
            out.synced_here += u32::from(matches!(state, 2 | 4..=7));
        }
        let root = |root: &str| ROOTS.contains(&root.to_ascii_lowercase().as_str());
        out.strange_root |= sources.saves.iter().any(|(name, _)| !root(name));
        for n in 0..MAX_SAVES {
            let key = CString::new(format!("ufs/rootoverrides/{n}/root")).unwrap_or_default();
            out.root_overrides |= !steam.known.text(app, &key)?.is_empty();
        }

        let begun = Instant::now();
        let mut scan = None;
        while look(steam, app, &mut scan)? == Scanned::NotYet {}
        out.longest = out.longest.max(begun.elapsed());
        Ok(())
    }
}

/// Goes on with the look at the files of `app`, or begins it.
fn look(steam: Steam, app: u32, scan: &mut Option<(u32, Scan)>) -> Result<Scanned, CoreError> {
    if scan.as_ref().is_none_or(|(of, _)| *of != app) {
        *scan = steam
            .known
            .install_dir(app)?
            .map(|dir| (app, Scan::new(dir.as_ref())));
    }
    Ok(match scan {
        Some((_, scan)) => scan.go(steam.disk, Instant::now() + SLICE),
        // The rule about folders speaks of it.
        None => Scanned::Clean,
    })
}

fn entries(steam: Steam, app: u32) -> Result<Option<Vec<Entry>>, CoreError> {
    let Some(numbers) = steam.valve.options(app)? else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for number in numbers {
        let text = |name: &str| {
            let key = CString::new(format!("config/launch/{number}/{name}")).unwrap_or_default();
            steam.known.text(app, &key)
        };
        entries.push(Entry {
            number,
            kind: text("type")?,
            text: text("description")?,
            program: text("executable")?,
        });
    }
    Ok(Some(entries))
}

#[cfg(test)]
pub(crate) mod tests;
