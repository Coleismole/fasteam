//! The scenarios of SPEC 9.2 (Phase 1), 10.2 (Phase 2), 11 (Phase 3), 12 (Phase 4) and
//! 12.4 (Phase 6). Each group is measured in one host lifetime.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hushwisp_ipc::control::{
    SOCIAL_ANNOUNCED, SOCIAL_CHAT, SOCIAL_LINK_READY, SOCIAL_LIST, SOCIAL_REQUEST, SOCIAL_WEB,
};
use hushwisp_ipc::{brand, CoreState, Logon, ParkReason, Snapshot, Trust};
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    REG_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
};

use crate::budgets::{judge, limits, CoreKind, Limits, Metric, Scenario, Totals, LOADING_MB, MB};
use crate::covers::Covers;
use crate::host::{
    describe, wait_for, Host, Setup, Tab, DOWN, ENTER, FRIEND_ROW, GAME_ROW, HOME, HOST_EXE,
    SETUP_EXE,
};
use crate::sample::{cross_check, is_ours, named_threads, report_name, usage, Process, Reading};
use crate::update;

const UI_CYCLES: usize = 10;
/// Without covers in memory the scenario `lib-open` would measure an easier case than it says.
const COVER_GROWTH: u64 = 1024 * 1024;
/// The short download takes 20 s. After 60 s the host itself gives up a job that does not start.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(50);
/// How long to look whether the Downloads tab is open, and the least messages the host must have
/// sent it by then. It sends one per second, and none to any other tab.
const TAB_CHECK: Duration = Duration::from_secs(5);
const TAB_MESSAGES: u32 = 3;

/// The gate `PROVEN_LINK` of the core. Once it is open, a signed-in run without a link is not valid.
const LINK_PROVEN: bool = true;
/// Until the program has ended and the host has cleaned up behind it, with some time to spare.
const WEB_END: Duration = Duration::from_secs(7);
/// After the key, until the host has heard of the chat.
const CHAT_CHECK: Duration = Duration::from_millis(1500);
/// The window ignores what is pressed right after something has moved.
const BUTTON_PAUSE: Duration = Duration::from_secs(1);
/// Requests stand above the friends, and nobody can chat with them.
const CHAT_TRIES: u32 = 40;
const FRIENDS: u32 = 300;

/// Answers of `Host::downloads`.
pub const NO_JOB: u64 = 0;
const RUNNING: u64 = 2;

pub struct Options {
    pub dir: PathBuf,
    pub core: CoreKind,
    /// Only what is signed in. The real core runs either this or the rest.
    pub signed_in: bool,
    /// Only friends, chat and web views.
    pub friends: bool,
    /// The host shows its user to others, as he has chosen. Real core only.
    pub announced: bool,
    pub mock_extra: Option<String>,
    pub expect_fail: Option<Metric>,
}

pub struct ThreadRate {
    pub pid: u32,
    pub tid: u32,
    /// As it may stand in a report, or empty.
    pub name: String,
    pub per_second: f64,
}

pub struct Window {
    pub seconds: f64,
    pub totals: Totals,
    /// CPU of `hushwisp.exe` alone, in % of one core.
    pub host_cpu_pct: f64,
    pub threads: Vec<ThreadRate>,
}

impl Window {
    /// Switches per second of all threads with the same name.
    pub fn switches_by_name(&self) -> BTreeMap<&str, f64> {
        let mut out = BTreeMap::new();
        for thread in &self.threads {
            let name = match thread.name.as_str() {
                "" => "(no name)",
                name => name,
            };
            *out.entry(name).or_insert(0.0) += thread.per_second;
        }
        out
    }
}

pub struct Outcome {
    pub scenario: Scenario,
    pub logon: Logon,
    /// From the request for a window until it was given the library. Only `lib-open` has it.
    pub ms_to_library: Option<u32>,
    /// How much the host grew while it loaded an update. Only `upd-after` has it.
    pub loading_mb: Option<f64>,
    pub totals: Totals,
    pub windows: Vec<Window>,
    pub limits: Limits,
    pub failed: Vec<Metric>,
}

pub struct Report {
    pub trust: Trust,
    pub outcomes: Vec<Outcome>,
    /// Never in silence: these need a part of Windows that is missing here.
    pub not_measured: Vec<Scenario>,
}

struct Plan {
    settle: Duration,
    windows: usize,
    seconds: u64,
}

fn plan(options: &Options, scenario: Scenario) -> Plan {
    let (settle, windows, seconds) = match (options.core, scenario) {
        (CoreKind::Mock, _) if options.expect_fail.is_some() => (5, 1, 20),
        (CoreKind::Mock, _) => (10, 3, 20),
        (CoreKind::Real, Scenario::Tray | Scenario::InTray) => (300, 1, 300),
        (CoreKind::Real, _) => (30, 1, 60),
    };
    Plan {
        settle: Duration::from_secs(settle),
        windows,
        seconds,
    }
}

