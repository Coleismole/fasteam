//! Valve's core: steamclient64.dll from the user's own Steam install, driven in this process.
//!
//! Every call goes through a slot or a name that was checked first. If anything looks different
//! from what we know, we refuse before calling it.

use crate::active_process::{read_value, ActiveProcess, Saved, Value, Witness};
use crate::config::GET_CONFIG_IFACE;
use crate::content::{self, Answer, Content, Facts, Order, Progress};
use crate::extras::{self, ExtraCore, Extras};
use crate::goals::GET_STATS_IFACE;
use crate::guard::Now;
use crate::library::{Library, APPS_CLASS, MANAGER_CLASS};
use crate::pe::Image;
use crate::play::{Calls, Play, PlayCore, PlayEvent, GET_STORAGE_IFACE, GET_UTILS_IFACE};
#[cfg(feature = "attended")]
use crate::probe::{self, Probe};
use crate::signature::{Held, Modules};
use crate::social::{Ask, Push, Reply, Social, Ticket};
#[cfg(feature = "attended")]
use crate::social::{SocialProbe, SocialTest};
use crate::social_wire::person;
use crate::stock::Stock;
use crate::{
    builds, last_error, AppRead, CloseReport, Core, CoreError, CoreEvent, InstallLock, Login,
    OpenError, Refusal, Site,
};
use hushwisp_ipc::{Act, Folder, FriendRow, Logon, Reach, Row, Shown, SocialReach, Trust};
use std::ffi::{c_char, c_void, CStr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::IntoRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED;
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH,
};
use windows_sys::Win32::System::Registry::REG_SZ;

mod play;

const DLL: &str = "steamclient64.dll";

pub(crate) type Obj = *mut c_void;
type Pipe = i32;
type User = i32;

// IClientEngine slots, from the public open-steamworks header: most carry no name of their own.
// On x64 `this` is simply the first argument.
const CREATE_GLOBAL_USER: usize = 2;
type CreateGlobalUser = unsafe extern "system" fn(Obj, *mut Pipe) -> User;
const RELEASE_PIPE: usize = 1;
type ReleasePipe = unsafe extern "system" fn(Obj, Pipe) -> u8;
const RELEASE_USER: usize = 6;
type ReleaseUser = unsafe extern "system" fn(Obj, Pipe, User);
const GET_USER_IFACE: usize = 8;
const GET_APPS_IFACE: usize = 17;
const GET_MANAGER_IFACE: usize = 43;
/// The form of these three and of all others but the one for `GET_UTILS_IFACE`.
type GetIface = unsafe extern "system" fn(Obj, User, Pipe) -> Obj;
type GetUtilsIface = unsafe extern "system" fn(Obj, Pipe) -> Obj;
const RUN_FRAME: usize = 19;
type RunFrame = unsafe extern "system" fn(Obj);
const SHUTDOWN: usize = 49;
type Shutdown = unsafe extern "system" fn(Obj) -> u8;

const ENGINE_VERSION: &CStr = c"CLIENTENGINE_INTERFACE_VERSION005";
const ENGINE_CLASS: &str = "CSteamClient";
const ENGINE_SLOTS: usize = 84;
/// Engine methods that do name themselves. They bracket the fixed slots above.
const ANCHORS: [(usize, &str); 5] = [
    (2, "CSteamClient::CreateGlobalUser"),
    (19, "CSteamClient::RunFrame"),
    (32, "IsOverlayEnabled"),
    (45, "BOverlayNeedsPresent"),
    (48, "CSteamClient::FlushBeforeValidate"),
];

// Methods of IClientUser, found by name.
const USER_CLASS: &str = "IClientUserMap";
/// Without these we do not run the core at all.
const NEEDED: [&str; 3] = ["GetLogonState", "LogOff", "NumGamesRunning"];
type GetLogonState = unsafe extern "system" fn(Obj) -> i32;
type LogOff = unsafe extern "system" fn(Obj);
type NumGamesRunning = unsafe extern "system" fn(Obj) -> i32;
/// Without these there is no sign-in.
const SIGN_IN: [&str; 2] = ["SetLoginToken", "LogOn"];
/// Token first, then account.
type SetLoginToken = unsafe extern "system" fn(Obj, *const c_char, *const c_char);
type LogOn = unsafe extern "system" fn(Obj, u64) -> i32;

// Exports.
type CreateInterface = unsafe extern "C" fn(*const c_char, *mut i32) -> Obj;
type GetCallback = unsafe extern "C" fn(Pipe, *mut CallbackMsg) -> u8;
type FreeCallback = unsafe extern "C" fn(Pipe);

#[repr(C)]
struct CallbackMsg {
    user: User,
    id: i32,
    data: *const u8,
    len: i32,
}

pub(crate) fn site() -> Result<Site, CoreError> {
    let path = read_value("Software\\Valve\\Steam", "SteamPath")?;
    site_at(path)
}

fn site_at(steam_path: Option<Value>) -> Result<Site, CoreError> {
    let dir = steam_path
        .and_then(folder)
        .filter(|dir| dir.join(DLL).is_file())
        .ok_or(CoreError::NoInstall)?;
    // The same folder can be written in many ways, but it must give one mutex.
    let canonical = std::fs::canonicalize(&dir).map_err(|_| CoreError::NoInstall)?;
    let id = fnv1a(canonical.to_string_lossy().to_lowercase().as_bytes());
    Ok(Site {
        dir: Some(dir),
        lock: format!("Global\\hushwisp-core-{id:016x}"),
        key: ActiveProcess::new("Software\\Valve\\Steam\\ActiveProcess".to_owned()),
        stock: Stock {
            main: "steam.exe".to_owned(),
            helper: Some("steamwebhelper.exe".to_owned()),
        },
    })
}

/// SteamPath is stored with forward slashes.
fn folder(value: Value) -> Option<PathBuf> {
    if value.kind != REG_SZ {
        return None;
    }
    let text: Vec<u16> = value
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&c| c != 0)
        .collect();
    let dir = PathBuf::from(String::from_utf16(&text).ok()?.replace('/', "\\"));
    // The loader needs an absolute path, or it would search for the DLL.
    dir.is_absolute().then_some(dir)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}

pub(crate) fn open(site: &Site, dir: &Path) -> Result<Box<dyn Core>, OpenError> {
    let clean = |error| OpenError {
        error,
        dirty: false,
    };
    let dirty = |error| OpenError { error, dirty: true };

    let lock = InstallLock::take(&site.lock).map_err(clean)?;
    if site.stock.running().map_err(clean)? {
        return Err(clean(CoreError::StockRunning));
    }
    // Before anything of Valve's runs. The files stay locked until they are loaded.
    let held = Held::new(dir).map_err(clean)?;
    let signature_ms = held.took.as_millis() as u32;
    let saved = site.key.save().map_err(clean)?;
    silence_output().map_err(clean)?;
    // Not an environment variable: those would leak into programs that the core starts.
    std::env::set_current_dir(dir).map_err(|e| clean(io_error("steam_dir", &e)))?;

    let dll: Vec<u16> = dir.join(DLL).as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: zero-terminated absolute path. The DLL is never freed.
    let module = unsafe {
        LoadLibraryExW(
            dll.as_ptr(),
            std::ptr::null_mut(),
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    };
    if module.is_null() {
        return Err(dirty(last_error("load_core")));
    }
    let mut modules = Modules::new(dir);
    modules.loaded(held);
    let export = |name: &CStr| {
        // SAFETY: loaded module, zero-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|f| f as usize)
    };
    // SAFETY: the loader mapped the image, it stays mapped, and the exports are its own.
    let mut core = unsafe { Image::new(module) }
        .map_err(CoreError::Refused)
        .and_then(|image| unsafe { start(&image, &export, site, lock, saved, modules) })
        .map_err(dirty)?;
    core.signature_ms = signature_ms;
    Ok(Box::new(core))
}

fn io_error(op: &'static str, e: &std::io::Error) -> CoreError {
    CoreError::Os {
        op,
        code: e.raw_os_error().unwrap_or(0) as u32,
    }
}

/// The core prints the paths of launched games.
fn silence_output() -> Result<(), CoreError> {
    let nul = std::fs::OpenOptions::new()
        .write(true)
        .open("NUL")
        .map_err(|e| io_error("nul", &e))?;
    // Stays open for the rest of the process.
    let nul = nul.into_raw_handle();
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: a valid handle that is never closed.
        if unsafe { SetStdHandle(which, nul) } == 0 {
            return Err(last_error("nul"));
        }
    }
    Ok(())
}

/// Turns a checked address into a function pointer.
///
/// # Safety
/// `F` must be the function pointer type of the code at `address`.
pub(crate) unsafe fn function<F: Copy>(address: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    std::mem::transmute_copy(&address)
}

/// `CSteamClient`, after all checks.
struct Engine(Obj);

impl Engine {
    /// # Safety
    /// `slot` must be below `ENGINE_SLOTS`, and `F` must be the type of that method.
    unsafe fn method<F: Copy>(&self, slot: usize) -> F {
        let vtable = *(self.0 as *const *const usize);
        function(*vtable.add(slot))
    }
}

/// Everything between "the DLL is loaded" and "the core is ready".
///
/// # Safety
/// `image` must stay mapped for the rest of the process, or until the result is dropped. `export`
/// must return the addresses of its exports.
unsafe fn start(
    image: &Image,
    export: &dyn Fn(&CStr) -> Option<usize>,
    site: &Site,
    lock: InstallLock,
    saved: Saved,
    modules: Modules,
) -> Result<SteamCore, CoreError> {
    let refuse = CoreError::Refused;
    let export = |name| export(name).ok_or(refuse(Refusal::NoExport));

    // All exports first: a missing one should stop us before the core has a user.
    let create_interface: CreateInterface = function(export(c"CreateInterface")?);
    let get_callback: GetCallback = function(export(c"Steam_BGetCallback")?);
    let free_callback: FreeCallback = function(export(c"Steam_FreeLastCallback")?);

    let mut code = 0;
    let engine = create_interface(ENGINE_VERSION.as_ptr(), &mut code);
    if image.class_name(engine).as_deref() != Some(ENGINE_CLASS) {
        return Err(refuse(Refusal::EngineClass));
    }
    if image.slot_count(engine) != ENGINE_SLOTS {
        return Err(refuse(Refusal::EngineSlots));
    }
    if !ANCHORS
        .iter()
        .all(|(slot, name)| image.slot_mentions(engine, *slot, name))
    {
        return Err(refuse(Refusal::Anchor));
    }

    // Loading took a while. Last chance to leave without a trace.
    if site.stock.running()? {
        return Err(CoreError::StockRunning);
    }

    // From here on, dropping `session` shuts the core down again.
    let session = Session::create(Engine(engine), site, lock, saved)?;
    let interface = |slot| {
        let get: GetIface = session.engine.method(slot);
        get(engine, session.user, session.pipe)
    };
    let user = interface(GET_USER_IFACE);
    if image.class_name(user).as_deref() != Some(USER_CLASS) {
        return Err(refuse(Refusal::IfaceClass));
    }
    let methods = image.methods(user);
    let find = |name| methods.get(name).copied();
    let [Some(get_logon_state), Some(log_off), Some(num_games_running)] = NEEDED.map(find) else {
        return Err(refuse(Refusal::MethodMissing));
    };
    let [set_login_token, log_on] = SIGN_IN.map(find);
    let sign_in = set_login_token.zip(log_on);
    let apps = interface(GET_APPS_IFACE);
    let manager = interface(GET_MANAGER_IFACE);
    let manager_methods = image.methods_of(manager, MANAGER_CLASS);
    let trust = builds::trust(image.build());
    let social = Social::new(image, trust, &interface);
    // Of any other build we do not even know whether the slots still are what they were.
    #[cfg(feature = "attended")]
    let mut reader = None;
    let (calls, extras) = if trust == Trust::Tested {
        let apps_methods = image.methods_of(apps, APPS_CLASS);
        let of_apps = (apps, &apps_methods);
        let of_manager = (manager, &manager_methods);
        let get_utils: GetUtilsIface = session.engine.method(GET_UTILS_IFACE);
        let utils = get_utils(engine, session.pipe);
        let storage = interface(GET_STORAGE_IFACE);
        // Without their gate nothing uses these two, so a start does not depend on their getters.
        // The live test of that gate does need them.
        let ask = extras::Gates::PROVEN.read || cfg!(feature = "attended");
        let rest = [GET_CONFIG_IFACE, GET_STATS_IFACE].map(|slot| {
            if ask {
                interface(slot)
            } else {
                std::ptr::null_mut()
            }
        });
        let of_user = (user, &methods);
        #[cfg(feature = "attended")]
        {
            let gates = extras::Gates {
                read: true,
                accept: false,
                text: false,
            };
            reader = Extras::new(image, trust, of_apps, of_manager, rest, gates);
        }
        (
            Calls::new(image, trust, of_apps, of_manager, of_user, storage, utils),
            Extras::new(
                image,
                trust,
                of_apps,
                of_manager,
                rest,
                extras::Gates::PROVEN,
            ),
        )
    } else {
        (None, None)
    };
    #[cfg(feature = "attended")]
    let attended = Attended {
        reader,
        ..Attended::new(&methods, manager, &manager_methods)
    };
    Ok(SteamCore {
        run_frame: session.engine.method(RUN_FRAME),
        user,
        get_logon_state: function(get_logon_state),
        log_off: function(log_off),
        num_games_running: function(num_games_running),
        sign_in: sign_in.map(|(token, log_on)| (function(token), function(log_on))),
        library: Library::new(image, user, &methods, apps, manager, &manager_methods),
        content: Content::new(image, manager, &manager_methods, trust, modules.dir()),
        social,
        play: Play::new(),
        calls,
        extras,
        play_events: Vec::new(),
        modules,
        signature_ms: 0,
        #[cfg(feature = "attended")]
        attended,
        get_callback,
        free_callback,
        trust,
        logon: Logon::Out,
        logging_off: false,
        session,
    })
}

/// The global user and its pipe. Shuts the core down when dropped, so no error path can forget it.
struct Session {
    engine: Engine,
    user: User,
    pipe: Pipe,
    site: Site,
    saved: Saved,
    witness: Witness,
    closed: bool,
    /// Released after everything else.
    _lock: InstallLock,
}

impl Session {
    /// # Safety
    /// `engine` must have passed all checks.
    unsafe fn create(
        engine: Engine,
        site: &Site,
        lock: InstallLock,
        saved: Saved,
    ) -> Result<Self, CoreError> {
        let create: CreateGlobalUser = engine.method(CREATE_GLOBAL_USER);
        let mut pipe = 0;
        let user = create(engine.0, &mut pipe);
        let session = Self {
            engine,
            user,
            pipe,
            site: site.clone(),
            saved,
            witness: Witness::default(),
            closed: false,
            _lock: lock,
        };
        if user == 0 || pipe == 0 {
            return Err(CoreError::Refused(Refusal::NoUser));
        }
        Ok(session)
    }

    fn look(&mut self) {
        self.witness.look(&self.site.key);
    }

