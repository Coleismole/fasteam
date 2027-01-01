//! What the sign-in looks like to the window, and what a refusal of the core means. No Windows
//! calls and no clock of its own, so that every rule can be tested in a table.

use std::time::{Duration, Instant};

use hushwisp_ipc::{AuthView, Note, Stage};

/// How long a new attempt is answered with `Limited` after Valve limited one.
const LIMITED_FOR: Duration = Duration::from_secs(5 * 60);

/// The sign-in of the core, written by `fs-core`. No `Debug`, because it names the account.
#[derive(Clone, PartialEq)]
pub enum CoreAuth {
    /// The core has not looked for a saved sign-in yet.
    Unknown,
    Out(Note, i32),
    /// With a note while we wait before we try again. The user need not wait.
    Connecting(Note, i32),
    /// Stays while a lost connection comes back. The note is as for `Connecting`.
    In {
        account: String,
        expires_days: i16,
        note: Note,
        code: i32,
    },
    /// The saved sign-in is kept, but only the user may use it again.
    Held(Note, i32),
    Leaving,
}

impl CoreAuth {
    /// Whether a new sign-in may begin.
    pub fn may_start(&self) -> bool {
        match self {
            CoreAuth::Out(note, _) => *note != Note::NotSupported,
            CoreAuth::Held(..) => true,
            _ => false,
        }
    }

    pub fn may_sign_out(&self) -> bool {
        matches!(
            self,
            CoreAuth::In { .. } | CoreAuth::Held(..) | CoreAuth::Connecting(..)
        )
    }

    /// Whether the user may ask for the saved sign-in to be used now.
    pub fn may_use_saved(&self) -> bool {
        match self {
            // The user wants to be rid of this one.
            CoreAuth::Held(note, _) => *note != Note::NotRemoved,
            CoreAuth::Connecting(note, _) | CoreAuth::In { note, .. } => *note != Note::None,
            _ => false,
        }
    }

    /// What it is once the saved sign-in is used.
    pub fn use_saved(&mut self) {
        match self {
            CoreAuth::In { .. } => self.set_waiting(None),
            _ => *self = CoreAuth::Connecting(Note::None, 0),
        }
    }

    /// Why we wait before we try again, or `None` if we do not.
    pub fn set_waiting(&mut self, why: Option<(Note, i32)>) {
        if let CoreAuth::Connecting(note, code) | CoreAuth::In { note, code, .. } = self {
            (*note, *code) = why.unwrap_or((Note::None, 0));
        }
    }

    pub fn is_in(&self) -> bool {
        matches!(self, CoreAuth::In { .. })
    }
}

/// Picks what the window shows: the running attempt, or else the core.
pub struct Account {
    core: CoreAuth,
    /// Last view of the running attempt.
    attempt: Option<AuthView>,
    /// Why the last attempt failed, until the user does something else.
    failed: Option<(Note, i32)>,
    /// Valve's code, and until when we do not ask again.
    limited: Option<(i32, Instant)>,
}

impl Account {
    pub fn new() -> Self {
        Self {
            core: CoreAuth::Unknown,
            attempt: None,
            failed: None,
            limited: None,
        }
    }

    pub fn core(&self) -> &CoreAuth {
        &self.core
    }

    pub fn set_core(&mut self, core: CoreAuth, now: Instant) {
        match core {
            CoreAuth::Held(Note::Limited, code) => self.limit(code, now),
            CoreAuth::In { .. } => self.failed = None,
            _ => {}
        }
        self.core = core;
    }

    /// True if a new attempt must not ask Valve. The view says why then.
    pub fn refuse_limited(&mut self, now: Instant) -> bool {
        let limited = self.limited.filter(|(_, until)| now < *until);
        if let Some((code, _)) = limited {
            self.attempt = None;
            self.failed = Some((Note::Limited, code));
        }
        limited.is_some()
    }

    pub fn attempt_started(&mut self, number: u32) {
        self.failed = None;
        self.attempt = Some(AuthView {
            attempt: number,
            ..blank(Stage::Working)
        });
    }

    /// `view` comes from the attempt, which does not know its own number.
    pub fn attempt_moved(&mut self, number: u32, view: AuthView) {
        self.attempt = Some(AuthView {
            attempt: number,
            ..view
        });
    }

    pub fn attempt_failed(&mut self, note: Note, code: i32, now: Instant) {
        self.attempt = None;
        self.failed = Some((note, code));
        if note == Note::Limited {
            self.limit(code, now);
        }
    }