/// One start of the host and what is measured before it quits.
pub struct Lifetime {
    /// Makes the id of its mock differ from the others, so nothing of one reaches the next.
    letter: char,
    signed_in: bool,
    /// The host downloads something by itself. Only a mock does that.
    job: bool,
    /// The host announces a state and has a link for messages.
    social: bool,
    /// There is a newer version, and the mock seems to be installed.
    update: bool,
    mock: &'static str,
    scenarios: &'static [Scenario],
}

impl Lifetime {
    pub const SIGNED_OUT: Lifetime = Lifetime {
        letter: 'a',
        signed_in: false,
        job: false,
        social: false,
        update: false,
        mock: "",
        scenarios: &Scenario::SIGNED_OUT,
    };
    const SIGNED_IN: Lifetime = Lifetime {
        letter: 'b',
        signed_in: true,
        job: false,
        social: false,
        update: false,
        mock: ",signed_in=1,apps=2000",
        scenarios: &Scenario::SIGNED_IN,
    };
    const LOADING: Lifetime = Lifetime {
        letter: 'c',
        signed_in: true,
        job: true,
        social: false,
        update: false,
        mock: ",signed_in=1,apps=2000,job=1,size_mb=1000000",
        scenarios: &Scenario::LOADING,
    };
    const LOADED: Lifetime = Lifetime {
        letter: 'd',
        signed_in: true,
        job: true,
        social: false,
        update: false,
        mock: ",signed_in=1,apps=2000,job=1,size_mb=2000",
        scenarios: &Scenario::LOADED,
    };

    const FRIENDS: Lifetime = Lifetime {
        letter: 'e',
        signed_in: true,
        job: false,
        social: true,
        update: false,
        mock: ",signed_in=1,apps=2000,friends=300,friend_churn=5,presence=online",
        scenarios: &Scenario::FRIENDS,
    };
    /// Friend 1 writes. The unread messages put him above all others.
    const CHAT: Lifetime = Lifetime {
        letter: 'f',
        mock: ",signed_in=1,apps=2000,friends=300,friend_churn=5,presence=online,\
               chat_every_ms=5000,offline_msgs=3",
        scenarios: &Scenario::CHAT,
        ..Lifetime::FRIENDS
    };
    const WEB: Lifetime = Lifetime {
        letter: 'g',
        mock: ",signed_in=1,apps=2000,friends=300,friend_churn=5,presence=online,web=selftest",
        scenarios: &Scenario::WEB,
        ..Lifetime::FRIENDS
    };

    const UPDATE: Lifetime = Lifetime {
        letter: 'h',
        update: true,
        scenarios: &Scenario::UPDATE,
        ..Lifetime::SIGNED_IN
    };

    fn only(self, scenarios: &'static [Scenario]) -> Lifetime {
        Lifetime { scenarios, ..self }
    }
}

fn lifetimes(options: &Options) -> Vec<Lifetime> {
    use Lifetime as L;
    if options.friends {
        return match options.expect_fail {
            Some(_) => vec![L::FRIENDS.only(&[Scenario::FrOpen])],
            None => vec![L::FRIENDS, L::CHAT, L::WEB],
        };
    }
    match (options.core, options.signed_in, options.expect_fail) {
        (_, false, Some(_)) => vec![L::SIGNED_OUT.only(&[Scenario::Tray])],
        // The tray has its own such runs. This one is about the open window.
        (_, true, Some(_)) => vec![L::SIGNED_IN.only(&[Scenario::LibOpen])],
        (CoreKind::Mock, true, None) => {
            vec![L::SIGNED_IN, L::LOADING, L::LOADED, L::UPDATE]
        }
        (CoreKind::Mock, false, None) => vec![
            L::SIGNED_OUT,
            L::SIGNED_IN,
            L::LOADING,
            L::LOADED,
            L::FRIENDS,
            L::CHAT,
            L::WEB,
            L::UPDATE,
        ],
        (CoreKind::Real, true, None) => vec![L::SIGNED_IN],
        // Signing in is the choice of the person who sits there.
        (CoreKind::Real, false, None) => vec![L::SIGNED_OUT],
    }
}

/// Refuses to measure Valve's core beside Steam or beside a build, which would disturb both.
pub fn refuse_busy_pc(start: &Reading) -> Result<(), String> {
    for name in ["steam.exe", "cargo.exe", "rustc.exe", "link.exe"] {
        if start.has_image(name) {
            return Err(format!("{name} is running, close it first"));
        }
    }
    Ok(())
}

