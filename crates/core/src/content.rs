//! Downloads and installed files.
//!
//! These methods change what is on the disk, so a name alone is not enough: a method that kept its
//! name but takes other parameters must be noticed before the first call. Every wrapper writes two
//! numbers of its own around its arguments. As far as we know they belong to one form of the
//! method, so we look for both of them.

use crate::guard::{self, Ask, No, Now, Target};
use crate::library::{Buffer, Library};
use crate::pe::Image;
use crate::real::{function, Obj};
use crate::{wide, CoreError};
use hushwisp_ipc::{
    Act, Folder, Part, Reach, Trust, Why, INSTALLED, INSTALL_KNOWN, LIMIT_OF_STEAM, PARTLY,
    UPDATE_NEEDED,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use windows_sys::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_NOT_SUPPORTED};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

// What a live test has shown to work (docs/phase3/REPORT.md). While one of these is false, the real
// core refuses the orders that need it. The mock does not care.
/// The core names the licence agreement of an app that has one.
const PROVEN_LICENCE: bool = true;
/// Install, update, verify, and the speed limit.
const PROVEN_DOWNLOAD: bool = true;
/// An uninstall leaves the files that do not belong to the game.
const PROVEN_UNINSTALL: bool = true;

/// The three above.
#[derive(Clone, Copy)]
struct Gates {
    licence: bool,
    download: bool,
    uninstall: bool,
}

/// The only apps that a live test may install. Both are free and belong to no library of games.
#[cfg(feature = "attended")]
pub(crate) const TEST_APPS: [u32; 2] = [1007, 480];

/// How far a job of the core has come. No `Debug`: a size can tell which game it is.
#[derive(Clone, Copy, PartialEq)]
pub struct Progress {
    pub part: Part,
    /// Bytes.
    pub done: u64,
    pub total: u64,
    /// Number of Valve's error list.
    pub error: u8,
}

/// What can be done with an app, and why not more. No `Debug`: it holds a path.
#[derive(Clone, PartialEq)]
pub struct Facts {
    /// Bits of the install state.
    pub state: u32,
    pub why: Why,
    /// `CAN_*` of `hushwisp-ipc`.
    pub can: u8,
    pub needed: u64,
    pub on_disk: u64,
    /// Complete, or empty if unknown.
    pub path: String,
}

impl Facts {
    pub(crate) fn unsupported(state: u32) -> Self {
        Facts {
            state,
            why: Why::Unsupported,
            can: 0,
            needed: 0,
            on_disk: 0,
            path: String::new(),
        }
    }
}

/// The number is an app, or kbit/s for `Limit`.
#[derive(Clone, Copy, PartialEq)]
pub enum Order {
    Install {
        app: u32,
        folder: u16,
    },
    /// Update, or go on with what was begun.
    Go(u32),
    Verify(u32),
    Uninstall(u32),
    Limit(u32),
}

/// `Sent` only says that the core has taken it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Sent,
    /// With a number of Valve's error list, or 0.
    No(Why, u8),
}

/// A method of an interface and how to recognise its form.
pub(crate) struct Method {
    pub name: &'static str,
    /// The numbers that its wrapper writes before and after the arguments.
    pub marks: [u32; 2],
    /// Size of the structure that it fills, if there is one.
    pub size: Option<u32>,
}

pub(crate) const fn of(name: &'static str, before: u32, after: u32) -> Method {
    Method {
        name,
        marks: [before, after],
        size: None,
    }
}

const fn filling(name: &'static str, before: u32, after: u32, size: u32) -> Method {
    Method {
        name,
        marks: [before, after],
        size: Some(size),
    }
}

/// All that can only stop something or ask for it.
pub(crate) const HOLD: [Method; 2] = [
    of("SetDownloadingEnabled", 0xC5C0_57CD, 0xC803_F66F),
    of("GetDownloadingAppID", 0xAE86_F2E8, 0xB0CC_4A91),
];
type SetDownloadingEnabled = unsafe extern "system" fn(Obj, u8) -> u8;
type GetDownloadingAppId = unsafe extern "system" fn(Obj) -> u32;

// Sizes of two structures, in bytes.
const UPDATE_INFO: u32 = 0xF8;
const DOWNLOAD_STATS: u32 = 0x21C;

