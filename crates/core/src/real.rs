//! Valve's core: steamclient64.dll from the user's own Steam install, driven in this process.
//!
//! Every call goes through a slot or a name that was checked first. If anything looks different
//! from what we know, we refuse before calling it.

use crate::active_process::{read_value, ActiveProcess, Saved, Value, Witness};
use crate::content::Content;
use crate::library::{Library, MANAGER_CLASS};
use crate::pe::Image;
#[cfg(feature = "attended")]
use crate::probe::{self, Probe};
use crate::signature::{Held, Modules};
use crate::stock::Stock;
use crate::{
    builds, last_error, AppRead, CloseReport, Core, CoreError, CoreEvent, InstallLock, Login,
    OpenError, Refusal, Site,
};
use fasteam_ipc::{Logon, Reach, Row, Trust};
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
/// The form of all three.
type GetIface = unsafe extern "system" fn(Obj, User, Pipe) -> Obj;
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
        lock: format!("Global\\fasteam-core-{id:016x}"),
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
    #[cfg(feature = "attended")]
    let attended = Attended::new(&methods, manager, &manager_methods);
    Ok(SteamCore {
        run_frame: session.engine.method(RUN_FRAME),
        user,
        get_logon_state: function(get_logon_state),
        log_off: function(log_off),
        num_games_running: function(num_games_running),
        sign_in: sign_in.map(|(token, log_on)| (function(token), function(log_on))),
        library: Library::new(image, user, &methods, apps, manager, &manager_methods),
        content: Content::new(image, manager, &manager_methods, trust),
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
    callbacks: Vec<(i32, i32)>,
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
            callbacks: Vec::new(),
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

impl CallbackMsg {
    /// The only parts of a payload that we ever read: the EResult at the start of 102 and 103,
    /// the byte behind it in 102, and what the two constants above say.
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
            _ => None,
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
            on(CoreEvent::Logon(logon));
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
        unsafe { (self.log_off)(self.user) };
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
            callbacks: a.callbacks.clone(),
        }
    }

    fn close(mut self: Box<Self>) -> CloseReport {
        self.session.close()
    }
}

#[cfg(test)]
mod tests {
    //! These run the whole start and shutdown against a made-up image whose methods are the
    //! functions below. Nothing of Valve's is loaded, and no real Steam key is read.

    use super::*;
    use crate::content;
    use crate::pe::fake::{Class, FakeImage, TESTED_STAMP};
    use crate::testing::{unique_id, FakeProcess, KeyCleanup, TempDir};
    use crate::wide;
    use fasteam_ipc::{Kind, INSTALLED, INSTALL_KNOWN, MINUTES_KNOWN, PLAYED_KNOWN, UPDATE_NEEDED};
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};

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
        note("app data", world(|w| w.apps_iface == this) && size == 512);
        // SAFETY: C string of the caller.
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap();
        world(|w| {
            if let Some(value) = w.data.get(&(id, key)) {
                assert!(value.len() <= 512);
                // SAFETY: the caller has at least `size` + 4096 bytes.
                unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len()) };
            }
            if w.overrun == Overrun::Text {
                // SAFETY: as above.
                unsafe { *out.add(512) = 0 };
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
        tested: bool,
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
            let mut apps = vec![("GetAppData", get_app_data as *const () as usize)];
            apps.extend(traps);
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
            manager.extend(content::CHANGE.map(|m| (m.name, unnamed.1)));
            manager.extend(traps);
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
                tested: false,
                ids: (USER, PIPE),
                missing_export: None,
                damage: |_, _, _| {},
            }
        }

        fn start(self) -> (Result<SteamCore, CoreError>, Test) {
            let id = unique_id();
            let key = ActiveProcess::new(format!("Software\\fasteam-mock\\{id}\\ActiveProcess"));
            key.create().unwrap();
            let site = Site {
                dir: None,
                lock: format!("Global\\fasteam-core-mock-{id}"),
                key: key.clone(),
                stock: Stock {
                    main: format!("fasteam-fake-{id}.exe"),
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
            (self.damage)(&fake, engine, user);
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
                "get manager"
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

    /// Must not appear in `USER`, `APPS` or `MANAGER` lists of this crate.
    const NEVER_RESOLVED: [&str; 28] = [
        "LaunchApp",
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
        "RunInstallScript",
        "ShutdownApp",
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
    ];

    /// The closed list: section 6.2 of the Phase 1 and Phase 2 specs, 4.1 of Phase 3.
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
        let mut resolved = [&user[..], &library::APPS_METHODS, &library::MANAGER_METHODS].concat();
        resolved.extend(content.iter().map(|m| m.0));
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
        let key = ActiveProcess::new(format!("Software\\fasteam-mock\\{id}\\ActiveProcess"));
        key.create().unwrap();
        let dir = TempDir::new();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        for name in [DLL, "tier0_s64.dll", "vstdlib_s64.dll"] {
            std::fs::copy(system.join("version.dll"), dir.join(name)).unwrap();
        }
        let site = Site {
            dir: Some(dir.to_path_buf()),
            lock: format!("Global\\fasteam-core-mock-{id}"),
            key,
            stock: Stock {
                main: format!("fasteam-fake-{id}.exe"),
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
            assert_eq!(error.park(), fasteam_ipc::ParkReason::Failed);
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

    #[test]
    fn what_is_not_built_yet_says_so() {
        let (_test, mut core) = running(Setup {
            tested: true,
            ..Setup::good()
        });
        assert!(core.app_state(1).is_err() && core.rate().is_err());
        assert!(core.progress(1, fasteam_ipc::Act::Update).is_err());
        assert!(core.folders(&mut Vec::new()).is_err() && core.facts(1).is_err());
        let no = crate::Answer::No(fasteam_ipc::Why::Unsupported, 0);
        assert_eq!(core.order(&crate::Order::Go(1)), Ok(no));
        assert_eq!(calls(), [""; 0]);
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

        let dir = std::env::temp_dir().join(format!("fasteam-core-{}", unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap();
        assert!(no_install(value(path)), "no DLL in it");
        std::fs::write(dir.join(DLL), "not a DLL").unwrap();
        let a = site_at(value(&path.replace('\\', "/"))).ok().unwrap();
        let b = site_at(value(&path.to_uppercase())).ok().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(a.dir == Some(dir));
        assert_eq!(a.lock, b.lock, "one folder, one mutex");
        assert_eq!(a.lock.len(), "Global\\fasteam-core-".len() + 16);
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