/// Runs everything. `Err` means the measurement is not valid.
pub fn run(options: &Options) -> Result<Report, String> {
    let start = Reading::take()?;
    if options.core == CoreKind::Real {
        refuse_busy_pc(&start)?;
    }
    let mut report = Report {
        trust: Trust::Unknown,
        outcomes: Vec::new(),
        not_measured: Vec::new(),
    };
    for lifetime in lifetimes(options) {
        if lifetime.scenarios.contains(&Scenario::WebOpen) && !has_web_runtime() {
            report.not_measured.extend(lifetime.scenarios);
            continue;
        }
        let bench = Bench::new(options.core, &lifetime, options.announced, &start);
        let mut mock = match options.core {
            CoreKind::Mock => Some(Mock::new(&lifetime, options.mock_extra.as_deref())?),
            CoreKind::Real => None,
        };
        if let Some(mock) = mock.as_mut().filter(|_| lifetime.update) {
            mock.offer_update(&options.dir)?;
        }
        let mut host = Host::start(Setup {
            dir: &options.dir,
            mock_spec: mock.as_ref().map(|mock| mock.spec.clone()),
            kill_on_close: mock.is_some(),
            announce: options.announced,
        })?;
        let rows = mock.as_ref().map_or(0, Mock::rows);
        report.trust = bench.wait_ready(&host)?;
        for &scenario in lifetime.scenarios {
            let outcome = bench.scenario(&host, options, scenario, rows)?;
            report.outcomes.push(outcome);
        }
        host.quit()?;
        drop(host); // the registry key and the log file must be free now
        if let Some(mock) = mock {
            mock.remove_traces();
        }
    }
    Ok(report)
}

/// The settings of one mock host, and what it leaves on this PC.
pub struct Mock {
    id: String,
    pub spec: String,
    covers: Option<Covers>,
}

impl Mock {
    pub fn new(lifetime: &Lifetime, extra: Option<&str>) -> Result<Mock, String> {
        let id = mock_id(lifetime);
        let mut spec = format!("id={id}{}", lifetime.mock);
        if let Some(extra) = extra {
            spec += &format!(",{extra}");
        }
        let covers = match (lifetime.signed_in, data_dir(&id)) {
            (true, Some(dir)) => Some(Covers::create(dir.join("covers"), apps(&spec))?),
            _ => None,
        };
        Ok(Mock { id, spec, covers })
    }

    /// Makes this copy an installed one for the mock, and puts an update where it looks.
    fn offer_update(&mut self, dir: &Path) -> Result<(), String> {
        let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
        if !dir.join(SETUP_EXE).is_file() {
            return Err(format!(
                "{SETUP_EXE} is not in the given folder, so nothing can be updated"
            ));
        }
        let key = wide(&format!(
            "Software\\hushwisp-mock\\{}\\pc\\Uninstall\\{}",
            self.id,
            brand::ENTRY
        ));
        let place = wide(&dir.to_string_lossy());
        // SAFETY: terminated strings that outlive the call. The key is below our own test key.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide("InstallLocation").as_ptr(),
                REG_SZ,
                place.as_ptr().cast(),
                size_of_val(place.as_slice()) as u32,
            )
        };
        if status != 0 {
            return Err(format!("cannot write to the registry: error {status}"));
        }
        let data = data_dir(&self.id).ok_or("LOCALAPPDATA is not set")?;
        self.spec += &update::publish(&data.join("site"))?;
        Ok(())
    }

    fn rows(&self) -> u32 {
        self.covers.as_ref().map_or(0, |covers| covers.rows)
    }

    /// Each run uses a new id, so its registry key and folder would pile up. After a failed run
    /// they stay, because the log may explain the failure.
    pub fn remove_traces(self) {
        let key = wide(&format!("Software\\hushwisp-mock\\{}", self.id));
        // SAFETY: a terminated string that always names one mock id below our own test key.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        if let Some(dir) = data_dir(&self.id) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn mock_id(lifetime: &Lifetime) -> String {
    format!("bench{:x}{}", std::process::id(), lifetime.letter)
}

/// Where the mock with this id keeps its files.
fn data_dir(id: &str) -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(format!("hushwisp\\mock-{id}")))
}

