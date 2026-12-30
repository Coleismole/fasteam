//! The three scenarios of SPEC 9.2, measured in one host lifetime.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fasteam_ipc::{CoreState, ParkReason, Trust};
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
};

use crate::budgets::{judge, limits, CoreKind, Limits, Metric, Scenario, Totals, MB};
use crate::host::{describe, wait_for, Host, Setup, HOST_EXE};
use crate::sample::{cross_check, our_threads, usage, Process, Reading};

const UI_CYCLES: usize = 10;

pub struct Options {
    pub dir: PathBuf,
    pub core: CoreKind,
    pub mock_extra: Option<String>,
    pub expect_fail: Option<Metric>,
}

#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub seconds: f64,
    pub totals: Totals,
}

pub struct Outcome {
    pub scenario: Scenario,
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
        (CoreKind::Real, Scenario::Tray) => (300, 1, 300),
        (CoreKind::Real, _) => (30, 1, 60),
    };
    Plan {
        settle: Duration::from_secs(settle),
        windows,
        seconds,
    }
}

/// Runs everything. `Err` means the measurement is not valid.
pub fn run(options: &Options) -> Result<Report, String> {
    let start = Reading::take()?;
    if options.core == CoreKind::Real {
        for name in ["steam.exe", "cargo.exe", "rustc.exe", "link.exe"] {
            if start.has_image(name) {
                return Err(format!("{name} is running, close it first"));
            }
        }
    }
    let mock_id = format!("bench{:x}", std::process::id());
    let mock_spec = (options.core == CoreKind::Mock).then(|| {
        let extra = options.mock_extra.as_deref();
        let extra = extra.map(|e| format!(",{e}")).unwrap_or_default();
        format!("id={mock_id}{extra}")
    });
    let is_mock = mock_spec.is_some();
    let mut host = Host::start(Setup {
        dir: &options.dir,
        mock_spec,
        kill_on_close: is_mock,
    })?;
    let bench = Bench {
        core: options.core,
        count_service: options.core == CoreKind::Real && !start.has_image("SteamService.exe"),
    };
    let report = bench.scenarios(&mut host, options)?;
    drop(host); // the registry key and the log file must be free now
    if is_mock {
        remove_mock_traces(&mock_id);
    }
    Ok(report)
}

struct Bench {
    core: CoreKind,
    /// Valve's service was not running before, so whatever it uses was caused by our core.
    count_service: bool,
}

impl Bench {
    fn scenarios(&self, host: &mut Host, options: &Options) -> Result<Report, String> {
        let trust = host.wait_ready(Duration::from_secs(60))?.trust;
        let scenarios: &[Scenario] = match options.expect_fail {
            Some(_) => &[Scenario::Tray],
            None => &Scenario::ALL,
        };
        let mut outcomes = Vec::new();
        for &scenario in scenarios {
            match scenario {
                Scenario::Tray => {}
                Scenario::UiOpen => host.open_ui()?,
                Scenario::UiClosed => {
                    host.close_ui()?;
                    for _ in 0..UI_CYCLES {
                        host.open_ui()?;
                        host.close_ui()?;
                    }
                }
            }
            let plan = plan(options, scenario);
            eprintln!("{}: settling {} s", scenario.name(), plan.settle.as_secs());
            std::thread::sleep(plan.settle);
            if scenario == Scenario::Tray {
                self.cross_check_host(host)?;
            }
            let mut windows = Vec::new();
            for n in 1..=plan.windows {
                eprintln!("{}: window {n}/{}", scenario.name(), plan.windows);
                windows.push(self.window(host, plan.seconds)?);
            }
            let totals = combine(&windows);
            let limits = limits(self.core, scenario);
            outcomes.push(Outcome {
                scenario,
                totals,
                failed: judge(self.core, &limits, &totals),
                windows,
                limits,
            });
        }
        host.quit()?;
        Ok(Report { trust, outcomes })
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

    fn window(&self, host: &Host, seconds: u64) -> Result<Window, String> {
        let state = host.snapshot()?;
        if state.state != CoreState::Ready {
            return Err(format!("the core is not ready: {}", describe(&state)));
        }
        // The queries enclose the readings, so they do not add switches between them.
        let loop_start = Instant::now();
        let wakes = host.wakes()?;
        let first = Reading::take()?;
        let first_group = self.group(host, &first)?;
        let mut ours = our_threads(&first_group);
        for needed in ["fs-main", "fs-core"] {
            if !ours.iter().any(|(_, _, name)| name == needed) {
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

        for thread in our_threads(&last) {
            if !ours.contains(&thread) {
                ours.push(thread);
            }
        }
        let ids: Vec<(u32, u32)> = ours.iter().map(|&(pid, tid, _)| (pid, tid)).collect();
        let elapsed = (end.at - first.at).as_secs_f64();
        let used = usage(&first_group, &last, &ids, elapsed, end.tsc - first.tsc);
        Ok(Window {
            seconds: elapsed,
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

/// Each run uses a new mock id, so its registry key and log folder would pile up. After a failed
/// run they stay, because the log may explain the failure.
fn remove_mock_traces(id: &str) {
    let key: Vec<u16> = format!("Software\\fasteam-mock\\{id}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: a terminated string that always names one mock id below our own test key.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let logs = PathBuf::from(base).join(format!("fasteam\\mock-{id}"));
        let _ = std::fs::remove_dir_all(logs);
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
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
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