    fn close(&mut self) -> CloseReport {
        self.closed = true;
        // The core clears ActiveUser on its way out, even if another Steam owns it by now.
        self.look();
        let engine = &self.engine;
        // SAFETY: the engine passed all checks, and `closed` makes this run once.
        let (pipe_released, shut_down) = unsafe {
            if self.user != 0 {
                engine.method::<ReleaseUser>(RELEASE_USER)(engine.0, self.pipe, self.user);
            }
            let released = self.pipe != 0
                && engine.method::<ReleasePipe>(RELEASE_PIPE)(engine.0, self.pipe) != 0;
            (released, engine.method::<Shutdown>(SHUTDOWN)(engine.0) != 0)
        };
        let site = &self.site;
        let user_restored = site.key.repair(&self.witness, &self.saved, &site.stock);
        CloseReport {
            pipe_released,
            shut_down,
            user_restored,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.closed {
            self.close();
        }
    }
}

/// `!Send` because of the raw pointers.
pub(crate) struct SteamCore {
    session: Session,
    user: Obj,
    run_frame: RunFrame,
    get_logon_state: GetLogonState,
    log_off: LogOff,
    num_games_running: NumGamesRunning,
    sign_in: Option<(SetLoginToken, LogOn)>,
    library: Library,
    content: Content,
    social: Social,
    play: Play,
    /// `None` if this build cannot start games.
    calls: Option<Calls>,
    extras: Option<Extras>,
    /// Of the last step.
    play_events: Vec<PlayEvent>,
    modules: Modules,
    signature_ms: u32,
    #[cfg(feature = "attended")]
    attended: Attended,
    get_callback: GetCallback,
    free_callback: FreeCallback,
    trust: Trust,
    logon: Logon,
    /// From a log-off on, every step looks at `ActiveUser` first.
    logging_off: bool,
}

/// What only the live tests need.
#[cfg(feature = "attended")]
struct Attended {
    has_cached_credentials: Option<probe::HasCachedCredentials>,
    num_installed_apps: Option<probe::NumInstalledApps>,
    manager: Obj,
    tally: probe::Tally,
    content: probe::ContentTally,
    callbacks: Vec<(i32, i32)>,
    /// `extras` with the gate for reading open.
    reader: Option<Extras>,
    play: crate::PlayProbe,
}

#[cfg(feature = "attended")]
impl Attended {
    /// # Safety
    /// As for `Library::new`.
    unsafe fn new(
        user_methods: &std::collections::HashMap<String, usize>,
        manager: Obj,
        manager_methods: &std::collections::HashMap<String, usize>,
    ) -> Self {
        let [cached] = probe::USER_METHODS.map(|name| user_methods.get(name).copied());
        let [installed] = probe::MANAGER_METHODS.map(|name| manager_methods.get(name).copied());
        Self {
            has_cached_credentials: cached.map(|a| function(a)),
            num_installed_apps: installed.map(|a| function(a)),
            manager,
            tally: probe::Tally::default(),
            content: probe::ContentTally::default(),
            callbacks: Vec::new(),
            reader: None,
            play: Default::default(),
        }
    }
}

fn logon(state: i32) -> Logon {
    match state {
        0 => Logon::Out,
        4 => Logon::In,
        5 => Logon::Leaving,
        _ => Logon::Connecting,
    }
}

/// Something about licences, app data or installed apps has changed. The public sources disagree on
/// some of these numbers, so they are only a hint to read again, and no payload is looked at.
const LIBRARY_CHANGED: [i32; 6] = [1020094, 1020046, 1020070, 1280003, 1280006, 1280010];
/// The state of an app has changed: app, old state, new state, error.
const APP_STATE: i32 = 1270006;
/// Downloads began or ended: the first byte.
const TRANSFERS: i32 = 1270009;
/// A friend has changed: the SteamID at the start.
const FRIEND_CHANGED: i32 = 304;
/// The friends list has changed. Its layout is not settled, so it is not read.
const FRIENDS_CHANGED: i32 = 1010019;
/// The shared connection has a message.
const LINK_MESSAGE: i32 = 1160001;
/// Other news: three counts.
const NEWS_OF_THREE: i32 = 1020060;
/// Other news: a number that is not our business, and one count.
const NEWS_OF_ONE: i32 = 1020071;

impl CallbackMsg {
    /// The only parts of a payload that we ever read: the EResult at the start of 102 and 103,
    /// the byte behind it in 102, and what the constants above say.
    ///
    /// # Safety
    /// If `data` is not null, it must point to `len` readable bytes.
    unsafe fn event(&self) -> Option<CoreEvent> {
        let eresult = || {
            if self.data.is_null() || self.len < 4 {
                0 // k_EResultNone
            } else {
                // SAFETY: at least four bytes, by the contract above.
                unsafe { self.data.cast::<i32>().read_unaligned() }
            }
        };
        match self.id {
            101 => Some(CoreEvent::Connected),
            102 => Some(CoreEvent::ConnectFailed {
                result: eresult(),
                retrying: (!self.data.is_null() && self.len >= 5)
                    // SAFETY: at least five bytes, by the contract above.
                    .then(|| unsafe { *self.data.add(4) } != 0),
            }),
            103 => Some(CoreEvent::Disconnected(eresult())),
            APP_STATE if !self.data.is_null() && self.len == 16 => {
                // SAFETY: sixteen bytes, by the contract above.
                let [app, old, state, error] =
                    unsafe { self.data.cast::<[u32; 4]>().read_unaligned() };
                Some(CoreEvent::AppState {
                    app,
                    old,
                    state,
                    error,
                })
            }
            TRANSFERS if !self.data.is_null() && self.len == 144 => Some(CoreEvent::Transfers {
                // SAFETY: not empty, by the contract above.
                on: unsafe { *self.data } != 0,
            }),
            APP_STATE | TRANSFERS => Some(CoreEvent::Transfers { on: true }),
            id if LIBRARY_CHANGED.contains(&id) => Some(CoreEvent::LibraryChanged),
            FRIEND_CHANGED if !self.data.is_null() && self.len == 16 => {
                // SAFETY: sixteen bytes, by the contract above.
                person(unsafe { self.data.cast::<u64>().read_unaligned() })
                    .map(CoreEvent::FriendChanged)
            }
            FRIEND_CHANGED | FRIENDS_CHANGED => Some(CoreEvent::FriendsChanged),
            LINK_MESSAGE => Some(CoreEvent::LinkMessage),
            NEWS_OF_THREE if !self.data.is_null() && self.len == 12 => {
                // SAFETY: twelve bytes, by the contract above.
                let counts = unsafe { self.data.cast::<[u32; 3]>().read_unaligned() };
                (counts != [0; 3]).then_some(CoreEvent::News)
            }
            NEWS_OF_ONE if !self.data.is_null() && self.len == 8 => {
                // SAFETY: eight bytes, by the contract above.
                let [_, count] = unsafe { self.data.cast::<[u32; 2]>().read_unaligned() };
                (count != 0).then_some(CoreEvent::News)
            }
            _ => None,
        }
    }

    /// The same for games and saves. What is read of them is in `play::event`.
    ///
    /// # Safety
    /// As for `event`.
    unsafe fn play_event(&self) -> Option<PlayEvent> {
        let data = match usize::try_from(self.len) {
            Ok(len) if !self.data.is_null() => std::slice::from_raw_parts(self.data, len),
            _ => &[],
        };
        crate::play::event(self.id, data)
    }
}

impl SteamCore {
    fn signed_in(&self) -> bool {
        // SAFETY: as in `step`.
        logon(unsafe { (self.get_logon_state)(self.user) }) == Logon::In
    }

    /// Nothing goes out after the log-off has begun, also while the core still says `In`.
    fn may_talk(&self) -> bool {
        !self.logging_off && self.signed_in()
    }

    fn now(&self) -> Now {
        let signed_in = self.signed_in();
        // SAFETY: as in `step`.
        let games = unsafe { (self.num_games_running)(self.user) };
        Now {
            reach: self.content.reach(),
            signed_in,
            games: u32::try_from(games).ok(),
        }
    }
}

impl Core for SteamCore {
    fn trust(&self) -> Trust {
        self.trust
    }

    fn signature_ms(&self) -> Option<u32> {
        Some(self.signature_ms)
    }

    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
        if self.logging_off {
            // Before the frame, because the core may clear the value inside it.
            self.session.look();
        }
        self.play_events.clear();
        let pipe = self.session.pipe;
        // SAFETY: pointers checked in `start`, used on the thread that created them.
        let state = unsafe {
            (self.run_frame)(self.session.engine.0);
            loop {
                let mut msg = CallbackMsg {
                    user: 0,
                    id: 0,
                    data: std::ptr::null(),
                    len: 0,
                };
                if (self.get_callback)(pipe, &mut msg) == 0 {
                    break;
                }
                // The payload is gone after the free, so read it first.
                let event = msg.event();
                if let Some(event) = msg.play_event() {
                    self.play.notice(event);
                    self.play_events.push(event);
                }
                #[cfg(feature = "attended")]
                if !self.attended.callbacks.contains(&(msg.id, msg.len)) {
                    self.attended.callbacks.push((msg.id, msg.len));
                }
                (self.free_callback)(pipe);
                if let Some(event) = event {
                    on(event);
                }
            }
            (self.get_logon_state)(self.user)
        };
        let logon = logon(state);
        if logon != self.logon {
            self.logon = logon;
            if logon != Logon::In {
                // SAFETY: as above.
                unsafe { self.social.sign_out() };
            }
            on(CoreEvent::Logon(logon));
        }
        if self.social.has_pushes() {
            // The core has said so already, but we have not taken all of it.
            on(CoreEvent::LinkMessage);
        }
        Ok(())
    }

    fn games_running(&mut self) -> Result<u32, CoreError> {
        // SAFETY: as in `step`.
        let count = unsafe { (self.num_games_running)(self.user) };
        u32::try_from(count).map_err(|_| CoreError::Os {
            op: "games_running",
            code: count as u32,
        })
    }

    fn begin_log_off(&mut self) -> Result<(), CoreError> {
        self.session.look();
        // SAFETY: as in `step`.
        unsafe {
            self.social.sign_out();
            (self.log_off)(self.user);
        }
        self.session.look();
        self.logging_off = true;
        Ok(())
    }

    fn can_sign_in(&self) -> bool {
        self.sign_in.is_some()
    }

    fn log_on(&mut self, login: &Login) -> Result<i32, CoreError> {
        let (set_login_token, log_on) = self.sign_in.ok_or(CoreError::Os {
            op: "sign_in",
            code: ERROR_NOT_SUPPORTED,
        })?;
        // The core loads more files while it runs. None of them may see a token unchecked.
        self.modules.check()?;
        // A user seen during an earlier log-off says nothing about the next one.
        self.logging_off = false;
        self.session.witness = Witness::default();
        // SAFETY: as in `step`. Both texts are zero-terminated and outlive the call.
        unsafe {
            self.social.sign_in(login.steam_id);
            set_login_token(self.user, login.token.as_ptr(), login.account.as_ptr());
            Ok(log_on(self.user, login.steam_id))
        }
    }

    fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.library.owned(out) }?;
        #[cfg(feature = "attended")]
        {
            self.attended.tally = probe::Tally::new(out.len());
        }
        Ok(())
    }

    #[cfg(not(feature = "attended"))]
    fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.library.read_app(id, with) }
    }

    #[cfg(feature = "attended")]
    fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.attended.tally.read_app(&self.library, id, with) }
    }

    fn reach(&self) -> Reach {
        self.content.reach()
    }

    fn hold(&mut self) -> Result<(), CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.content.hold() }
    }

    fn downloading(&mut self) -> Result<u32, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.content.downloading() }
    }

    fn app_state(&mut self, app: u32) -> Result<u32, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.library.install_state(app) }.ok_or(content::unsupported())
    }

    fn progress(&mut self, app: u32, act: Act) -> Result<Option<Progress>, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.content.progress(app, act) }
    }

    fn rate(&mut self) -> Result<u32, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.content.rate() }
    }

    fn folders(&mut self, out: &mut Vec<Folder>) -> Result<(), CoreError> {
        out.clear();
        // SAFETY: as in `step`.
        out.append(&mut unsafe { self.content.folders() }?);
        Ok(())
    }

    fn facts(&mut self, app: u32) -> Result<Facts, CoreError> {
        // SAFETY: as in `step`.
        unsafe {
            self.content.facts(app, self.now(), &self.library, &|app| {
                self.licences_accepted(app)
            })
        }
    }

    fn order(&mut self, order: &Order) -> Result<Answer, CoreError> {
        // SAFETY: as in `step`.
        unsafe {
            self.content
                .order(order, self.now(), &self.library, &|app| {
                    self.licences_accepted(app)
                })
        }
    }

    fn play(&mut self) -> Option<&mut dyn PlayCore> {
        match self.calls {
            Some(_) => Some(self),
            None => None,
        }
    }

    fn extras(&mut self) -> Option<&mut dyn ExtraCore> {
        match self.extras {
            Some(_) => Some(self),
            None => None,
        }
    }

    fn play_events(&mut self) -> Vec<PlayEvent> {
        std::mem::take(&mut self.play_events)
    }

    fn social_reach(&self) -> SocialReach {
        self.social.reach()
    }

    fn social_can(&self) -> u8 {
        self.social.can()
    }

    fn friends(&mut self, out: &mut Vec<u32>) -> Result<Option<()>, CoreError> {
        let signed_in = self.signed_in();
        // SAFETY: as in `step`.
        unsafe { self.social.friends(signed_in, out) }
    }

    fn friend(&mut self, id: u32, with: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.social.friend(id, &self.library, with) }
    }

    fn link_open(&mut self) -> Result<bool, CoreError> {
        let signed_in = self.may_talk();
        // SAFETY: as in `step`.
        unsafe { self.social.link_open(signed_in) }
    }

    fn link_close(&mut self) {
        // SAFETY: as in `step`.
        unsafe { self.social.link_close() }
    }

    fn announce(&mut self, state: Shown, first: bool) -> Result<bool, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.social.announce(self.may_talk(), state, first) }
    }

    fn ask(&mut self, ask: Ask) -> Result<Option<Ticket>, CoreError> {
        let signed_in = self.may_talk();
        // SAFETY: as in `step`.
        unsafe { self.social.ask(signed_in, ask) }
    }

    fn answer(&mut self, ticket: &Ticket) -> Result<Option<Reply>, CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.social.answer(ticket) }
    }

    fn forget(&mut self, ticket: Ticket) {
        // SAFETY: as in `step`.
        unsafe { self.social.forget(&ticket) }
    }

    fn mark_read(&mut self, friend: u32, time: u32) -> Result<(), CoreError> {
        // SAFETY: as in `step`.
        unsafe { self.social.mark_read(self.may_talk(), friend, time) }
    }

    fn pushes(&mut self, on: &mut dyn FnMut(Push)) -> Result<(), CoreError> {
        let signed_in = self.may_talk();
        // SAFETY: as in `step`.
        unsafe { self.social.pushes(signed_in, on) }
    }

    #[cfg(feature = "attended")]
    fn social_probe(&mut self) -> SocialProbe {
        // SAFETY: as in `step`.
        unsafe { self.social.probe() }
    }

    #[cfg(feature = "attended")]
    fn play_test(&mut self) {
        self.play = Play::with(crate::play::Gates {
            play: false,
            read: true,
        });
        if let Some(reader) = self.attended.reader.take() {
            self.extras = Some(reader);
        }
    }

    #[cfg(feature = "attended")]
    fn read_play(&mut self, app: u32) -> Result<(), CoreError> {
        self.read_for_probe(app)
    }

    #[cfg(feature = "attended")]
    fn play_probe(&mut self) -> crate::PlayProbe {
        std::mem::take(&mut self.attended.play)
    }

    #[cfg(feature = "attended")]
    fn social_test(&mut self, test: SocialTest) {
        self.social.open_for_test(test);
    }

    #[cfg(feature = "attended")]
    fn content_test(&mut self, app: Option<u32>, ours: bool) -> Result<bool, CoreError> {
        self.content.test_only(None, false);
        let Some(app) = app else {
            return Ok(false);
        };
        // SAFETY: as in `step`.
        let fits = unsafe {
            let ask = content::Live::new(&self.content, &self.library);
            probe::is_test_app(app, ours, &self.library.subscribed()?, &ask)?
        };
        if fits {
            self.content.test_only(Some(app), ours);
        }
        Ok(fits)
    }

    #[cfg(feature = "attended")]
    fn find_test_app(&mut self) -> Result<Option<u32>, CoreError> {
        // SAFETY: as in `step`.
        unsafe {
            let ask = content::Live::new(&self.content, &self.library);
            probe::find_test_app(&self.library.subscribed()?, &ask)
        }
    }

    #[cfg(feature = "attended")]
    fn read_content(&mut self, app: u32) -> Result<(), CoreError> {
        // SAFETY: as in `step`.
        let ask = unsafe { content::Live::new(&self.content, &self.library) };
        self.attended.content.read(app, &ask)
    }

    #[cfg(feature = "attended")]
    fn stored_limit(&mut self) -> Result<Option<i32>, CoreError> {
        // SAFETY: as in `step`.
        Ok(unsafe { self.content.stored_limit() })
    }

    #[cfg(feature = "attended")]
    fn check_modules(&self) -> Result<(), CoreError> {
        self.modules.look()
    }

    #[cfg(feature = "attended")]
    fn probe(&mut self, account: Option<&CStr>) -> Probe {
        let a = &self.attended;
        // SAFETY: as in `step`; both methods belong to these objects.
        let (cached, installed) = unsafe {
            (
                probe::has_cached_credentials(self.user, a.has_cached_credentials, account),
                a.num_installed_apps.map(|call| call(a.manager)),
            )
        };
        // SAFETY: as above.
        let unsure = unsafe {
            match self.library.installed() {
                Ok(ids) if !ids.is_empty() => {
                    Some(ids.iter().any(|&id| !self.library.is_installed(id)))
                }
                _ => None,
            }
        };
        Probe {
            cached_credentials: cached,
            installed_total_equal: a.tally.installed_total_equal(installed),
            installed_unsure: unsure,
            shares: a.tally.shares(),
            content: a.content.shares(),
            callbacks: a.callbacks.clone(),
        }
    }

    fn close(mut self: Box<Self>) -> CloseReport {
        // SAFETY: as in `step`.
        unsafe { self.social.sign_out() };
        self.session.close()
    }
}