/// The key `apps` of a mock. The last one counts, as in the product.
fn apps(spec: &str) -> u32 {
    let value = spec.rsplit(',').find_map(|part| part.strip_prefix("apps="));
    value.and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub struct Bench {
    core: CoreKind,
    signed_in: bool,
    job: bool,
    /// The link has to be ready.
    link: bool,
    /// Something has to be announced. With the real core it must not be otherwise.
    announced: bool,
    /// Where the web program of this host keeps its files.
    web_folder: Option<PathBuf>,
    /// Where the mock keeps its files.
    data: Option<PathBuf>,
    /// Valve's service was not running before, so whatever it uses was caused by our core.
    count_service: bool,
}

impl Bench {
    pub fn new(core: CoreKind, lifetime: &Lifetime, announced: bool, start: &Reading) -> Self {
        let real_link = LINK_PROVEN && core == CoreKind::Real && lifetime.signed_in;
        Bench {
            core,
            signed_in: lifetime.signed_in,
            job: lifetime.job,
            link: lifetime.social || real_link,
            announced: lifetime.social || announced,
            web_folder: match core {
                CoreKind::Mock => data_dir(&mock_id(lifetime)).map(|dir| dir.join("web")),
                CoreKind::Real => None,
            },
            data: match core {
                CoreKind::Mock => data_dir(&mock_id(lifetime)),
                CoreKind::Real => None,
            },
            count_service: core == CoreKind::Real && !start.has_image("SteamService.exe"),
        }
    }

    /// Waits for the core, and for its sign-in and its download if there should be one.
    pub fn wait_ready(&self, host: &Host) -> Result<Trust, String> {
        let trust = host.wait_ready(Duration::from_secs(60))?.trust;
        if self.signed_in {
            let limit = match self.core {
                CoreKind::Mock => 10,
                CoreKind::Real => 60,
            };
            let signed_in = |s: &Snapshot| s.logon == Logon::In;
            wait_for(Duration::from_secs(limit), || {
                host.snapshot().ok().filter(signed_in)
            })
            .ok_or("the core did not sign in in time")?;
        }
        if self.job {
            wait_for(Duration::from_secs(10), || {
                host.downloads().ok().filter(|&jobs| jobs == RUNNING)
            })
            .ok_or("the download did not start in time")?;
        }
        let limit = Duration::from_secs(match self.core {
            CoreKind::Mock => 10,
            CoreKind::Real => 60,
        });
        for (needed, bit, what) in [
            (self.link, SOCIAL_LINK_READY, LINK_MISSING),
            (self.announced, SOCIAL_ANNOUNCED, NOT_ANNOUNCED),
        ] {
            if needed && !host.wait_social(bit, true, limit)? {
                return Err(what.into());
            }
        }
        Ok(trust)
    }

    /// Friends, chat and web views must be as this scenario says. An idle host has none of them.
    fn check_social(&self, host: &Host, scenario: Scenario) -> Result<(), String> {
        let (needed, idle) = match scenario {
            Scenario::FrOpen => (SOCIAL_LIST, false),
            Scenario::ChatOpen => (SOCIAL_CHAT, false),
            Scenario::WebOpen => (SOCIAL_WEB, false),
            _ => (0, true),
        };
        self.judge_social(host.social()?, needed, idle)
    }

    fn judge_social(&self, bits: usize, needed: usize, idle: bool) -> Result<(), String> {
        let has = |bit| bits & bit != 0;
        let problem = if self.link && !has(SOCIAL_LINK_READY) {
            LINK_MISSING
        } else if self.announced && !has(SOCIAL_ANNOUNCED) {
            NOT_ANNOUNCED
        } else if self.core == CoreKind::Real && !self.announced && has(SOCIAL_ANNOUNCED) {
            "the host shows its user to others, but this run must not"
        } else if bits & needed != needed {
            "the friends list, the chat or the web view is not open any more"
        } else if idle && has(SOCIAL_CHAT) {
            "a chat is open, but this run is about an idle host"
        } else if idle && has(SOCIAL_WEB) {
            "there is a web view or its folder, but this run is about an idle host"
        } else if idle && has(SOCIAL_REQUEST) {
            "a request to Steam is open, but this run is about an idle host"
        } else {
            return Ok(());
        };
        Err(problem.into())
    }

    /// The state in which everything is measured.
    fn check_state(&self, host: &Host, downloads: u64) -> Result<Logon, String> {
        let state = host.snapshot()?;
        if state.state != CoreState::Ready {
            return Err(format!("the core is not ready: {}", describe(&state)));
        }
        // Otherwise the limits of the one state would judge the other.
        match (downloads, host.downloads()?) {
            (expected, found) if expected == found => {}
            (NO_JOB, _) => {
                return Err("there is a download, but this run is about an idle host".into())
            }
            _ => return Err("the download does not run any more".into()),
        }
        match (self.signed_in, state.logon) {
            (true, Logon::In) | (false, Logon::Out) => Ok(state.logon),
            (true, _) => Err("the core is no longer signed in".into()),
            (false, _) => Err("the core signs in, but this run is about a signed-out core".into()),
        }
    }

    fn scenario(
        &self,
        host: &Host,
        options: &Options,
        scenario: Scenario,
        rows: u32,
    ) -> Result<Outcome, String> {
        let mut ms_to_library = None;
        let mut loading_mb = None;
        match scenario {
            Scenario::Tray | Scenario::InTray | Scenario::DlTray => {}
            Scenario::DlOpen => {
                self.open_library(host)?;
                host.open_tab(Tab::Downloads)?;
            }
            Scenario::FrTray => {}
            Scenario::FrOpen => {
                self.open_friends(host)?;
                host.scroll_list(FRIENDS, FRIEND_ROW)?;
            }
            Scenario::ChatOpen => {
                self.open_friends(host)?;
                open_chat(host)?;
            }
            Scenario::WebOpen => {
                self.open_library(host)?;
                open_web(host)?;
            }
            Scenario::WebAfter | Scenario::WebAfterReal => {
                if host.social()? & SOCIAL_WEB != 0 {
                    self.close_web(host)?;
                }
                for _ in 0..UI_CYCLES {
                    open_web(host)?;
                    self.close_web(host)?;
                }
                host.close_ui()?;
            }
            Scenario::DlAfter => {
                eprintln!("{}: waiting for the end of the download", scenario.name());
                wait_for(DOWNLOAD_LIMIT, || match host.downloads() {
                    Ok(NO_JOB) => Some(Ok(())),
                    Ok(_) => None,
                    Err(e) => Some(Err(e)),
                })
                .ok_or("the download did not end in time")??;
            }
            Scenario::UpdAfter => {
                // Nothing of the start may count as part of the loading.
                std::thread::sleep(Duration::from_secs(5));
                self.open_library(host)?;
                let data = self.data.as_deref().ok_or("only the mock has an update")?;
                loading_mb = Some(update::look_and_cancel(host, data)?);
                host.close_ui()?;
            }
            Scenario::UiOpen => host.open_ui()?,
            Scenario::LibOpen => {
                ms_to_library = Some(self.open_library(host)?);
                // Never with the real core: it would download the covers of a whole library.
                if self.core == CoreKind::Mock {
                    self.scroll(host, rows)?;
                }
            }
            Scenario::UiClosed | Scenario::LibClosed => {
                host.close_ui()?;
                for _ in 0..UI_CYCLES {
                    match scenario {
                        Scenario::LibClosed => drop(self.open_library(host)?),
                        _ => host.open_ui()?,
                    }
                    host.close_ui()?;
                }
            }
        }
        let plan = plan(options, scenario);
        eprintln!("{}: settling {} s", scenario.name(), plan.settle.as_secs());
        std::thread::sleep(plan.settle);
        match scenario {
            Scenario::UiOpen | Scenario::UiClosed | Scenario::LibOpen | Scenario::LibClosed => {}
            Scenario::FrOpen | Scenario::ChatOpen | Scenario::WebOpen => {}
            Scenario::DlOpen => check_downloads_tab(host)?,
            _ => self.cross_check_host(host)?,
        }
        let downloads = match scenario {
            Scenario::DlTray | Scenario::DlOpen => RUNNING,
            _ => NO_JOB,
        };
        let logon = self.check_state(host, downloads)?;
        self.check_social(host, scenario)?;
        let mut windows = Vec::new();
        for n in 1..=plan.windows {
            eprintln!("{}: window {n}/{}", scenario.name(), plan.windows);
            windows.push(self.window(host, plan.seconds, downloads)?);
            self.check_social(host, scenario)?;
        }
        let totals = combine(&windows);
        let limits = limits(self.core, scenario);
        let mut failed = judge(self.core, &limits, &totals);
        if loading_mb.is_some_and(|mb| mb > LOADING_MB) && !failed.contains(&Metric::Private) {
            failed.push(Metric::Private);
        }
        Ok(Outcome {
            scenario,
            logon,
            ms_to_library,
            loading_mb,
            totals,
            failed,
            windows,
            limits,
        })
    }

    /// Opens a window and waits for its library. Returns the milliseconds.
    fn open_library(&self, host: &Host) -> Result<u32, String> {
        let limit = match self.core {
            CoreKind::Mock => 20,
            CoreKind::Real => 60,
        };
        let start = Instant::now();
        host.open_ui()?;
        host.wait_library(Duration::from_secs(limit))?;
        Ok(start.elapsed().as_millis() as u32)
    }

    fn open_friends(&self, host: &Host) -> Result<(), String> {
        self.open_library(host)?;
        host.open_tab(Tab::Friends)?;
        match host.wait_social(SOCIAL_LIST, true, Duration::from_secs(10))? {
            true => Ok(()),
            false => Err("the friends list did not arrive in time".into()),
        }
    }

    /// Closes the web window. Nothing may be left of it, neither a process nor its folder.
    fn close_web(&self, host: &Host) -> Result<(), String> {
        host.close_web()?;
        if !host.wait_social(SOCIAL_WEB, false, WEB_END)? {
            return Err("the host still has a web view or its folder".into());
        }
        if host.strangers()? != 0 {
            return Err("processes of the web view are left".into());
        }
        if self
            .web_folder
            .as_ref()
            .is_some_and(|folder| folder.exists())
        {
            return Err("the folder of the web view is still there".into());
        }
        Ok(())
    }

    fn scroll(&self, host: &Host, rows: u32) -> Result<(), String> {
        let ui = host.ui_pid()?;
        let private = || {
            let reading = Reading::take()?;
            let process = reading.by_pid(ui).ok_or("the window ended")?;
            Ok::<u64, String>(process.private_bytes)
        };
        let before = private()?;
        host.scroll_list(rows, GAME_ROW)?;
        if private()? < before + COVER_GROWTH {
            return Err("the window did not grow by 1 MB, so it loaded no covers".into());
        }
        Ok(())
    }

    /// The group to measure: every process of the job, plus Valve's service if we caused it.
    fn group(&self, host: &Host, reading: &Reading) -> Result<Vec<Process>, String> {
        let mut pids = host.pids()?;
        if self.count_service {
            let service = |p: &&Process| p.name.eq_ignore_ascii_case("SteamService.exe");
            pids.extend(reading.processes.iter().filter(service).map(|p| p.pid));
        }
        Ok(reading.only(&pids))
    }

    fn cross_check_host(&self, host: &Host) -> Result<(), String> {
        let group = self.group(host, &Reading::take()?)?;
        let main = group
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(HOST_EXE))
            .ok_or("the host process is missing")?;
        cross_check(main)
    }

    pub fn window(&self, host: &Host, seconds: u64, downloads: u64) -> Result<Window, String> {
        self.check_state(host, downloads)?;
        // The queries enclose the readings, so they do not add switches between them.
        let loop_start = Instant::now();
        let wakes = host.wakes()?;
        let first = Reading::take()?;
        let first_group = self.group(host, &first)?;
        let mut named = named_threads(&first_group);
        for needed in ["fs-main", "fs-core"] {
            if !named.iter().any(|(_, _, name)| name == needed) {
                return Err(format!("the host has no thread named {needed}"));
            }
        }

        let (mut private, mut commit) = memory(&first_group);
        let mut last = first_group.clone();
        let mut last_reading = None;
        for second in 1..=seconds {
            let due = first.at + Duration::from_secs(second);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let reading = Reading::take()?;
            last = self.group(host, &reading)?;
            if let Some(name) = missing(&first_group, &last) {
                return Err(format!("{name} ended during a window"));
            }
            if self.core == CoreKind::Real && reading.has_image("steam.exe") {
                return Err("steam.exe appeared during a window".into());
            }
            let now = memory(&last);
            private = private.max(now.0);
            commit = commit.max(now.1);
            last_reading = Some(reading);
        }
        let end = last_reading.ok_or("empty window")?;
        let loop_wakes = host.wakes()?.since(wakes);
        let loop_seconds = loop_start.elapsed().as_secs_f64();

        self.check_state(host, downloads)?;

        for thread in named_threads(&last) {
            if !named.contains(&thread) {
                named.push(thread);
            }
        }
        let ours: Vec<(u32, u32)> = named
            .iter()
            .filter(|(_, _, name)| is_ours(name))
            .map(|&(pid, tid, _)| (pid, tid))
            .collect();
        let elapsed = (end.at - first.at).as_secs_f64();
        let tsc = end.tsc - first.tsc;
        let used = usage(&first_group, &last, &ours, elapsed, tsc);
        let host_only = usage(
            &first.only(&[host.pid()]),
            &end.only(&[host.pid()]),
            &[],
            elapsed,
            tsc,
        );
        let threads = used.threads.iter().map(|t| {
            let known = named
                .iter()
                .find(|&&(pid, tid, _)| (pid, tid) == (t.pid, t.tid));
            ThreadRate {
                pid: t.pid,
                tid: t.tid,
                name: known.map_or(String::new(), |(_, _, name)| report_name(name)),
                per_second: t.per_second,
            }
        });
        Ok(Window {
            seconds: elapsed,
            host_cpu_pct: host_only.cpu_pct_cycles,
            threads: threads.collect(),
            totals: Totals {
                private_mb: private as f64 / MB,
                commit_mb: commit as f64 / MB,
                cpu_pct_cycles: used.cpu_pct_cycles,
                cpu_pct_times: used.cpu_pct_times,
                wakes_threads: used.wakes_ours,
                switches_all: used.wakes_all,
                wakes_loop: loop_wakes as f64 / loop_seconds,
            },
        })
    }
}

