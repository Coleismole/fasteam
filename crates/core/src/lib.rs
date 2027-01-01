//! Hosts the Steam core, real or mock.
//!
//! This crate does no logging. Errors carry fixed names and numbers only, never a path, an account
//! id or anything else that belongs to the user.

mod active_process;
mod builds;
mod cloud;
mod config;
mod content;
mod extras;
mod goals;
mod guard;
// For the collections (section 10.5 of docs/phase5/SPEC.md), which are not built yet.
#[allow(dead_code)]
mod json;
mod library;
mod licence;
mod mock;
mod mock_apps;
mod mock_content;
mod mock_extra;
mod mock_play;
mod mock_social;
mod pe;
mod play;
#[cfg(feature = "attended")]
mod play_probe;
mod play_rules;
#[cfg(feature = "attended")]
mod probe;
mod real;
mod signature;
mod social;
mod social_wire;
mod starter;
mod stock;
#[cfg(test)]
mod testing;

use active_process::ActiveProcess;
use hushwisp_ipc::{
    Act, Folder, FriendRow, Logon, ParkReason, Reach, Row, Shown, SocialReach, Trust, Why,
};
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
pub use config::LaunchText;
pub use content::{row_flags, Answer, Facts, Order, Progress};
pub use extras::{Dlc, ExtraCore};
pub use goals::{Goal, Goals, Look};
pub use licence::{Licence, LicenceId, LicenceState};
pub use mock::{MockHang, MockLibrary, MockSpec, MockUpdate};
pub use mock_apps::{mock_app, mock_app_id};
pub use mock_content::MockFail;
pub use mock_play::{MockPlay, PlaySpec};
pub use mock_social::{mock_friend_id, MockChat, MockLink, MockSocialReach};
pub use play::{
    Again, Closed, CloudKind, Down, Launch, OpenRun, PlayCore, PlayEvent, PlayFacts, Prepare,
    Ready, Saved,
};
#[cfg(feature = "attended")]
pub use play_probe::PlayProbe;
pub use play_rules::LaunchOption;
#[cfg(feature = "attended")]
pub use probe::{Changes, ContentShares, Installed, Probe, Shares};
#[cfg(feature = "attended")]
pub use signature::suspect;
pub use social::{Ask, Push, Reply, Session, Ticket};
#[cfg(feature = "attended")]
pub use social::{SocialProbe, SocialTest};
pub use starter::{is_only_account, Starter};
pub use stock::ProcessWatch;

/// Open since R-1 of the live tests, 2027-01-01. Without it the page of a game says nothing about its
/// cloud and shows nothing of section 10 of docs/phase5/SPEC.md, and every licence counts as not
/// accepted.
const PROVEN_READ: bool = true;

// There is one of it in a process.
#[allow(clippy::large_enum_variant)]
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
    /// Something about this friend may have changed.
    FriendChanged(u32),
    /// The friends list, or somebody on it, may have changed.
    FriendsChanged,
    /// Messages wait for `Core::pushes`.
    LinkMessage,
    /// Steam has other news, such as a comment or a gift.
    News,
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
    // Friends and chat. A core that cannot do them on this build answers with an error, and
    // `social_reach` says so before. A shut gate is no error: then nothing is sent.
    fn social_reach(&self) -> SocialReach {
        SocialReach::None
    }
    /// `MAY_ANNOUNCE` and `MAY_SAY`.
    fn social_can(&self) -> u8 {
        0
    }
    /// Replaces `out` with the account ids of all friends and open requests, at most 2,500.
    /// `None`: the core has no list yet.
    fn friends(&mut self, _out: &mut Vec<u32>) -> Result<Option<()>, CoreError> {
        Err(social::unsupported())
    }
    /// Calls `with` once. `Relation::None` if this is no friend and has no open request.
    fn friend(&mut self, _id: u32, _with: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError> {
        Err(social::unsupported())
    }
    /// Opens the connection on which messages arrive. True once it is ready. `link_close` releases
    /// it.
    fn link_open(&mut self) -> Result<bool, CoreError> {
        Err(social::unsupported())
    }
    fn link_close(&mut self) {}
    /// Tells Valve a state of the user. `first`: the first one after a sign-in. False if nothing
    /// was sent.
    fn announce(&mut self, _state: Shown, _first: bool) -> Result<bool, CoreError> {
        Err(social::unsupported())
    }
    /// `None`: not accepted, nothing was sent. At most 4 requests are open at a time.
    fn ask(&mut self, _ask: Ask) -> Result<Option<Ticket>, CoreError> {
        Err(social::unsupported())
    }
    /// `None` as long as there is no answer. The ticket ends with the answer.
    fn answer(&mut self, _ticket: &Ticket) -> Result<Option<Reply>, CoreError> {
        Err(social::unsupported())
    }
    /// The answer is not wanted any more.
    fn forget(&mut self, _ticket: Ticket) {}
    /// Marks the messages of a friend up to this time as read, on all devices of the user.
    fn mark_read(&mut self, _friend: u32, _time: u32) -> Result<(), CoreError> {
        Err(social::unsupported())
    }
    /// Everything that was pushed since the last call.
    fn pushes(&mut self, _on: &mut dyn FnMut(Push)) -> Result<(), CoreError> {
        Err(social::unsupported())
    }
    /// Starting games. `None` if this build cannot do it: then a game can only be started in Steam.
    /// What the gates allow is asked behind it.
    fn play(&mut self) -> Option<&mut dyn PlayCore> {
        None
    }
    /// What the page of a game shows besides. `None` if this build cannot do it.
    fn extras(&mut self) -> Option<&mut dyn ExtraCore> {
        None
    }
    /// What the last step has heard about games and saves, in that order. The next step drops what
    /// was not taken.
    fn play_events(&mut self) -> Vec<PlayEvent> {
        Vec::new()
    }
    /// Opens the gate for reading for the rest of this run, and no other one. Only for
    /// `--play-test`, before anything else is asked.
    #[cfg(feature = "attended")]
    fn play_test(&mut self) {}
    /// Counts for `play_probe` what the core says about this installed game. Changes nothing.
    #[cfg(feature = "attended")]
    fn read_play(&mut self, _app: u32) -> Result<(), CoreError> {
        Ok(())
    }
    /// Everything since the last call.
    #[cfg(feature = "attended")]
    fn play_probe(&mut self) -> PlayProbe {
        PlayProbe::default()
    }
    /// Opens gates for the rest of this run. Only for `--social-test`.
    #[cfg(feature = "attended")]
    fn social_test(&mut self, _test: SocialTest) {}
    /// What the live tests of friends and chat record, up to now.
    #[cfg(feature = "attended")]
    fn social_probe(&mut self) -> SocialProbe {
        SocialProbe::default()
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
        let name = format!("Global\\hushwisp-core-mock-lock{}", std::process::id());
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