    /// The attempt succeeded or was cancelled, or the user did something else or left.
    pub fn clear_attempt(&mut self) {
        self.attempt = None;
        self.failed = None;
    }

    fn limit(&mut self, code: i32, now: Instant) {
        self.limited = Some((code, now + LIMITED_FOR));
    }

    pub fn view(&self) -> AuthView {
        if let Some(view) = &self.attempt {
            return view.clone();
        }
        let noted = |stage, note, code| {
            let (note, code) = self.failed.unwrap_or((note, code));
            AuthView {
                note,
                code,
                ..blank(stage)
            }
        };
        match &self.core {
            CoreAuth::Unknown => blank(Stage::Unknown),
            CoreAuth::Out(note, code) => noted(Stage::Out, *note, *code),
            CoreAuth::Held(note, code) => noted(Stage::Held, *note, *code),
            CoreAuth::Connecting(note, code) => AuthView {
                note: *note,
                code: *code,
                ..blank(Stage::Connecting)
            },
            CoreAuth::Leaving => blank(Stage::Leaving),
            CoreAuth::In {
                account,
                expires_days,
                note,
                code,
            } => AuthView {
                note: *note,
                code: *code,
                expires_days: *expires_days,
                account: account.clone(),
                ..blank(Stage::In)
            },
        }
    }
}

fn blank(stage: Stage) -> AuthView {
    AuthView {
        attempt: 0,
        stage,
        note: Note::None,
        code: 0,
        ways: 0,
        seen: false,
        expires_days: -1,
        url: String::new(),
        hint: String::new(),
        account: String::new(),
    }
}

/// What to do when the core reports that a wanted sign-in does not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The core tries again by itself.
    Wait,
    /// We try again later if the core gives up.
    Retry,
    /// Forget the saved sign-in.
    Forget,
    /// Keep the saved sign-in, but do not use it again before the user asks.
    Hold(Note),
}

/// `result` is Valve's EResult. Never ask about our own log-off.
pub fn verdict(result: i32, retrying: Option<bool>) -> Verdict {
    if retrying == Some(true) {
        return Verdict::Wait;
    }
    match result {
        0 | 2 | 3 | 16 | 20 | 48 => Verdict::Retry,
        26 | 27 => Verdict::Forget,
        5 | 15 => Verdict::Hold(Note::Rejected),
        43 => Verdict::Hold(Note::Disabled),
        // Trying again by itself would make two PCs throw each other out.
        6 | 34 | 50 => Verdict::Hold(Note::UsedElsewhere),
        84 | 87 => Verdict::Hold(Note::Limited),
        _ => Verdict::Hold(Note::Other),
    }
}

/// Our own second, third... logon after the core gave up.
pub struct Retry {
    needed: bool,
    /// Note and EResult of the last failure, if the core named one.
    why: Option<(Note, i32)>,
    at: Option<Instant>,
    pause: Duration,
}

impl Retry {
    const FIRST: Duration = Duration::from_secs(60);
    const LONGEST: Duration = Duration::from_secs(15 * 60);

    pub fn new() -> Self {
        Self {
            needed: false,
            why: None,
            at: None,
            pause: Self::FIRST,
        }
    }

    /// `result` is the EResult, if there is one.
    pub fn need(&mut self, result: Option<i32>) {
        self.needed = true;
        if let Some(result) = result {
            const SERVICE_UNAVAILABLE: i32 = 20;
            let note = match result {
                SERVICE_UNAVAILABLE => Note::ServiceDown,
                _ => Note::NoNetwork,
            };
            self.why = Some((note, result));
        }
    }

    /// Why nobody tries at the moment. `None` while the core is at it.
    pub fn waiting(&self) -> Option<(Note, i32)> {
        self.at.map(|_| self.why.unwrap_or((Note::NoNetwork, 0)))
    }