const LINK_MISSING: &str = "the link for messages is not ready, so this run would be too easy";
const NOT_ANNOUNCED: &str = "the host announces no state, so this run would be too easy";

/// Opens the chat of the first person in the list who can be written to.
fn open_chat(host: &Host) -> Result<(), String> {
    host.press(&[HOME])?;
    for _ in 0..CHAT_TRIES {
        host.press(&[ENTER])?;
        if host.wait_social(SOCIAL_CHAT, true, CHAT_CHECK)? {
            return Ok(());
        }
        host.press(&[DOWN])?;
    }
    Err("no chat opened".into())
}

/// The first button of the Store tab has the focus when the tab opens, so another tab comes first.
fn open_web(host: &Host) -> Result<(), String> {
    host.open_tab(Tab::Friends)?;
    host.open_tab(Tab::Store)?;
    std::thread::sleep(BUTTON_PAUSE);
    host.press(&[ENTER])?;
    host.wait_web()
}

/// Another tab would be an easier case than the one that the report names.
fn check_downloads_tab(host: &Host) -> Result<(), String> {
    let before = host.wakes()?;
    std::thread::sleep(TAB_CHECK);
    // fs-main wakes for each message to the window. One wake is this second query.
    let messages = host
        .wakes()?
        .main
        .wrapping_sub(before.main)
        .saturating_sub(1);
    if messages < TAB_MESSAGES {
        return Err("the host sends no progress, so the Downloads tab is not open".into());
    }
    Ok(())
}

