//! What the window shows for each state. Pure, so a table can test it.

use hushwisp_ipc::{
    AuthView, CodeKind, CoreState, Denial, LibGap, Logon, Note, ParkReason, Snapshot, Stage,
    WAY_APP_CODE, WAY_EMAIL_CODE,
};

use crate::{text, Page};

/// Days before the end of a saved sign-in from which the window mentions it.
const EXPIRY_NOTICE: i16 = 14;

pub struct State {
    pub snapshot: Snapshot,
    pub auth: AuthView,
    gap: LibGap,
    /// Entries without details, while there is a library.
    library: Option<u32>,
    denied: Option<Denial>,
    /// What `Denial::Saving` meant when it came.
    why_saving: &'static str,
    /// "Sign in again" was chosen on the held page, or an attempt from there has failed.
    again: bool,
    /// The held sign-in is one that the user wants to be rid of. A failed attempt hides that note.
    not_removed: bool,
    /// The user signed out in this window.
    signed_out: bool,
    /// A new sign-in has succeeded in this window, and the state for friends can be asked now.
    fresh: bool,
    /// That state can be chosen, and is not.
    unset: bool,
    /// The host has not answered the last click yet. Keeps a second click from sending twice.
    pub busy: bool,
    lost: bool,
    pub restart_failed: bool,
}

/// What the first button of the held page does, and the one of the notice line and of a sign-in
/// that has to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Nothing,
    /// The saved sign-in once more.
    TryAgain,
    /// The same, where "Try again" would seem to mean a new sign-in that has just failed.
    UseSaved,
    SignOut,
}

impl Offer {
    pub fn label(self) -> &'static str {
        match self {
            Offer::Nothing => "",
            Offer::TryAgain => text::TRY_AGAIN,
            Offer::UseSaved => text::USE_SAVED,
            Offer::SignOut => text::SIGN_OUT,
        }
    }
}