/// `Reach::Change` needs these as well.
pub(crate) const CHANGE: [Method; 13] = [
    of("InstallApp", 0xDD9A_F16D, 0xDFC0_8995),
    of("ChangeAppDownloadQueuePlacement", 0x9BD9_43AA, 0x9E23_C668),
    of("StartValidatingApp", 0x5078_03D3, 0x52A7_7423),
    of("UninstallApp", 0x4505_E2C8, 0x4731_2407),
    of("SetDownloadThrottleRateKbps", 0x7BDD_20A3, 0x7E39_D9AB),
    of("GetDownloadThrottleRateKbps", 0x1F58_5F34, 0x21B5_573D),
    filling("GetUpdateInfo", 0x27B7_A56B, 0x29EB_83CD, UPDATE_INFO),
    filling("GetDownloadStats", 0x5AF3_472C, 0x5D37_E1D2, DOWNLOAD_STATS),
    of("GetAppContentInfo", 0xF3C5_DFD0, 0xF5E6_8BE4),
    of("GetAppInstallDir", 0x369A_58D4, 0x38C4_DD10),
    of("GetNumLibraryFolders", 0xAB50_EB23, 0xADA5_C40B),
    of("GetLibraryFolderPath", 0xF27C_5D44, 0xF4D2_7131),
    of("BIsLibraryFolderMounted", 0xE13F_518F, 0xE396_DF82),
];

type InstallApp = unsafe extern "system" fn(Obj, u32, i32, u8) -> i32;
type PlaceApp = unsafe extern "system" fn(Obj, u32, i32) -> u8;
type StartValidating = unsafe extern "system" fn(Obj, u32) -> u8;
type UninstallApp = unsafe extern "system" fn(Obj, u32) -> i32;
type SetThrottle = unsafe extern "system" fn(Obj, i32, u8) -> u8;
type GetThrottle = unsafe extern "system" fn(Obj, u8) -> i32;
type GetUpdateInfo = unsafe extern "system" fn(Obj, u32, *mut u64) -> u8;
type GetDownloadStats = unsafe extern "system" fn(Obj, *mut u32) -> u8;
type GetContentInfo =
    unsafe extern "system" fn(Obj, u32, u8, *mut u32, *mut u32, *mut u64, *mut u64) -> i32;
type GetInstallDir = unsafe extern "system" fn(Obj, u32, *mut u8, i32) -> i32;
type GetFolderCount = unsafe extern "system" fn(Obj) -> i32;
type GetFolderPath = unsafe extern "system" fn(Obj, i32, *mut u8, i32) -> i32;
type IsMounted = unsafe extern "system" fn(Obj, i32) -> u8;

/// The methods of `CHANGE`, in that order.
struct Calls {
    install: InstallApp,
    place: PlaceApp,
    verify: StartValidating,
    uninstall: UninstallApp,
    set_throttle: SetThrottle,
    get_throttle: GetThrottle,
    update_info: GetUpdateInfo,
    stats: GetDownloadStats,
    content_info: GetContentInfo,
    install_dir: GetInstallDir,
    folder_count: GetFolderCount,
    folder_path: GetFolderPath,
    is_mounted: IsMounted,
}

/// In front of the queue.
const FIRST: i32 = 1;
/// Of a speed limit: not stored.
const THIS_SESSION: u8 = 1;
/// The largest one that the core takes.
const MAX_THROTTLE: i32 = 100_000_000;
/// Size that we tell the core for a path.
const MAX_PATH: i32 = 1024;
/// Sizes and progress from here on are nonsense.
const TOO_BIG: u64 = 1 << 53;
/// Valve's list of update errors ends here.
const LAST_ERROR: u32 = 57;
/// Indexes of library folders from here on are nonsense.
const MAX_FOLDER_INDEX: i32 = 1024;
/// What a message to the window can hold.
const MAX_FOLDERS: usize = 26;

/// How much of a wrapper is searched. Today everything lies within the first 0x160 bytes.
const SEARCHED: usize = 1024;

impl Method {
    /// Its address, if the code there has the form that we know.
    ///
    /// # Safety
    /// `methods` must come from `image`.
    pub unsafe fn find(&self, image: &Image, methods: &HashMap<String, usize>) -> Option<usize> {
        let start = *methods.get(self.name)?;
        let has = |bytes: &[u8]| image.code_contains(start, SEARCHED, bytes);
        let marked = self.marks.iter().all(|mark| has(&mark.to_le_bytes()));
        // `mov r8d, size`
        let sized = self.size.is_none_or(|size| {
            let [a, b, c, d] = size.to_le_bytes();
            has(&[0x41, 0xB8, a, b, c, d])
        });
        (marked && sized).then_some(start)
    }
}