fn memory(group: &[Process]) -> (u64, u64) {
    let private = group.iter().map(|p| p.private_bytes).sum();
    let commit = group.iter().map(|p| p.commit_bytes).sum();
    (private, commit)
}

/// The first process of ours in `before` that is gone in `after`.
fn missing<'a>(before: &'a [Process], after: &[Process]) -> Option<&'a str> {
    let still_there = |b: &Process| {
        after
            .iter()
            .any(|a| a.pid == b.pid && a.created == b.created)
    };
    before
        .iter()
        .find(|b| b.name.to_ascii_lowercase().starts_with("hushwisp") && !still_there(b))
        .map(|b| b.name.as_str())
}

/// Highest memory sample, lowest CPU and wake window: noise from other programs only adds.
fn combine(windows: &[Window]) -> Totals {
    let max = |f: fn(&Totals) -> f64| windows.iter().map(|w| f(&w.totals)).fold(0.0, f64::max);
    let min = |f: fn(&Totals) -> f64| {
        let values = windows.iter().map(|w| f(&w.totals));
        values.fold(f64::INFINITY, f64::min)
    };
    Totals {
        private_mb: max(|t| t.private_mb),
        commit_mb: max(|t| t.commit_mb),
        cpu_pct_cycles: min(|t| t.cpu_pct_cycles),
        cpu_pct_times: min(|t| t.cpu_pct_times),
        wakes_threads: min(|t| t.wakes_threads),
        switches_all: min(|t| t.switches_all),
        wakes_loop: min(|t| t.wakes_loop),
    }
}

