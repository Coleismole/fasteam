//! Hosts the Steam core, real or mock.
//!
//! This crate does no logging. Errors carry fixed names and numbers only, never a path, an account
//! id or anything else that belongs to the user.

mod active_process;
mod builds;
mod content;
mod guard;
mod library;
mod mock;
mod mock_apps;
mod mock_content;
mod pe;
#[cfg(feature = "attended")]
mod probe;
mod real;
mod signature;
mod stock;
#[cfg(test)]
mod testing;

use active_process::ActiveProcess;
use fasteam_ipc::{Act, Folder, Logon, ParkReason, Reach, Row, Trust, Why};
use std::ffi::CStr;
use std::marker::PhantomData;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use stock::Stock;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, WAIT_ABANDONED, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub use active_process::KeyWatch;
pub use content::{row_flags, Answer, Facts, Order, Progress};
pub use mock::{MockHang, MockLibrary, MockSpec};
pub use mock_apps::{mock_app, mock_app_id};
pub use mock_content::MockFail;
#[cfg(feature = "attended")]
pub use probe::{Changes, ContentShares, Installed, Probe, Shares};
#[cfg(feature = "attended")]
pub use signature::suspect;
pub use stock::ProcessWatch;

pub enum Mode {
    Real,
    Mock(MockSpec),
}

impl Mode {
    /// `None` for the real product, `Some("mock-<id>")` for a mock.
    pub fn instance(&self) -> Option<String> {
        match self {
            Mode::Real => None,
            Mode::Mock(spec) => Some(format!("mock-{}", spec.id)),
        }
    }
}

/// Why we will not drive this build of the Steam core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Refusal {
    NotX64 = 1,
    NoExport = 2,
    EngineClass = 3,
    EngineSlots = 4,
    Anchor = 5,
    IfaceClass = 6,
    MethodMissing = 7,
    NoUser = 8,
    /// A file is not signed by Valve.
    Signature = 9,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreError {
    NoInstall,
    StockRunning,
    Busy,
    Refused(Refusal),
    Os { op: &'static str, code: u32 },
}

impl CoreError {
    /// `Os` becomes `Failed`, the others go by name.
    pub fn park(self) -> ParkReason {
        match self {
            CoreError::NoInstall => ParkReason::NoInstall,
            CoreError::StockRunning => ParkReason::StockSteam,
            CoreError::Busy => ParkReason::Busy,
            CoreError::Refused(_) => ParkReason::Refused,
            CoreError::Os { .. } => ParkReason::Failed,
        }
    }

    /// Refusal number, or the low 16 bits of the OS code, else 0.
    pub fn detail(self) -> u16 {
        match self {
            CoreError::Refused(refusal) => refusal as u16,
            CoreError::Os { code, .. } => code as u16,
            _ => 0,
        }
    }
}

/// `dirty`: Valve's DLL is mapped in this process, so this process must not try again.
pub struct OpenError {
    pub error: CoreError,
    pub dirty: bool,
}

pub enum CoreEvent {
    Connected,
    ConnectFailed {
        /// EResult.
        result: i32,
        /// Whether the core tries again by itself. `None` if this build does not say.
        retrying: Option<bool>,
    },
    Disconnected(i32),
    /// Sent when the state changes. A new core starts at `Logon::Out`.
    Logon(Logon),
    /// Something about the games may have changed. Only a hint.
    LibraryChanged,
    /// The install state of an app has changed.
    AppState {
        app: u32,
        old: u32,
        state: u32,
        /// Number of Valve's error list.
        error: u32,
    },
    /// Downloads began or ended. Also sent as `on` if this build reports such a change in a form
    /// that we do not know, so that the host looks for itself.
    Transfers {
        on: bool,
    },
}

/// A sign-in for the core. No `Debug`.
pub struct Login<'a> {
    pub steam_id: u64,
    pub account: &'a CStr,
    pub token: &'a CStr,
}

/// What `Core::read_app` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRead {
    /// The row was handed over.
    Listed,
    /// A kind that we do not list, such as a soundtrack.
    Skipped,
    /// The core does not know yet what this is.
    NoInfo,
}

pub struct CloseReport {
    pub pipe_released: bool,
    pub shut_down: bool,
    pub user_restored: bool,
}

