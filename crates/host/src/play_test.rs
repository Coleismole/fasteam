//! The live tests R-1 and R-3 of docs/phase5/SPEC.md, as fixed scripts. Only with the feature
//! `attended`.
//!
//! No order for a save, no start of a game, no change of a setting. The log gets yes or no, times,
//! Valve's codes and percentages, never a number or a name of a game.

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use hushwisp_core::{Core, CoreError, Look, PlayProbe};
use hushwisp_ipc::Logon;
use hushwisp_log::{log, Code, Count};

use super::{ms_since, to_ms, CoreAuth, CoreThread, FAST_MS, QUIT};
use crate::args::PlayTest;
use crate::hand_over;

const PATIENCE: Duration = Duration::from_secs(120);
const PAUSE: Duration = Duration::from_secs(10);
/// A percentage of fewer games than this could name one of them.
const LEAST_GAMES: u32 = 6;
/// Games that are asked for achievements.
const GOALS_OF: usize = 5;
const INSTALLED: u32 = 4;

pub struct Script {
    test: PlayTest,
    since: Instant,
    stage: Stage,
    /// Installed games, and how many of them were read in this round.
    apps: Vec<u32>,
    next: usize,
    first: Option<PlayProbe>,
    /// Size and time of Steam's file with sign-ins before ours. It is never opened.
    vault: Option<(u64, SystemTime)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    SignIn,
    Read,
    Pause,
    Goals,
    Quit,
}