/// On a PC without Steam the shipped program must park cleanly. CI only. Returns where it parked: on a
/// PC that never had hushwisp that is the first page, and then nothing has looked for Steam yet.
pub fn no_steam(dir: &Path) -> Result<ParkReason, String> {
    if steam_is_installed() {
        return Err("Steam is installed here, this check is for CI machines only".into());
    }
    let mut host = Host::start(Setup {
        dir,
        mock_spec: None,
        kill_on_close: true, // no Valve code can be loaded here
        // Without a core nothing can be announced. With `--no-announce` the host refuses to start
        // before its first page was accepted, as for every live test.
        announce: true,
    })?;
    let parked = wait_for(Duration::from_secs(10), || match host.snapshot() {
        Ok(s) if s.state == CoreState::Starting => None,
        other => Some(other),
    });
    let state = parked.ok_or("the host did not park within 10 s")??;
    let expected = [ParkReason::NoInstall, ParkReason::Welcome];
    if state.state != CoreState::Parked || !expected.contains(&state.park) {
        return Err(format!(
            "expected no-install or welcome, got {}",
            describe(&state)
        ));
    }
    host.quit()?;
    Ok(state.park)
}

fn steam_is_installed() -> bool {
    // Anything but "not found" counts as installed, which is the safe side.
    registry_text(HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath", 0) != Err(2)
}

/// Where Microsoft's installer notes the version of the browser part, as its documentation says.
fn has_web_runtime() -> bool {
    const PRODUCT: &str =
        "Software\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY),
        (HKEY_CURRENT_USER, 0),
    ]
    .into_iter()
    .any(|(root, view)| {
        let version = registry_text(root, PRODUCT, "pv", view);
        version.is_ok_and(|v| !v.is_empty() && v != "0.0.0.0")
    })
}

