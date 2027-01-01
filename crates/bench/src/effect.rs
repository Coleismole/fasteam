//! Why is Valve's core busier while a window is open? (SPEC 10.5 of Phase 2.)
//!
//! Compares five situations in one lifetime of a real, signed-out host: is it the window itself,
//! its being drawn, any Slint window on the PC, or a faster system timer that it asks for?

use std::path::Path;
use std::time::Duration;

use crate::budgets::CoreKind;
use crate::host::{Host, Setup};
use crate::sample::Reading;
use crate::scenario::{refuse_busy_pc, Bench, Lifetime, Mock, Window, NO_JOB};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Tray,
    Open,
    Minimised,
    /// No window of the measured host, but one of a separate mock.
    OtherWindow,
    /// Like `Open`, but Windows ignores the timer wishes of the host.
    OpenWithFlag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    OpenWindow,
    Minimise,
    CloseWindow,
    OpenOther,
    CloseOther,
    /// Stays until the host ends, so it comes last.
    SetFlag,
}

impl Phase {
    const ALL: [Phase; 5] = [
        Phase::Tray,
        Phase::Open,
        Phase::Minimised,
        Phase::OtherWindow,
        Phase::OpenWithFlag,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Tray => "tray",
            Phase::Open => "window-open",
            Phase::Minimised => "window-minimised",
            Phase::OtherWindow => "other-window",
            Phase::OpenWithFlag => "window-open-timer-flag",
        }
    }

    /// The way here from the phase before.
    fn steps(self) -> &'static [Step] {
        match self {
            Phase::Tray => &[],
            Phase::Open => &[Step::OpenWindow],
            Phase::Minimised => &[Step::Minimise],
            Phase::OtherWindow => &[Step::CloseWindow, Step::OpenOther],
            Phase::OpenWithFlag => &[Step::CloseOther, Step::SetFlag, Step::OpenWindow],
        }
    }

    fn settle(self) -> Duration {
        Duration::from_secs(if self == Phase::Tray { 300 } else { 30 })
    }
}

const SECONDS: u64 = 60;

/// One phase, with everything that a report may show.
pub struct Measured {
    pub phase: Phase,
    pub window: Window,
    /// Threads of `hushwisp.exe`, busiest first. The label is the same in every phase.
    pub host_threads: Vec<(String, f64)>,
}

pub fn run(dir: &Path) -> Result<Vec<Measured>, String> {
    let start = Reading::take()?;
    refuse_busy_pc(&start)?;
    let bench = Bench::new(CoreKind::Real, &Lifetime::SIGNED_OUT, false, &start);
    let host = Host::start(Setup {
        dir,
        mock_spec: None,
        kill_on_close: false,
        announce: false,
    })?;
    let mut other: Option<(Host, Mock)> = None;
    let mut labels = Labels::default();
    let mut out = Vec::new();
    bench.wait_ready(&host)?;
    for phase in Phase::ALL {
        for step in phase.steps() {
            match step {
                Step::OpenWindow => host.open_ui()?,
                Step::Minimise => host.minimise_ui()?,
                Step::CloseWindow => host.close_ui()?,
                Step::OpenOther => {
                    let mock = Mock::new(&Lifetime::SIGNED_OUT, None)?;
                    let second = Host::start(Setup {
                        dir,
                        mock_spec: Some(mock.spec.clone()),
                        kill_on_close: true,
                        announce: false,
                    })?;
                    second.open_ui()?;
                    other = Some((second, mock));
                }
                Step::CloseOther => {
                    if let Some((mut second, mock)) = other.take() {
                        second.quit()?;
                        drop(second); // it holds the files that go now
                        mock.remove_traces();
                    }
                }
                Step::SetFlag => host.ignore_timer_resolution()?,
            }
        }
        eprintln!("{}: settling {} s", phase.name(), phase.settle().as_secs());
        std::thread::sleep(phase.settle());
        eprintln!("{}: measuring {SECONDS} s", phase.name());
        let window = bench.window(&host, SECONDS, NO_JOB)?;
        out.push(Measured {
            phase,
            host_threads: labels.host_threads(&window, host.pid()),
            window,
        });
    }
    let mut host = host;
    host.quit()?;
    Ok(out)
}

