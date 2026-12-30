//! A core that behaves like the real one towards the host but touches nothing of Steam.
//! It ships inside the product so that CI measures the exact release bytes.

use crate::active_process::{ActiveProcess, Saved};
use crate::stock::Stock;
use crate::{CloseReport, Core, CoreError, CoreEvent, InstallLock, OpenError, Refusal, Site};
use fasteam_ipc::Trust;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_REGISTRY_IO_FAILED;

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
                "refuse" => spec.refuse = number(0, Refusal::NoUser as u32)? as u16,
                "games" => spec.games = number(0, u32::MAX)?,
                "step_hang_after" => spec.step_hang_after = Some(number(1, u32::MAX)?),
                "close_hang" => spec.close_hang = number(0, 1)? == 1,
                "ballast_mb" => spec.ballast_mb = number(0, 4096)?,
                "spin_pct" => spec.spin_pct = number(0, 100)?,
                "tick_ms" => spec.tick_ms = Some(number(1, u32::MAX - 1)?), // MAX is INFINITE
                "stock" => spec.stock = stock_name(value)?,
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
        steps: 0,
        // Not zero, so that every page is really written.
        _ballast: std::hint::black_box(vec![1; spec.ballast_mb as usize * 1024 * 1024]),
        _spinner: (spec.spin_pct > 0).then(|| Spinner::start(spec.spin_pct)),
        _lock: lock,
        _one_thread: PhantomData,
    }))
}

struct MockCore {
    spec: MockSpec,
    site: Site,
    saved: Saved,
    steps: u32,
    _ballast: Vec<u8>,
    _spinner: Option<Spinner>,
    _lock: InstallLock,
    /// `!Send`, like the real core.
    _one_thread: PhantomData<*const ()>,
}

impl Core for MockCore {
    /// This is no build of Valve's core.
    fn trust(&self) -> Trust {
        Trust::Unknown
    }

    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
        self.steps = self.steps.saturating_add(1);
        if self.spec.step_hang_after == Some(self.steps) {
            hang();
        }
        if self.steps == 1 {
            on(CoreEvent::Connected);
        }
        Ok(())
    }

    fn games_running(&mut self) -> Result<u32, CoreError> {
        Ok(self.spec.games)
    }

    fn begin_log_off(&mut self) -> Result<(), CoreError> {
        Ok(())
    }

    fn close(self: Box<Self>) -> CloseReport {
        if self.spec.close_hang {
            hang();
        }
        let before = self.site.key.read();
        // The real core does this even when another Steam owns the key by now.
        self.site.key.write_user(0);
        let user_restored = self.site.key.repair(before, &self.saved, &self.site.stock);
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
        assert_eq!(Mode::Mock(s).instance().as_deref(), Some("mock-a1"));
        assert_eq!(Mode::Real.instance(), None);
    }

    #[test]
    fn parse_every_key() {
        let s = MockSpec::parse(
            "open_ms=1,refuse=5,games=2,step_hang_after=3,close_hang=1,ballast_mb=64,\
             spin_pct=6,tick_ms=50,stock=Fake-2.exe,id=0z",
        )
        .unwrap();
        assert_eq!((s.id.as_str(), s.open_ms, s.refuse), ("0z", 1, 5));
        assert_eq!((s.games, s.step_hang_after), (2, Some(3)));
        assert_eq!((s.close_hang, s.ballast_mb), (true, 64));
        assert_eq!((s.spin_pct, s.tick_ms), (6, Some(50)));
        assert_eq!(s.stock, "fake-2.exe");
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
            "id=a,refuse=9",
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
        for number in 1..=8u16 {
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