pub(crate) struct Content {
    manager: Obj,
    brake: Option<(SetDownloadingEnabled, GetDownloadingAppId)>,
    /// Only with `Reach::Change`.
    calls: Option<Calls>,
    /// Steam's folder.
    steam: PathBuf,
    /// The speed limit that is set in Steam, once it was needed.
    stored_limit: Cell<Option<i32>>,
    gates: Gates,
    #[cfg(feature = "attended")]
    test: Cell<Test>,
}

/// Whether this is a run that tests orders for real.
#[cfg(feature = "attended")]
#[derive(Clone, Copy, PartialEq)]
enum Test {
    No,
    /// Yes, but no app was chosen.
    Nothing,
    /// Only this app, and whether one of our tests has installed it.
    Only(u32, bool),
}

impl Content {
    /// `methods` are those of `manager`, `steam` is the folder of Steam.
    ///
    /// # Safety
    /// As for `Library::new`.
    pub unsafe fn new(
        image: &Image,
        manager: Obj,
        methods: &HashMap<String, usize>,
        trust: Trust,
        steam: &Path,
    ) -> Self {
        let [set, get] = HOLD.map(|method| method.find(image, methods));
        let brake = set
            .zip(get)
            .map(|(set, get)| (function(set), function(get)));
        let found = CHANGE.map(|method| method.find(image, methods).unwrap_or(0));
        let complete = brake.is_some() && trust == Trust::Tested && !found.contains(&0);
        let [install, place, verify, uninstall, set_throttle, get_throttle, update_info, stats, content_info, install_dir, folder_count, folder_path, is_mounted] =
            found;
        // Not `then_some`: a null function pointer must not even exist.
        let calls = complete.then(|| Calls {
            install: function(install),
            place: function(place),
            verify: function(verify),
            uninstall: function(uninstall),
            set_throttle: function(set_throttle),
            get_throttle: function(get_throttle),
            update_info: function(update_info),
            stats: function(stats),
            content_info: function(content_info),
            install_dir: function(install_dir),
            folder_count: function(folder_count),
            folder_path: function(folder_path),
            is_mounted: function(is_mounted),
        });
        Self {
            manager,
            brake,
            calls,
            steam: steam.to_owned(),
            stored_limit: Cell::new(None),
            gates: Gates {
                licence: PROVEN_LICENCE,
                download: PROVEN_DOWNLOAD,
                uninstall: PROVEN_UNINSTALL,
            },
            #[cfg(feature = "attended")]
            test: Cell::new(Test::No),
        }
    }

    pub fn reach(&self) -> Reach {
        match (&self.brake, &self.calls) {
            (_, Some(_)) => Reach::Change,
            (Some(_), None) => Reach::Hold,
            (None, None) => Reach::None,
        }
    }

    /// Switches downloads off. We never switch them on this way: that would also lift the block
    /// while a game runs.
    ///
    /// # Safety
    /// On the thread that owns the core, while its user exists.
    pub unsafe fn hold(&self) -> Result<(), CoreError> {
        let (set, _) = self.brake.ok_or(unsupported())?;
        // The core never refuses a 0, so "no" means that the call did not get through.
        if set(self.manager, 0) == 0 {
            return Err(CoreError::Os {
                op: "hold",
                code: ERROR_GEN_FAILURE,
            });
        }
        Ok(())
    }

    /// The app whose update job is alive, or 0. After `hold` it stays until that job has ended.
    ///
    /// # Safety
    /// As for `hold`.
    pub unsafe fn downloading(&self) -> Result<u32, CoreError> {
        let (_, get) = self.brake.ok_or(unsupported())?;
        Ok(get(self.manager))
    }

