//! The scenarios of SPEC 9.2 (Phase 1), 10.2 (Phase 2) and 11 (Phase 3). Each group is measured in
//! one host lifetime.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fasteam_ipc::{CoreState, Logon, ParkReason, Snapshot, Trust};
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
};

use crate::budgets::{judge, limits, CoreKind, Limits, Metric, Scenario, Totals, MB};
use crate::covers::Covers;
use crate::host::{describe, wait_for, Host, Setup, HOST_EXE};
use crate::sample::{cross_check, is_ours, named_threads, report_name, usage, Process, Reading};

const UI_CYCLES: usize = 10;
/// Without covers in memory the scenario `lib-open` would measure an easier case than it says.
const COVER_GROWTH: u64 = 1024 * 1024;
/// The short download takes 20 s. After 60 s the host itself gives up a job that does not start.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(50);
/// How long to look whether the Downloads tab is open, and the least messages the host must have
/// sent it by then. It sends one per second, and none to any other tab.
const TAB_CHECK: Duration = Duration::from_secs(5);
const TAB_MESSAGES: u32 = 3;

/// Answers of `Host::downloads`.
pub const NO_JOB: u64 = 0;
const RUNNING: u64 = 2;

pub struct Options {
    pub dir: PathBuf,
    pub core: CoreKind,
    /// Only what is signed in. The real core runs either this or the rest.
    pub signed_in: bool,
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
    /// CPU of `fasteam.exe` alone, in % of one core.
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
    pub totals: Totals,
    pub windows: Vec<Window>,
    pub limits: Limits,
    pub failed: Vec<Metric>,
}

pub struct Report {
    pub trust: Trust,
    pub outcomes: Vec<Outcome>,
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
    mock: &'static str,
    scenarios: &'static [Scenario],
}

impl Lifetime {
    pub const SIGNED_OUT: Lifetime = Lifetime {
        letter: 'a',
        signed_in: false,
        job: false,
        mock: "",
        scenarios: &Scenario::SIGNED_OUT,
    };
    const SIGNED_IN: Lifetime = Lifetime {
        letter: 'b',
        signed_in: true,
        job: false,
        mock: ",signed_in=1,apps=2000",
        scenarios: &Scenario::SIGNED_IN,
    };
    const LOADING: Lifetime = Lifetime {
        letter: 'c',
        signed_in: true,
        job: true,
        mock: ",signed_in=1,apps=2000,job=1,size_mb=1000000",
        scenarios: &Scenario::LOADING,
    };
    const LOADED: Lifetime = Lifetime {
        letter: 'd',
        signed_in: true,
        job: true,
        mock: ",signed_in=1,apps=2000,job=1,size_mb=2000",
        scenarios: &Scenario::LOADED,
    };

    fn only(self, scenarios: &'static [Scenario]) -> Lifetime {
        Lifetime { scenarios, ..self }
    }
}

