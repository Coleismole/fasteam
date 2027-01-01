//! Starting games and the page of a game with the real core: `play.rs` and `extras.rs`, and what
//! the other parts of the core know for them.

use super::{logon, GetLogonState, NumGamesRunning, Obj, SteamCore};
use crate::cloud::Real;
use crate::config::LaunchText;
use crate::content::{self, Content};
use crate::extras::{Dlc, ExtraCore, Extras};
use crate::goals::{Goals, Look};
use crate::library::Library;
use crate::licence::Licence;
use crate::play::{
    Again, Closed, CloudKind, Down, Known, Launch, OpenRun, PlayCore, PlayFacts, PlayReach,
    PlayWhy, Prepare, Ready, Saved, Steam,
};
use crate::CoreError;
use hushwisp_ipc::{Logon, Secret};
use std::ffi::CStr;
use std::time::Instant;

/// The rest of the core. Made only inside calls of `SteamCore`, so the user exists and the thread
/// is the right one.
struct Around<'a> {
    user: Obj,
    get_logon_state: GetLogonState,
    num_games_running: NumGamesRunning,
    logging_off: bool,
    library: &'a Library,
    content: &'a Content,
    extras: Option<&'a Extras>,
}

impl Known for Around<'_> {
    /// Not while it signs out either: then nothing of ours may begin.
    fn signed_in(&self) -> bool {
        // SAFETY: see the type. The same holds for all calls below.
        !self.logging_off && logon(unsafe { (self.get_logon_state)(self.user) }) == Logon::In
    }
    fn games(&self) -> Option<u32> {
        // SAFETY: as above.
        u32::try_from(unsafe { (self.num_games_running)(self.user) }).ok()
    }
    fn text(&self, app: u32, key: &CStr) -> Result<String, CoreError> {
        // SAFETY: as above.
        unsafe { self.library.raw(app, key) }
    }
    fn install_state(&self, app: u32) -> Result<Option<u32>, CoreError> {
        // SAFETY: as above.
        Ok(unsafe { self.library.install_state(app) })
    }
    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError> {
        // SAFETY: as above.
        unsafe { self.content.install_dir(app) }
    }
    fn may_remove(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: as above.
        unsafe { self.content.may_remove(app, self.library) }
    }
    fn licences_accepted(&self, app: u32) -> Result<bool, CoreError> {
        // SAFETY: as above.
        if !unsafe { self.library.has_licence(app) }? {
            return Ok(true);
        }
        match self.extras {
            Some(extras) => extras.licences_accepted(self, app),
            None => Ok(false),
        }
    }
    fn last_played(&self, app: u32) -> Result<Option<u32>, CoreError> {
        // SAFETY: as above.
        Ok(unsafe { self.library.last_played(app) })
    }
}

impl SteamCore {
    fn around(&self) -> Around<'_> {
        Around {
            user: self.user,
            get_logon_state: self.get_logon_state,
            num_games_running: self.num_games_running,
            logging_off: self.logging_off,
            library: &self.library,
            content: &self.content,
            extras: self.extras.as_ref(),
        }
    }

    /// For the checks before an install.
    pub(super) fn licences_accepted(&self, app: u32) -> Result<bool, CoreError> {
        self.around().licences_accepted(app)
    }
}

/// Runs `$call` with `Play` and everything that it asks. `Core::play` is `None` without `Calls`, so
/// the error never comes.
macro_rules! play {
    ($self:ident, $play:ident, $steam:ident => $call:expr) => {{
        let SteamCore {
            play: $play,
            calls: Some(calls),
            ..
        } = $self
        else {
            return Err(content::unsupported());
        };
        let around = Around {
            user: $self.user,
            get_logon_state: $self.get_logon_state,
            num_games_running: $self.num_games_running,
            logging_off: $self.logging_off,
            library: &$self.library,
            content: &$self.content,
            extras: $self.extras.as_ref(),
        };
        let $steam = Steam {
            valve: calls,
            known: &around,
            disk: &Real,
        };
        $call
    }};
}

