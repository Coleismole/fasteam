//! The limits of SPEC 9.3 (Phase 1), 10.3 (Phase 2), 11 (Phase 3), 12 (Phase 4) and
//! 12.4 (Phase 6), and the comparison against them.
//!
//! Raising a number here needs a reviewed reason. A missed real budget is reported, not raised.

/// 1 MB as used in every report.
pub const MB: f64 = 1_048_576.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreKind {
    Mock,
    Real,
}

impl CoreKind {
    pub fn name(self) -> &'static str {
        match self {
            CoreKind::Mock => "mock",
            CoreKind::Real => "real",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    Tray,
    UiOpen,
    UiClosed,
    InTray,
    LibOpen,
    LibClosed,
    DlTray,
    DlOpen,
    DlAfter,
    FrTray,
    FrOpen,
    ChatOpen,
    /// The web window was opened and closed ten times, without the browser part of Windows.
    WebAfter,
    /// With the real browser part and a page that is built in.
    WebOpen,
    WebAfterReal,
    /// After a look for an update and a loading that was cancelled.
    UpdAfter,
}

impl Scenario {
    /// The scenarios of one host lifetime, in order.
    pub const SIGNED_OUT: [Scenario; 3] = [Scenario::Tray, Scenario::UiOpen, Scenario::UiClosed];
    pub const SIGNED_IN: [Scenario; 3] = [Scenario::InTray, Scenario::LibOpen, Scenario::LibClosed];
    /// A download that does not end during the run, and one that has ended.
    pub const LOADING: [Scenario; 2] = [Scenario::DlTray, Scenario::DlOpen];
    pub const LOADED: [Scenario; 1] = [Scenario::DlAfter];
    pub const FRIENDS: [Scenario; 3] = [Scenario::FrTray, Scenario::FrOpen, Scenario::WebAfter];
    pub const CHAT: [Scenario; 1] = [Scenario::ChatOpen];
    pub const WEB: [Scenario; 2] = [Scenario::WebOpen, Scenario::WebAfterReal];

    pub const UPDATE: [Scenario; 1] = [Scenario::UpdAfter];

    pub fn name(self) -> &'static str {
        match self {
            Scenario::Tray => "tray",
            Scenario::UiOpen => "ui-open",
            Scenario::UiClosed => "ui-closed",
            Scenario::InTray => "in-tray",
            Scenario::LibOpen => "lib-open",
            Scenario::LibClosed => "lib-closed",
            Scenario::DlTray => "dl-tray",
            Scenario::DlOpen => "dl-open",
            Scenario::DlAfter => "dl-after",
            Scenario::FrTray => "fr-tray",
            Scenario::FrOpen => "fr-open",
            Scenario::ChatOpen => "chat-open",
            Scenario::WebAfter => "web-after",
            Scenario::WebOpen => "web-open",
            Scenario::WebAfterReal => "web-after-real",
            Scenario::UpdAfter => "upd-after",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Private,
    Commit,
    Cpu,
    Wakes,
}

impl Metric {
    pub const ALL: [Metric; 4] = [Metric::Private, Metric::Commit, Metric::Cpu, Metric::Wakes];