/// On a way out without `close`. The fields end after this, `session` first.
impl Drop for SteamCore {
    fn drop(&mut self) {
        if !self.session.closed {
            // SAFETY: the user still exists.
            unsafe { self.social.sign_out() };
        }
    }
}

#[cfg(test)]
mod tests {
    //! These run the whole start and shutdown against a made-up image whose methods are the
    //! functions below. Nothing of Valve's is loaded, and no real Steam key is read.

    use super::*;
    use crate::guard;
    use crate::pe::fake::{Class, FakeImage, TESTED_STAMP};
    use crate::social;
    use crate::testing::{unique_id, FakeProcess, KeyCleanup, TempDir};
    use crate::wide;
    use hushwisp_ipc::{
        Kind, Why, INSTALLED, INSTALL_KNOWN, MINUTES_KNOWN, PLAYED_KNOWN, UPDATE_NEEDED,
    };
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};

    /// Starting games, and the page of a game.
    mod play_calls;
    /// The calls for friends and chat.
    mod social_calls;

    const PIPE: Pipe = 11;
    const USER: User = 22;
    const STEAM_ID: u64 = 0x0110_0001 << 32 | 7;

    /// What the fake functions share with the test. Each test has its own thread.
    struct World {
        engine: Obj,
        user_iface: Obj,
        key: ActiveProcess,
        calls: Vec<&'static str>,
        ids: (User, Pipe),
        logon: i32,
        games: i32,
        callbacks: VecDeque<(i32, Vec<u8>)>,
        /// When the core clears `ActiveUser`.
        wipe: Wipe,
        apps_iface: Obj,
        manager_iface: Obj,
        /// Friends, shared connection, requests.
        social_ifaces: [Obj; 3],
        /// In the order of `play_calls::IFACES`.
        play_ifaces: [Obj; 4],
        login: Vec<(String, String)>,
        /// Ids that the core says are owned.
        owned: Vec<u32>,
        /// Returned instead of the number of ids written.
        owned_count: Option<u32>,
        data: HashMap<(u32, &'static str), Vec<u8>>,
        /// Return value of `GetAppData`, whatever it wrote.
        data_result: i32,
        /// Bytes that the library methods write behind their buffers.
        overrun: Overrun,
        minutes: HashMap<u32, u32>,
        played: HashMap<u32, u32>,
        states: HashMap<u32, u32>,
        /// Ids that the core lists as installed.
        listed: Vec<u32>,
        listed_count: Option<u32>,
        /// What the switch for downloads was set to.
        switched: Vec<u8>,
        switch_result: u8,
        downloading: u32,
        disk: Disk,
    }

    /// What the methods for downloads and files know.
    #[derive(Default)]
    struct Disk {
        /// Paths of the library folders by index. Empty is a hole.
        folders: Vec<String>,
        folder_count: Option<i32>,
        unmounted: bool,
        /// Folder index, size on disk and own folder of the installed apps.
        installed: HashMap<u32, (i32, u64, String)>,
        needed: HashMap<u32, u64>,
        info: Vec<u8>,
        stats: Vec<u8>,
        stored_limit: i32,
        /// Every call that changes something, with its arguments.
        sent: Vec<(&'static str, Vec<i64>)>,
        /// What the methods that return an error number say, and the opposite of the others.
        code: i32,
        /// The method that writes behind its buffer, and behind which one.
        overrun: Option<(&'static str, usize)>,
        /// The returned length instead of the true one.
        path_len: Option<i32>,
    }

    impl World {
        fn set_state(&mut self, app: u32, state: u32) {
            self.states.insert(app, state);
        }

        fn set_needed(&mut self, app: u32, bytes: u64) {
            self.disk.needed.insert(app, bytes);
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Overrun {
        No,
        Ids,
        Installed,
        Text,
        Total,
        Recent,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Wipe {
        OnRelease,
        InLogOff,
        InFrameAfterLogOff,
    }

    thread_local!(static WORLD: RefCell<Option<World>> = const { RefCell::new(None) });

    fn world<R>(f: impl FnOnce(&mut World) -> R) -> R {
        WORLD.with_borrow_mut(|w| f(w.as_mut().unwrap()))
    }

    // A wrong argument is recorded, not asserted: these functions must not unwind.
    fn note(call: &'static str, arguments_ok: bool) {
        world(|w| {
            w.calls
                .push(if arguments_ok { call } else { "bad arguments" })
        });
    }
    fn is_engine(this: Obj) -> bool {
        world(|w| w.engine == this)
    }
    fn is_user(this: Obj) -> bool {
        world(|w| w.user_iface == this)
    }

    extern "C" fn create_interface(name: *const c_char, code: *mut i32) -> Obj {
        // SAFETY: called by `start` with a C string and a live integer.
        let ok = unsafe {
            *code = 0;
            CStr::from_ptr(name) == c"CLIENTENGINE_INTERFACE_VERSION005"
        };
        note("interface", ok);
        world(|w| w.engine)
    }
    extern "system" fn create_user(this: Obj, pipe: *mut Pipe) -> User {
        note("create user", is_engine(this));
        world(|w| {
            // SAFETY: out parameter of the caller.
            unsafe { *pipe = w.ids.1 };
            w.key.write_pid(std::process::id());
            w.key.write_user(7);
            w.ids.0
        })
    }
    extern "system" fn get_user_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        note("get user", is_engine(this) && (user, pipe) == (USER, PIPE));
        world(|w| w.user_iface)
    }
    extern "system" fn run_frame(this: Obj) {
        note("frame", is_engine(this));
        world(|w| {
            if w.wipe == Wipe::InFrameAfterLogOff {
                w.key.write_user(0);
            }
        });
    }
    extern "system" fn release_user(this: Obj, pipe: Pipe, user: User) {
        note(
            "release user",
            is_engine(this) && (user, pipe) == (USER, PIPE),
        );
        // The habit that `repair` makes up for.
        world(|w| w.key.write_user(0));
    }
    extern "system" fn release_pipe(this: Obj, pipe: Pipe) -> u8 {
        note("release pipe", is_engine(this) && pipe == PIPE);
        1
    }
    extern "system" fn shutdown(this: Obj) -> u8 {
        note("shutdown", is_engine(this));
        1
    }
    extern "system" fn get_apps_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        note("get apps", is_engine(this) && (user, pipe) == (USER, PIPE));
        world(|w| w.apps_iface)
    }
    extern "system" fn get_manager_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        note(
            "get manager",
            is_engine(this) && (user, pipe) == (USER, PIPE),
        );
        world(|w| w.manager_iface)
    }
    fn play_iface(which: usize, this: Obj, ids: (User, Pipe)) -> Obj {
        note(
            play_calls::IFACES[which].2,
            is_engine(this) && ids == (USER, PIPE),
        );
        world(|w| w.play_ifaces[which])
    }
    extern "system" fn get_utils_iface(this: Obj, pipe: Pipe) -> Obj {
        play_iface(0, this, (USER, pipe))
    }
    extern "system" fn get_storage_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        play_iface(1, this, (user, pipe))
    }
    extern "system" fn get_config_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        play_iface(2, this, (user, pipe))
    }
    extern "system" fn get_stats_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        play_iface(3, this, (user, pipe))
    }
    /// Slot of the engine, class, and methods, in the order of `World::social_ifaces`.
    const SOCIAL: [(usize, &str, &[content::Method]); 3] = [
        (13, "IClientFriendsMap", &social::FRIENDS),
        (69, "IClientSharedConnectionMap", &social::LINK),
        (52, "IClientUnifiedMessagesMap", &social::REQUESTS),
    ];
    fn social_iface(call: &'static str, which: usize, this: Obj, user: User, pipe: Pipe) -> Obj {
        note(call, is_engine(this) && (user, pipe) == (USER, PIPE));
        world(|w| w.social_ifaces[which])
    }
    extern "system" fn get_friends_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        social_iface("get friends", 0, this, user, pipe)
    }
    extern "system" fn get_link_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        social_iface("get link", 1, this, user, pipe)
    }
    extern "system" fn get_requests_iface(this: Obj, user: User, pipe: Pipe) -> Obj {
        social_iface("get requests", 2, this, user, pipe)
    }
    extern "system" fn set_login_token(this: Obj, token: *const c_char, account: *const c_char) {
        note("set token", is_user(this));
        // SAFETY: C strings of the caller.
        let text = |p| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
        world(|w| w.login.push((text(token), text(account))));
    }
    extern "system" fn log_on(this: Obj, steam_id: u64) -> i32 {
        note("log on", is_user(this) && steam_id == STEAM_ID);
        1
    }
    extern "system" fn get_subscribed(this: Obj, out: *mut u32, capacity: u32, flag: u8) -> u32 {
        note(
            "subscribed",
            is_user(this) && capacity == 65_536 && flag == 0,
        );
        world(|w| {
            // SAFETY: the caller has at least `capacity` + 1024 cells.
            unsafe {
                std::ptr::copy_nonoverlapping(w.owned.as_ptr(), out, w.owned.len());
                if w.overrun == Overrun::Ids {
                    *out.add(capacity as usize) = 0;
                }
            }
            w.owned_count.unwrap_or(w.owned.len() as u32)
        })
    }
    extern "system" fn get_minutes(this: Obj, id: u32, total: *mut u32, recent: *mut u32) -> u8 {
        note("minutes", is_user(this));
        world(|w| {
            // SAFETY: out parameters of the caller, with room to spare.
            unsafe {
                *recent = 99;
                *total = w.minutes.get(&id).copied().unwrap_or(77);
                match w.overrun {
                    Overrun::Total => *total.add(1) = 0,
                    Overrun::Recent => *recent.add(1) = 0,
                    _ => {}
                }
            }
            w.minutes.contains_key(&id).into()
        })
    }
    extern "system" fn get_last_played(this: Obj, id: u32) -> u32 {
        note("last played", is_user(this));
        world(|w| w.played.get(&id).copied().unwrap_or(0))
    }
    extern "system" fn get_app_data(
        this: Obj,
        id: u32,
        key: *const c_char,
        out: *mut u8,
        size: i32,
    ) -> i32 {
        // SAFETY: C string of the caller.
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap();
        let room = match key {
            "extended/listofdlc" => 65_536,
            _ => 512,
        };
        note("app data", world(|w| w.apps_iface == this) && size == room);
        world(|w| {
            if let Some(value) = w.data.get(&(id, key)) {
                assert!(value.len() <= room as usize);
                // SAFETY: the caller has at least `size` + 4096 bytes.
                unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len()) };
            }
            if w.overrun == Overrun::Text {
                // SAFETY: as above.
                unsafe { *out.add(room as usize) = 0 };
            }
            w.data_result
        })
    }
    extern "system" fn get_install_state(this: Obj, id: u32) -> u32 {
        note("install state", world(|w| w.manager_iface == this));
        world(|w| w.states.get(&id).copied().unwrap_or(0))
    }
    extern "system" fn get_installed(this: Obj, out: *mut u32, capacity: u32) -> u32 {
        note(
            "installed list",
            world(|w| w.manager_iface == this) && capacity == 65_536,
        );
        world(|w| {
            // SAFETY: the caller has at least `capacity` + 1024 cells.
            unsafe {
                std::ptr::copy_nonoverlapping(w.listed.as_ptr(), out, w.listed.len());
                if w.overrun == Overrun::Installed {
                    *out.add(capacity as usize) = 0;
                }
            }
            w.listed_count.unwrap_or(w.listed.len() as u32)
        })
    }
    extern "system" fn set_downloading(this: Obj, on: u8) -> u8 {
        note("switch", world(|w| w.manager_iface == this));
        world(|w| {
            w.switched.push(on);
            w.switch_result
        })
    }
    extern "system" fn get_downloading(this: Obj) -> u32 {
        note("downloading", world(|w| w.manager_iface == this));
        world(|w| w.downloading)
    }
    fn is_manager(this: Obj) -> bool {
        world(|w| w.manager_iface == this)
    }
    fn send(this: Obj, call: &'static str, arguments: Vec<i64>) -> i32 {
        note(call, is_manager(this));
        world(|w| {
            w.disk.sent.push((call, arguments));
            w.disk.code
        })
    }
    extern "system" fn install_app(this: Obj, app: u32, folder: i32, verify: u8) -> i32 {
        send(
            this,
            "install",
            vec![app.into(), folder.into(), verify.into()],
        )
    }
    extern "system" fn place_app(this: Obj, app: u32, place: i32) -> u8 {
        u8::from(send(this, "place", vec![app.into(), place.into()]) == 0)
    }
    extern "system" fn start_validating(this: Obj, app: u32) -> u8 {
        u8::from(send(this, "verify", vec![app.into()]) == 0)
    }
    extern "system" fn uninstall_app(this: Obj, app: u32) -> i32 {
        send(this, "uninstall", vec![app.into()])
    }
    extern "system" fn set_throttle(this: Obj, kbps: i32, session: u8) -> u8 {
        u8::from(send(this, "set throttle", vec![kbps.into(), session.into()]) == 0)
    }
    extern "system" fn get_throttle(this: Obj, session: u8) -> i32 {
        note("get throttle", is_manager(this) && session == 0);
        world(|w| w.disk.stored_limit)
    }
    /// Copies `data` to `out`, and one byte behind `size` if `call` is the one that does so.
    fn fill(call: &'static str, which: usize, data: &[u8], out: *mut u8, size: usize) {
        assert!(data.len() <= size);
        // SAFETY: the caller has at least `size` + 4096 bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
            if world(|w| w.disk.overrun) == Some((call, which)) {
                *out.add(size) = 0;
            }
        }
    }
    extern "system" fn get_update_info(this: Obj, _app: u32, out: *mut u8) -> u8 {
        note("update info", is_manager(this));
        let info = world(|w| w.disk.info.clone());
        fill("update info", 0, &info, out, 0xF8);
        u8::from(!info.is_empty())
    }
    extern "system" fn get_stats(this: Obj, out: *mut u8) -> u8 {
        note("stats", is_manager(this));
        let stats = world(|w| w.disk.stats.clone());
        fill("stats", 0, &stats, out, 0x21C);
        u8::from(!stats.is_empty())
    }
    extern "system" fn get_content_info(
        this: Obj,
        app: u32,
        installed: u8,
        build: *mut u8,
        time: *mut u8,
        total: *mut u8,
        part: *mut u8,
    ) -> i32 {
        note("content info", is_manager(this) && installed < 2);
        let (index, size) = world(|w| match installed {
            1 => w.disk.installed.get(&app).map_or((-1, 0), |i| (i.0, i.1)),
            _ => (3, w.disk.needed.get(&app).copied().unwrap_or(0)),
        });
        fill("content info", 0, &[3, 0, 0, 0], build, 4);
        fill("content info", 1, &[9; 4], time, 4);
        fill("content info", 2, &size.to_le_bytes(), total, 8);
        fill("content info", 3, &[9; 8], part, 8);
        index
    }
    extern "system" fn get_install_dir(this: Obj, app: u32, out: *mut u8, size: i32) -> i32 {
        note("install dir", is_manager(this) && size == 1024);
        let dir = world(|w| w.disk.installed.get(&app).map(|i| i.2.clone()));
        fill(
            "install dir",
            0,
            dir.as_deref().unwrap_or("").as_bytes(),
            out,
            1024,
        );
        world(|w| w.disk.path_len).unwrap_or(dir.map_or(0, |d| d.len() as i32 + 1))
    }
    extern "system" fn get_folder_count(this: Obj) -> i32 {
        note("folder count", is_manager(this));
        world(|w| w.disk.folder_count.unwrap_or(w.disk.folders.len() as i32))
    }
    extern "system" fn get_folder_path(this: Obj, index: i32, out: *mut u8, size: i32) -> i32 {
        note("folder path", is_manager(this) && size == 1024);
        let path = world(|w| w.disk.folders.get(index as usize).cloned()).unwrap_or_default();
        fill("folder path", 0, path.as_bytes(), out, 1024);
        world(|w| w.disk.path_len).unwrap_or(path.len() as i32)
    }
    extern "system" fn is_mounted(this: Obj, _index: i32) -> u8 {
        note("mounted", is_manager(this));
        world(|w| (!w.disk.unmounted).into())
    }
    #[cfg(feature = "attended")]
    extern "system" fn has_cached_credentials(this: Obj, account: *const c_char) -> u8 {
        // SAFETY: C string of the caller.
        let ok = unsafe { CStr::from_ptr(account) } == c"ab";
        note("cached", is_user(this) && ok);
        1
    }
    #[cfg(feature = "attended")]
    extern "system" fn num_installed(this: Obj) -> u32 {
        note("installed", world(|w| w.manager_iface == this));
        world(|w| w.states.values().filter(|s| **s & 4 != 0).count() as u32)
    }
    extern "system" fn wrong_method() {
        note("wrong method", true);
    }
    extern "system" fn get_logon_state(this: Obj) -> i32 {
        note("logon state", is_user(this));
        world(|w| w.logon)
    }
    extern "system" fn log_off(this: Obj) {
        note("log off", is_user(this));
        world(|w| {
            if w.wipe == Wipe::InLogOff {
                w.key.write_user(0);
            }
        });
    }
    extern "system" fn num_games_running(this: Obj) -> i32 {
        note("games", is_user(this));
        world(|w| w.games)
    }
    extern "C" fn get_callback(pipe: Pipe, msg: *mut CallbackMsg) -> u8 {
        world(|w| match w.callbacks.front() {
            Some((id, data)) if pipe == PIPE => {
                // SAFETY: out parameter of the caller. The payload lives until the free.
                unsafe {
                    *msg = CallbackMsg {
                        user: USER,
                        id: *id,
                        data: data.as_ptr(),
                        len: data.len() as i32,
                    }
                };
                1
            }
            _ => 0,
        })
    }
    extern "C" fn free_callback(pipe: Pipe) {
        note("free", pipe == PIPE);
        world(|w| {
            if let Some((_, mut data)) = w.callbacks.pop_front() {
                data.fill(0xEE); // a late read would show
            }
        });
    }

    /// Name and marks of a method.
    type Marked = (&'static str, [u32; 2]);

    /// The parts of a test that can be made wrong on purpose.
    struct Setup {
        engine_class: &'static str,
        engine: Vec<(&'static str, usize)>,
        user_class: &'static str,
        user: Vec<(&'static str, usize)>,
        apps_class: &'static str,
        apps: Vec<(&'static str, usize)>,
        manager_class: &'static str,
        manager: Vec<(&'static str, usize)>,
        /// Bytes in the code of methods of the manager.
        marks: Vec<(&'static str, Vec<u8>)>,
        /// Class and methods of the three interfaces of `SOCIAL`, each method with its marks.
        social: [(&'static str, Vec<Marked>); 3],
        tested: bool,
        /// Of the objects of `play_calls::IFACES`. `None` is a null pointer.
        play_classes: [Option<&'static str>; 4],
        ids: (User, Pipe),
        missing_export: Option<&'static CStr>,
        /// Runs after the image is built.
        damage: fn(&FakeImage, engine: Class, user: Class),
    }

    impl Setup {
        fn good() -> Self {
            let unnamed = ("unnamed method", wrong_method as *const () as usize);
            let mut engine = vec![unnamed; ENGINE_SLOTS];
            for (slot, name) in ANCHORS {
                engine[slot].0 = name;
            }
            for (slot, function) in [
                (1, release_pipe as *const ()),
                (2, create_user as *const ()),
                (6, release_user as *const ()),
                (8, get_user_iface as *const ()),
                (17, get_apps_iface as *const ()),
                (19, run_frame as *const ()),
                (43, get_manager_iface as *const ()),
                (13, get_friends_iface as *const ()),
                (52, get_requests_iface as *const ()),
                (69, get_link_iface as *const ()),
                (14, get_utils_iface as *const ()),
                (21, get_stats_iface as *const ()),
                (24, get_storage_iface as *const ()),
                (44, get_config_iface as *const ()),
                (49, shutdown as *const ()),
            ] {
                engine[slot].1 = function as usize;
            }
            // The real interfaces have these too. None of them may ever be called.
            let traps = NEVER_RESOLVED.map(|name| (name, unnamed.1));
            let mut user = vec![
                ("LogOn", log_on as *const () as usize),
                ("LogOff", log_off as *const () as usize),
                ("BLoggedOn", unnamed.1),
                ("GetLogonState", get_logon_state as *const () as usize),
                ("NumGamesRunning", num_games_running as *const () as usize),
                ("SetLoginToken", set_login_token as *const () as usize),
                ("GetSubscribedApps", get_subscribed as *const () as usize),
                ("BGetAppMinutesPlayed", get_minutes as *const () as usize),
                (
                    "GetAppLastPlayedTime",
                    get_last_played as *const () as usize,
                ),
            ];
            user.extend(traps);
            user.extend(play_calls::methods("IClientUserMap"));
            let mut apps = vec![("GetAppData", get_app_data as *const () as usize)];
            apps.extend(traps);
            apps.extend(play_calls::methods("IClientAppsMap"));
            let mut manager = vec![
                (
                    "GetAppInstallState",
                    get_install_state as *const () as usize,
                ),
                ("GetInstalledApps", get_installed as *const () as usize),
                (
                    "SetDownloadingEnabled",
                    set_downloading as *const () as usize,
                ),
                ("GetDownloadingAppID", get_downloading as *const () as usize),
            ];
            manager.extend([
                ("InstallApp", install_app as *const () as usize),
                (
                    "ChangeAppDownloadQueuePlacement",
                    place_app as *const () as usize,
                ),
                ("StartValidatingApp", start_validating as *const () as usize),
                ("UninstallApp", uninstall_app as *const () as usize),
                (
                    "SetDownloadThrottleRateKbps",
                    set_throttle as *const () as usize,
                ),
                (
                    "GetDownloadThrottleRateKbps",
                    get_throttle as *const () as usize,
                ),
                ("GetUpdateInfo", get_update_info as *const () as usize),
                ("GetDownloadStats", get_stats as *const () as usize),
                ("GetAppContentInfo", get_content_info as *const () as usize),
                ("GetAppInstallDir", get_install_dir as *const () as usize),
                (
                    "GetNumLibraryFolders",
                    get_folder_count as *const () as usize,
                ),
                (
                    "GetLibraryFolderPath",
                    get_folder_path as *const () as usize,
                ),
                ("BIsLibraryFolderMounted", is_mounted as *const () as usize),
            ]);
            manager.extend(traps);
            manager.extend(play_calls::methods("IClientAppManagerMap"));
            let mut marks = Vec::new();
            for m in content::HOLD.iter().chain(&content::CHANGE) {
                marks.extend(m.marks.map(|mark| (m.name, mark.to_le_bytes().to_vec())));
                let size = m
                    .size
                    .map(|size| [&[0x41, 0xB8], &size.to_le_bytes()[..]].concat());
                marks.extend(size.map(|size| (m.name, size)));
            }
            #[cfg(feature = "attended")]
            {
                user.push((
                    "BHasCachedCredentials",
                    has_cached_credentials as *const () as usize,
                ));
                manager.push(("GetNumInstalledApps", num_installed as *const () as usize));
            }
            Self {
                engine_class: "CSteamClient",
                engine,
                user_class: "IClientUserMap",
                user,
                apps_class: "IClientAppsMap",
                apps,
                manager_class: "IClientAppManagerMap",
                manager,
                marks,
                social: SOCIAL.map(|(_, class, methods)| {
                    (class, methods.iter().map(|m| (m.name, m.marks)).collect())
                }),
                tested: false,
                play_classes: play_calls::IFACES.map(|iface| Some(iface.1)),
                ids: (USER, PIPE),
                missing_export: None,
                damage: |_, _, _| {},
            }
        }

        fn start(self) -> (Result<SteamCore, CoreError>, Test) {
            let id = unique_id();
            let key = ActiveProcess::new(format!("Software\\hushwisp-mock\\{id}\\ActiveProcess"));
            key.create().unwrap();
            let site = Site {
                dir: None,
                lock: format!("Global\\hushwisp-core-mock-{id}"),
                key: key.clone(),
                stock: Stock {
                    main: format!("hushwisp-fake-{id}.exe"),
                    helper: None,
                },
            };
            let mut fake = FakeImage::new();
            let engine = fake.add_class(self.engine_class, &self.engine);
            let user = fake.add_class(self.user_class, &self.user);
            let apps = fake.add_class(self.apps_class, &self.apps);
            let manager = fake.add_class(self.manager_class, &self.manager);
            if self.tested {
                fake.set_stamp(TESTED_STAMP);
            }
            for (i, (name, bytes)) in self.marks.iter().enumerate() {
                let slot = self.manager.iter().position(|m| m.0 == *name);
                // SAFETY: a slot of the class that was just added.
                let code = slot.map(|s| unsafe { *((manager.vtable + s * 8) as *const usize) });
                if let Some(code) = code {
                    // Behind the code that runs, and no two in one place.
                    fake.put(code + 0x40 + i * 8, bytes);
                }
            }
            let social_ifaces = self.social.map(|(class, wanted)| {
                let trap = wrong_method as *const () as usize;
                let wanted_methods = wanted.iter().map(|m| (m.0, social_calls::fake(m.0)));
                let traps = NEVER_RESOLVED.map(|name| (name, trap));
                let methods: Vec<_> = wanted_methods.chain(traps).collect();
                let class = fake.add_class(class, &methods);
                for (slot, (_, marks)) in wanted.iter().enumerate() {
                    // SAFETY: a slot of the class that was just added.
                    let code = unsafe { *((class.vtable + slot * 8) as *const usize) };
                    fake.put(code + 0x40, &marks[0].to_le_bytes());
                    fake.put(code + 0x80, &marks[1].to_le_bytes());
                }
                class.obj
            });
            for (class, of) in [
                (user, "IClientUserMap"),
                (apps, "IClientAppsMap"),
                (manager, "IClientAppManagerMap"),
            ] {
                play_calls::mark(&fake, class, of);
            }
            let mut names = self.play_classes.into_iter();
            let play_ifaces = play_calls::IFACES.map(|(_, class, _)| {
                let Some(name) = names.next().flatten() else {
                    return std::ptr::null_mut();
                };
                let trap = wrong_method as *const () as usize;
                let mut methods = play_calls::methods(class);
                methods.extend(NEVER_RESOLVED.map(|name| (name, trap)));
                let added = fake.add_class(name, &methods);
                play_calls::mark(&fake, added, class);
                added.obj
            });
            (self.damage)(&fake, engine, user);
            social_calls::reset();
            WORLD.set(Some(World {
                engine: engine.obj,
                user_iface: user.obj,
                key,
                calls: Vec::new(),
                ids: self.ids,
                logon: 0,
                games: 0,
                callbacks: VecDeque::new(),
                wipe: Wipe::OnRelease,
                apps_iface: apps.obj,
                manager_iface: manager.obj,
                social_ifaces,
                play_ifaces,
                login: Vec::new(),
                owned: Vec::new(),
                owned_count: None,
                data: HashMap::new(),
                data_result: 0,
                overrun: Overrun::No,
                minutes: HashMap::new(),
                played: HashMap::new(),
                states: HashMap::new(),
                listed: Vec::new(),
                listed_count: None,
                switched: Vec::new(),
                switch_result: 1,
                downloading: 0,
                disk: Disk::default(),
            }));
            let export = |name: &CStr| {
                let address = match name.to_str().unwrap() {
                    _ if self.missing_export == Some(name) => return None,
                    "CreateInterface" => create_interface as *const (),
                    "Steam_BGetCallback" => get_callback as *const (),
                    "Steam_FreeLastCallback" => free_callback as *const (),
                    other => panic!("unexpected export {other}"),
                };
                Some(address as usize)
            };
            let lock = InstallLock::take(&site.lock).ok().unwrap();
            let saved = site.key.save().unwrap();
            let image = fake.image().ok().unwrap();
            let steam_dir = TempDir::new();
            let modules = Modules::new(&steam_dir);
            // SAFETY: `Test` keeps the image until the end of the test.
            let core = unsafe { start(&image, &export, &site, lock, saved, modules) };
            let test = Test {
                site,
                steam_dir,
                _fake: fake,
                _cleanup: KeyCleanup(id),
            };
            (core, test)
        }

        fn refused(self) -> (Refusal, Vec<&'static str>) {
            let (result, test) = self.start();
            let Err(CoreError::Refused(refusal)) = result else {
                panic!("not refused");
            };
            let key = test.site.key.read().unwrap();
            assert!(key.pid == 0 && key.user == 0, "registry not repaired");
            assert!(InstallLock::take(&test.site.lock).is_ok(), "still locked");
            (refusal, calls())
        }
    }

    struct Test {
        site: Site,
        /// Stands for the folder of Steam. Nothing is loaded from it.
        steam_dir: TempDir,
        /// The core reads it as long as the test runs.
        _fake: FakeImage,
        _cleanup: KeyCleanup,
    }

    fn calls() -> Vec<&'static str> {
        world(|w| std::mem::take(&mut w.calls))
    }

    #[test]
    fn full_life() {
        let (core, test) = Setup::good().start();
        let mut core: Box<dyn Core> = Box::new(core.ok().unwrap());
        assert_eq!(
            calls(),
            [
                "interface",
                "create user",
                "get user",
                "get apps",
                "get manager",
                "get friends"
            ]
        );
        assert_eq!(core.trust(), Trust::Compatible, "not a listed build");

        world(|w| {
            w.logon = 1;
            w.callbacks = [
                (101, vec![]),
                (5, vec![1; 100]),
                (102, 3i32.to_le_bytes().to_vec()),
                (103, [&(-2i32).to_le_bytes()[..], &[9; 9]].concat()),
                (103, vec![1, 2, 3]), // too short
            ]
            .into();
        });
        let mut seen = Vec::new();
        core.step(&mut |e| {
            seen.push(match e {
                CoreEvent::Connected => ("connected", 0),
                CoreEvent::ConnectFailed { result, retrying } => {
                    assert_eq!(retrying, None, "only four bytes");
                    ("failed", result)
                }
                CoreEvent::Disconnected(r) => ("disconnected", r),
                CoreEvent::Logon(l) => ("logon", l as i32),
                CoreEvent::LibraryChanged => ("library", 0),
                CoreEvent::AppState { .. } | CoreEvent::Transfers { .. } => ("content", 0),
                CoreEvent::FriendChanged(_)
                | CoreEvent::FriendsChanged
                | CoreEvent::LinkMessage
                | CoreEvent::News => ("social", 0),
            });
        })
        .unwrap();
        let want = [
            ("connected", 0),
            ("failed", 3),
            ("disconnected", -2),
            ("disconnected", 0),
            ("logon", Logon::Connecting as i32),
        ];
        assert_eq!(seen, want);
        assert_eq!(
            calls(),
            [
                "frame",
                "free",
                "free",
                "free",
                "free",
                "free",
                "logon state"
            ]
        );
        core.step(&mut |_| panic!("nothing has changed")).unwrap();
        calls();

        world(|w| w.games = 2);
        assert_eq!(core.games_running(), Ok(2));
        world(|w| w.games = -1);
        assert!(core.games_running().is_err());
        core.begin_log_off().unwrap();
        assert_eq!(calls(), ["games", "games", "log off"]);

        let report = core.close();
        assert!(report.pipe_released && report.shut_down && !report.user_restored);
        assert_eq!(calls(), ["release user", "release pipe", "shutdown"]);
        let key = test.site.key.read().unwrap();
        assert!(key.pid == 0 && key.user == 0);
        assert!(InstallLock::take(&test.site.lock).is_ok());
    }

    #[test]
    fn close_gives_the_user_back_to_another_steam() {
        let (core, test) = Setup::good().start();
        let steam = FakeProcess::start(&test.site.stock.main);
        let key = &test.site.key;
        assert!(key.write_pid(steam.pid()) && key.write_user(42));
        let core: Box<dyn Core> = Box::new(core.ok().unwrap());
        assert!(core.close().user_restored);
        let after = key.read().unwrap();
        assert!(after.pid == steam.pid() && after.user == 42);
    }

    #[test]
    fn log_off_does_not_lose_the_user_of_another_steam() {
        for wipe in [Wipe::InLogOff, Wipe::InFrameAfterLogOff] {
            // 7 is what our own core published: the same account in both.
            for user in [42, 7] {
                let (core, test) = Setup::good().start();
                let mut core: Box<dyn Core> = Box::new(core.ok().unwrap());
                let key = &test.site.key;
                let steam = FakeProcess::start(&test.site.stock.main);
                assert!(key.write_pid(steam.pid()) && key.write_user(user));
                world(|w| w.wipe = wipe);
                core.begin_log_off().unwrap();
                core.step(&mut |_| {}).unwrap();
                assert_eq!(key.read().unwrap().user, 0, "{wipe:?}");
                assert!(core.close().user_restored, "{wipe:?}");
                let after = key.read().unwrap();
                assert!(after.pid == steam.pid() && after.user == user);
            }
        }

        // Published only after the log-off, then cleared by the next frame.
        let (core, test) = Setup::good().start();
        let mut core = core.ok().unwrap();
        let key = &test.site.key;
        core.begin_log_off().unwrap();
        let steam = FakeProcess::start(&test.site.stock.main);
        assert!(key.write_pid(steam.pid()) && key.write_user(42));
        world(|w| w.wipe = Wipe::InFrameAfterLogOff);
        core.step(&mut |_| {}).unwrap();
        assert!(Box::new(core).close().user_restored);
        assert_eq!(key.read().unwrap().user, 42);
    }

    #[test]
    fn dropping_the_core_shuts_it_down() {
        let (core, _test) = Setup::good().start();
        calls();
        drop(core);
        assert_eq!(calls(), ["release user", "release pipe", "shutdown"]);
    }

    #[test]
    fn unknown_engine_is_refused_before_any_engine_call() {
        let check = |setup: Setup, want| {
            assert_eq!(setup.refused(), (want, vec!["interface"]));
        };
        let good = Setup::good;
        check(
            Setup {
                engine_class: "CSteamClient2",
                ..good()
            },
            Refusal::EngineClass,
        );
        // The engine object leads out of the image.
        check(
            Setup {
                damage: |fake, engine, _| fake.put(engine.obj as usize, &8usize.to_le_bytes()),
                ..good()
            },
            Refusal::EngineClass,
        );
        for len in [ENGINE_SLOTS - 1, ENGINE_SLOTS + 1] {
            let mut setup = good();
            setup.engine.resize(len, setup.engine[0]);
            check(setup, Refusal::EngineSlots);
        }
        // One slot leads out of the image.
        check(
            Setup {
                damage: |fake, engine, _| fake.put(engine.vtable + 80, &8usize.to_le_bytes()),
                ..good()
            },
            Refusal::EngineSlots,
        );
        for (slot, _) in ANCHORS {
            let mut setup = good();
            setup.engine[slot].0 = "SomethingElse";
            check(setup, Refusal::Anchor);
            // Moved by one, as after an inserted method.
            let mut setup = good();
            setup.engine.swap(slot, slot + 1);
            check(setup, Refusal::Anchor);
        }
    }

    #[test]
    fn a_missing_export_is_refused_first() {
        for name in [
            c"CreateInterface",
            c"Steam_BGetCallback",
            c"Steam_FreeLastCallback",
        ] {
            let setup = Setup {
                missing_export: Some(name),
                ..Setup::good()
            };
            assert_eq!(setup.refused(), (Refusal::NoExport, vec![]));
        }
    }

    #[test]
    fn unknown_user_interface_is_refused_and_the_core_shut_down() {
        const UNDONE: [&str; 6] = [
            "interface",
            "create user",
            "get user",
            "release user",
            "release pipe",
            "shutdown",
        ];
        let setup = Setup {
            user_class: "IClientUtilsMap",
            ..Setup::good()
        };
        assert_eq!(setup.refused(), (Refusal::IfaceClass, UNDONE.to_vec()));

        for name in ["GetLogonState", "LogOff", "NumGamesRunning"] {
            let mut renamed = Setup::good();
            let slot = renamed.user.iter().position(|m| m.0 == name).unwrap();
            renamed.user[slot].0 = "Renamed";
            assert_eq!(renamed.refused(), (Refusal::MethodMissing, UNDONE.to_vec()));

            let mut twice = Setup::good();
            twice.user.push((name, wrong_method as *const () as usize));
            assert_eq!(twice.refused(), (Refusal::MethodMissing, UNDONE.to_vec()));
        }
    }

    #[test]
    fn no_user_is_refused_and_only_what_exists_is_released() {
        let no_user = Setup {
            ids: (0, PIPE),
            ..Setup::good()
        };
        let want = ["interface", "create user", "release pipe", "shutdown"];
        // Without a user nothing resets ActiveUser but our own repair.
        assert_eq!(no_user.refused(), (Refusal::NoUser, want.to_vec()));
        let nothing = Setup {
            ids: (0, 0),
            ..Setup::good()
        };
        let want = ["interface", "create user", "shutdown"];
        assert_eq!(nothing.refused(), (Refusal::NoUser, want.to_vec()));
    }

    #[test]
    fn callback_layout_matches_the_dll() {
        use std::mem::offset_of;
        assert_eq!(size_of::<CallbackMsg>(), 24);
        assert_eq!(offset_of!(CallbackMsg, user), 0);
        assert_eq!(offset_of!(CallbackMsg, id), 4);
        assert_eq!(offset_of!(CallbackMsg, data), 8);
        assert_eq!(offset_of!(CallbackMsg, len), 16);
    }

    /// Must not appear in any list of methods of this crate.
    const NEVER_RESOLVED: [&str; 91] = [
        "MoveApp",
        "VerifyApp",
        "SetAppConfigValue",
        "GetAppStateInfo",
        "RequestAppInfoUpdate",
        "SetLoginInformation",
        "GetCachedJWT",
        "DestroyCachedCredentials",
        "InvalidateCredentials",
        "GetAppDataSection",
        "RemoveLibraryFolder",
        "AddLibraryFolder",
        "ForceInstallDirOverride",
        "SetDebugInstallDir",
        "MarkContentCorrupt",
        "BuildBackup",
        "BuildInstaller",
        "RestoreAppFromBackup",
        "SetAppAutoUpdateBehavior",
        "SetGlobalAppUpdateBehavior",
        "SetAppDownloadQueueIndex",
        "SetActiveBeta",
        "SetDlcEnabled",
        "SetLocalAppConfig",
        "BGetLibraryFolderInfo",
        "InitiateConnection",
        "SendMessageAndAwaitResponse",
        "RegisterEMsgHandler",
        "SetPersonaName",
        "SetPersonaNameSDK",
        "SetPersonaState",
        "GetPersonaState",
        "SendMsgToFriend",
        "ReplyToFriendMessage",
        "SetListenForFriendsMessages",
        "RequestFriendMessageHistory",
        "ClearChatHistory",
        "SetIgnoreFriend",
        "HideFriend",
        "SetPlayerNickname",
        "CreateFriendsGroup",
        "DeleteFriendsGroup",
        "RenameFriendsGroup",
        "AddFriendToGroup",
        "RemoveFriendFromGroup",
        "InviteUserToGame",
        "InviteFriendToClan",
        "InviteUserToChatRoom",
        "RequestTrade",
        "TradeResponse",
        "CancelTradeRequest",
        "JoinChatRoom",
        "JoinClanChatRoom",
        "JoinChatRoomGroup",
        "SendChatMsg",
        "SendClanChatMessage",
        "SetRichPresence",
        "SetPlayedWith",
        "SetCommunityPreference",
        "VoiceCall",
        "VoiceCallNew",
        "ActivateGameOverlay",
        "GetSmallFriendAvatar",
        "GetMediumFriendAvatar",
        "GetLargeFriendAvatar",
        "RequestUserInformation",
        "RequestWebAuthToken",
        "GetCurrentWebAuthToken",
        "SetClientCommandLine",
        "CancelCurrentAndPendingOperations",
        "ResolveSyncConflict",
        "GetPendingRemoteOperationInfo",
        "ResetFileRequestState",
        "SetCloudEnabledForAccount",
        "SetCloudEnabledForApp",
        "RunAutoCloudOnAppLaunch",
        "RunAutoCloudOnAppExit",
        "LoadLocalFileInfoCache",
        "EvaluateRemoteStorageSyncState",
        "BKickOtherPlayingSession",
        "AcceptAllEULAs",
        "AcceptEULA",
        "AddShortcut",
        "RemoveShortcut",
        "SetAchievement",
        "ClearAchievement",
        "StoreStats",
        "ResetAllStats",
        "IndicateAchievementProgress",
        "UploadLeaderboardScore",
        "CheckBetaPassword",
    ];

    /// The closed list: section 6.2 of the Phase 1 and Phase 2 specs, 4.1 of Phase 3 and
    /// 5.1 of Phase 4.
    #[test]
    fn only_the_listed_methods_are_resolved() {
        use crate::library;
        let user = [&NEEDED[..], &SIGN_IN, &library::USER_METHODS].concat();
        assert_eq!(
            user,
            [
                "GetLogonState",
                "LogOff",
                "NumGamesRunning",
                "SetLoginToken",
                "LogOn",
                "GetSubscribedApps",
                "BGetAppMinutesPlayed",
                "GetAppLastPlayedTime",
            ]
        );
        assert_eq!((GET_USER_IFACE, USER_CLASS), (8, "IClientUserMap"));
        assert_eq!(library::APPS_METHODS, ["GetAppData"]);
        assert_eq!(
            (GET_APPS_IFACE, library::APPS_CLASS),
            (17, "IClientAppsMap")
        );
        assert_eq!(
            library::MANAGER_METHODS,
            ["GetAppInstallState", "GetInstalledApps"]
        );
        assert_eq!(
            (GET_MANAGER_IFACE, library::MANAGER_CLASS),
            (43, "IClientAppManagerMap")
        );
        let content: Vec<_> = content::HOLD
            .iter()
            .chain(&content::CHANGE)
            .map(|m| (m.name, m.marks, m.size))
            .collect();
        #[rustfmt::skip]
        let want = [
            ("SetDownloadingEnabled", [0xC5C057CD, 0xC803F66F], None),
            ("GetDownloadingAppID", [0xAE86F2E8, 0xB0CC4A91], None),
            ("InstallApp", [0xDD9AF16D, 0xDFC08995], None),
            ("ChangeAppDownloadQueuePlacement", [0x9BD943AA, 0x9E23C668], None),
            ("StartValidatingApp", [0x507803D3, 0x52A77423], None),
            ("UninstallApp", [0x4505E2C8, 0x47312407], None),
            ("SetDownloadThrottleRateKbps", [0x7BDD20A3, 0x7E39D9AB], None),
            ("GetDownloadThrottleRateKbps", [0x1F585F34, 0x21B5573D], None),
            ("GetUpdateInfo", [0x27B7A56B, 0x29EB83CD], Some(248)),
            ("GetDownloadStats", [0x5AF3472C, 0x5D37E1D2], Some(540)),
            ("GetAppContentInfo", [0xF3C5DFD0, 0xF5E68BE4], None),
            ("GetAppInstallDir", [0x369A58D4, 0x38C4DD10], None),
            ("GetNumLibraryFolders", [0xAB50EB23, 0xADA5C40B], None),
            ("GetLibraryFolderPath", [0xF27C5D44, 0xF4D27131], None),
            ("BIsLibraryFolderMounted", [0xE13F518F, 0xE396DF82], None),
        ];
        assert_eq!(content, want);
        let social = SOCIAL.map(|(slot, class, methods)| {
            let methods: Vec<_> = methods.iter().map(|m| (m.name, m.marks, m.size)).collect();
            (slot, class, methods)
        });
        #[rustfmt::skip]
        let want = [
            (13, "IClientFriendsMap", vec![
                ("GetFriendArray", [0x80FD04D8, 0x82232000], None),
                ("GetFriendRelationship", [0xC7509DDB, 0xC867F4C7], None),
                ("GetFriendPersonaState", [0xBB9A6E86, 0xBCB20473], None),
                ("GetFriendPersonaName", [0x3063E884, 0x317BBD72], None),
                ("GetPlayerNickname", [0xE169AE35, 0xE28C184E], None),
                ("GetFriendGamePlayed", [0xE0CE1828, 0xE1FF467D], None),
                ("GetFriendGamePlayedExtraInfo", [0xA6127B95, 0xA77F38DC], None),
                ("GetFriendAvatarHash", [0x857CD7BA, 0x869959BB], None),
            ]),
            (69, "IClientSharedConnectionMap", vec![
                ("AllocateSharedConnection", [0x309E423E, 0x357151AC], None),
                ("ReleaseSharedConnection", [0x6BCDC51D, 0x70A1138C], None),
                ("RegisterServiceMethodHandler", [0xCD563E36, 0xD22E39B8], None),
                ("SendMessage", [0x8AD70A51, 0x8FAC11C7], None),
                ("BPopReceivedMessage", [0xC37B2BD8, 0xC854A160], None),
            ]),
            (52, "IClientUnifiedMessagesMap", vec![
                ("SendMethod", [0x3A827C55, 0x3E68FF95], None),
                ("GetMethodResponseInfo", [0x2E0D5B7E, 0x31F597C5], None),
                ("GetMethodResponseData", [0x10A0688D, 0x148B1ADE], None),
                ("ReleaseMethod", [0xA62F2683, 0xAA1AD4D8], None),
                ("SendNotification", [0x044E3DA5, 0x083B6600], None),
            ]),
        ];
        assert_eq!(social, want);
        assert_eq!(
            [
                social::GET_FRIENDS_IFACE,
                social::GET_LINK_IFACE,
                social::GET_REQUESTS_IFACE
            ],
            [13, 69, 52]
        );
        assert_eq!(
            [
                social::FRIENDS_CLASS,
                social::LINK_CLASS,
                social::REQUESTS_CLASS
            ],
            want.map(|w| w.1)
        );
        let mut resolved = [&user[..], &library::APPS_METHODS, &library::MANAGER_METHODS].concat();
        resolved.extend(content.iter().map(|m| m.0));
        resolved.extend(SOCIAL.iter().flat_map(|s| s.2).map(|m| m.name));
        assert!(NEVER_RESOLVED.iter().all(|name| !resolved.contains(name)));
        #[cfg(feature = "attended")]
        {
            assert_eq!(probe::USER_METHODS, ["BHasCachedCredentials"]);
            assert_eq!(probe::MANAGER_METHODS, ["GetNumInstalledApps"]);
        }
    }

    /// Bind the result in this order: the image must outlive the core.
    fn running(setup: Setup) -> (Test, SteamCore) {
        let (core, test) = setup.start();
        calls();
        (test, core.ok().unwrap())
    }

    fn rename(methods: &mut [(&'static str, usize)], name: &str) {
        methods.iter_mut().find(|m| m.0 == name).unwrap().0 = "Renamed";
    }

    const LOGIN: Login = Login {
        steam_id: STEAM_ID,
        account: c"ab",
        token: c"a.b.c",
    };

    #[test]
    fn log_on_hands_over_token_account_and_id() {
        let (_test, mut core) = running(Setup::good());
        assert!(core.can_sign_in());
        assert_eq!(core.log_on(&LOGIN), Ok(1));
        assert_eq!(calls(), ["set token", "log on"]);
        let login = world(|w| std::mem::take(&mut w.login));
        assert!(login == [("a.b.c".to_owned(), "ab".to_owned())]);
    }

    #[test]
    fn no_token_for_a_process_with_a_foreign_module() {
        use windows_sys::Win32::Foundation::FreeLibrary;
        let (test, mut core) = running(Setup::good());
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let planted = test.steam_dir.join("planted.dll");
        std::fs::copy(system.join("version.dll"), &planted).unwrap();
        let name = wide(planted.to_str().unwrap());
        // SAFETY: a copy of a system DLL.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), 0) };
        assert!(!module.is_null());
        for _ in 0..2 {
            let refused = Err(CoreError::Refused(Refusal::Signature));
            assert_eq!(core.log_on(&LOGIN), refused);
            #[cfg(feature = "attended")]
            assert!(core.check_modules().is_err());
        }
        assert_eq!(calls(), [""; 0]);
        // SAFETY: loaded above.
        unsafe { FreeLibrary(module) };
        assert_eq!(core.log_on(&LOGIN), Ok(1));
    }

    #[test]
    fn without_a_sign_in_method_the_core_still_runs() {
        for name in SIGN_IN {
            let mut setup = Setup::good();
            rename(&mut setup.user, name);
            let (_test, mut core) = running(setup);
            assert!(!core.can_sign_in());
            assert!(matches!(core.log_on(&LOGIN), Err(CoreError::Os { .. })));
            assert_eq!(calls(), [""; 0]);
            assert!(core.step(&mut |_| {}).is_ok());
        }
    }

    #[test]
    fn files_that_are_not_valves_are_refused_before_loading() {
        let id = unique_id();
        let _cleanup = KeyCleanup(id.clone());
        let key = ActiveProcess::new(format!("Software\\hushwisp-mock\\{id}\\ActiveProcess"));
        key.create().unwrap();
        let dir = TempDir::new();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        for name in [DLL, "tier0_s64.dll", "vstdlib_s64.dll"] {
            std::fs::copy(system.join("version.dll"), dir.join(name)).unwrap();
        }
        let site = Site {
            dir: Some(dir.to_path_buf()),
            lock: format!("Global\\hushwisp-core-mock-{id}"),
            key,
            stock: Stock {
                main: format!("hushwisp-fake-{id}.exe"),
                helper: None,
            },
        };
        let error = open(&site, &dir).err().unwrap();
        assert_eq!(error.error, CoreError::Refused(Refusal::Signature));
        assert_eq!((error.error.detail(), error.dirty), (9, false));
        // Nothing of it was loaded or is still open.
        std::fs::remove_file(dir.join(DLL)).unwrap();
        assert!(InstallLock::take(&site.lock).is_ok());
    }

    /// A row that can be compared.
    type Copied = (u32, Kind, u8, u32, u32, u32, String, String);

    fn read(core: &mut SteamCore, id: u32) -> (Result<AppRead, CoreError>, Vec<Copied>) {
        let mut rows = Vec::new();
        let result = core.read_app(id, &mut |r| {
            rows.push((
                r.id,
                r.kind,
                r.flags,
                r.minutes,
                r.last_played,
                r.art_time,
                r.name.to_owned(),
                r.art.to_owned(),
            ));
        });
        (result, rows)
    }

    fn set(id: u32, key: &'static str, value: &[u8]) {
        world(|w| w.data.insert((id, key), value.to_vec()));
    }

    const ALL_KNOWN: u8 = INSTALL_KNOWN | MINUTES_KNOWN | PLAYED_KNOWN;
    const ART: &str = "common/library_assets_full/library_capsule/image/english";

    #[test]
    fn owned_ids() {
        let (_test, mut core) = running(Setup::good());
        let mut ids = vec![5];
        core.owned(&mut ids).unwrap();
        assert!(ids.is_empty());
        world(|w| w.owned = vec![10, 20, 30]);
        core.owned(&mut ids).unwrap();
        assert_eq!(ids, [10, 20, 30]);
        assert_eq!(calls(), ["subscribed", "subscribed", "installed list"]);
        // A count that cannot be true.
        world(|w| w.owned_count = Some(u32::MAX));
        core.owned(&mut ids).unwrap();
        assert_eq!(ids.len(), 65_536);

        world(|w| w.overrun = Overrun::Ids);
        let overrun = core.owned(&mut ids).unwrap_err();
        assert!(matches!(overrun, CoreError::Os { op: "overrun", .. }));
        assert!(ids.is_empty());
    }

    #[test]
    fn installed_apps_of_others_are_added() {
        let (_test, mut core) = running(Setup::good());
        let mut ids = Vec::new();
        world(|w| {
            w.listed = vec![40, 20, 50, 40, 60];
            // 50 is only being installed, and the core knows nothing of 60.
            w.states = [(20, 4), (40, 6), (50, 2)].into();
        });
        // Right after a sign-in the core does not know the account's own apps yet.
        core.owned(&mut ids).unwrap();
        assert!(ids.is_empty());
        world(|w| w.owned = vec![30, 20, 10]);
        core.owned(&mut ids).unwrap();
        assert_eq!(ids, [30, 20, 10, 40]);

        // A count that cannot be true, and what a misread list could hold.
        world(|w| w.listed_count = Some(u32::MAX));
        core.owned(&mut ids).unwrap();
        assert_eq!(ids, [30, 20, 10, 40]);

        world(|w| w.overrun = Overrun::Installed);
        let overrun = core.owned(&mut ids).unwrap_err();
        assert!(matches!(overrun, CoreError::Os { op: "overrun", .. }));

        // Without the method, the account's own apps are still there.
        let mut setup = Setup::good();
        rename(&mut setup.manager, "GetInstalledApps");
        let (_test, mut core) = running(setup);
        world(|w| w.owned = vec![1]);
        core.owned(&mut ids).unwrap();
        assert_eq!(ids, [1]);
    }

    #[test]
    fn a_complete_app() {
        let (_test, mut core) = running(Setup::good());
        let art = format!("{}/capsule.jpg", "0a".repeat(20));
        set(10, "common/name", "Caf\u{e9}\u{202e} One\0rest".as_bytes());
        set(10, "common/type", b"Game\0");
        set(10, ART, art.as_bytes());
        set(10, "common/store_asset_mtime", b"1700000001\0");
        world(|w| {
            w.minutes.insert(10, 90);
            w.played.insert(10, 1_600_000_000);
            w.states.insert(10, 4 | 2);
        });
        // Whatever number the core returns, the text is the same.
        for result in [0, -1, 3, 9, i32::MAX] {
            world(|w| w.data_result = result);
            let (read, rows) = read(&mut core, 10);
            assert_eq!(read, Ok(AppRead::Listed));
            let flags = ALL_KNOWN | INSTALLED | UPDATE_NEEDED;
            let name = "Caf\u{e9} One".to_owned();
            let want = (
                10,
                Kind::Game,
                flags,
                90,
                1_600_000_000,
                1_700_000_001,
                name,
                art.clone(),
            );
            assert!(rows == [want]);
            assert!(!calls().contains(&"bad arguments"));
        }
    }

    #[test]
    fn incomplete_and_unlisted_apps() {
        let (_test, mut core) = running(Setup::good());
        assert_eq!(read(&mut core, 1).0, Ok(AppRead::NoInfo));
        set(2, "common/name", b"Only a name");
        assert_eq!(read(&mut core, 2).0, Ok(AppRead::NoInfo));
        set(3, "common/type", b"Music");
        assert_eq!(read(&mut core, 3).0, Ok(AppRead::Skipped));

        // Only a type, a refused art path, a time that is no number, and never played.
        set(4, "common/type", b"tool");
        set(4, ART, b"../../a.jpg");
        set(4, "common/store_asset_mtime", b"-5");
        world(|w| w.states.insert(4, 1));
        let (read4, rows) = read(&mut core, 4);
        assert_eq!(read4, Ok(AppRead::Listed));
        let flags = INSTALL_KNOWN | PLAYED_KNOWN;
        assert!(rows == [(4, Kind::Tool, flags, 0, 0, 0, String::new(), String::new())]);

        // No zero at the end, and cut inside a character.
        let mut long = vec![b'x'; 511];
        long.push(0xC3);
        set(5, "common/type", b"demo");
        set(5, "common/name", &long);
        let (_, rows) = read(&mut core, 5);
        assert!(rows[0].6 == format!("{}\u{fffd}", "x".repeat(511)));
    }

    #[test]
    fn an_overrun_is_an_error_and_gives_no_row() {
        for overrun in [Overrun::Text, Overrun::Total, Overrun::Recent] {
            let (_test, mut core) = running(Setup::good());
            set(10, "common/type", b"game");
            world(|w| w.overrun = overrun);
            let (result, rows) = read(&mut core, 10);
            assert!(matches!(result, Err(CoreError::Os { op: "overrun", .. })));
            assert!(rows.is_empty());
        }
    }

    #[test]
    fn a_missing_method_makes_one_value_unknown() {
        let known = |setup: Setup| {
            let (_test, mut core) = running(setup);
            set(10, "common/type", b"game");
            world(|w| w.minutes.insert(10, 5));
            assert!(core.owned(&mut Vec::new()).is_ok());
            let (result, rows) = read(&mut core, 10);
            assert_eq!(result, Ok(AppRead::Listed));
            assert!(core.can_sign_in());
            rows[0].2
        };
        assert_eq!(known(Setup::good()), ALL_KNOWN);
        for (name, flag) in [
            ("BGetAppMinutesPlayed", MINUTES_KNOWN),
            ("GetAppLastPlayedTime", PLAYED_KNOWN),
        ] {
            let mut setup = Setup::good();
            rename(&mut setup.user, name);
            assert_eq!(known(setup), ALL_KNOWN & !flag);
        }
        let mut setup = Setup::good();
        rename(&mut setup.manager, "GetAppInstallState");
        assert_eq!(known(setup), ALL_KNOWN & !INSTALL_KNOWN);
        let setup = Setup {
            manager_class: "IClientOtherMap",
            ..Setup::good()
        };
        assert_eq!(known(setup), ALL_KNOWN & !INSTALL_KNOWN);
    }

    #[test]
    fn without_ids_or_app_data_there_is_no_library() {
        let mut no_ids = Setup::good();
        rename(&mut no_ids.user, "GetSubscribedApps");
        let mut no_data = Setup::good();
        rename(&mut no_data.apps, "GetAppData");
        let other_class = Setup {
            apps_class: "IClientOtherMap",
            ..Setup::good()
        };
        for setup in [no_ids, no_data, other_class] {
            let (_test, mut core) = running(setup);
            let error = core.owned(&mut Vec::new()).unwrap_err();
            assert_eq!(error.park(), hushwisp_ipc::ParkReason::Failed);
            assert!(core.can_sign_in());
            assert_eq!(calls(), [""; 0]);
        }
    }

    #[test]
    fn retry_byte_and_library_hints() {
        let (_test, mut core) = running(Setup::good());
        let with = |byte: &[u8]| [&5i32.to_le_bytes()[..], byte].concat();
        world(|w| {
            w.callbacks = [
                (102, with(&[])),
                (102, with(&[0])),
                (102, with(&[1])),
                (102, with(&[2, 9, 9, 9])),
                (102, vec![1, 0, 0]),
            ]
            .into();
        });
        let mut seen = Vec::new();
        core.step(&mut |e| {
            if let CoreEvent::ConnectFailed { result, retrying } = e {
                seen.push((result, retrying));
            }
        })
        .unwrap();
        let (no, yes) = (Some(false), Some(true));
        assert_eq!(seen, [(5, None), (5, no), (5, yes), (5, yes), (0, None)]);

        // Both numberings of the public sources, with and without a payload.
        let ids = [1020094, 1020046, 1020070, 1280003, 1280006, 1280010];
        for id in ids {
            world(|w| w.callbacks = [(id, vec![]), (id, vec![1; 40]), (id + 1, vec![])].into());
            let mut hints = 0;
            core.step(&mut |e| hints += u32::from(matches!(e, CoreEvent::LibraryChanged)))
                .unwrap();
            assert_eq!(hints, 2, "{id}");
        }
    }

    #[test]
    fn events_about_downloads() {
        let (_test, mut core) = running(Setup::good());
        let state: Vec<u8> = [10u32, 6, 0x506, 12]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        let transfers = |first: u8| [&[first][..], &[1; 143]].concat();
        world(|w| {
            w.callbacks = [
                (1270006, state.clone()),
                (1270009, transfers(0)),
                (1270009, transfers(1)),
                // Another length: the host must look for itself.
                (1270006, state[..15].to_vec()),
                (1270006, [&state[..], &[0]].concat()),
                (1270006, vec![]),
                (1270009, transfers(0)[..143].to_vec()),
                (1270009, vec![0; 145]),
                (1270009, vec![]),
                // Comes all the time during a download.
                (1270010, vec![0; 16]),
            ]
            .into();
        });
        let mut seen = Vec::new();
        core.step(&mut |e| {
            seen.push(match e {
                CoreEvent::AppState {
                    app,
                    old,
                    state,
                    error,
                } => [app, old, state, error],
                CoreEvent::Transfers { on } => [on.into(), 0, 0, 0],
                _ => panic!("another event"),
            });
        })
        .unwrap();
        let (on, off) = ([1, 0, 0, 0], [0; 4]);
        let want = [[10, 6, 0x506, 12], off, on, on, on, on, on, on, on];
        assert_eq!(seen, want);
    }

    #[test]
    fn events_about_friends_and_messages() {
        const FRIEND: u64 = 0x0110_0001_0000_0008;
        let friend = |id: u64| [id.to_le_bytes(), [9; 8]].concat();
        let numbers = |n: &[u32]| n.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
        let nothing = [""; 0];
        for (id, data, want) in [
            (304, friend(FRIEND), &["friend 8"][..]),
            (304, friend(0x0110_0001_0000_0000), &nothing),
            // A group, and an account of another kind.
            (304, friend(0x0170_0000_0000_0008), &nothing),
            (304, friend(0x0110_0002_0000_0008), &nothing),
            (304, friend(FRIEND)[..15].to_vec(), &["friends"]),
            (304, [friend(FRIEND), vec![0]].concat(), &["friends"]),
            (304, vec![], &["friends"]),
            (1010019, vec![9; 16], &["friends"]),
            (1010019, vec![], &["friends"]),
            (1160001, vec![9; 4], &["link"]),
            (1160001, vec![], &["link"]),
            (1020071, numbers(&[5, 1]), &["news"]),
            (1020071, numbers(&[5, 0]), &nothing),
            (1020071, numbers(&[1, 1, 1]), &nothing),
            (1020071, vec![1; 7], &nothing),
            (1020071, vec![], &nothing),
            (1020060, numbers(&[1, 0, 0]), &["news"]),
            (1020060, numbers(&[0, 1, 0]), &["news"]),
            (1020060, numbers(&[0, 0, 1]), &["news"]),
            (1020060, numbers(&[0, 0, 0]), &nothing),
            (1020060, numbers(&[1, 1]), &nothing),
            (1020060, vec![1; 13], &nothing),
            (1020060, vec![], &nothing),
            // Would carry a token for web pages.
            (1020042, vec![1; 1025], &nothing),
        ] {
            let (_test, mut core) = running(Setup::good());
            let len = data.len();
            world(|w| w.callbacks = [(id, data)].into());
            let mut seen = Vec::new();
            core.step(&mut |e| {
                seen.push(match e {
                    CoreEvent::FriendChanged(id) => format!("friend {id}"),
                    CoreEvent::FriendsChanged => "friends".to_owned(),
                    CoreEvent::LinkMessage => "link".to_owned(),
                    CoreEvent::News => "news".to_owned(),
                    _ => panic!("another event"),
                });
            })
            .unwrap();
            assert_eq!(seen, want, "{id} with {len} bytes");
        }
    }

    #[test]
    fn a_payload_without_data_is_not_read() {
        for (id, len, some) in [(304, 16, true), (1020060, 12, false), (1020071, 8, false)] {
            let msg = CallbackMsg {
                user: USER,
                id,
                data: std::ptr::null(),
                len,
            };
            // SAFETY: no data.
            assert_eq!(unsafe { msg.event() }.is_some(), some, "{id}");
        }
    }

    #[test]
    fn social_reach_needs_every_method_in_the_known_form() {
        // With the gate for the link shut, and then open.
        let check = |setup: Setup, want: SocialReach, what: &str| {
            let (_test, mut core) = running(setup);
            let shut = match want {
                SocialReach::Full => SocialReach::Read,
                want => want,
            };
            assert_eq!(core.social_can(), 0);
            core.social.open_gates(false, false, false);
            assert_eq!(core.social_reach().code(), shut.code(), "{what}");
            core.social.open_gates(true, false, false);
            assert_eq!(core.social_reach().code(), want.code(), "{what}");
            assert_eq!(core.social_can(), 0);
            // Not a reason to refuse anything else.
            assert!(core.can_sign_in() && core.reach() != Reach::None);
            calls();
            if want == SocialReach::None {
                assert!(core.friends(&mut Vec::new()).is_err());
                assert!(core.friend(8, &mut |_| {}).is_err());
            }
            if want != SocialReach::Full {
                social_calls::nothing_of_the_chat_works(&mut core);
            }
            assert_eq!(
                calls().iter().find(|&&c| c != "logon state"),
                None,
                "{what}"
            );
        };
        let tested = || Setup {
            tested: true,
            ..Setup::good()
        };
        check(tested(), SocialReach::Full, "a listed build");
        check(Setup::good(), SocialReach::Read, "another build");
        for which in 0..3 {
            let less = match which {
                0 => SocialReach::None,
                _ => SocialReach::Read,
            };
            let mut setup = tested();
            setup.social[which].0 = "IClientOtherMap";
            check(setup, less, "another class");
            for i in 0..tested().social[which].1.len() {
                let mut setup = tested();
                let method = &mut setup.social[which].1[i];
                let name = std::mem::replace(&mut method.0, "Renamed");
                check(setup, less, name);
                for mark in 0..2 {
                    let mut setup = tested();
                    setup.social[which].1[i].1[mark] ^= 1;
                    check(setup, less, name);
                }
            }
        }
    }

    #[test]
    fn only_a_listed_build_is_asked_for_the_connection() {
        for (tested, want) in [
            (false, &["get friends"][..]),
            (true, &["get friends", "get link", "get requests"]),
        ] {
            let (core, _test) = Setup {
                tested,
                ..Setup::good()
            }
            .start();
            let calls = calls();
            let (friends, play) = calls[5..].split_at(want.len());
            assert_eq!(friends, want);
            let ifaces = ["get utils", "get storage", "get config", "get stats"];
            // The last two only for the live test of their gate.
            let asked = if cfg!(feature = "attended") { 4 } else { 2 };
            assert_eq!(play, if tested { &ifaces[..asked] } else { &[] });
            // Before the image goes.
            assert!(core.is_ok());
            drop(core);
        }
    }

    #[cfg(feature = "attended")]
    #[test]
    fn a_live_test_opens_only_its_own_gates() {
        use hushwisp_ipc::{MAY_ANNOUNCE, MAY_SAY};
        let (_test, mut core) = running(Setup {
            tested: true,
            ..Setup::good()
        });
        for (test, can) in [
            (SocialTest::Link, 0),
            (SocialTest::State, MAY_ANNOUNCE),
            (SocialTest::Chat, MAY_ANNOUNCE | MAY_SAY),
        ] {
            core.social_test(test);
            assert!(core.social_reach() == SocialReach::Full);
            assert_eq!(core.social_can(), can);
        }
    }

    #[test]
    fn the_brake_only_ever_sends_a_zero() {
        let (_test, mut core) = running(Setup::good());
        assert_eq!(core.reach(), Reach::Hold, "not a listed build");
        world(|w| w.downloading = 10);
        for _ in 0..2 {
            assert_eq!(core.hold(), Ok(()));
        }
        assert_eq!(core.downloading(), Ok(10));
        world(|w| w.switch_result = 0);
        let error = core.hold().unwrap_err();
        assert!(matches!(error, CoreError::Os { op: "hold", .. }));
        assert_eq!(calls(), ["switch", "switch", "downloading", "switch"]);
        assert_eq!(world(|w| w.switched.clone()), [0; 3]);
    }

    #[test]
    fn reach_needs_every_method_in_the_known_form() {
        let check = |setup: Setup, want: Reach, what: &str| {
            let (_test, mut core) = running(setup);
            assert_eq!(core.reach(), want, "{what}");
            assert!(core.can_sign_in() && core.owned(&mut Vec::new()).is_ok());
            calls();
            if want == Reach::None {
                assert!(core.hold().is_err() && core.downloading().is_err());
                assert_eq!(calls(), [""; 0], "{what}");
            }
        };
        let tested = || Setup {
            tested: true,
            ..Setup::good()
        };
        check(tested(), Reach::Change, "a listed build");
        check(Setup::good(), Reach::Hold, "another build");
        let other_class = Setup {
            manager_class: "IClientOtherMap",
            ..tested()
        };
        check(other_class, Reach::None, "another class");

        let without = |name: &str| match content::HOLD.iter().any(|m| m.name == name) {
            true => Reach::None,
            false => Reach::Hold,
        };
        // Each number and each size.
        for i in 0..tested().marks.len() {
            let mut setup = tested();
            let (name, bytes) = &mut setup.marks[i];
            *bytes.last_mut().unwrap() ^= 1;
            let name = *name;
            check(setup, without(name), name);
        }
        for m in content::HOLD.iter().chain(&content::CHANGE) {
            let mut setup = tested();
            rename(&mut setup.manager, m.name);
            check(setup, without(m.name), m.name);
        }
    }

    /// A signed-in core on a listed build, with app 10 installed below the folder of Steam and
    /// app 20 not installed. The gates are open.
    fn content_ready() -> (Test, SteamCore) {
        let (test, mut core) = running(Setup {
            tested: true,
            ..Setup::good()
        });
        guard::fake::install(&test.steam_dir, 10, "Game");
        let steam = test.steam_dir.to_str().unwrap().to_owned();
        world(|w| {
            w.logon = 4;
            w.states = [(10, 4), (20, 1)].into();
            w.data.insert((20, "common/type"), b"game".to_vec());
            w.data.insert((20, "config/installdir"), b"New".to_vec());
            w.data.insert((10, "config/installdir"), b"game".to_vec());
            let dir = format!(r"{steam}\steamapps\common\Game");
            w.disk.folders = vec![String::new(), steam];
            w.disk.installed.insert(10, (1, 1000, dir));
            w.disk.needed.insert(20, 500);
        });
        core.content.set_gates(true);
        (test, core)
    }

    fn sent() -> Vec<(&'static str, Vec<i64>)> {
        world(|w| std::mem::take(&mut w.disk.sent))
    }

    const INSTALL: Order = Order::Install { app: 20, folder: 1 };

    #[test]
    fn orders_and_their_arguments() {
        let (_test, mut core) = content_ready();
        world(|w| w.set_state(30, 6));
        let orders = [
            (INSTALL, ("install", vec![20, 1, 0])),
            (Order::Go(30), ("place", vec![30, 1])),
            (Order::Verify(10), ("verify", vec![10])),
            (Order::Uninstall(10), ("uninstall", vec![10])),
            (Order::Limit(0), ("set throttle", vec![0, 1])),
            (Order::Limit(5000), ("set throttle", vec![5000, 1])),
            (
                Order::Limit(100_000_000),
                ("set throttle", vec![100_000_000, 1]),
            ),
        ];
        for (order, want) in &orders {
            world(|w| w.disk.code = 0);
            assert_eq!(core.order(order), Ok(Answer::Sent));
            assert_eq!(sent(), std::slice::from_ref(want));
            // The core says no. Two of the methods say why.
            world(|w| w.disk.code = 16);
            let why = u8::from(matches!(want.0, "install" | "uninstall")) * 16;
            assert_eq!(core.order(order), Ok(Answer::No(Why::Steam, why)));
            assert_eq!(sent().len(), 1);
        }
        assert!(!calls().contains(&"bad arguments"));
        assert_eq!(world(|w| w.switched.clone()), [0; 0], "never switched on");
    }

    #[test]
    fn the_limit_of_steam_is_read_once_and_never_unlimited_by_accident() {
        for (stored, want) in [(7000, 7000), (0, 0), (-1, 0), (i32::MAX, 100_000_000)] {
            let (_test, mut core) = content_ready();
            world(|w| w.disk.stored_limit = stored);
            let limit = Order::Limit(hushwisp_ipc::LIMIT_OF_STEAM);
            assert_eq!(core.order(&limit), Ok(Answer::Sent));
            world(|w| w.disk.stored_limit = 1);
            assert_eq!(core.order(&limit), Ok(Answer::Sent));
            assert_eq!(sent(), vec![("set throttle", vec![want, 1]); 2]);
            let read = calls().iter().filter(|c| **c == "get throttle").count();
            assert_eq!(read, 1);
        }
    }

    #[test]
    fn shut_gates_refuse_every_order() {
        let (_test, mut core) = content_ready();
        core.content.set_gates(false);
        assert_eq!(core.reach(), Reach::Change);
        let unsupported = Ok(Answer::No(Why::Unsupported, 0));
        for order in [
            INSTALL,
            Order::Go(10),
            Order::Verify(10),
            Order::Uninstall(10),
            Order::Limit(1),
        ] {
            assert_eq!(core.order(&order), unsupported);
        }
        for app in [10, 20] {
            let facts = core.facts(app).ok().unwrap();
            assert_eq!((facts.can, facts.why), (0, Why::Unsupported));
        }
        assert_eq!(sent(), []);
    }

    #[test]
    fn without_reach_nothing_is_called() {
        for setup in [
            Setup::good(),
            Setup {
                manager_class: "IClientOtherMap",
                ..Setup::good()
            },
        ] {
            let hold = setup.manager_class == "IClientAppManagerMap";
            let (_test, mut core) = running(setup);
            core.content.set_gates(true);
            world(|w| {
                w.logon = 4;
                w.states.insert(10, 4);
            });
            assert!(core.progress(10, Act::Update).ok().unwrap().is_none());
            assert_eq!(core.rate(), Ok(0));
            let mut folders = Vec::new();
            assert_eq!(core.folders(&mut folders), Ok(()));
            assert!(folders.is_empty());
            let facts = core.facts(10).ok().unwrap();
            assert_eq!((facts.can, facts.why), (0, Why::Unsupported));
            assert_eq!(core.app_state(10).ok(), hold.then_some(4));
            for order in [INSTALL, Order::Uninstall(10), Order::Limit(1)] {
                let no = Ok(Answer::No(Why::Unsupported, 0));
                assert_eq!(core.order(&order), no);
            }
            let allowed = ["install state", "logon state", "games"];
            assert!(calls().iter().all(|call| allowed.contains(call)));
        }
    }

    #[test]
    fn each_check_stops_the_call() {
        let install = INSTALL;
        let go = Order::Go(30);
        let uninstall = Order::Uninstall(10);
        type Damage = fn(&mut World);
        let checks: [(Order, Damage, Why); 21] = [
            (install, |w| w.logon = 3, Why::SignedOut),
            (install, |w| w.games = 1, Why::GameRuns),
            (install, |w| w.games = -1, Why::GameRuns),
            (install, |w| w.data.clear(), Why::State),
            (install, |w| w.set_state(20, 0x402), Why::State),
            (install, |w| w.disk.unmounted = true, Why::Folder),
            (install, |w| w.disk.folders[1].push('x'), Why::Folder),
            (install, |w| w.disk.folder_count = Some(1), Why::Folder),
            (install, |w| w.disk.folder_count = Some(-1), Why::Folder),
            (install, |w| w.disk.folder_count = Some(9999), Why::Folder),
            (install, |w| w.disk.needed.clear(), Why::NoSize),
            (install, |w| w.set_needed(20, 1 << 53), Why::NoSize),
            (install, |w| w.set_needed(20, 1 << 52), Why::Space),
            (
                install,
                |w| drop(w.data.insert((20, "config/installdir"), b"Game".to_vec())),
                Why::Folder,
            ),
            (
                install,
                |w| drop(w.data.remove(&(20, "config/installdir"))),
                Why::Folder,
            ),
            (install, |w| replace(w, 20), Why::Unsupported),
            (Order::Verify(10), |w| replace(w, 10), Why::Unsupported),
            (go, |_| {}, Why::State),
            (Order::Verify(10), |w| w.set_state(10, 0x104), Why::State),
            (uninstall, |w| w.set_state(10, 6), Why::State),
            (uninstall, |w| w.logon = 5, Why::SignedOut),
        ];
        for (i, (order, damage, want)) in checks.into_iter().enumerate() {
            let (test, mut core) = content_ready();
            std::fs::write(test.steam_dir.join(r"steamapps\common\Game\x"), "").unwrap();
            world(damage);
            assert_eq!(core.order(&order), Ok(Answer::No(want, 0)), "{i}");
            assert_eq!(sent(), [], "{i}");
        }
    }

    fn replace(w: &mut World, app: u32) {
        let key = (app, "config/replaceinstalledappid");
        w.data.insert(key, b"30".to_vec());
    }

    #[test]
    fn a_licence_of_a_dlc_counts_if_it_would_come_along() {
        const LIST: &str = "extended/listofdlc";
        let order = |owned: &[u32], list: &[u8], damage: fn(&mut World)| {
            let (_test, mut core) = content_ready();
            world(|w| {
                w.owned = owned.to_vec();
                w.data.insert((20, LIST), list.to_vec());
                for dlc in [21, 22] {
                    w.data.insert((dlc, "common/type"), b"dlc".to_vec());
                }
                damage(w);
            });
            let answer = core.order(&INSTALL).unwrap();
            assert_eq!(sent().len(), usize::from(answer == Answer::Sent));
            assert!(!calls().contains(&"bad arguments"));
            answer
        };
        let no = Answer::No(Why::Eula, 0);
        let licence: fn(&mut World) =
            |w| drop(w.data.insert((22, "common/eulas/1/url"), b"x".to_vec()));
        assert_eq!(order(&[20, 21, 22], b"21,22", |_| {}), Answer::Sent);
        assert_eq!(order(&[20, 21, 22], b"21,22", licence), no);
        assert_eq!(order(&[20, 21, 22], b" 21, 22,", licence), no);
        assert_eq!(order(&[20, 21], b"21,22", licence), Answer::Sent);
        assert_eq!(order(&[], b"21,22", licence), no, "a game of the family");
        assert_eq!(order(&[20, 22, 23], b"23", |_| {}), no, "unknown DLC");
        for list in [
            &b"21;22"[..],
            b"x",
            b"\xFF",
            &[b'1'; 65_535],
            &[b','; 65_536],
        ] {
            assert_eq!(order(&[20], list, |_| {}), no);
        }
    }

    #[test]
    fn an_uninstall_that_would_reach_a_lender_is_refused() {
        // State of the app that lends a depot, and whether the game may go.
        for (state, want) in [
            (Some(4), Answer::Sent),
            (Some(6), Answer::Sent),
            (Some(0x44), Answer::No(Why::Shared, 0)),
            (Some(0x40), Answer::No(Why::Shared, 0)),
            (Some(0), Answer::No(Why::Shared, 0)),
            // Not known to the core, so it skips that one.
            (Some(1), Answer::Sent),
            (None, Answer::No(Why::Shared, 0)),
        ] {
            let (test, mut core) = content_ready();
            let shared = r#""SharedDepots" { "98" "40" "99" "30" }"#;
            let text = guard::fake::acf(10, "Game", &guard::fake::DEPOTS, shared);
            std::fs::write(test.steam_dir.join("steamapps/appmanifest_10.acf"), text).unwrap();
            world(|w| {
                w.set_state(40, 4);
                w.states.extend(state.map(|state| (30, state)));
            });
            assert_eq!(core.order(&Order::Uninstall(10)), Ok(want), "{state:?}");
            assert_eq!(sent().len(), usize::from(want == Answer::Sent));
            let can = core.facts(10).ok().unwrap().can & hushwisp_ipc::CAN_UNINSTALL;
            assert_eq!(can != 0, want == Answer::Sent);
        }
    }

    #[test]
    fn a_library_folder_that_we_cannot_read_stops_an_uninstall() {
        for (extra, want) in [
            ("", Answer::Sent), // a hole
            (r"relative\folder", Answer::No(Why::Folder, 0)),
        ] {
            let (_test, mut core) = content_ready();
            world(|w| w.disk.folders.push(extra.to_owned()));
            assert_eq!(core.order(&Order::Uninstall(10)), Ok(want), "{extra}");
        }
    }

    #[test]
    fn a_damaged_list_of_files_stops_an_uninstall() {
        let (test, mut core) = content_ready();
        let path = test.steam_dir.join("depotcache/12_5.manifest");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[10] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        let no = Ok(Answer::No(Why::Files, 0));
        assert_eq!(core.order(&Order::Uninstall(10)), no);
        assert_eq!(sent(), []);
    }

    #[test]
    fn a_licence_under_any_number_is_found() {
        let keys = (0..10).flat_map(|n| ["id", "url"].map(|k| format!("common/eulas/{n}/{k}")));
        for key in keys {
            // Lives as long as the test program, which is short.
            let key: &'static str = key.leak();
            for value in [&b"x"[..], b"\0x"] {
                let (_test, mut core) = content_ready();
                set(20, key, value);
                let no = Ok(Answer::No(Why::Eula, 0));
                assert_eq!(core.order(&INSTALL), no, "{key}");
                world(|w| w.set_state(20, 0x402));
                assert_eq!(core.order(&Order::Go(20)), no, "{key}");
                assert_eq!(sent(), []);
            }
        }
        let mut setup = Setup {
            tested: true,
            ..Setup::good()
        };
        rename(&mut setup.apps, "GetAppData");
        let (_test, mut core) = running(setup);
        core.content.set_gates(true);
        world(|w| {
            w.logon = 4;
            w.states.insert(20, 0x402);
        });
        let no = Ok(Answer::No(Why::Eula, 0));
        assert_eq!(core.order(&Order::Go(20)), no, "cannot be found out");
    }

    #[test]
    fn an_uninstall_looks_at_the_disk_every_time() {
        type Damage = fn(&mut World, &Path);
        let damages: [(Damage, Why); 10] = [
            (
                |_, steam| {
                    let text = guard::fake::acf(10, "Game", &guard::fake::DEPOTS, "");
                    let text = text.replace("\"3\"", "\"4\"");
                    std::fs::write(steam.join("steamapps/appmanifest_10.acf"), text).unwrap();
                },
                Why::Files,
            ),
            (
                |w, steam| {
                    let more = steam.to_str().unwrap().to_owned();
                    w.disk.folders.extend(vec![more; 26]);
                },
                Why::Folder,
            ),
            (
                |w, _| w.disk.installed.get_mut(&10).unwrap().0 = 0,
                Why::Folder,
            ),
            (
                |w, _| w.disk.installed.get_mut(&10).unwrap().0 = -1,
                Why::Folder,
            ),
            (|w, _| w.disk.unmounted = true, Why::Folder),
            (|w, _| w.disk.path_len = Some(0), Why::Folder),
            (
                |w, steam| {
                    let steam = steam.to_str().unwrap().to_owned();
                    w.disk.installed.get_mut(&10).unwrap().2 = steam;
                },
                Why::Folder,
            ),
            (
                |_, steam| {
                    let text = guard::fake::acf(11, "game", &[], "");
                    std::fs::write(steam.join("steamapps/appmanifest_11.acf"), text).unwrap();
                },
                Why::Shared,
            ),
            (
                |_, steam| {
                    std::fs::remove_file(steam.join("steamapps/appmanifest_10.acf")).unwrap();
                },
                Why::Files,
            ),
            (
                |_, steam| std::fs::remove_file(steam.join("depotcache/12_5.manifest")).unwrap(),
                Why::Files,
            ),
        ];
        for (i, (damage, want)) in damages.into_iter().enumerate() {
            let (test, mut core) = content_ready();
            let facts = core.facts(10).ok().unwrap();
            let can = hushwisp_ipc::CAN_VERIFY | hushwisp_ipc::CAN_UNINSTALL;
            assert_eq!((facts.can, facts.why), (can, Why::None));
            world(|w| damage(w, &test.steam_dir));
            let no = Ok(Answer::No(want, 0));
            assert_eq!(core.order(&Order::Uninstall(10)), no, "{i}");
            assert_eq!(sent(), [], "{i}");
            assert!(core.facts(10).ok().unwrap().why == want);
        }
    }

    #[test]
    fn facts_of_apps() {
        let (test, mut core) = content_ready();
        let facts = core.facts(10).ok().unwrap();
        assert_eq!((facts.state, facts.needed, facts.on_disk), (4, 0, 1000));
        let dir = test.steam_dir.join(r"steamapps\common\Game");
        assert!(Path::new(&facts.path) == dir);
        let facts = core.facts(20).ok().unwrap();
        assert_eq!((facts.state, facts.needed, facts.on_disk), (1, 500, 0));
        assert_eq!(
            (facts.can, facts.why),
            (hushwisp_ipc::CAN_INSTALL, Why::None)
        );
        assert!(facts.path.is_empty());
        assert_eq!(core.app_state(10), Ok(4));
    }

    #[test]
    fn library_folders() {
        let (test, mut core) = content_ready();
        let steam = test.steam_dir.to_str().unwrap().to_owned();
        world(|w| {
            w.disk.folders.extend([
                r"relative\folder".to_owned(),
                format!(r"{steam}\missing"),
                format!(r"{steam}\..\up"),
            ]);
        });
        let mut folders = Vec::new();
        // Twice, because the old ones must go.
        for _ in 0..2 {
            core.folders(&mut folders).unwrap();
            let found: Vec<_> = folders.iter().map(|f| (f.index, f.usable)).collect();
            assert_eq!(found, [(1, true), (3, false)]);
        }
        assert!(folders[0].path == steam && folders[0].free > 0);
        assert!(folders[0].total >= folders[0].free);
        assert!((folders[1].free, folders[1].total) == (0, 0));

        world(|w| w.disk.path_len = Some(1024));
        core.folders(&mut folders).unwrap();
        assert!(folders.is_empty(), "it did not fit");
        world(|w| {
            w.disk.path_len = None;
            w.disk.folders = vec![steam; 30];
        });
        core.folders(&mut folders).unwrap();
        assert_eq!(folders.len(), 26);
    }

    #[test]
    fn progress_and_rate() {
        let (_test, mut core) = content_ready();
        assert!(core.progress(10, Act::Update).ok().unwrap().is_none());
        assert_eq!(core.rate(), Ok(0));
        world(|w| {
            let mut info = vec![0; 0xF8];
            info[0x80] = 3;
            info[0x88] = 7;
            info[0x3C] = 12;
            w.disk.info = info;
            w.disk.stats = vec![0xEE; 0x21C];
            w.disk.stats[4..8].copy_from_slice(&1234u32.to_le_bytes());
        });
        let p = core.progress(10, Act::Update).ok().unwrap().unwrap();
        assert!((p.part, p.done, p.total, p.error) == (hushwisp_ipc::Part::Download, 3, 7, 12));
        assert_eq!(core.rate(), Ok(1234));
        world(|w| w.disk.info[0x80] = 8);
        assert!(core.progress(10, Act::Update).ok().unwrap().is_none());
    }

    #[test]
    fn an_overrun_stops_everything_before_the_call() {
        let overrun = |method, which| {
            let (_test, mut core) = content_ready();
            world(|w| w.disk.overrun = Some((method, which)));
            let is_overrun = |e: CoreError| matches!(e, CoreError::Os { op: "overrun", .. });
            let checked = [
                core.progress(10, Act::Verify).err(),
                core.rate().err(),
                core.folders(&mut Vec::new()).err(),
                core.facts(10).err(),
                core.order(&INSTALL).err(),
                core.order(&Order::Uninstall(10)).err(),
            ];
            assert_eq!(
                sent().is_empty(),
                !matches!(method, "update info" | "stats" | "install dir")
            );
            checked.map(|e| e.is_some_and(is_overrun))
        };
        let (y, n) = (true, false);
        assert_eq!(overrun("update info", 0), [y, n, n, n, n, n]);
        assert_eq!(overrun("stats", 0), [n, y, n, n, n, n]);
        assert_eq!(overrun("folder path", 0), [n, n, y, y, y, y]);
        assert_eq!(overrun("install dir", 0), [n, n, n, y, n, y]);
        for which in 0..4 {
            assert_eq!(overrun("content info", which), [n, n, n, y, y, y]);
        }
    }

    #[cfg(feature = "attended")]
    #[test]
    fn a_content_test_only_touches_the_test_app() {
        let (_test, mut core) = content_ready();
        let no = Ok(Answer::No(Why::Unsupported, 0));
        world(|w| {
            w.states.insert(480, 1);
            w.owned = vec![480];
            w.data.insert((480, "common/type"), b"game".to_vec());
            w.data.insert((480, "config/installdir"), b"Test".to_vec());
            w.disk.needed.insert(480, 500);
        });
        let test_app = Order::Install {
            app: 480,
            folder: 1,
        };
        // Even though the gates are open here.
        for app in [None, Some(10), Some(0)] {
            assert_eq!(core.content_test(app, true), Ok(false));
            for order in [test_app, INSTALL, Order::Uninstall(10), Order::Limit(1)] {
                assert_eq!(core.order(&order), no);
            }
        }
        assert_eq!(core.content_test(Some(480), false), Ok(true));
        for order in [
            INSTALL,
            Order::Verify(10),
            Order::Uninstall(10),
            Order::Go(1007),
        ] {
            assert_eq!(core.order(&order), no);
        }
        assert_eq!(sent(), []);
        assert_eq!(core.order(&test_app), Ok(Answer::Sent));
        assert_eq!(core.order(&Order::Limit(5000)), Ok(Answer::Sent));
        assert_eq!(sent().len(), 2);
        // The other checks stay.
        set(480, "common/eulas/3/id", b"x");
        assert_eq!(core.order(&test_app), Ok(Answer::No(Why::Eula, 0)));
        assert_eq!(core.facts(10).ok().unwrap().can, 0);
    }

    #[cfg(feature = "attended")]
    #[test]
    fn a_content_test_never_removes_what_the_owner_installed() {
        let ready = || {
            let (test, mut core) = content_ready();
            guard::fake::install(&test.steam_dir, 480, "Test");
            let dir = test.steam_dir.join(r"steamapps\common\Test");
            world(|w| {
                w.owned = vec![480];
                w.data.insert((480, "common/type"), b"game".to_vec());
                w.data.insert((480, "config/installdir"), b"Test".to_vec());
                w.set_state(480, 4);
                let dir = dir.to_str().unwrap().to_owned();
                w.disk.installed.insert(480, (1, 1000, dir));
            });
            assert_eq!(core.content_test(None, true), Ok(false));
            (test, core)
        };
        let uninstall = Order::Uninstall(480);
        let no = Ok(Answer::No(Why::Unsupported, 0));
        let (_test, mut core) = ready();
        assert_eq!(core.content_test(Some(480), false), Ok(false));
        for order in [uninstall, Order::Verify(480), Order::Limit(1)] {
            assert_eq!(core.order(&order), no);
        }
        // An earlier test has installed it.
        assert_eq!(core.content_test(Some(480), true), Ok(true));
        assert_eq!(core.order(&uninstall), Ok(Answer::Sent));
        assert_eq!(core.content_test(Some(1007), true), Ok(false));
        assert_eq!(core.order(&uninstall), no);

        // The conditions that stay for it, and those of an app that is not there.
        let conditions: [fn(&mut World); 5] = [
            |w| w.owned.clear(),
            |w| drop(w.data.remove(&(480, "common/type"))),
            |w| drop(w.data.insert((480, "common/eulas/0/id"), b"x".to_vec())),
            |w| w.set_state(480, 1),
            |w| {
                w.set_state(480, 0);
                w.set_needed(480, 500_000_000);
            },
        ];
        for (i, damage) in conditions.into_iter().enumerate() {
            let (_test, mut core) = ready();
            world(damage);
            assert_eq!(core.content_test(Some(480), true), Ok(false), "{i}");
        }

        // This run installs it, but only if the core has taken the order.
        let (_test, mut core) = ready();
        world(|w| {
            w.set_state(480, 1);
            w.set_needed(480, 500);
        });
        assert_eq!(core.content_test(Some(480), false), Ok(true));
        let install = Order::Install {
            app: 480,
            folder: 1,
        };
        world(|w| w.disk.code = 5);
        assert_eq!(core.order(&install), Ok(Answer::No(Why::Steam, 5)));
        world(|w| w.disk.code = 0);
        assert_eq!(core.order(&uninstall), no);
        assert_eq!(core.order(&install), Ok(Answer::Sent));
        world(|w| w.set_state(480, 4));
        assert_eq!(core.order(&uninstall), Ok(Answer::Sent));
    }

    #[cfg(feature = "attended")]
    #[test]
    fn finds_a_test_app() {
        let (_test, mut core) = content_ready();
        assert_eq!(core.find_test_app(), Ok(None));
        world(|w| {
            w.owned = vec![480, 1007];
            for app in [480, 1007] {
                w.data.insert((app, "common/type"), b"tool".to_vec());
                w.disk.needed.insert(app, 499_999_999);
            }
        });
        assert_eq!(core.find_test_app(), Ok(Some(1007)));
        let damages: [fn(&mut World); 6] = [
            |w| w.owned = vec![480],
            |w| w.set_state(1007, 4),
            |w| w.set_state(1007, 0x402),
            |w| w.set_needed(1007, 500_000_000),
            |w| w.set_needed(1007, 0),
            |w| drop(w.data.insert((1007, "common/eulas/9/url"), b"x".to_vec())),
        ];
        for (i, damage) in damages.into_iter().enumerate() {
            world(damage);
            assert_eq!(core.find_test_app(), Ok(Some(480)), "{i}");
            world(|w| {
                w.owned = vec![480, 1007];
                w.states.remove(&1007);
                w.disk.needed.insert(1007, 5);
                w.data.remove(&(1007, "common/eulas/9/url"));
            });
            assert_eq!(core.find_test_app(), Ok(Some(1007)), "{i}");
        }
        assert_eq!(sent(), []);
        world(|w| w.disk.stored_limit = 5);
        assert_eq!(core.stored_limit(), Ok(Some(5)));
    }

    #[cfg(feature = "attended")]
    #[test]
    fn what_the_core_says_against_the_disk() {
        let (test, mut core) = content_ready();
        assert!(core.probe(None).content.is_none());
        core.read_content(10).unwrap();
        core.read_content(20).unwrap();
        let shares = core.probe(None).content.unwrap();
        let want = crate::ContentShares {
            folder_equal: 100,
            size_equal: 100,
            manifests_whole: true,
            folder_named: 100,
            all_removable: true,
            refused_shared: false,
            refused_files: false,
            refused_folder: false,
            licence_found: false,
            dlc_found: false,
            dlc_licence_found: false,
            idle: 100,
            longest_ms: shares.longest_ms,
            longest_removable_ms: shares.longest_removable_ms,
        };
        assert_eq!(shares, want);

        // An app that needs an update could not be uninstalled anyway.
        world(|w| w.set_state(10, 6));
        core.read_content(10).unwrap();
        assert!(core.probe(None).content.unwrap().all_removable);
        world(|w| w.set_state(10, 4));

        set(20, "extended/listofdlc", b"21");
        core.read_content(20).unwrap();
        let shares = core.probe(None).content.unwrap();
        assert!(shares.dlc_found && !shares.dlc_licence_found && !shares.licence_found);
        set(21, "common/eulas/2/id", b"x");
        core.read_content(20).unwrap();
        let shares = core.probe(None).content.unwrap();
        assert!(shares.dlc_licence_found && !shares.licence_found);

        set(20, "common/eulas/2/id", b"x");
        set(10, "config/installdir", b"other");
        world(|w| {
            w.states.insert(20, 0x402);
            w.disk.installed.get_mut(&10).unwrap().1 = 999;
        });
        std::fs::remove_file(test.steam_dir.join("depotcache/12_5.manifest")).unwrap();
        core.read_content(10).unwrap();
        core.read_content(20).unwrap();
        let shares = core.probe(None).content.unwrap();
        let want = crate::ContentShares {
            size_equal: 66,
            manifests_whole: false,
            folder_named: 66,
            all_removable: false,
            refused_files: true,
            licence_found: true,
            dlc_found: true,
            dlc_licence_found: true,
            idle: 75,
            longest_ms: shares.longest_ms,
            longest_removable_ms: shares.longest_removable_ms,
            ..want
        };
        assert_eq!(shares, want);
        assert_eq!(sent(), []);
    }

    #[cfg(feature = "attended")]
    #[test]
    fn probe_reports_shares_and_callbacks() {
        let (_test, mut core) = running(Setup::good());
        assert_eq!(core.probe(None), Probe::default());
        assert_eq!(core.probe(Some(c"ab")).cached_credentials, Some(true));

        world(|w| {
            w.owned = vec![1, 2, 3, 4];
            w.states = [(1, 4), (2, 6), (3, 1)].into();
            w.minutes.insert(1, 5);
            w.played.insert(1, 9);
            w.callbacks = [(101, vec![]), (5, vec![0; 8]), (5, vec![0; 8])].into();
        });
        set(1, "common/type", b"game");
        set(1, "common/name", b"One");
        set(1, ART, b"capsule.jpg");
        set(2, "common/type", b"music");
        set(3, "common/type", b"tool");
        set(3, ART, b"no");
        core.step(&mut |_| {}).unwrap();
        let mut ids = Vec::new();
        core.owned(&mut ids).unwrap();
        assert!(read(&mut core, 1).0.is_ok());
        assert_eq!(core.probe(None).installed_total_equal, None, "not all read");
        for id in 2..=4 {
            assert!(read(&mut core, id).0.is_ok());
        }
        let probe = core.probe(None);
        assert_eq!(probe.installed_total_equal, Some(true));
        assert_eq!(probe.callbacks, [(101, 0), (5, 8)]);
        let want = crate::Shares {
            name: 25,
            kind: 75,
            minutes: 50,
            last_played: 50,
            art_hashed: 0,
            art_plain: 50,
            art_refused: 50,
        };
        assert_eq!(probe.shares, Some(want));
        assert!(!calls().contains(&"bad arguments"));
    }

    #[test]
    fn logon_states() {
        let want = [Logon::Out, Logon::Connecting, Logon::Connecting];
        assert_eq!([0, 1, 3].map(logon), want);
        assert_eq!(logon(2), Logon::Connecting);
        assert_eq!(logon(4), Logon::In);
        assert_eq!(logon(5), Logon::Leaving);
        assert_eq!(logon(-1), Logon::Connecting);
    }

    #[test]
    fn site_needs_a_folder_with_the_dll() {
        fn value(s: &str) -> Option<Value> {
            let data = wide(s).iter().flat_map(|c| c.to_le_bytes()).collect();
            Some(Value { kind: REG_SZ, data })
        }
        let no_install = |v| matches!(site_at(v), Err(CoreError::NoInstall));
        assert!(no_install(None));
        assert!(no_install(value("")));
        assert!(no_install(value("relative/folder")));
        assert!(no_install(Some(Value {
            kind: REG_SZ + 1,
            data: vec![],
        })));

        let dir = std::env::temp_dir().join(format!("hushwisp-core-{}", unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap();
        assert!(no_install(value(path)), "no DLL in it");
        std::fs::write(dir.join(DLL), "not a DLL").unwrap();
        let a = site_at(value(&path.replace('\\', "/"))).ok().unwrap();
        let b = site_at(value(&path.to_uppercase())).ok().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(a.dir == Some(dir));
        assert_eq!(a.lock, b.lock, "one folder, one mutex");
        assert_eq!(a.lock.len(), "Global\\hushwisp-core-".len() + 16);
    }

    #[test]
    fn fnv1a_vectors() {
        assert_eq!(fnv1a(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_F739_67E8);
    }

    /// Does not compile if `SteamCore` is `Send`: then both impls would match.
    #[test]
    fn steam_core_is_not_send() {
        trait AmbiguousIfSend<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousIfSend<()> for T {}
        impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
        <SteamCore as AmbiguousIfSend<_>>::check();
    }
}