    /// # Safety
    /// As for `hold`.
    pub unsafe fn progress(&self, app: u32, act: Act) -> Result<Option<Progress>, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(None);
        };
        let mut info = Buffer::<u64>::new(UPDATE_INFO as usize / 8);
        let known = (calls.update_info)(self.manager, app, info.as_mut_ptr()) != 0;
        let info = info.checked()?;
        Ok(if known { progress(info, act) } else { None })
    }

    /// Bytes per second.
    ///
    /// # Safety
    /// As for `hold`.
    pub unsafe fn rate(&self) -> Result<u32, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(0);
        };
        let mut stats = Buffer::<u32>::new(DOWNLOAD_STATS as usize / 4);
        let known = (calls.stats)(self.manager, stats.as_mut_ptr()) != 0;
        // Nothing else in there is our business: it can name another PC and its user.
        let rate = stats.checked()?[1];
        Ok(if known { rate } else { 0 })
    }

    /// # Safety
    /// As for `hold`.
    pub unsafe fn folders(&self) -> Result<Vec<Folder>, CoreError> {
        let mut folders = Vec::new();
        let Some(calls) = &self.calls else {
            return Ok(folders);
        };
        let count = (calls.folder_count)(self.manager);
        if !(0..=MAX_FOLDER_INDEX).contains(&count) {
            return Ok(folders);
        }
        for index in 0..count {
            // There are holes where a folder was removed.
            let (_, Some(path)) = self.folder_path(calls, index)? else {
                continue;
            };
            let space = match (calls.is_mounted)(self.manager, index) {
                0 => None,
                _ => space(&path),
            };
            let (free, total) = space.unwrap_or((0, 0));
            folders.push(Folder {
                index: index as u16,
                usable: space.is_some(),
                free,
                total,
                path,
            });
        }
        folders.truncate(MAX_FOLDERS);
        Ok(folders)
    }

    /// Whether `folders` leaves out nothing but holes. A folder with a path that we cannot use may
    /// hold a game that matters.
    unsafe fn all_folders_known(&self) -> Result<bool, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(false);
        };
        let count = (calls.folder_count)(self.manager);
        if !(0..=MAX_FOLDER_INDEX).contains(&count) {
            return Ok(false);
        }
        let mut folders = 0;
        for index in 0..count {
            match self.folder_path(calls, index)? {
                (_, Some(_)) => folders += 1,
                (0, None) => {}
                _ => return Ok(false),
            }
        }
        Ok(folders <= MAX_FOLDERS)
    }

    /// Also what the core returned: 0 for a hole.
    unsafe fn folder_path(
        &self,
        calls: &Calls,
        index: i32,
    ) -> Result<(i32, Option<String>), CoreError> {
        let mut text = Buffer::<u8>::new(MAX_PATH as usize);
        let len = (calls.folder_path)(self.manager, index, text.as_mut_ptr(), MAX_PATH);
        let path = path(text.checked()?, (1..MAX_PATH).contains(&len))?;
        Ok((len, path))
    }

    /// # Safety
    /// As for `hold`.
    pub unsafe fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(None);
        };
        let mut text = Buffer::<u8>::new(MAX_PATH as usize);
        // This one counts the zero at the end.
        let len = (calls.install_dir)(self.manager, app, text.as_mut_ptr(), MAX_PATH);
        path(text.checked()?, (1..=MAX_PATH).contains(&len))
    }

    /// Of the installed app or for a new install.
    unsafe fn content_info(&self, app: u32, installed: bool) -> Result<Info, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(Info {
                folder: -1,
                build: 0,
                bytes: 0,
            });
        };
        let mut build = Buffer::<u32>::new(1);
        let mut time = Buffer::<u32>::new(1);
        let mut total = Buffer::<u64>::new(1);
        // Bytes that `total` contains already.
        let mut part = Buffer::<u64>::new(1);
        let folder = (calls.content_info)(
            self.manager,
            app,
            installed.into(),
            build.as_mut_ptr(),
            time.as_mut_ptr(),
            total.as_mut_ptr(),
            part.as_mut_ptr(),
        );
        let build = build.checked()?[0];
        time.checked()?;
        part.checked()?;
        let total = total.checked()?[0];
        Ok(Info {
            folder,
            build,
            bytes: if total < TOO_BIG { total } else { 0 },
        })
    }

    /// Whether this build of ours may do `act` with an app in this state.
    fn is_open(&self, app: u32, act: Act, state: u32) -> bool {
        #[cfg(feature = "attended")]
        if self.test.get() != Test::No {
            // For the speed limit, `app` is 0.
            return match self.test.get() {
                Test::Only(only, ours) if app == only => ours || act != Act::Uninstall,
                Test::Only(..) => act == Act::Limit,
                _ => false,
            };
        }
        let _ = app;
        self.gates.allow(act, state)
    }

    #[cfg(test)]
    pub fn set_gates(&mut self, open: bool) {
        self.gates = Gates {
            licence: open,
            download: open,
            uninstall: open,
        };
    }

    /// From now on everything is refused but orders for `app`, and those do not need the gates.
    /// The caller has checked that it is a test app. It can only be uninstalled if one of our
    /// tests has installed it: an earlier one, as `ours` says, or this one.
    #[cfg(feature = "attended")]
    pub fn test_only(&self, app: Option<u32>, ours: bool) {
        self.test
            .set(app.map_or(Test::Nothing, |app| Test::Only(app, ours)));
    }

    /// # Safety
    /// As for `hold`.
    pub unsafe fn facts(
        &self,
        app: u32,
        now: Now,
        library: &Library,
        accepted: Accepted,
    ) -> Result<Facts, CoreError> {
        let ask = Live {
            content: self,
            library,
            accepted,
        };
        guard::facts(app, now, &ask, &|act, state| self.is_open(app, act, state))
    }

    /// The checks for an uninstall, without the search for damage.
    ///
    /// # Safety
    /// As for `hold`.
    pub unsafe fn may_remove(&self, app: u32, library: &Library) -> Result<bool, CoreError> {
        let ask = Live {
            content: self,
            library,
            accepted: &|_| Ok(false),
        };
        guard::may_uninstall(app, &ask)
    }

    /// Makes all checks and then the one call.
    ///
    /// # Safety
    /// As for `hold`.
    pub unsafe fn order(
        &self,
        order: &Order,
        now: Now,
        library: &Library,
        accepted: Accepted,
    ) -> Result<Answer, CoreError> {
        let Some(calls) = &self.calls else {
            return Ok(Answer::No(Why::Unsupported, 0));
        };
        let ask = Live {
            content: self,
            library,
            accepted,
        };
        let (app, act) = order.target();
        // Without a state the strictest gate counts.
        let state = library.install_state(app).unwrap_or(0);
        if !self.is_open(app, act, state) {
            return Ok(Answer::No(Why::Unsupported, 0));
        }
        match guard::check(order, now, &ask) {
            Ok(()) => {}
            Err(No::Why(why)) => return Ok(Answer::No(why, 0)),
            Err(No::Core(error)) => return Err(error),
        }
        let manager = self.manager;
        let yes = |ok: u8| if ok == 0 { REFUSED } else { Answer::Sent };
        Ok(match *order {
            // The last one would ask for a verify, not for an install.
            Order::Install { app, folder } => {
                let answer = result((calls.install)(manager, app, folder.into(), 0));
                #[cfg(feature = "attended")]
                if answer == Answer::Sent && self.test.get() != Test::No {
                    self.test_only(Some(app), true);
                }
                answer
            }
            Order::Go(app) => yes((calls.place)(manager, app, FIRST)),
            Order::Verify(app) => yes((calls.verify)(manager, app)),
            Order::Uninstall(app) => result((calls.uninstall)(manager, app)),
            Order::Limit(kbps) => {
                let stored = self.limit_of_steam(calls);
                let kbps = match kbps {
                    LIMIT_OF_STEAM => stored,
                    kbps => kbps as i32,
                };
                yes((calls.set_throttle)(manager, kbps, THIS_SESSION))
            }
        })
    }

    /// Read before our first own limit, and then never again.
    unsafe fn limit_of_steam(&self, calls: &Calls) -> i32 {
        let stored = match self.stored_limit.get() {
            Some(stored) => stored,
            None => (calls.get_throttle)(self.manager, 0),
        };
        self.stored_limit.set(Some(stored));
        stored.clamp(0, MAX_THROTTLE)
    }

    /// The speed limit that is set in Steam, asked anew.
    ///
    /// # Safety
    /// As for `hold`.
    #[cfg(feature = "attended")]
    pub unsafe fn stored_limit(&self) -> Option<i32> {
        let calls = self.calls.as_ref()?;
        Some((calls.get_throttle)(self.manager, 0))
    }
}