    pub fn name(self) -> &'static str {
        match self {
            Metric::Private => "private",
            Metric::Commit => "commit",
            Metric::Cpu => "cpu",
            Metric::Wakes => "wakes",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// `None` means the value is reported but has no limit, and so does an infinite memory limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub private_mb: f64,
    pub commit_mb: f64,
    pub cpu_pct: Option<f64>,
    /// Switches of our named threads.
    pub wakes_threads: Option<f64>,
    /// Switches of every thread, so that a thread without a name counts as well.
    pub switches_all: Option<f64>,
    pub wakes_loop: Option<f64>,
}

/// The values of one scenario that are compared with the limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Totals {
    pub private_mb: f64,
    pub commit_mb: f64,
    pub cpu_pct_cycles: f64,
    pub cpu_pct_times: f64,
    pub wakes_threads: f64,
    pub switches_all: f64,
    pub wakes_loop: f64,
}

/// Not a wakeup budget, that is the loop counter. Windows also interrupts threads that are awake,
/// which adds switches. This only catches a thread or timer that the loop counter does not see.
const MOCK_SWITCHES: f64 = 5.0;
/// The same with a download, whose tick alone may use up to 5 wakeups.
const MOCK_SWITCHES_LOADING: f64 = 10.0;

/// What the host may need more while it loads an update. An assumption, to be changed once after the
/// first honest measurement.
pub const LOADING_MB: f64 = 8.0;

pub const fn limits(core: CoreKind, scenario: Scenario) -> Limits {
    match (core, scenario) {
        (
            CoreKind::Mock,
            Scenario::Tray
            | Scenario::InTray
            | Scenario::DlAfter
            | Scenario::FrTray
            | Scenario::WebAfter
            | Scenario::WebAfterReal
            | Scenario::UpdAfter,
        ) => Limits {
            private_mb: 5.0,
            commit_mb: 8.0,
            cpu_pct: Some(0.10),
            wakes_threads: Some(MOCK_SWITCHES),
            switches_all: Some(MOCK_SWITCHES),
            wakes_loop: Some(1.0),
        },
        (CoreKind::Mock, Scenario::UiOpen | Scenario::LibOpen) => Limits {
            private_mb: 20.0,
            commit_mb: 28.0,
            cpu_pct: Some(0.20),
            wakes_threads: None,
            switches_all: None,
            wakes_loop: None,
        },
        (CoreKind::Mock, Scenario::UiClosed | Scenario::LibClosed) => Limits {
            private_mb: 6.0,
            commit_mb: 9.0,
            cpu_pct: Some(0.10),
            wakes_threads: Some(MOCK_SWITCHES),
            switches_all: Some(MOCK_SWITCHES),
            wakes_loop: Some(1.0),
        },
        (CoreKind::Mock, Scenario::DlTray) => Limits {
            private_mb: 5.0,
            commit_mb: 8.0,
            cpu_pct: Some(0.20),
            wakes_threads: Some(MOCK_SWITCHES_LOADING),
            switches_all: Some(MOCK_SWITCHES_LOADING),
            wakes_loop: Some(5.0),
        },
        (CoreKind::Mock, Scenario::DlOpen) => Limits {
            private_mb: 20.0,
            commit_mb: 28.0,
            cpu_pct: Some(0.50),
            wakes_threads: None,
            switches_all: None,
            wakes_loop: None,
        },
        // The first two numbers of both are assumptions.
        (CoreKind::Mock, Scenario::FrOpen) => Limits {
            private_mb: 24.0,
            commit_mb: 32.0,
            cpu_pct: Some(0.50),
            wakes_threads: None,
            switches_all: None,
            wakes_loop: None,
        },
        (CoreKind::Mock, Scenario::ChatOpen) => Limits {
            private_mb: 24.0,
            commit_mb: 32.0,
            cpu_pct: Some(0.50),
            wakes_threads: None,
            switches_all: None,
            wakes_loop: Some(5.0),
        },
        // What a page needs is not in our hands. The budget of the tray holds again afterwards.
        (_, Scenario::WebOpen) => Limits {
            private_mb: f64::INFINITY,
            commit_mb: f64::INFINITY,
            cpu_pct: None,
            wakes_threads: None,
            switches_all: None,
            wakes_loop: None,
        },
        // fs-core also blocks inside Valve's code. Those switches are not ours, so only the loop
        // counter has a limit here.
        (CoreKind::Real, Scenario::Tray | Scenario::InTray) => Limits {
            private_mb: 100.0,
            commit_mb: 150.0,
            cpu_pct: Some(0.5),
            wakes_threads: None,
            switches_all: None,
            wakes_loop: Some(1.0),
        },
        (CoreKind::Real, _) => Limits {
            private_mb: 100.0,
            commit_mb: 150.0,
            cpu_pct: None,
            wakes_threads: None,
            switches_all: None,
            wakes_loop: None,
        },
    }
}

/// Which limits were missed.
pub fn judge(core: CoreKind, limits: &Limits, t: &Totals) -> Vec<Metric> {
    let over = |value: f64, limit: Option<f64>| limit.is_some_and(|l| value > l);
    // The product goal is "under 0.5%", so exactly 0.5 is a miss for the real core.
    let cpu_over = match core {
        CoreKind::Mock => over(t.cpu_pct_cycles, limits.cpu_pct),
        CoreKind::Real => limits.cpu_pct.is_some_and(|l| t.cpu_pct_cycles >= l),
    };
    let checks = [
        (Metric::Private, t.private_mb > limits.private_mb),
        (Metric::Commit, t.commit_mb > limits.commit_mb),
        (Metric::Cpu, cpu_over),
        (
            Metric::Wakes,
            over(t.wakes_threads, limits.wakes_threads)
                || over(t.switches_all, limits.switches_all)
                || over(t.wakes_loop, limits.wakes_loop),
        ),
    ];
    checks
        .into_iter()
        .filter_map(|(metric, missed)| missed.then_some(metric))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Scenario> {
        [
            &Scenario::SIGNED_OUT[..],
            &Scenario::SIGNED_IN,
            &Scenario::LOADING,
            &Scenario::LOADED,
            &Scenario::FRIENDS,
            &Scenario::CHAT,
            &Scenario::WEB,
            &Scenario::UPDATE,
        ]
        .into_iter()
        .flatten()
        .copied()
    }

    const GOOD: Totals = Totals {
        private_mb: 1.0,
        commit_mb: 1.4,
        cpu_pct_cycles: 0.01,
        cpu_pct_times: 0.0,
        wakes_threads: 0.9,
        switches_all: 0.9,
        wakes_loop: 0.9,
    };

    /// A projection from Phase 0 numbers, not a measurement: our own budget plus what Valve's core
    /// used signed in and idle must still fit the product limits.
    #[test]
    fn mock_budgets_leave_room_for_the_core() {
        const VALVE_PRIVATE_MB: f64 = 40.6;
        const VALVE_COMMIT_MB: f64 = 97.7;
        // A web view has no limit at all.
        for scenario in all().filter(|s| *s != Scenario::WebOpen) {
            let mock = limits(CoreKind::Mock, scenario);
            let real = limits(CoreKind::Real, scenario);
            assert_eq!((real.private_mb, real.commit_mb), (100.0, 150.0));
            assert!(mock.private_mb + VALVE_PRIVATE_MB <= real.private_mb);
            assert!(mock.commit_mb + VALVE_COMMIT_MB <= real.commit_mb);
        }
    }

    #[test]
    fn each_metric_is_judged() {
        let l = limits(CoreKind::Mock, Scenario::Tray);
        let judge = |t: Totals| judge(CoreKind::Mock, &l, &t);
        assert_eq!(judge(GOOD), []);
        let private_mb = 5.1;
        assert_eq!(judge(Totals { private_mb, ..GOOD }), [Metric::Private]);
        let commit_mb = 8.1;
        assert_eq!(judge(Totals { commit_mb, ..GOOD }), [Metric::Commit]);
        let cpu_pct_cycles = 0.11;
        assert_eq!(
            judge(Totals {
                cpu_pct_cycles,
                ..GOOD
            }),
            [Metric::Cpu]
        );
    }

    /// The loop counter is the budget, both switch counters are guards. Any of them is enough.
    #[test]
    fn wake_limits() {
        let open = [
            Scenario::UiOpen,
            Scenario::LibOpen,
            Scenario::DlOpen,
            Scenario::FrOpen,
            Scenario::WebOpen,
        ];
        let own = [Scenario::DlTray, Scenario::ChatOpen];
        for scenario in all().filter(|s| !own.contains(s) && !open.contains(s)) {
            let l = limits(CoreKind::Mock, scenario);
            let judge = |wakes_loop, wakes_threads, switches_all| {
                let t = Totals {
                    wakes_loop,
                    wakes_threads,
                    switches_all,
                    ..GOOD
                };
                judge(CoreKind::Mock, &l, &t)
            };
            assert_eq!(judge(0.9, 1.65, 1.75), [], "a healthy build");
            assert_eq!(judge(1.0, 5.0, 5.0), [], "at the limits");
            assert_eq!(judge(1.05, 0.9, 0.9), [Metric::Wakes]);
            assert_eq!(judge(0.9, 5.1, 0.9), [Metric::Wakes]);
            assert_eq!(judge(0.9, 0.9, 5.1), [Metric::Wakes]);
        }
        // With the window open the wakes are only reported.
        let busy = Totals {
            wakes_loop: 50.0,
            wakes_threads: 50.0,
            switches_all: 50.0,
            ..GOOD
        };
        for scenario in open {
            let open = limits(CoreKind::Mock, scenario);
            assert_eq!(super::judge(CoreKind::Mock, &open, &busy), []);
        }
    }

    /// The tick is faster during a download and only then.
    #[test]
    fn a_download_has_its_own_limits() {
        let judge = |scenario, cpu_pct_cycles, wakes_loop| {
            let t = Totals {
                cpu_pct_cycles,
                wakes_loop,
                wakes_threads: wakes_loop,
                switches_all: wakes_loop,
                ..GOOD
            };
            judge(CoreKind::Mock, &limits(CoreKind::Mock, scenario), &t)
        };
        assert_eq!(judge(Scenario::DlTray, 0.20, 4.2), []);
        assert_eq!(judge(Scenario::DlTray, 0.21, 4.2), [Metric::Cpu]);
        assert_eq!(judge(Scenario::DlTray, 0.20, 5.1), [Metric::Wakes]);
        assert_eq!(judge(Scenario::DlOpen, 0.50, 50.0), []);
        assert_eq!(judge(Scenario::DlOpen, 0.51, 50.0), [Metric::Cpu]);
        assert_eq!(judge(Scenario::DlAfter, 0.05, 4.2), [Metric::Wakes]);
        let after = limits(CoreKind::Mock, Scenario::DlAfter);
        assert_eq!(after, limits(CoreKind::Mock, Scenario::InTray));
    }

    #[test]
    fn friends_and_web_views() {
        let judge = |scenario, private_mb, cpu_pct_cycles, wakes_loop| {
            let t = Totals {
                private_mb,
                cpu_pct_cycles,
                wakes_loop,
                ..GOOD
            };
            judge(CoreKind::Mock, &limits(CoreKind::Mock, scenario), &t)
        };
        assert_eq!(judge(Scenario::FrOpen, 24.0, 0.50, 50.0), []);
        let missed = [Metric::Private, Metric::Cpu];
        assert_eq!(judge(Scenario::FrOpen, 24.1, 0.51, 50.0), missed);
        assert_eq!(judge(Scenario::ChatOpen, 24.0, 0.50, 5.0), []);
        assert_eq!(judge(Scenario::ChatOpen, 1.0, 0.1, 5.1), [Metric::Wakes]);
        assert_eq!(judge(Scenario::WebOpen, 900.0, 90.0, 90.0), []);
        // As if there had never been a web view.
        let tray = limits(CoreKind::Mock, Scenario::InTray);
        for scenario in [
            Scenario::FrTray,
            Scenario::WebAfter,
            Scenario::WebAfterReal,
            Scenario::UpdAfter,
        ] {
            assert_eq!(limits(CoreKind::Mock, scenario), tray);
        }
    }

    #[test]
    fn real_core_rules() {
        let at_limit = Totals {
            cpu_pct_cycles: 0.5,
            wakes_threads: 50.0,
            switches_all: 50.0,
            ..GOOD
        };
        for scenario in all() {
            let l = limits(CoreKind::Real, scenario);
            let expected: &[Metric] = match scenario {
                Scenario::Tray | Scenario::InTray => &[Metric::Cpu],
                _ => &[],
            };
            assert_eq!(judge(CoreKind::Real, &l, &at_limit), expected);
        }
    }

    #[test]
    fn metric_names_are_reversible() {
        for m in Metric::ALL {
            assert_eq!(Metric::from_name(m.name()), Some(m));
        }
        assert_eq!(Metric::from_name("ram"), None);
    }
}