/// Created, used and closed on one thread. Implementations must be `!Send`.
pub trait Core {
    fn trust(&self) -> Trust;
    /// Milliseconds that `open` spent on Valve's signatures. `None` for a mock, which has none.
    fn signature_ms(&self) -> Option<u32>;
    /// One RunFrame plus all queued callbacks. Payloads never leave this call.
    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError>;
    fn games_running(&mut self) -> Result<u32, CoreError>;
    fn begin_log_off(&mut self) -> Result<(), CoreError>;
    /// False if this build lacks something that a sign-in needs.
    fn can_sign_in(&self) -> bool;
    /// Checks the loaded modules, then starts to sign in. Returns the EResult, 1 = started.
    fn log_on(&mut self, login: &Login) -> Result<i32, CoreError>;
    /// Replaces `out` with the ids of all owned apps and of the other installed ones. `Err` if the library cannot be read on this build.
    fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError>;
    /// Calls `with` once for a kind that we list.
    fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError>;
    /// What this build may do with downloads. The defaults below are those of a core that can do
    /// nothing with them.
    fn reach(&self) -> Reach {
        Reach::None
    }
    /// Stops all downloads, always, whatever the core says about them. It takes a moment: see
    /// `downloading`.
    fn hold(&mut self) -> Result<(), CoreError> {
        Err(content::unsupported())
    }
    /// The app that the core is updating right now, or 0.
    fn downloading(&mut self) -> Result<u32, CoreError> {
        Err(content::unsupported())
    }
    /// The bits of the install state. Works with every reach, and fails if this build cannot say.
    fn app_state(&mut self, _app: u32) -> Result<u32, CoreError> {
        Err(content::unsupported())
    }
    // The ones below do not fail just because this build cannot do them: then they know nothing, or
    // refuse. An error means that the core did something that it must not.
    /// `None` if the core gives no believable numbers. `act` is what the job of the app does.
    fn progress(&mut self, _app: u32, _act: Act) -> Result<Option<Progress>, CoreError> {
        Ok(None)
    }
    /// Bytes per second.
    fn rate(&mut self) -> Result<u32, CoreError> {
        Ok(0)
    }
    /// Replaces `out` with the library folders, at most 26, with their whole paths.
    fn folders(&mut self, out: &mut Vec<Folder>) -> Result<(), CoreError> {
        out.clear();
        Ok(())
    }
    /// What can be done with an app. Makes the same checks as `order`, but for an install any
    /// folder will do.
    fn facts(&mut self, _app: u32) -> Result<Facts, CoreError> {
        Ok(Facts::unsupported(0))
    }
    /// Makes all checks again, then the one call.
    fn order(&mut self, _order: &Order) -> Result<Answer, CoreError> {
        Ok(Answer::No(Why::Unsupported, 0))
    }
    /// Makes this a run that tests orders for real: from now on `order` refuses every app but
    /// this one, and with `None` every app. The gates of this build do not count for it, all other
    /// checks do. False, and then every app is refused, if `find_test_app` could not have found it.
    ///
    /// `ours`: a note in our own data folder says that an earlier test has installed this app. Only
    /// then may it be there already. It can be uninstalled if that is so, or once this run has
    /// installed it.
    #[cfg(feature = "attended")]
    fn content_test(&mut self, _app: Option<u32>, _ours: bool) -> Result<bool, CoreError> {
        Ok(false)
    }
    /// The first test app that belongs to the account, is not installed, has no licence agreement
    /// and is small enough.
    #[cfg(feature = "attended")]
    fn find_test_app(&mut self) -> Result<Option<u32>, CoreError> {
        Ok(None)
    }
    /// Compares what the core says about one owned app with the files on the disk, and counts the
    /// result for `probe`. Changes nothing.
    #[cfg(feature = "attended")]
    fn read_content(&mut self, _app: u32) -> Result<(), CoreError> {
        Ok(())
    }
    /// The speed limit that is set in Steam. Only to compare it, never to write it down.
    #[cfg(feature = "attended")]
    fn stored_limit(&mut self) -> Result<Option<i32>, CoreError> {
        Ok(None)
    }
    /// The check of `log_on` at another time, so that a live test can stop before there is a token.
    /// It does not count for `log_on`.
    #[cfg(feature = "attended")]
    fn check_modules(&self) -> Result<(), CoreError>;
    /// Measurements for the live tests. `account` is only used to ask whether the core keeps a
    /// sign-in of it.
    #[cfg(feature = "attended")]
    fn probe(&mut self, account: Option<&CStr>) -> Probe;
    /// Release user and pipe, shut down, repair the registry, release the install mutex.
    fn close(self: Box<Self>) -> CloseReport;
}

/// Where Steam is and how it is recognised. No `Debug`: it holds a path.
#[derive(Clone)]
pub struct Site {
    /// Steam's folder. `None` for a mock.
    dir: Option<PathBuf>,
    /// Name of the mutex that allows one core per install.
    lock: String,
    key: ActiveProcess,
    stock: Stock,
}

impl Site {
    /// `NoInstall` if SteamPath or steamclient64.dll is missing.
    pub fn new(mode: &Mode) -> Result<Site, CoreError> {
        match mode {
            Mode::Real => real::site(),
            Mode::Mock(spec) => mock::site(spec),
        }
    }