impl Gates {
    fn allow(self, act: Act, state: u32) -> bool {
        match act {
            Act::Install => self.licence && self.download,
            Act::Update if state & STATE_INSTALLED == 0 => self.licence && self.download,
            Act::Update | Act::Verify | Act::Limit => self.download,
            Act::Uninstall => self.uninstall,
            Act::Remove | Act::First | Act::Pause | Act::Resume => false,
        }
    }
}

impl Order {
    /// The app is 0 for a speed limit.
    pub(crate) fn target(&self) -> (u32, Act) {
        match *self {
            Order::Install { app, .. } => (app, Act::Install),
            Order::Go(app) => (app, Act::Update),
            Order::Verify(app) => (app, Act::Verify),
            Order::Uninstall(app) => (app, Act::Uninstall),
            Order::Limit(_) => (0, Act::Limit),
        }
    }
}

/// The core said no, without a reason.
const REFUSED: Answer = Answer::No(Why::Steam, 0);

fn result(code: i32) -> Answer {
    match code {
        0 => Answer::Sent,
        // A number outside the list is still a no.
        _ => Answer::No(Why::Steam, u8::try_from(code).unwrap_or(u8::MAX)),
    }
}

/// From `GetAppContentInfo`.
struct Info {
    /// Index of the library folder, or -1.
    folder: i32,
    build: u32,
    bytes: u64,
}