/// `Err` holds the error of Windows.
fn registry_text(root: HKEY, key: &str, value: &str, view: u32) -> Result<String, u32> {
    let mut text = [0u16; 512];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: terminated strings, and a buffer whose size is passed.
    let status = unsafe {
        RegGetValueW(
            root,
            wide(key).as_ptr(),
            wide(value).as_ptr(),
            RRF_RT_REG_SZ | view,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return Err(status);
    }
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    Ok(String::from_utf16_lossy(&text[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(private_mb: f64, cpu: f64, wakes: f64) -> Window {
        Window {
            seconds: 20.0,
            host_cpu_pct: cpu,
            threads: vec![],
            totals: Totals {
                private_mb,
                commit_mb: private_mb * 2.0,
                cpu_pct_cycles: cpu,
                cpu_pct_times: cpu,
                wakes_threads: wakes,
                switches_all: wakes + 1.0,
                wakes_loop: wakes,
            },
        }
    }

    #[test]
    fn highest_memory_and_lowest_noise_count() {
        let windows = [window(1.0, 0.3, 0.9), window(3.0, 0.1, 5.0)];
        let t = combine(&windows);
        assert_eq!((t.private_mb, t.commit_mb), (3.0, 6.0));
        assert_eq!((t.cpu_pct_cycles, t.wakes_loop), (0.1, 0.9));
        assert_eq!((t.wakes_threads, t.switches_all), (0.9, 1.9));
    }

    #[test]
    fn switches_add_up_by_name_and_without_ids() {
        let thread = |tid, name: &str, per_second| ThreadRate {
            pid: 1,
            tid,
            name: name.into(),
            per_second,
        };
        let mut w = window(1.0, 0.1, 1.0);
        w.threads = vec![
            thread(1, "fs-core", 1.0),
            thread(2, "", 2.0),
            thread(3, "", 0.5),
        ];
        let all: Vec<_> = w.switches_by_name().into_iter().collect();
        assert_eq!(all, [("(no name)", 2.5), ("fs-core", 1.0)]);
    }

    #[test]
    fn what_each_run_measures() {
        let run_all = |core, signed_in, friends, expect_fail| {
            let options = Options {
                dir: PathBuf::new(),
                core,
                signed_in,
                friends,
                announced: false,
                mock_extra: None,
                expect_fail,
            };
            let count = |l: Lifetime| (l.signed_in, l.job, l.scenarios.len());
            lifetimes(&options)
                .into_iter()
                .map(count)
                .collect::<Vec<_>>()
        };
        let run = |core, signed_in, expect_fail| run_all(core, signed_in, false, expect_fail);
        use CoreKind::{Mock, Real};
        let (out, signed_in) = ((false, false, 3), (true, false, 3));
        let (friends, chat, web) = ((true, false, 3), (true, false, 1), (true, false, 2));
        let (loading, loaded) = ((true, true, 2), (true, true, 1));
        let update = (true, false, 1);
        let all = [out, signed_in, loading, loaded, friends, chat, web, update];
        assert_eq!(run(Mock, false, None), all);
        assert_eq!(run_all(Mock, false, true, None), all[4..7]);
        let busy = run_all(Mock, false, true, Some(Metric::Cpu));
        assert_eq!(busy, [(true, false, 1)]);
        assert_eq!(run(Mock, true, None), [signed_in, loading, loaded, update]);
        assert_eq!(run(Mock, false, Some(Metric::Cpu)), [(false, false, 1)]);
        assert_eq!(run(Mock, true, Some(Metric::Cpu)), [(true, false, 1)]);
        // The real core never signs in without being told so, and never downloads.
        assert_eq!(run(Real, false, None), [out]);
        assert_eq!(run(Real, true, None), [signed_in]);
    }

    #[test]
    fn friends_chat_and_web_views_have_their_place() {
        let bench = |core, link, announced| Bench {
            core,
            signed_in: true,
            job: false,
            link,
            announced,
            web_folder: None,
            data: None,
            count_service: false,
        };
        let judge = |b: &Bench, bits, needed, idle| b.judge_social(bits, needed, idle).err();
        let says = |b: &Bench, bits, needed, idle, text: &str| {
            let problem = judge(b, bits, needed, idle).unwrap_or_default();
            assert!(problem.contains(text), "{bits}: {problem}");
        };
        let ready = SOCIAL_LINK_READY | SOCIAL_ANNOUNCED;
        let mock = bench(CoreKind::Mock, true, true);
        assert_eq!(judge(&mock, ready, 0, true), None);
        // A list that is still there after its window has closed costs nothing.
        assert_eq!(judge(&mock, ready | SOCIAL_LIST, 0, true), None);
        assert_eq!(judge(&mock, ready | SOCIAL_LIST, SOCIAL_LIST, false), None);
        says(&mock, ready, SOCIAL_LIST, false, "not open any more");
        says(&mock, SOCIAL_ANNOUNCED, 0, true, "link");
        says(&mock, SOCIAL_LINK_READY, 0, true, "announces no state");
        says(&mock, ready | SOCIAL_CHAT, 0, true, "a chat is open");
        says(&mock, ready | SOCIAL_WEB, 0, true, "web view");
        says(&mock, ready | SOCIAL_REQUEST, 0, true, "request");

        // The owner must not be shown to his friends by a measurement.
        let quiet = bench(CoreKind::Real, false, false);
        assert_eq!(judge(&quiet, 0, 0, true), None);
        assert_eq!(judge(&quiet, SOCIAL_LINK_READY, 0, true), None);
        says(&quiet, SOCIAL_ANNOUNCED, 0, true, "shows its user");
        let shown = bench(CoreKind::Real, false, true);
        assert_eq!(judge(&shown, SOCIAL_ANNOUNCED, 0, true), None);
        says(&shown, 0, 0, true, "announces no state");
    }

    /// Whoever opens the gate has to change it here, too. Otherwise the tray of the real core would
    /// be measured without looking whether the link is there.
    #[test]
    fn the_gate_of_the_link_is_the_one_of_the_core() {
        let core = include_str!("../../core/src/social.rs");
        assert!(core.contains(&format!("const PROVEN_LINK: bool = {LINK_PROVEN};")));
    }

    #[test]
    fn the_last_number_of_apps_counts() {
        assert_eq!(apps("id=a,signed_in=1,apps=2000"), 2000);
        assert_eq!(apps("id=a,apps=2000,churn=1,apps=30"), 30);
        assert_eq!(apps("id=apps"), 0);
    }

    #[test]
    fn only_our_own_processes_must_survive() {
        let process = |pid, created, name: &str| Process {
            pid,
            name: name.into(),
            created,
            private_bytes: 0,
            commit_bytes: 0,
            cycles: 0,
            cpu_time: 0,
            threads: vec![],
        };
        let before = [process(1, 1, "hushwisp.exe"), process(2, 1, "helper.exe")];
        assert_eq!(missing(&before, &before[..1]), None);
        assert_eq!(missing(&before, &before[1..]), Some("hushwisp.exe"));
        // The same pid with another start time is another process.
        let reused = [process(1, 2, "hushwisp.exe")];
        assert_eq!(missing(&before, &reused), Some("hushwisp.exe"));
    }
}