impl State {
    pub fn new() -> Self {
        State {
            snapshot: Snapshot::START,
            auth: AuthView {
                attempt: 0,
                stage: Stage::Unknown,
                note: Note::None,
                code: 0,
                ways: 0,
                seen: false,
                expires_days: -1,
                url: String::new(),
                hint: String::new(),
                account: String::new(),
            },
            gap: LibGap::Reading,
            library: None,
            denied: None,
            why_saving: text::STILL_SAVING,
            again: false,
            not_removed: false,
            signed_out: false,
            fresh: false,
            unset: false,
            busy: false,
            lost: false,
            restart_failed: false,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        self.denied = None;
    }

    /// True if the library must be dropped: nobody is signed in any more.
    pub fn set_auth(&mut self, auth: AuthView) -> bool {
        let before = self.auth.stage;
        if auth.stage != before {
            // The file may have needed a second try, or a third.
            let signing_out = before == Stage::Leaving || self.not_removed;
            self.signed_out = signing_out && auth.stage == Stage::Out && auth.note == Note::None;
            // The error of a new sign-in belongs to the page where it was tried.
            self.again = in_attempt(before) && auth.stage == Stage::Held && auth.note != Note::None;
        }
        // Each new sign-in forgets that choice, so only then it is asked.
        self.fresh = match auth.stage {
            Stage::Connecting => self.fresh || in_attempt(before),
            Stage::In => self.fresh,
            _ => false,
        };
        match auth.stage {
            Stage::Held if auth.note == Note::NotRemoved => self.not_removed = true,
            Stage::Held => {}
            stage if in_attempt(stage) => {}
            _ => self.not_removed = false,
        }
        self.auth = auth;
        self.busy = false;
        self.denied = None;
        let gone = matches!(self.auth.stage, Stage::Out | Stage::Held);
        if gone {
            self.library = None;
            self.gap = LibGap::Reading;
        }
        gone
    }

    /// True if the library must be dropped.
    pub fn set_gap(&mut self, gap: LibGap) -> bool {
        self.gap = gap;
        // While the games are read again, the old list is better than none.
        let gone = gap != LibGap::Reading;
        if gone {
            self.library = None;
        }
        gone
    }

    pub fn set_library(&mut self, unknown: u32) {
        self.library = Some(unknown);
    }

    pub fn set_denied(&mut self, denial: Denial) {
        self.denied = Some(denial);
        self.busy = false;
    }

    pub fn set_why_saving(&mut self, text: &'static str) {
        self.why_saving = text;
    }

    /// A payment page is in the way of what the user wants, or not any more. Returns whether that
    /// is new.
    pub fn set_paying(&mut self, paying: bool) -> bool {
        let told = self.denied == Some(Denial::Payment);
        if told != paying {
            self.denied = paying.then_some(Denial::Payment);
        }
        told != paying
    }

    pub fn set_lost(&mut self) {
        self.lost = true;
    }

    /// The user did something, so what was said about the last action is old.
    pub fn acted(&mut self) {
        self.denied = None;
        self.signed_out = false;
    }

    /// Whether the state for friends waits for a choice. Returns whether that is new.
    pub fn set_unset(&mut self, unset: bool) -> bool {
        std::mem::replace(&mut self.unset, unset) != unset
    }

    pub fn decide_later(&mut self) {
        self.fresh = false;
    }

    pub fn sign_in_again(&mut self) {
        self.acted();
        self.again = self.auth.stage == Stage::Held;
    }

    /// Refused here because it cannot be right and does not fit a message.
    pub fn password_too_long(&mut self) {
        self.auth.note = Note::BadPassword;
        self.auth.code = 0;
    }

    pub fn page(&self) -> Page {
        let s = &self.snapshot;
        if !self.lost && s.state == CoreState::Parked && s.park == ParkReason::Welcome {
            return Page::Welcome;
        }
        if self.lost || self.snapshot.state != CoreState::Ready {
            return Page::Status;
        }
        match self.auth.stage {
            Stage::Out => Page::SignIn,
            Stage::Held if self.again => Page::SignIn,
            Stage::Held => Page::Held,
            Stage::Working => Page::Working,
            Stage::Qr => Page::Qr,
            Stage::Guard => Page::Guard,
            Stage::In if self.library.is_some() && self.fresh && self.unset => Page::Announce,
            Stage::In | Stage::Connecting if self.library.is_some() => Page::Library,
            Stage::Unknown | Stage::Connecting | Stage::In | Stage::Leaving => Page::Status,
        }
    }

    /// Main text of the pages `Status` and `Held`.
    pub fn title(&self) -> String {
        if self.lost {
            return text::LOST.to_owned();
        }
        if self.snapshot.state != CoreState::Ready {
            return self.core();
        }
        match (self.auth.stage, self.gap) {
            (Stage::Held, _) => self.held(),
            (Stage::Leaving, _) => text::SIGNING_OUT.to_owned(),
            _ if self.waiting() => self.note(),
            (Stage::In, LibGap::Unavailable) => text::UNAVAILABLE.to_owned(),
            (Stage::In, _) => text::READING.to_owned(),
            _ => text::SIGNING_IN.to_owned(),
        }
    }

    pub fn detail(&self) -> &'static str {
        if self.restart_failed {
            text::RESTART_FAILED
        } else if self.offer() != Offer::Nothing && self.waiting() {
            text::TRIES_AGAIN
        } else {
            ""
        }
    }