/// From the structure of `GetUpdateInfo`. `None` if the numbers cannot be true.
fn progress(info: &[u64], act: Act) -> Option<Progress> {
    let error = u32::try_from(info[0x38 / 8] >> 32).ok()?;
    let step = |i: usize| {
        let at = (0x50 + 0x18 * i) / 8;
        let (done, total) = (info[at], info[at + 1]);
        (done <= total && total < TOO_BIG).then_some((done, total))
    };
    let (part, (done, total)) = match act {
        Act::Verify => (Part::Check, step(0)?),
        Act::Install | Act::Update => {
            let (download, finish) = (step(2)?, step(3)?);
            // Before the core knows what to do, both are empty.
            let over = download.0 == download.1 && (download.1 != 0 || finish.1 != 0);
            match over {
                true => (Part::Finish, finish),
                false => (Part::Download, download),
            }
        }
        Act::Uninstall => (Part::Remove, (0, 0)),
        _ => return None,
    };
    let error = u8::try_from(error).ok().filter(|_| error <= LAST_ERROR)?;
    Some(Progress {
        part,
        done,
        total,
        error,
    })
}

/// A path from a zeroed buffer, if the core says that it has written one.
fn path(text: &[u8], written: bool) -> Result<Option<String>, CoreError> {
    let end = text.iter().position(|&c| c == 0).filter(|_| written);
    let text = end.and_then(|end| std::str::from_utf8(&text[..end]).ok());
    Ok(text.filter(|text| is_full_path(text)).map(str::to_owned))
}

fn is_full_path(text: &str) -> bool {
    let path = Path::new(text);
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

/// Bytes that the user can still write, and all bytes.
fn space(path: &str) -> Option<(u64, u64)> {
    let (mut free, mut total) = (0, 0);
    // SAFETY: zero-terminated path and two live numbers.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(path).as_ptr(),
            &mut free,
            &mut total,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some((free, total))
}

/// The answers of the real core. Exists only inside the calls of `Content`, whose callers promise
/// what the methods below need: the right thread and a core that still has its user.
pub(crate) struct Live<'a> {
    content: &'a Content,
    library: &'a Library,
    accepted: Accepted<'a>,
}

/// Whether all licences of an app are accepted. Only asked if it has one.
pub(crate) type Accepted<'a> = &'a dyn Fn(u32) -> Result<bool, CoreError>;

impl<'a> Live<'a> {
    /// # Safety
    /// As for `Content::hold`, as long as the result is used.
    #[cfg(feature = "attended")]
    pub unsafe fn new(content: &'a Content, library: &'a Library) -> Self {
        // A live test takes no app with a licence, accepted or not.
        Self {
            content,
            library,
            accepted: &|_| Ok(false),
        }
    }

    #[cfg(feature = "attended")]
    pub fn steam(&self) -> &Path {
        &self.content.steam
    }

    /// The library folder that the core names for an installed app.
    #[cfg(feature = "attended")]
    pub fn library_of(&self, app: u32) -> Result<Option<Folder>, CoreError> {
        // SAFETY: see the type.
        let index = unsafe { self.content.content_info(app, true) }?.folder;
        let folders = self.folders()?;
        Ok(folders.into_iter().find(|f| i32::from(f.index) == index))
    }

    /// Whether the app has DLC, and whether one of them has a licence agreement, owned or not. Both
    /// are also true if this build cannot say.
    #[cfg(feature = "attended")]
    pub fn dlc(&self, app: u32) -> Result<(bool, bool), CoreError> {
        // SAFETY: see the type.
        unsafe {
            let Some(dlc) = self.library.dlc(app)? else {
                return Ok((true, true));
            };
            let mut licence = false;
            for &dlc in &dlc {
                licence = licence || self.library.has_licence(dlc)?;
            }
            Ok((!dlc.is_empty(), licence))
        }
    }

    /// Without its DLC.
    #[cfg(feature = "attended")]
    pub fn app_has_licence(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: see the type.
        unsafe { self.library.has_licence(app) }
    }

    /// The name of the folder that an install would get.
    #[cfg(feature = "attended")]
    pub fn folder_name(&self, app: u32) -> Result<String, CoreError> {
        // SAFETY: see the type.
        unsafe { self.library.folder_name(app) }
    }
}