fn lifetimes(options: &Options) -> Vec<Lifetime> {
    use Lifetime as L;
    match (options.core, options.signed_in, options.expect_fail) {
        (_, false, Some(_)) => vec![L::SIGNED_OUT.only(&[Scenario::Tray])],
        // The tray has its own such runs. This one is about the open window.
        (_, true, Some(_)) => vec![L::SIGNED_IN.only(&[Scenario::LibOpen])],
        (CoreKind::Mock, true, None) => vec![L::SIGNED_IN, L::LOADING, L::LOADED],
        (CoreKind::Mock, false, None) => vec![L::SIGNED_OUT, L::SIGNED_IN, L::LOADING, L::LOADED],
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
    };
    for lifetime in lifetimes(options) {
        let bench = Bench::new(options.core, &lifetime, &start);
        let mock = match options.core {
            CoreKind::Mock => Some(Mock::new(&lifetime, options.mock_extra.as_deref())?),
            CoreKind::Real => None,
        };
        let mut host = Host::start(Setup {
            dir: &options.dir,
            mock_spec: mock.as_ref().map(|mock| mock.spec.clone()),
            kill_on_close: mock.is_some(),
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
        let id = format!("bench{:x}{}", std::process::id(), lifetime.letter);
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

    fn rows(&self) -> u32 {
        self.covers.as_ref().map_or(0, |covers| covers.rows)
    }

    /// Each run uses a new id, so its registry key and folder would pile up. After a failed run
    /// they stay, because the log may explain the failure.
    pub fn remove_traces(self) {
        let key = wide(&format!("Software\\fasteam-mock\\{}", self.id));
        // SAFETY: a terminated string that always names one mock id below our own test key.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        if let Some(dir) = data_dir(&self.id) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Where the mock with this id keeps its files.
fn data_dir(id: &str) -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(format!("fasteam\\mock-{id}")))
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
    /// Valve's service was not running before, so whatever it uses was caused by our core.
    count_service: bool,
}

impl Bench {
    pub fn new(core: CoreKind, lifetime: &Lifetime, start: &Reading) -> Self {
        Bench {
            core,
            signed_in: lifetime.signed_in,
            job: lifetime.job,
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
        Ok(trust)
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
        match scenario {
            Scenario::Tray | Scenario::InTray | Scenario::DlTray => {}
            Scenario::DlOpen => {
                self.open_library(host)?;
                host.open_downloads()?;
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
            Scenario::DlOpen => check_downloads_tab(host)?,
            _ => self.cross_check_host(host)?,
        }
        let downloads = match scenario {
            Scenario::DlTray | Scenario::DlOpen => RUNNING,
            _ => NO_JOB,
        };
        let logon = self.check_state(host, downloads)?;
        let mut windows = Vec::new();
        for n in 1..=plan.windows {
            eprintln!("{}: window {n}/{}", scenario.name(), plan.windows);
            windows.push(self.window(host, plan.seconds, downloads)?);
        }
        let totals = combine(&windows);
        let limits = limits(self.core, scenario);
        Ok(Outcome {
            scenario,
            logon,
            ms_to_library,
            totals,
            failed: judge(self.core, &limits, &totals),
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

    fn scroll(&self, host: &Host, rows: u32) -> Result<(), String> {
        let ui = host.ui_pid()?;
        let private = || {
            let reading = Reading::take()?;
            let process = reading.by_pid(ui).ok_or("the window ended")?;
            Ok::<u64, String>(process.private_bytes)
        };
        let before = private()?;
        host.scroll_list(rows)?;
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
        .find(|b| b.name.to_ascii_lowercase().starts_with("fasteam") && !still_there(b))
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

/// On a PC without Steam the shipped program must park cleanly. CI only.
pub fn no_steam(dir: &Path) -> Result<(), String> {
    if steam_is_installed() {
        return Err("Steam is installed here, this check is for CI machines only".into());
    }
    let mut host = Host::start(Setup {
        dir,
        mock_spec: None,
        kill_on_close: true, // no Valve code can be loaded here
    })?;
    let parked = wait_for(Duration::from_secs(10), || match host.snapshot() {
        Ok(s) if s.state == CoreState::Starting => None,
        other => Some(other),
    });
    let state = parked.ok_or("the host did not park within 10 s")??;
    if state.state != CoreState::Parked || state.park != ParkReason::NoInstall {
        return Err(format!("expected no-install, got {}", describe(&state)));
    }
    host.quit()
}

fn steam_is_installed() -> bool {
    let (key, value) = (wide("Software\\Valve\\Steam"), wide("SteamPath"));
    // SAFETY: terminated strings; only the presence of the value is asked for.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    // Anything but "not found" counts as installed, which is the safe side.
    status != 2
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
        let run = |core, signed_in, expect_fail| {
            let options = Options {
                dir: PathBuf::new(),
                core,
                signed_in,
                mock_extra: None,
                expect_fail,
            };
            let count = |l: Lifetime| (l.signed_in, l.job, l.scenarios.len());
            lifetimes(&options)
                .into_iter()
                .map(count)
                .collect::<Vec<_>>()
        };
        use CoreKind::{Mock, Real};
        let (out, signed_in) = ((false, false, 3), (true, false, 3));
        let (loading, loaded) = ((true, true, 2), (true, true, 1));
        assert_eq!(run(Mock, false, None), [out, signed_in, loading, loaded]);
        assert_eq!(run(Mock, true, None), [signed_in, loading, loaded]);
        assert_eq!(run(Mock, false, Some(Metric::Cpu)), [(false, false, 1)]);
        assert_eq!(run(Mock, true, Some(Metric::Cpu)), [(true, false, 1)]);
        // The real core never signs in without being told so, and never downloads.
        assert_eq!(run(Real, false, None), [out]);
        assert_eq!(run(Real, true, None), [signed_in]);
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
        let before = [process(1, 1, "fasteam.exe"), process(2, 1, "helper.exe")];
        assert_eq!(missing(&before, &before[..1]), None);
        assert_eq!(missing(&before, &before[1..]), Some("fasteam.exe"));
        // The same pid with another start time is another process.
        let reused = [process(1, 2, "fasteam.exe")];
        assert_eq!(missing(&before, &reused), Some("fasteam.exe"));
    }
}