    /// State of the core.
    pub fn core(&self) -> String {
        let s = &self.snapshot;
        let with_code = |text| text::with_code(text, s.detail.into());
        match s.state {
            CoreState::Starting => text::STARTING.into(),
            CoreState::Ready => text::READY.into(),
            CoreState::Stopping if s.games > 0 => text::WAITING_FOR_GAME.into(),
            CoreState::Stopping => text::STOPPING.into(),
            CoreState::Parked => match s.park {
                // **Start in Steam** has closed our core, and then it did not work.
                ParkReason::StockSteam if s.detail != 0 => with_code(text::STEAM_NOT_STARTED),
                ParkReason::StockSteam => text::STOCK_STEAM.into(),
                ParkReason::NoInstall => text::NO_INSTALL.into(),
                // 9 is `Refusal::Signature` of the core.
                ParkReason::Refused if s.detail == 9 => text::NOT_VERIFIED.into(),
                ParkReason::Refused => with_code(text::REFUSED),
                ParkReason::Busy => text::BUSY.into(),
                // The first page takes the place of this text.
                ParkReason::Welcome => text::FAILED.into(),
                ParkReason::Failed | ParkReason::None => with_code(text::FAILED),
            },
        }
    }

    pub fn can_resume(&self) -> bool {
        !self.lost
            && self.snapshot.state == CoreState::Parked
            && self.snapshot.park != ParkReason::Welcome
    }

    pub fn lost(&self) -> bool {
        self.lost
    }

    fn note(&self) -> String {
        text::with_code(text::note(self.auth.note), self.auth.code)
    }

    /// Why there is a saved sign-in that is not used. Never empty: a button goes with it.
    fn held(&self) -> String {
        match self.auth.note {
            Note::None => text::NOT_SIGNED_IN.to_owned(),
            _ => self.note(),
        }
    }

    /// The core is out and nobody tries at the moment. The note says why.
    fn waiting(&self) -> bool {
        matches!(self.auth.stage, Stage::Connecting | Stage::In) && self.auth.note != Note::None
    }

    /// What can be done with the saved sign-in now.
    pub fn offer(&self) -> Offer {
        if self.lost || self.snapshot.state != CoreState::Ready {
            return Offer::Nothing;
        }
        match self.auth.stage {
            Stage::Held if self.not_removed => Offer::SignOut,
            Stage::Held if self.again || self.auth.note == Note::OldKept => Offer::UseSaved,
            Stage::Held => Offer::TryAgain,
            _ if self.waiting() => Offer::TryAgain,
            _ => Offer::Nothing,
        }
    }

    /// The line under the tabs. Empty if there is nothing to say.
    pub fn notice(&self) -> (String, Offer) {
        let plain = |text: &str| (text.to_owned(), Offer::Nothing);
        if self.lost {
            return plain("");
        }
        if let Some(denial) = self.denied {
            return plain(match denial {
                Denial::Saving => self.why_saving,
                _ => text::denied(denial),
            });
        }
        match self.page() {
            Page::SignIn if self.auth.stage == Stage::Held => (self.held(), self.offer()),
            Page::SignIn if self.auth.note == Note::None && self.signed_out => {
                plain(text::SIGNED_OUT_HERE)
            }
            Page::SignIn | Page::Working | Page::Qr | Page::Guard => plain(&match self.auth.note {
                Note::None => String::new(),
                _ => self.note(),
            }),
            Page::Library | Page::Announce if self.waiting() => (self.note(), self.offer()),
            Page::Library | Page::Announce if !self.online() => plain(text::CONNECTION_LOST),
            Page::Library => match self.library {
                Some(unknown) if unknown > 0 => plain(&text::no_details(unknown)),
                _ => plain(""),
            },
            Page::Welcome | Page::Status | Page::Held | Page::Announce => plain(""),
        }
    }

    /// What the notice says is about the list of games. An answer to a click never is.
    pub fn notice_for_games(&self) -> bool {
        self.denied.is_none() && self.page() == Page::Library && self.online()
    }

    /// The host takes a `Watch` only from a window that knows of a sign-in.
    pub fn listening(&self) -> bool {
        !self.lost && self.snapshot.state == CoreState::Ready && self.auth.stage == Stage::In
    }