/// Gives every thread a label that is no id but the same in every phase: its name and, if several
/// share it, a number in the order of their appearance.
#[derive(Default)]
struct Labels(Vec<(u32, String, usize)>);

impl Labels {
    fn host_threads(&mut self, window: &Window, host: u32) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = window
            .threads
            .iter()
            .filter(|t| t.pid == host)
            .map(|t| (self.label(t.tid, &t.name), t.per_second))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    fn label(&mut self, tid: u32, name: &str) -> String {
        let name = if name.is_empty() { "(no name)" } else { name };
        let known = self.0.iter().find(|(id, n, _)| *id == tid && n == name);
        let number = match known {
            Some((_, _, number)) => *number,
            None => {
                let number = 1 + self.0.iter().filter(|(_, n, _)| n == name).count();
                self.0.push((tid, name.to_owned(), number));
                number
            }
        };
        match number {
            1 => name.to_owned(),
            _ => format!("{name} ({number})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budgets::Totals;
    use crate::scenario::ThreadRate;

    /// Walks the steps on paper. The real walk needs Valve's core and the owner beside it.
    #[test]
    fn the_steps_lead_to_what_each_phase_says() {
        let (mut open, mut minimised, mut other, mut flag) = (false, false, false, false);
        let mut seen = Vec::new();
        for phase in Phase::ALL {
            for step in phase.steps() {
                match step {
                    Step::OpenWindow => {
                        assert!(!open);
                        (open, minimised) = (true, false);
                    }
                    Step::Minimise => {
                        assert!(open);
                        minimised = true;
                    }
                    Step::CloseWindow => {
                        assert!(open);
                        (open, minimised) = (false, false);
                    }
                    Step::OpenOther => other = true,
                    Step::CloseOther => {
                        assert!(other);
                        other = false;
                    }
                    Step::SetFlag => flag = true,
                }
            }
            seen.push((phase, [open, minimised, other, flag]));
        }
        let expected = [
            (Phase::Tray, [false, false, false, false]),
            (Phase::Open, [true, false, false, false]),
            (Phase::Minimised, [true, true, false, false]),
            (Phase::OtherWindow, [false, false, true, false]),
            (Phase::OpenWithFlag, [true, false, false, true]),
        ];
        assert_eq!(seen, expected);
    }

    #[test]
    fn labels_stay_the_same_and_hold_no_id() {
        let window = |threads: &[(u32, u32, &str, f64)]| Window {
            seconds: 60.0,
            host_cpu_pct: 0.0,
            totals: Totals {
                private_mb: 0.0,
                commit_mb: 0.0,
                cpu_pct_cycles: 0.0,
                cpu_pct_times: 0.0,
                wakes_threads: 0.0,
                switches_all: 0.0,
                wakes_loop: 0.0,
            },
            threads: threads
                .iter()
                .map(|&(pid, tid, name, per_second)| ThreadRate {
                    pid,
                    tid,
                    name: name.into(),
                    per_second,
                })
                .collect(),
        };
        let mut labels = Labels::default();
        let first = window(&[
            (1, 70, "fs-core", 1.0),
            (1, 71, "", 3.0),
            (1, 72, "", 2.0),
            (9, 90, "fs-win-rx", 5.0),
        ]);
        let named = |list: &[(&str, f64)]| -> Vec<(String, f64)> {
            list.iter().map(|&(n, v)| (n.to_owned(), v)).collect()
        };
        assert_eq!(
            labels.host_threads(&first, 1),
            named(&[("(no name)", 3.0), ("(no name) (2)", 2.0), ("fs-core", 1.0)])
        );
        // The first thread without a name has ended, and a new one came.
        let second = window(&[(1, 72, "", 9.0), (1, 73, "", 4.0), (1, 70, "fs-core", 1.0)]);
        assert_eq!(
            labels.host_threads(&second, 1),
            named(&[
                ("(no name) (2)", 9.0),
                ("(no name) (3)", 4.0),
                ("fs-core", 1.0)
            ])
        );
    }
}
