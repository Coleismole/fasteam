//! A core that behaves like the real one towards the host but touches nothing of Steam.
//! It ships inside the product so that CI measures the exact release bytes.

use crate::active_process::{ActiveProcess, Saved, Witness};
use crate::mock_apps::{mock_app, mock_app_id, MAX_APPS};
use crate::mock_content::MockContent;
use crate::stock::Stock;
use crate::{
    AppRead, CloseReport, Core, CoreError, CoreEvent, InstallLock, Login, OpenError, Refusal, Site,
};
use fasteam_ipc::{Logon, Reach, Row, Trust};
use std::marker::PhantomData;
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
}

/// Values of `signin`. `MockService::new` of `fasteam-auth` knows the same names; this crate must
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
    /// Value of `games_running`.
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
            stock: "fasteam-fake-steam.exe".to_owned(),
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
                _ => return Err(()),
            }
        }
        let id_ok = (1..=24).contains(&spec.id.len())
            && spec
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        if id_ok {
            Ok(spec)
        } else {
            Err(())
        }
    }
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
        "Software\\fasteam-mock\\{}\\ActiveProcess",
        spec.id
    ));
    key.create()?;
    Ok(Site {
        dir: None,
        lock: format!("Global\\fasteam-core-mock-{}", spec.id),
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
        content: MockContent::new(spec),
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
    _ballast: Vec<u8>,
    _spinner: Option<Spinner>,
    _lock: InstallLock,
    /// `!Send`, like the real core.
    _one_thread: PhantomData<*const ()>,
}

impl MockCore {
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
        self.content.step(logon == Logon::In, on);
        Ok(())
    }

    fn games_running(&mut self) -> Result<u32, CoreError> {
        Ok(self.spec.games)
    }

    fn begin_log_off(&mut self) -> Result<(), CoreError> {
        if self.spec.hang == MockHang::LogOff {
            hang();
        }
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
        Ok(mock_app(id, with))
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

fn hang() -> ! {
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
    use crate::testing::{unique_id, FakeProcess, KeyCleanup};
    use crate::{KeyWatch, Mode};

    #[test]
    fn parse_defaults() {
        let s = MockSpec::parse("id=a1").unwrap();
        assert_eq!((s.id.as_str(), s.open_ms, s.refuse), ("a1", 300, 0));
        assert_eq!((s.games, s.step_hang_after, s.close_hang), (0, None, false));
        assert_eq!((s.ballast_mb, s.spin_pct, s.tick_ms), (0, 0, None));
        assert_eq!(s.stock, "fasteam-fake-steam.exe");
        assert_eq!((s.signed_in, s.signin), (false, "ok"));
        assert_eq!((s.logon, s.logon_ms, s.kick), (1, 200, 0));
        assert_eq!((s.log_off_ms, s.hang), (0, MockHang::None));
        assert_eq!((s.wipe_user, s.apps, s.churn), (true, 0, false));
        assert_eq!(s.lib, MockLibrary::Ok);
        assert_eq!((s.reach, s.foreign, s.stop_ms), (Reach::Change, 0, 100));
        assert_eq!(Mode::Mock(s).instance().as_deref(), Some("mock-a1"));
        assert_eq!(Mode::Real.instance(), None);
    }

    #[test]
    fn parse_every_key() {
        let s = MockSpec::parse(
            "open_ms=1,refuse=5,games=2,step_hang_after=3,close_hang=1,ballast_mb=64,\
             spin_pct=6,tick_ms=50,stock=Fake-2.exe,id=0z,signed_in=1,signin=wrong-once,\
             logon=84,logon_ms=7,kick=6,wipe_user=0,apps=20000,lib=slow,churn=1,\
             log_off_ms=8,hang=log-on,reach=hold,foreign=9,stop_ms=5",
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
        let stock = format!("fasteam-fake-{id}.exe");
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
        assert_eq!(seen, ["connected", "connecting", "connected", "in"]);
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