impl Ask for Live<'_> {
    fn state(&self, app: u32) -> Result<Option<u32>, CoreError> {
        // SAFETY: see the type.
        Ok(unsafe { self.library.install_state(app) })
    }

    fn type_known(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: see the type.
        unsafe { self.library.type_known(app) }
    }

    fn has_licence(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: see the type.
        unsafe {
            Ok(self.library.has_licence(app)? && !(self.accepted)(app)?
                || self.library.dlc_has_licence(app)?)
        }
    }

    fn replaces(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: see the type.
        unsafe { self.library.replaces(app) }
    }

    fn taken(&self, app: u32, folder: &Folder) -> Result<bool, CoreError> {
        // SAFETY: see the type.
        let name = unsafe { self.library.folder_name(app) }?;
        Ok(guard::taken(&folder.path, &name, app))
    }

    fn folders(&self) -> Result<Vec<Folder>, CoreError> {
        // SAFETY: see the type.
        unsafe { self.content.folders() }
    }

    fn needed(&self, app: u32) -> Result<u64, CoreError> {
        // SAFETY: see the type.
        Ok(unsafe { self.content.content_info(app, false) }?.bytes)
    }

    fn on_disk(&self, app: u32) -> Result<u64, CoreError> {
        // SAFETY: see the type.
        Ok(unsafe { self.content.content_info(app, true) }?.bytes)
    }

    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError> {
        // SAFETY: see the type.
        unsafe { self.content.install_dir(app) }
    }

    fn removable(&self, app: u32, thorough: bool) -> Result<(), No> {
        // SAFETY: see the type.
        let info = unsafe { self.content.content_info(app, true) }?;
        let folders = self.folders()?;
        // SAFETY: see the type.
        let known = unsafe { self.content.all_folders_known() }?;
        let Some(dir) = self.install_dir(app)?.filter(|_| known) else {
            return Err(No::Why(Why::Folder));
        };
        let target = Target {
            app,
            folder: info.folder,
            dir: &dir,
            build: info.build,
        };
        let steam = &self.content.steam;
        let files = guard::removable(steam, &folders, &target).map_err(No::Why)?;
        if thorough && !files.undamaged(steam) {
            return Err(No::Why(Why::Files));
        }
        for source in files.sources {
            // 0 comes if the call fails. An app that the core does not know has 1, and the core
            // skips it.
            let state = self.state(source)?.unwrap_or(0);
            if state == 0 || state & STATE_SHARED != 0 {
                return Err(No::Why(Why::Shared));
            }
        }
        Ok(())
    }
}

pub(crate) fn unsupported() -> CoreError {
    CoreError::Os {
        op: "content",
        code: ERROR_NOT_SUPPORTED,
    }
}

// Bits of the install state.
pub(crate) const STATE_UNINSTALLED: u32 = 1;
pub(crate) const STATE_UPDATE: u32 = 2;
pub(crate) const STATE_INSTALLED: u32 = 4;
const STATE_OPTIONAL_UPDATE: u32 = 0x10;
/// Only other apps still need its files.
pub(crate) const STATE_SHARED: u32 = 0x40;
pub(crate) const STATE_RUNNING: u32 = 0x100;
pub(crate) const STATE_PAUSED: u32 = 0x200;
pub(crate) const STATE_STARTED: u32 = 0x400;
pub(crate) const STATE_UNINSTALLING: u32 = 0x800;
/// Something was begun and is not finished, if it is not installed.
pub(crate) const STATE_BEGUN: u32 = STATE_UPDATE | STATE_PAUSED | STATE_STARTED;
pub(crate) const STATE_NEEDS_WORK: u32 = STATE_BEGUN | STATE_OPTIONAL_UPDATE;