impl PlayCore for SteamCore {
    fn watches_saves(&self) -> bool {
        self.play.watches_saves()
    }
    fn play_reach(&self) -> PlayReach {
        self.play.reach(self.calls.is_some())
    }
    fn play_facts(&mut self, app: u32) -> Result<PlayFacts, CoreError> {
        play!(self, play, steam => play.facts(steam, app))
    }
    fn prepare(&mut self, app: u32, step: Prepare) -> Result<Ready, CoreError> {
        play!(self, play, steam => play.prepare(steam, app, step))
    }
    fn run_open(&mut self, app: u32, option: u32) -> Result<Result<OpenRun, PlayWhy>, CoreError> {
        play!(self, play, steam => play.run_open(steam, app, option))
    }
    fn run_down(&mut self, run: &mut OpenRun, seen: Option<i32>) -> Result<Down, CoreError> {
        play!(self, play, steam => play.run_down(steam, run, seen))
    }
    fn run_start(&mut self, run: &mut OpenRun) -> Result<(), CoreError> {
        play!(self, play, steam => play.run_start(steam, run))
    }
    fn run_started(&mut self, run: &OpenRun) -> Result<Launch, CoreError> {
        play!(self, play, steam => play.run_started(steam, run))
    }
    fn run_close(&mut self, run: OpenRun, online: bool) -> Result<Closed, CoreError> {
        play!(self, play, steam => play.run_close(steam, run, online))
    }
    fn saved(&mut self, app: u32) -> Result<Saved, CoreError> {
        play!(self, play, steam => Ok(play.saved(steam, app)))
    }
    fn save_again(&mut self, app: u32) -> Result<Again, CoreError> {
        play!(self, play, steam => play.save_again(steam, app))
    }
    fn stop_game(&mut self, app: u32) -> Result<bool, CoreError> {
        play!(self, play, steam => Ok(play.stop_game(steam, app)))
    }
    fn cloud_kind(&mut self, app: u32) -> Result<Option<CloudKind>, CoreError> {
        play!(self, play, steam => play.cloud_kind(steam, app))
    }
    fn settled(&mut self, app: u32) -> Result<bool, CoreError> {
        play!(self, play, steam => play.settled(steam, app))
    }
    fn folders_there(&mut self, app: u32) -> Result<bool, CoreError> {
        play!(self, play, steam => play.folders_there(steam, app))
    }
    fn clash(&mut self, app: u32) -> Result<Option<(u32, u32)>, CoreError> {
        play!(self, play, steam => play.clash(steam, app))
    }
}

impl ExtraCore for SteamCore {
    fn licence_pages(&mut self, pages: &'static str) {
        if let Some(extras) = &mut self.extras {
            extras.set_pages(pages);
        }
    }
    fn licences(&mut self, app: u32) -> Result<Vec<Licence>, CoreError> {
        match &self.extras {
            Some(extras) => extras.licences(&self.around(), app),
            None => Ok(Vec::new()),
        }
    }
    fn accept(
        &mut self,
        app: u32,
        id: &str,
        version: i32,
    ) -> Result<Result<(), PlayWhy>, CoreError> {
        match &self.extras {
            Some(extras) => extras.accept(&self.around(), app, id, version),
            None => Ok(Err(PlayWhy::Unsupported)),
        }
    }
    fn launch_text(&mut self, app: u32) -> LaunchText {
        let extras = self.extras.as_ref();
        extras.map_or(LaunchText::Unknown, |extras| extras.launch_text(app))
    }
    fn can_set_launch_text(&self) -> bool {
        let extras = self.extras.as_ref();
        extras.is_some_and(Extras::can_set_launch_text)
    }
    fn set_launch_text(&mut self, app: u32, text: &Secret, run_open: bool) -> Result<(), PlayWhy> {
        match &self.extras {
            Some(extras) => extras.set_launch_text(&self.around(), app, text, run_open),
            None => Err(PlayWhy::Unsupported),
        }
    }
    fn goals(&mut self, app: u32, now: Instant) -> Option<Goals> {
        self.extras.as_ref()?.goals(app, now)
    }
    fn look(&mut self, goals: &mut Goals, now: Instant) -> Result<Look, CoreError> {
        match &self.extras {
            Some(extras) => extras.look(goals, now),
            None => Ok(Look::Nothing),
        }
    }
    fn dlc(&mut self, app: u32) -> Result<Option<Vec<Dlc>>, CoreError> {
        match &self.extras {
            Some(extras) => extras.dlc(app),
            None => Ok(None),
        }
    }
}

#[cfg(feature = "attended")]
impl SteamCore {
    /// The part of R-1 for one game.
    pub(super) fn read_for_probe(&mut self, app: u32) -> Result<(), CoreError> {
        let licences = match &self.extras {
            Some(extras) => extras.licences(&self.around(), app)?,
            None => Vec::new(),
        };
        let accepted = |one: &Licence| one.state == crate::LicenceState::Accepted;
        let text = self.launch_text(app);
        let probe = &mut self.attended.play;
        probe.with_licence += u32::from(!licences.is_empty());
        probe.licence_accepted |= licences.iter().any(accepted);
        probe.with_launch_text += u32::from(text != LaunchText::Unknown);
        let mut probe = std::mem::take(probe);
        let result = play!(self, play, steam => play.probe(steam, app, &mut probe));
        self.attended.play = probe;
        result
    }
}