    /// Asked on every tick. True once when it is time to log on again.
    pub fn due(&mut self, core_is_out: bool, now: Instant) -> bool {
        if !self.needed || !core_is_out {
            self.at = None;
            return false;
        }
        if now < *self.at.get_or_insert(now + self.pause) {
            return false;
        }
        self.needed = false;
        self.why = None;
        self.at = None;
        self.pause = (self.pause * 2).min(Self::LONGEST);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_in() -> CoreAuth {
        CoreAuth::In {
            account: "someone".to_owned(),
            expires_days: 12,
            note: Note::None,
            code: 0,
        }
    }

    fn seen(account: &Account) -> (u32, Stage, Note, i32) {
        let view = account.view();
        (view.attempt, view.stage, view.note, view.code)
    }

    #[test]
    fn view_without_an_attempt() {
        let now = Instant::now();
        let none = Note::None;
        for (core, stage, note, code) in [
            (CoreAuth::Unknown, Stage::Unknown, none, 0),
            (CoreAuth::Out(none, 0), Stage::Out, none, 0),
            (
                CoreAuth::Out(Note::NotStored, 112),
                Stage::Out,
                Note::NotStored,
                112,
            ),
            (CoreAuth::Connecting(none, 0), Stage::Connecting, none, 0),
            (
                CoreAuth::Connecting(Note::ServiceDown, 20),
                Stage::Connecting,
                Note::ServiceDown,
                20,
            ),
            (signed_in(), Stage::In, none, 0),
            (
                CoreAuth::Held(Note::Rejected, 5),
                Stage::Held,
                Note::Rejected,
                5,
            ),
            (CoreAuth::Leaving, Stage::Leaving, none, 0),
        ] {
            let mut account = Account::new();
            account.set_core(core, now);
            assert_eq!(seen(&account), (0, stage, note, code));
            let view = account.view();
            assert!(view.url.is_empty() && view.hint.is_empty());
            let (name, days) = match stage {
                Stage::In => ("someone", 12),
                _ => ("", -1),
            };
            assert_eq!((view.account.as_str(), view.expires_days), (name, days));
        }
    }

    #[test]
    fn a_running_attempt_hides_the_core() {
        let now = Instant::now();
        for core in [
            CoreAuth::Out(Note::SavedInvalid, 27),
            CoreAuth::Held(Note::Other, 1),
        ] {
            let mut account = Account::new();
            account.set_core(core, now);
            let before = seen(&account);
            account.attempt_started(7);
            assert_eq!(seen(&account), (7, Stage::Working, Note::None, 0));
            let guard = AuthView {
                note: Note::BadCode,
                code: 88,
                ..blank(Stage::Guard)
            };
            account.attempt_moved(7, guard);
            assert_eq!(seen(&account), (7, Stage::Guard, Note::BadCode, 88));
            account.clear_attempt();
            assert_eq!(seen(&account), before);
        }
    }

    #[test]
    fn a_failure_shows_until_the_next_action() {
        let now = Instant::now();
        let mut account = Account::new();
        account.set_core(CoreAuth::Out(Note::None, 0), now);
        account.attempt_started(1);
        account.attempt_failed(Note::Declined, 9, now);
        assert_eq!(seen(&account), (0, Stage::Out, Note::Declined, 9));
        account.attempt_started(2);
        account.clear_attempt();
        assert_eq!(seen(&account), (0, Stage::Out, Note::None, 0));

        // The core's own page stays, with the newer reason on it.
        account.set_core(CoreAuth::Held(Note::Rejected, 5), now);
        account.attempt_failed(Note::Expired, 27, now);
        assert_eq!(seen(&account), (0, Stage::Held, Note::Expired, 27));
        account.set_core(signed_in(), now);
        account.set_core(CoreAuth::Out(Note::None, 0), now);
        assert_eq!(seen(&account), (0, Stage::Out, Note::None, 0));
    }

    #[test]
    fn limited_lasts_five_minutes() {
        let now = Instant::now();
        let minutes = |n: u64| now + Duration::from_secs(60 * n);

        let mut by_attempt = Account::new();
        by_attempt.set_core(CoreAuth::Out(Note::None, 0), now);
        assert!(!by_attempt.refuse_limited(now));
        by_attempt.attempt_failed(Note::Limited, 84, now);
        let mut by_core = Account::new();
        by_core.set_core(CoreAuth::Held(Note::Limited, 84), now);

        for account in [&mut by_attempt, &mut by_core] {
            account.clear_attempt();
            assert!(account.refuse_limited(minutes(4)));
            let (_, _, note, code) = seen(account);
            assert_eq!((note, code), (Note::Limited, 84));
            assert!(!account.refuse_limited(minutes(5)));
        }
    }

    #[test]
    fn what_the_user_may_do() {
        let held = CoreAuth::Held(Note::None, 0);
        for (core, start, sign_out) in [
            (CoreAuth::Unknown, false, false),
            (CoreAuth::Out(Note::None, 0), true, false),
            (CoreAuth::Out(Note::SavedInvalid, 0), true, false),
            (CoreAuth::Out(Note::NotSupported, 0), false, false),
            (CoreAuth::Connecting(Note::None, 0), false, true),
            (CoreAuth::Connecting(Note::NoNetwork, 3), false, true),
            (signed_in(), false, true),
            (held, true, true),
            (CoreAuth::Leaving, false, false),
        ] {
            assert_eq!((core.may_start(), core.may_sign_out()), (start, sign_out));
        }
    }

    #[test]
    fn the_saved_sign_in_can_be_used_when_nobody_tries() {
        let waiting = Some((Note::NoNetwork, 3));
        let mut lost = signed_in();
        lost.set_waiting(waiting);
        for (mut core, may, stage) in [
            (CoreAuth::Unknown, false, None),
            (CoreAuth::Out(Note::None, 0), false, None),
            (CoreAuth::Leaving, false, None),
            (CoreAuth::Held(Note::NotRemoved, 32), false, None),
            (CoreAuth::Connecting(Note::None, 0), false, None),
            (signed_in(), false, None),
            (
                CoreAuth::Held(Note::OldKept, 5),
                true,
                Some(Stage::Connecting),
            ),
            (
                CoreAuth::Connecting(Note::ServiceDown, 20),
                true,
                Some(Stage::Connecting),
            ),
            // The window keeps its list meanwhile.
            (lost, true, Some(Stage::In)),
        ] {
            assert_eq!(core.may_use_saved(), may);
            if let Some(stage) = stage {
                core.use_saved();
                assert!(!core.may_use_saved(), "only once");
                let mut account = Account::new();
                account.set_core(core, Instant::now());
                assert_eq!(seen(&account), (0, stage, Note::None, 0));
            }
        }
        // Nothing else has a place for the reason.
        let mut out = CoreAuth::Out(Note::None, 0);
        out.set_waiting(waiting);
        assert!(out == CoreAuth::Out(Note::None, 0));
    }

    #[test]
    fn the_reason_shows_only_while_nobody_tries() {
        let now = Instant::now();
        for (result, want) in [
            (None, (Note::NoNetwork, 0)),
            (Some(3), (Note::NoNetwork, 3)),
            (Some(20), (Note::ServiceDown, 20)),
        ] {
            let mut retry = Retry::new();
            retry.need(result);
            // The core fell out as well, which says nothing new.
            retry.need(None);
            assert!(!retry.due(false, now));
            assert_eq!(retry.waiting(), None);
            assert!(!retry.due(true, now));
            assert_eq!(retry.waiting(), Some(want));
            assert!(retry.due(true, now + Retry::FIRST));
            assert_eq!(retry.waiting(), None);
        }
    }

    #[test]
    fn verdicts() {
        use Verdict::*;
        let table: [(&[i32], Verdict); 7] = [
            (&[0, 2, 3, 16, 20, 48], Retry),
            (&[26, 27], Forget),
            (&[5, 15], Hold(Note::Rejected)),
            (&[43], Hold(Note::Disabled)),
            (&[6, 34, 50], Hold(Note::UsedElsewhere)),
            (&[84, 87], Hold(Note::Limited)),
            (&[-1, 1, 4, 63, 65, 85, 88, i32::MAX], Hold(Note::Other)),
        ];
        for (results, expected) in table {
            for &result in results {
                assert_eq!(verdict(result, Some(false)), expected, "{result}");
                assert_eq!(verdict(result, None), expected, "{result}");
                assert_eq!(verdict(result, Some(true)), Wait, "{result}");
            }
        }
    }

    #[test]
    fn retries_wait_longer_each_time() {
        let mut now = Instant::now();
        let mut retry = Retry::new();
        assert!(!retry.due(true, now), "nothing failed");
        for minutes in [1, 2, 4, 8, 15, 15] {
            let pause = Duration::from_secs(60 * minutes);
            retry.need(None);
            // While the core tries by itself, no time runs.
            assert!(!retry.due(false, now));
            now += pause;
            assert!(!retry.due(true, now));
            now += pause - Duration::from_secs(1);
            assert!(!retry.due(true, now), "{minutes}");
            now += Duration::from_secs(1);
            assert!(retry.due(true, now), "{minutes}");
            assert!(!retry.due(true, now), "only once");
        }
    }
}