/// The flags of a row that come from the install state. The only place that reads them from it.
pub fn row_flags(state: u32) -> u8 {
    let mut flags = INSTALL_KNOWN;
    if state & STATE_INSTALLED != 0 {
        flags |= INSTALLED;
    } else if state & STATE_BEGUN != 0 {
        flags |= PARTLY;
    }
    if state & STATE_UPDATE != 0 {
        flags |= UPDATE_NEEDED;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_flags_of_every_kind_of_state() {
        for (state, want) in [
            (0, 0),
            (1, 0),
            (4, INSTALLED),
            (4 | 2, INSTALLED | UPDATE_NEEDED),
            (4 | 0x200, INSTALLED),
            (4 | 2 | 0x100 | 0x400, INSTALLED | UPDATE_NEEDED),
            (2, UPDATE_NEEDED | PARTLY),
            (0x200, PARTLY),
            (0x400, PARTLY),
            (1 | 2 | 0x400, UPDATE_NEEDED | PARTLY),
            // Neither installed nor begun.
            (0x10 | 0x40 | 0x100 | 0x800, 0),
        ] {
            assert_eq!(row_flags(state), INSTALL_KNOWN | want, "{state:#x}");
        }
    }

    #[test]
    fn which_gate_belongs_to_which_order() {
        let allowed = |licence, download, uninstall| {
            let gates = Gates {
                licence,
                download,
                uninstall,
            };
            [
                gates.allow(Act::Install, 0),
                gates.allow(Act::Update, 0x402),
                gates.allow(Act::Update, 6),
                gates.allow(Act::Verify, 4),
                gates.allow(Act::Limit, 0),
                gates.allow(Act::Uninstall, 4),
            ]
        };
        let (y, n) = (true, false);
        assert_eq!(allowed(n, n, n), [n; 6]);
        assert_eq!(allowed(y, n, n), [n; 6]);
        assert_eq!(allowed(n, y, n), [n, n, y, y, y, n]);
        assert_eq!(allowed(y, y, n), [y, y, y, y, y, n]);
        assert_eq!(allowed(n, n, y), [n, n, n, n, n, y]);
    }

    /// Done and total of the steps 0, 2 and 3, and the error.
    fn info(steps: [(u64, u64); 3], error: u32) -> Vec<u64> {
        let mut bytes = vec![0xEE; 0xF8];
        for (at, (done, total)) in [0x50, 0x80, 0x98].into_iter().zip(steps) {
            bytes[at..at + 8].copy_from_slice(&done.to_le_bytes());
            bytes[at + 8..at + 16].copy_from_slice(&total.to_le_bytes());
        }
        bytes[0x3C..0x40].copy_from_slice(&error.to_le_bytes());
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_le_bytes(*b))
            .collect()
    }

    #[test]
    fn progress_of_each_part() {
        let read = |act, steps, error| {
            progress(&info(steps, error), act).map(|p| (p.part, p.done, p.total, p.error))
        };
        let steps = [(1, 9), (3, 7), (2, 5)];
        let (check, load, end) = (Part::Check, Part::Download, Part::Finish);
        assert!(read(Act::Verify, steps, 0) == Some((check, 1, 9, 0)));
        for act in [Act::Install, Act::Update] {
            assert!(read(act, steps, 12) == Some((load, 3, 7, 12)));
            let over = [(1, 9), (7, 7), (2, 5)];
            assert!(read(act, over, 57) == Some((end, 2, 5, 57)));
            // Nothing to download, and nothing known yet.
            assert!(read(act, [(1, 9), (0, 0), (2, 5)], 0) == Some((end, 2, 5, 0)));
            assert!(read(act, [(1, 9), (0, 0), (0, 0)], 0) == Some((load, 0, 0, 0)));
        }
        assert!(read(Act::Uninstall, steps, 0) == Some((Part::Remove, 0, 0, 0)));
        assert!(read(Act::Pause, steps, 0).is_none());
    }

    #[test]
    fn numbers_that_cannot_be_true_are_no_progress() {
        let good = [(1, 9), (3, 7), (2, 5)];
        for (error, ok) in [(57, true), (58, false), (256, false), (u32::MAX, false)] {
            assert_eq!(progress(&info(good, error), Act::Update).is_some(), ok);
        }
        for bad in [(8, 7), (0, 1 << 53), (u64::MAX, u64::MAX)] {
            for (i, act) in [(0, Act::Verify), (1, Act::Update), (2, Act::Update)] {
                let mut steps = good;
                steps[i] = bad;
                assert!(progress(&info(steps, 0), act).is_none());
            }
        }
        let most = (1 << 53) - 1;
        let steps = [good[0], (0, most), good[2]];
        assert!(progress(&info(steps, 0), Act::Update).is_some_and(|p| p.total == most));
    }

    #[test]
    fn results_of_valves_methods() {
        assert_eq!(result(0), Answer::Sent);
        for (code, want) in [(5, 5), (57, 57), (255, 255), (256, 255), (-1, 255)] {
            assert_eq!(result(code), Answer::No(Why::Steam, want));
        }
    }

    #[test]
    fn only_whole_paths_count() {
        let read = |bytes: &[u8], written| path(bytes, written).ok().flatten();
        assert_eq!(read(b"D:\\S\0x\0", true).as_deref(), Some("D:\\S"));
        for bad in [
            &b"\0"[..],
            b"D:\\S",
            b"S\\T\0",
            b"\\S\0",
            b"D:S\0",
            b"D:\\S\\..\\T\0",
            b"D:\\\xFF\0",
        ] {
            assert_eq!(read(bad, true), None, "{bad:?}");
        }
        assert_eq!(read(b"D:\\S\0", false), None);
    }
}