    /// Clears the pid of a stock Steam that is no longer alive. True if something was cleared.
    pub fn repair_stale(&self) -> bool {
        self.key.repair_stale(&self.stock)
    }
}

pub fn open(site: &Site, mode: &Mode) -> Result<Box<dyn Core>, OpenError> {
    match (&site.dir, mode) {
        (Some(dir), Mode::Real) => real::open(site, dir),
        (None, Mode::Mock(spec)) => mock::open(site, spec),
        // A mock must never get hold of the real registry key.
        _ => Err(OpenError {
            error: CoreError::Os {
                op: "site_mode",
                code: ERROR_INVALID_PARAMETER,
            },
            dirty: false,
        }),
    }
}

/// UTF-16 with a terminating zero.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn last_error(op: &'static str) -> CoreError {
    // SAFETY: no arguments, always allowed.
    let code = unsafe { GetLastError() };
    CoreError::Os { op, code }
}

/// Mutex that allows one core per install, across sessions. Windows ties it to the thread.
struct InstallLock {
    handle: OwnedHandle,
    name: String,
    _one_thread: PhantomData<*const ()>,
}

/// Windows lets the owning thread take a mutex again, so our own process needs this list too.
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl InstallLock {
    fn take(name: &str) -> Result<Self, CoreError> {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if held.iter().any(|h| h == name) {
            return Err(CoreError::Busy);
        }
        // SAFETY: the name is zero-terminated and outlives the call.
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr()) };
        if raw.is_null() {
            // Another user's core on the same install: we may not even open its mutex.
            return Err(match last_error("install_mutex") {
                CoreError::Os { code, .. } if code == ERROR_ACCESS_DENIED => CoreError::Busy,
                error => error,
            });
        }
        // SAFETY: a valid handle that nobody else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: the handle is open.
        match unsafe { WaitForSingleObject(raw, 0) } {
            // Abandoned: the previous owner died. The mutex is ours.
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                held.push(name.to_owned());
                Ok(Self {
                    handle,
                    name: name.to_owned(),
                    _one_thread: PhantomData,
                })
            }
            WAIT_TIMEOUT => Err(CoreError::Busy),
            _ => Err(last_error("install_mutex")),
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|h| *h != self.name);
        // SAFETY: open handle; this type cannot leave the thread that owns the mutex.
        unsafe { ReleaseMutex(self.handle.as_raw_handle()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_park_reasons_and_details() {
        let os = CoreError::Os {
            op: "x",
            code: 0xABCD_0005,
        };
        let refused = CoreError::Refused(Refusal::Anchor);
        for (error, park, detail) in [
            (CoreError::NoInstall, ParkReason::NoInstall, 0),
            (CoreError::StockRunning, ParkReason::StockSteam, 0),
            (CoreError::Busy, ParkReason::Busy, 0),
            (refused, ParkReason::Refused, 5),
            (os, ParkReason::Failed, 5),
        ] {
            assert_eq!((error.park(), error.detail()), (park, detail));
        }
    }

    #[test]
    fn install_lock_is_exclusive_and_survives_a_dead_owner() {
        let name = format!("Global\\fasteam-core-mock-lock{}", std::process::id());
        let busy_elsewhere = || {
            let name = name.clone();
            std::thread::spawn(move || matches!(InstallLock::take(&name), Err(CoreError::Busy)))
                .join()
                .unwrap()
        };
        let lock = InstallLock::take(&name).ok().unwrap();
        assert!(matches!(InstallLock::take(&name), Err(CoreError::Busy)));
        assert!(busy_elsewhere());
        drop(lock);
        assert!(!busy_elsewhere());

        // A thread that ends without releasing abandons the mutex. Keep the object alive meanwhile.
        // SAFETY: valid name; the handle is closed by OwnedHandle.
        let _keep = unsafe {
            OwnedHandle::from_raw_handle(CreateMutexW(std::ptr::null(), 0, wide(&name).as_ptr()))
        };
        let raw = _keep.as_raw_handle() as usize;
        // SAFETY: the handle stays open until the end of the test.
        std::thread::spawn(move || unsafe { WaitForSingleObject(raw as _, 0) })
            .join()
            .unwrap();
        assert!(InstallLock::take(&name).is_ok());
    }

    #[test]
    fn site_and_mode_must_match() {
        let id = testing::unique_id();
        let mode = Mode::Mock(MockSpec::parse(&format!("id={id}")).unwrap());
        let _cleanup = testing::KeyCleanup(id);
        let site = Site::new(&mode).unwrap();
        let error = open(&site, &Mode::Real).err().unwrap();
        assert_eq!(error.error.park(), ParkReason::Failed);
        assert!(!error.dirty);
    }
}