    /// Also while a lost connection is made again.
    pub fn signed_in(&self) -> bool {
        self.listening()
            || (!self.lost
                && self.snapshot.state == CoreState::Ready
                && self.auth.stage == Stage::Connecting
                && self.library.is_some())
    }

    pub fn online(&self) -> bool {
        self.auth.stage == Stage::In && self.snapshot.logon == Logon::In
    }

    pub fn guard(&self) -> String {
        match self.auth.seen {
            true => text::SEEN.to_owned(),
            false => text::guard(self.auth.ways, &self.auth.hint),
        }
    }

    /// Which code can be typed in. The code of the app is there at once, an e-mail takes a while.
    pub fn code_kind(&self) -> Option<CodeKind> {
        let has = |way| self.auth.ways & way != 0;
        match self.auth.seen {
            true => None,
            false if has(WAY_APP_CODE) => Some(CodeKind::App),
            false if has(WAY_EMAIL_CODE) => Some(CodeKind::Email),
            false => None,
        }
    }

    pub fn account_title(&self) -> String {
        match (self.auth.stage, self.auth.account.as_str()) {
            (Stage::In, "") => "Signed in".to_owned(),
            (Stage::In, account) => text::signed_in_as(account),
            (Stage::Connecting, _) => text::SIGNING_IN.to_owned(),
            (Stage::Leaving, _) => text::SIGNING_OUT.to_owned(),
            _ => text::NOT_SIGNED_IN.to_owned(),
        }
    }

    pub fn connection(&self) -> &'static str {
        match self.auth.stage {
            _ if self.waiting() => text::WAITING,
            Stage::In if self.online() => text::CONNECTED,
            Stage::In => text::CONNECTION_LOST,
            Stage::Connecting if self.library.is_some() => text::CONNECTION_LOST,
            Stage::Connecting => text::CONNECTING,
            _ => "",
        }
    }

    pub fn trust(&self) -> &'static str {
        match self.snapshot.state {
            CoreState::Ready => text::trust(self.snapshot.trust),
            _ => "",
        }
    }

    pub fn expiry(&self) -> String {
        match (self.auth.stage, self.auth.expires_days) {
            (Stage::In, days @ 0..=EXPIRY_NOTICE) => text::expires(days),
            _ => String::new(),
        }
    }

    pub fn can_sign_out(&self) -> bool {
        !self.lost
            && self.snapshot.state == CoreState::Ready
            && matches!(self.auth.stage, Stage::In | Stage::Held | Stage::Connecting)
    }
}

