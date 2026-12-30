//! Valve's core: steamclient64.dll from the user's own Steam install, driven in this process.
//!
//! Every call goes through a slot or a name that was checked first. If anything looks different
//! from what we know, we refuse before calling it.

use crate::active_process::{read_value, ActiveProcess, Saved, Value};
use crate::pe::Image;
use crate::stock::Stock;
use crate::{
    builds, last_error, CloseReport, Core, CoreError, CoreEvent, InstallLock, OpenError, Refusal,
    Site,
};
use fasteam_ipc::{Logon, Trust};
use std::ffi::{c_char, c_void, CStr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::IntoRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH,
};
use windows_sys::Win32::System::Registry::REG_SZ;

const DLL: &str = "steamclient64.dll";

type Obj = *mut c_void;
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
type GetUserIface = unsafe extern "system" fn(Obj, User, Pipe) -> Obj;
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
type GetLogonState = unsafe extern "system" fn(Obj) -> i32;
type LogOff = unsafe extern "system" fn(Obj);
type NumGamesRunning = unsafe extern "system" fn(Obj) -> i32;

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
    let export = |name: &CStr| {
        // SAFETY: loaded module, zero-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|f| f as usize)
    };
    // SAFETY: the loader mapped the image, it stays mapped, and the exports are its own.
    let core = unsafe { Image::new(module) }
        .map_err(CoreError::Refused)
        .and_then(|image| unsafe { start(&image, &export, site, lock, saved) })
        .map_err(dirty)?;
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
unsafe fn function<F: Copy>(address: usize) -> F {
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
    let get_user: GetUserIface = session.engine.method(GET_USER_IFACE);
    let user = get_user(engine, session.user, session.pipe);
    if image.class_name(user).as_deref() != Some(USER_CLASS) {
        return Err(refuse(Refusal::IfaceClass));
    }
    let methods = image.methods(user);
    let method = |name| {
        let address = methods.get(name).copied();
        address.ok_or(refuse(Refusal::MethodMissing))
    };
    Ok(SteamCore {
        run_frame: session.engine.method(RUN_FRAME),
        user,
        get_logon_state: function(method("GetLogonState")?),
        log_off: function(method("LogOff")?),
        num_games_running: function(method("NumGamesRunning")?),
        get_callback,
        free_callback,
        trust: builds::trust(image.build()),
        logon: Logon::Out,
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
            closed: false,
            _lock: lock,
        };
        if user == 0 || pipe == 0 {
            return Err(CoreError::Refused(Refusal::NoUser));
        }
        Ok(session)
    }

    fn close(&mut self) -> CloseReport {
        self.closed = true;
        // The core clears ActiveUser on its way out, even if another Steam owns it by now.
        let before = self.site.key.read();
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
        let user_restored = self.site.key.repair(before, &self.saved, &self.site.stock);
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
    get_callback: GetCallback,
    free_callback: FreeCallback,
    trust: Trust,
    logon: Logon,
}

fn logon(state: i32) -> Logon {
    match state {
        0 => Logon::Out,
        4 => Logon::In,
        _ => Logon::Connecting,
    }
}

impl CallbackMsg {
    /// The only part of a payload that we ever read: the EResult at the start of 102 and 103.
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
            102 => Some(CoreEvent::ConnectFailed(eresult())),
            103 => Some(CoreEvent::Disconnected(eresult())),
            _ => None,
        }
    }
}

impl Core for SteamCore {
    fn trust(&self) -> Trust {
        self.trust
    }

    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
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
        // SAFETY: as in `step`.
        unsafe { (self.log_off)(self.user) };
        Ok(())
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
    use crate::pe::fake::{Class, FakeImage};
    use crate::testing::{unique_id, FakeProcess, KeyCleanup};
    use crate::wide;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    const PIPE: Pipe = 11;
    const USER: User = 22;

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
    extern "system" fn wrong_method() {
        note("wrong method", true);
    }
    extern "system" fn get_logon_state(this: Obj) -> i32 {
        note("logon state", is_user(this));
        world(|w| w.logon)
    }
    extern "system" fn log_off(this: Obj) {
        note("log off", is_user(this));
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
                (19, run_frame as *const ()),
                (49, shutdown as *const ()),
            ] {
                engine[slot].1 = function as usize;
            }
            let user = vec![
                ("LogOn", wrong_method as *const () as usize),
                ("LogOff", log_off as *const () as usize),
                ("BLoggedOn", wrong_method as *const () as usize),
                ("GetLogonState", get_logon_state as *const () as usize),
                ("NumGamesRunning", num_games_running as *const () as usize),
            ];
            Self {
                engine_class: "CSteamClient",
                engine,
                user_class: "IClientUserMap",
                user,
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
            // SAFETY: `Test` keeps the image until the end of the test.
            let core = unsafe { start(&image, &export, &site, lock, saved) };
            let test = Test {
                site,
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
        assert_eq!(calls(), ["interface", "create user", "get user"]);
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
                CoreEvent::ConnectFailed(r) => ("failed", r),
                CoreEvent::Disconnected(r) => ("disconnected", r),
                CoreEvent::Logon(l) => ("logon", l as i32),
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

    #[test]
    fn logon_states() {
        let want = [Logon::Out, Logon::Connecting, Logon::Connecting];
        assert_eq!([0, 1, 3].map(logon), want);
        assert_eq!(logon(4), Logon::In);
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