/// A mock has none, and must not look at the real one.
fn steam_vault(is_mock: bool) -> Option<(u64, SystemTime)> {
    if is_mock {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    let path = std::path::Path::new(&base).join("Steam").join("local.vdf");
    let data = fs::metadata(path).ok()?;
    Some((data.len(), data.modified().ok()?))
}

impl Script {
    pub fn new(test: PlayTest) -> Self {
        Self {
            test,
            since: Instant::now(),
            stage: Stage::SignIn,
            apps: Vec::new(),
            next: 0,
            first: None,
            vault: None,
        }
    }

    /// Before anything else is asked.
    pub fn open_gates(&self, core: &mut dyn Core) {
        if self.test == PlayTest::Read {
            core.play_test();
        }
    }

    pub fn wait_ms(&self) -> u32 {
        match self.stage {
            Stage::Read | Stage::Goals => FAST_MS,
            _ => u32::MAX,
        }
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    fn stop(&mut self, why: &'static str) {
        log!(Warn, "probe.play.stopped", why = Code(why));
        self.go(Stage::Quit);
    }
}

impl CoreThread {
    pub(super) fn follow_play_script(&mut self, core: &mut dyn Core) {
        // Taken out, so that both can be used at once.
        let Some(mut script) = self.play_script.take() else {
            return;
        };
        if let Err(error) = self.play_games(core, &mut script) {
            let op = match error {
                CoreError::Os { op, .. } => op,
                _ => error.park().code(),
            };
            log!(Error, "probe.play.error", op = Code(op));
            script.stop("error");
        }
        self.play_script = Some(script);
    }

    fn play_games(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        let age = script.since.elapsed();
        if script.stage == Stage::Quit {
            self.bits |= QUIT;
            return Ok(());
        }
        // Never a new sign-in.
        if matches!(self.shared.auth(), CoreAuth::Out(..) | CoreAuth::Held(..)) {
            script.stop("sign-in");
            return Ok(());
        }
        match script.stage {
            Stage::SignIn if self.logon() != Logon::In => {
                script.vault = script.vault.or_else(|| steam_vault(self.games.is_mock));
                if age > PATIENCE {
                    script.stop("sign-in");
                }
            }
            Stage::SignIn if !self.is_free() => {}
            Stage::SignIn if script.test == PlayTest::Handover => {
                let why = self.test_hurdle(core);
                log!(Info, "probe.play.handover", free = why.is_none());
                match why {
                    Some(why) => script.stop(why),
                    None => self.games.errand = Some(hand_over::NO_GAME),
                }
            }
            Stage::SignIn => self.begin_to_read(core, script)?,
            Stage::Read => match script.apps.get(script.next) {
                // One in each round, so that nothing else has to wait.
                Some(app) => {
                    core.read_play(*app)?;
                    script.next += 1;
                }
                None => {
                    let probe = core.play_probe();
                    log_probe(&probe);
                    script.next = 0;
                    match script.first.take() {
                        None => {
                            script.first = Some(probe);
                            script.go(Stage::Pause);
                        }
                        Some(first) => {
                            let same = first.is_same(&probe);
                            log!(Info, "probe.play.rounds", equal = same);
                            script.go(Stage::Goals);
                        }
                    }
                }
            },
            Stage::Pause if age >= PAUSE => script.go(Stage::Read),
            Stage::Goals => self.ask_for_goals(core, script, age)?,
            Stage::Pause | Stage::Quit => {}
        }
        Ok(())
    }

    fn test_hurdle(&mut self, core: &mut dyn Core) -> Option<&'static str> {
        if core.games_running() != Ok(0) {
            return Some("game-runs");
        }
        self.games.has_run().then_some("busy")
    }

    fn begin_to_read(&mut self, core: &mut dyn Core, script: &mut Script) -> Result<(), CoreError> {
        let mut all = Vec::new();
        core.owned(&mut all)?;
        all.retain(|app| {
            let state = core.app_state(*app);
            state.is_ok_and(|state| state & INSTALLED != 0)
        });
        script.apps = all;
        let reach = core.play().map_or("none", |play| play.play_reach().code());
        // At once: the sign-in writes to it, if it writes at all.
        let changed = script.vault != steam_vault(self.games.is_mock);
        log!(
            Info,
            "probe.play.start",
            reach = Code(reach),
            signed_in_ms = ms_since(script.since),
            one_account = self.games.own_account,
            steam_vault_changed = changed
        );
        match reach {
            "none" => script.stop("reach"),
            _ => script.go(Stage::Read),
        }
        Ok(())
    }

    /// Names and texts of the achievements of a few games, and their DLC.
    fn ask_for_goals(
        &mut self,
        core: &mut dyn Core,
        script: &mut Script,
        age: Duration,
    ) -> Result<(), CoreError> {
        let Some(extras) = core.extras() else {
            script.stop("extras");
            return Ok(());
        };
        let Some(app) = script.apps.get(script.next).copied() else {
            script.go(Stage::Quit);
            return Ok(());
        };
        if script.next >= GOALS_OF {
            script.go(Stage::Quit);
            return Ok(());
        }
        let now = Instant::now();
        let goals = match &mut self.games.probe_goals {
            Some(goals) => goals,
            none => match extras.goals(app, now) {
                Some(goals) => none.insert(goals),
                None => {
                    script.stop("no-goals");
                    return Ok(());
                }
            },
        };
        let (named, described, there) = match extras.look(goals, now)? {
            Look::Wait => return Ok(()),
            Look::Nothing => (false, false, false),
            Look::Some { goals, .. } => {
                let open = || goals.iter().filter(|goal| goal.achieved || !goal.hidden);
                (
                    open().any(|goal| !goal.name.is_empty()),
                    open().any(|goal| !goal.text.is_empty()),
                    true,
                )
            }
        };
        log!(
            Info,
            "probe.play.goals",
            there = there,
            named = named,
            described = described,
            ms = to_ms(age),
            dlc_read = extras.dlc(app)?.is_some()
        );
        self.games.probe_goals = None;
        script.next += 1;
        script.go(Stage::Goals);
        Ok(())
    }
}

fn log_probe(probe: &PlayProbe) {
    log!(
        Info,
        "probe.play.forms",
        strange_option = probe.strange_option,
        strange_root = probe.strange_root,
        root_overrides = probe.root_overrides,
        strange_state = probe.strange_state,
        licence_accepted = probe.licence_accepted,
        longest_ms = to_ms(probe.longest)
    );
    if probe.games >= LEAST_GAMES {
        let pct = |part: u32| Count(part * 100 / probe.games);
        log!(
            Info,
            "probe.play.games",
            loaded = pct(probe.loaded),
            categories = pct(probe.with_categories),
            options = pct(probe.with_options),
            launch_text = pct(probe.with_launch_text),
            licence = pct(probe.with_licence),
            cloud = pct(probe.with_cloud)
        );
    }
    if probe.with_cloud >= LEAST_GAMES {
        let pct = |part: u32| Count(part * 100 / probe.with_cloud);
        log!(
            Info,
            "probe.play.cloud",
            agrees = pct(probe.cloud_agrees),
            first_is_total = pct(probe.first_is_total),
            second_is_total = pct(probe.second_is_total),
            synced_here = pct(probe.synced_here)
        );
    }
}