/// A new sign-in is running.
pub fn in_attempt(stage: Stage) -> bool {
    matches!(stage, Stage::Working | Stage::Qr | Stage::Guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_ipc::{Trust, WAY_EMAIL_LINK, WAY_PHONE};

    fn snapshot(state: CoreState, park: ParkReason, detail: u16, games: u16) -> Snapshot {
        Snapshot {
            state,
            park,
            detail,
            games,
            ..Snapshot::START
        }
    }

    fn ready(logon: Logon) -> Snapshot {
        Snapshot {
            state: CoreState::Ready,
            trust: Trust::Tested,
            logon,
            ..Snapshot::START
        }
    }

    fn auth(stage: Stage, note: Note, code: i32) -> AuthView {
        AuthView {
            stage,
            note,
            code,
            ..State::new().auth
        }
    }

    fn at(stage: Stage, note: Note, code: i32) -> State {
        let mut state = State::new();
        state.set_snapshot(ready(match stage {
            Stage::In => Logon::In,
            _ => Logon::Out,
        }));
        state.set_auth(auth(stage, note, code));
        state
    }

    #[test]
    fn core_states() {
        use CoreState::*;
        let none = ParkReason::None;
        for (snapshot, title, resume) in [
            (snapshot(Starting, none, 0, 0), text::STARTING, false),
            (
                snapshot(Stopping, none, 0, 2),
                text::WAITING_FOR_GAME,
                false,
            ),
            (snapshot(Stopping, none, 0, 0), text::STOPPING, false),
            (
                snapshot(Parked, ParkReason::StockSteam, 0, 0),
                text::STOCK_STEAM,
                true,
            ),
            (
                snapshot(Parked, ParkReason::StockSteam, 2, 0),
                "Steam could not be started (code 2)",
                true,
            ),
            (
                snapshot(Parked, ParkReason::NoInstall, 0, 0),
                text::NO_INSTALL,
                true,
            ),
            (
                snapshot(Parked, ParkReason::Refused, 5, 0),
                "This Steam version is not supported (code 5)",
                true,
            ),
            (
                snapshot(Parked, ParkReason::Refused, 9, 0),
                "Steam's files could not be verified. Start Steam once so that it can repair \
                 them, then choose Resume (code 9).",
                true,
            ),
            (snapshot(Parked, ParkReason::Busy, 0, 0), text::BUSY, true),
            (
                snapshot(Parked, ParkReason::Failed, 1450, 0),
                "The core could not start (code 1450)",
                true,
            ),
        ] {
            // The stage does not matter while the core is not ready.
            for stage in [Stage::Unknown, Stage::Out, Stage::In] {
                let mut state = at(stage, Note::None, 0);
                state.set_snapshot(snapshot);
                assert_eq!(state.page(), Page::Status);
                assert_eq!(state.title(), title);
                assert_eq!(state.can_resume(), resume);
                assert!(!state.can_sign_out());
            }
        }
    }

    #[test]
    fn pages_of_a_ready_core() {
        for (stage, page, title) in [
            (Stage::Unknown, Page::Status, text::SIGNING_IN),
            (Stage::Out, Page::SignIn, ""),
            (Stage::Working, Page::Working, ""),
            (Stage::Qr, Page::Qr, ""),
            (Stage::Guard, Page::Guard, ""),
            (Stage::Held, Page::Held, "Sign-in failed. (code 7)"),
            (Stage::Leaving, Page::Status, text::SIGNING_OUT),
        ] {
            let state = at(stage, Note::Other, 7);
            assert_eq!(state.page(), page, "{stage:?}");
            if !title.is_empty() {
                assert_eq!(state.title(), title);
            }
        }
        let state = at(Stage::Connecting, Note::None, 0);
        assert_eq!(state.title(), text::SIGNING_IN);
        assert_eq!(
            (state.page(), state.offer()),
            (Page::Status, Offer::Nothing)
        );
        let mut state = at(Stage::In, Note::None, 0);
        assert_eq!(state.page(), Page::Status);
        assert_eq!(state.title(), text::READING);
        assert!(state.set_gap(LibGap::Unavailable));
        assert_eq!(
            (state.page(), state.title().as_str()),
            (Page::Status, text::UNAVAILABLE)
        );
        state.set_library(0);
        assert_eq!(state.page(), Page::Library);
        // A second reading keeps the old list.
        assert!(!state.set_gap(LibGap::Reading));
        assert_eq!(state.page(), Page::Library);
        assert!(state.set_gap(LibGap::Unavailable));
        assert_eq!(state.page(), Page::Status);
    }

    #[test]
    fn a_lost_connection_keeps_the_library() {
        let mut state = at(Stage::In, Note::None, 0);
        state.set_library(3);
        assert_eq!(state.notice().0, "3 entries have no details yet.");
        assert_eq!(state.connection(), text::CONNECTED);

        state.set_snapshot(ready(Logon::Connecting));
        assert_eq!(state.page(), Page::Library);
        assert_eq!(state.notice().0, text::CONNECTION_LOST);
        assert!(!state.set_auth(auth(Stage::Connecting, Note::None, 0)));
        assert_eq!(state.page(), Page::Library);
        assert_eq!(state.notice().0, text::CONNECTION_LOST);
        assert_eq!(state.connection(), text::CONNECTION_LOST);
        assert!(state.signed_in() && !state.listening());

        for end in [Stage::Out, Stage::Held] {
            let mut state = at(Stage::In, Note::None, 0);
            state.set_library(0);
            assert_eq!(state.notice().0, "");
            assert!(state.set_auth(auth(end, Note::None, 0)));
            assert_ne!(state.page(), Page::Library);
            assert!(!state.signed_in());
        }
    }

    #[test]
    fn held_offers_a_second_way() {
        assert_eq!(at(Stage::Held, Note::None, 0).title(), text::NOT_SIGNED_IN);
        let mut state = at(Stage::Held, Note::UsedElsewhere, 6);
        assert_eq!(state.notice().0, "");
        state.sign_in_again();
        assert_eq!(state.page(), Page::SignIn);
        let (notice, offer) = state.notice();
        assert_eq!(
            notice,
            "This account is in use by Steam somewhere else. (code 6)"
        );
        assert_eq!(offer, Offer::UseSaved);
        // A failed attempt stays on that page: "Try again" beside its error would do something else.
        for stage in [Stage::Working, Stage::Qr, Stage::Guard] {
            state.set_auth(auth(stage, Note::None, 0));
            state.set_auth(auth(Stage::Held, Note::BadPassword, 5));
            assert_eq!(state.page(), Page::SignIn);
            let bad = "The account name or password is not correct. (code 5)";
            assert_eq!(state.notice(), (bad.to_owned(), Offer::UseSaved));
        }
        state.set_auth(auth(Stage::Connecting, Note::None, 0));
        state.set_auth(auth(Stage::Held, Note::UsedElsewhere, 6));
        assert_eq!((state.page(), state.offer()), (Page::Held, Offer::TryAgain));
        let kept = at(Stage::Held, Note::OldKept, 112);
        assert_eq!((kept.page(), kept.offer()), (Page::Held, Offer::UseSaved));
    }

    #[test]
    fn a_sign_in_that_could_not_be_deleted_offers_only_that() {
        let mut state = at(Stage::Held, Note::NotRemoved, 32);
        assert!(state
            .title()
            .starts_with("The saved sign-in could not be deleted."));
        assert_eq!((state.page(), state.offer()), (Page::Held, Offer::SignOut));
        // Still so when a new sign-in from there has failed.
        state.set_auth(auth(Stage::Working, Note::None, 0));
        state.set_auth(auth(Stage::Held, Note::Declined, 9));
        assert_eq!(
            (state.page(), state.offer()),
            (Page::SignIn, Offer::SignOut)
        );
        // A later try has deleted it, so the user is told as after any other sign-out.
        state.set_auth(auth(Stage::Out, Note::None, 0));
        let mut usual = at(Stage::Leaving, Note::None, 0);
        usual.set_auth(auth(Stage::Out, Note::None, 0));
        assert!(!usual.notice().0.is_empty());
        assert_eq!(state.notice(), usual.notice());
        state.set_auth(auth(Stage::Held, Note::Rejected, 5));
        assert_eq!(state.offer(), Offer::TryAgain);
    }

    #[test]
    fn a_wait_says_why_and_offers_to_try_now() {
        let text = "No connection to Steam. Check your internet connection. (code 3)";
        let state = at(Stage::Connecting, Note::NoNetwork, 3);
        assert_eq!(state.page(), Page::Status);
        assert_eq!(
            (state.title().as_str(), state.offer()),
            (text, Offer::TryAgain)
        );
        assert_eq!(state.detail(), text::TRIES_AGAIN);
        assert_eq!(state.connection(), text::WAITING);

        let mut state = at(Stage::In, Note::NoNetwork, 3);
        state.set_library(0);
        state.set_snapshot(ready(Logon::Out));
        assert_eq!(state.page(), Page::Library);
        assert_eq!(state.notice(), (text.to_owned(), Offer::TryAgain));
        assert_eq!(state.connection(), text::WAITING);
        state.set_auth(auth(Stage::In, Note::None, 0));
        assert_eq!(state.notice().0, text::CONNECTION_LOST);
        state.set_snapshot(Snapshot::START);
        assert_eq!(state.offer(), Offer::Nothing);
    }

    #[test]
    fn notices() {
        let mut state = at(Stage::Out, Note::BadPassword, 5);
        let bad = "The account name or password is not correct. (code 5)";
        assert_eq!(state.notice(), (bad.to_owned(), Offer::Nothing));
        state.set_denied(Denial::NotNow);
        assert_eq!(state.notice().0, text::denied(Denial::NotNow));
        // It stays until something changes.
        state.set_snapshot(ready(Logon::Out));
        assert_eq!(state.notice().0, bad);

        let mut state = at(Stage::Leaving, Note::None, 0);
        state.set_auth(auth(Stage::Out, Note::None, 0));
        assert_eq!(state.notice().0, text::SIGNED_OUT_HERE);
        state.acted();
        assert_eq!(state.notice().0, "");
        assert_eq!(at(Stage::Out, Note::None, 0).notice().0, "");
        assert_eq!(
            at(Stage::Guard, Note::BadCode, 88).notice().0,
            "That code is not correct. Check it and try again. (code 88)"
        );
    }

    #[test]
    fn every_note_has_its_own_text() {
        let mut texts: Vec<_> = (0..=21)
            .map(|n| text::note(Note::from_u8(n).unwrap()))
            .collect();
        assert_eq!(texts.iter().filter(|text| text.is_empty()).count(), 1);
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 22);
    }

    #[test]
    fn guard_table() {
        let cases = [
            (
                WAY_APP_CODE,
                "Enter the code from the Steam app.",
                Some(CodeKind::App),
            ),
            (
                WAY_EMAIL_CODE,
                "Steam sent a code to an address at example.com.",
                Some(CodeKind::Email),
            ),
            (
                WAY_PHONE,
                "Approve the sign-in in the Steam app on your phone.",
                None,
            ),
            (
                WAY_APP_CODE | WAY_PHONE,
                "Approve it on your phone, or enter the code from the app.",
                Some(CodeKind::App),
            ),
            (
                WAY_EMAIL_LINK,
                "Open the link in the email from Steam.",
                None,
            ),
        ];
        for (ways, want, kind) in cases {
            let mut state = at(Stage::Guard, Note::None, 0);
            state.auth.ways = ways;
            state.auth.hint = "example.com".to_owned();
            assert_eq!(state.guard(), want);
            assert_eq!(state.code_kind(), kind);
            state.auth.seen = true;
            assert_eq!(state.guard(), text::SEEN);
            assert_eq!(state.code_kind(), None);
        }
    }

    #[test]
    fn account_page() {
        let mut state = at(Stage::In, Note::None, 0);
        state.auth.account = "someone".to_owned();
        assert_eq!(state.account_title(), "Signed in as someone");
        assert!(state.can_sign_out());
        for (days, want) in [
            (-1, ""),
            (15, ""),
            (14, "You will have to sign in again in 14 days."),
            (1, "You will have to sign in again in 1 day."),
        ] {
            state.auth.expires_days = days;
            assert_eq!(state.expiry(), want);
        }
        let state = at(Stage::Out, Note::None, 0);
        assert_eq!(state.account_title(), text::NOT_SIGNED_IN);
        assert!(!state.can_sign_out());
    }

    #[test]
    fn a_lost_host_leaves_only_a_restart() {
        let mut state = at(Stage::In, Note::None, 0);
        state.set_library(5);
        state.set_lost();
        assert_eq!(state.page(), Page::Status);
        assert!(!state.signed_in() && !state.listening());
        assert_eq!(state.title(), text::LOST);
        assert!(!state.can_resume() && !state.can_sign_out());
        assert_eq!(state.notice().0, "");
    }
}
