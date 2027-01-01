//! The part of `fs-core` for the page of a game: whether it can be started, its launch options,
//! licences, achievements and DLC (docs/phase5/SPEC.md, sections 10 and 12.1).

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

use hushwisp_core::{Core, CoreError, Goals, LaunchText, LicenceState as Found, Look};
use hushwisp_ipc::{
    split_dlc, split_goals, Cloud, DlcRow, GoalRow, GroupKind, HostMsg, LicencePage, LicenceRow,
    LicenceState, PlayMsg, PlayOption, PlayWhy, Secret, See, TextState, CAN_ACCEPT, CAN_EDIT,
    CAN_IN_STEAM, CAN_PLAY, CAN_STOP, PART_FAILED, PART_FIRST, PART_LAST,
};
use hushwisp_log::{log, Code, Os};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use super::{lock, CoreThread, CONTENT_CHANGED, FAST_MS, OPEN_LICENCE};
use crate::spawn;

/// What can change without an event is looked at again after this time.
const AGAIN: Duration = Duration::from_secs(5);
/// More licences than this are not sent.
const MAX_LICENCES: usize = 10;

/// The game page that is open.
#[derive(Default)]
pub struct Page {
    app: Option<u32>,
    /// Something of it may have changed.
    pub(super) is_due: bool,
    at: Option<Instant>,
    /// The look at the files goes on.
    scans: bool,
    /// What the window has of it.
    sent: Vec<PlayMsg>,
    goals: Option<Loading>,
    /// The core did something that it must not. Nothing of this is asked any more.
    off: bool,
}

struct Loading {
    goals: Goals,
    app: u32,
    begun: bool,
}

impl Page {
    /// The window looks at something else, or knows nothing yet.
    pub(super) fn show(&mut self, app: Option<u32>) {
        *self = Self {
            app: app.filter(|app| *app != 0),
            is_due: app.is_some(),
            off: self.off,
            ..Self::default()
        };
    }
}

fn goals(app: u32, flags: u8, goals: Vec<GoalRow>) -> HostMsg {
    HostMsg::Play(PlayMsg::Goals { app, flags, goals })
}

fn dlc(app: u32, flags: u8, dlc: Vec<DlcRow>) -> HostMsg {
    HostMsg::Play(PlayMsg::Extras { app, flags, dlc })
}

/// `FIRST` for the first part, `LAST` for the last one.
fn flag(begins: bool, ends: bool) -> u8 {
    (u8::from(begins) * PART_FIRST) | (u8::from(ends) * PART_LAST)
}

impl CoreThread {
    /// The longest wait that the page allows.
    pub(super) fn page_ms(&self) -> u32 {
        let page = &self.games.page;
        match page.scans || page.goals.is_some() {
            true => FAST_MS,
            false => u32::MAX,
        }
    }

    pub(super) fn work_on_page(&mut self, core: &mut dyn Core) {
        let now = Instant::now();
        if let Err(error) = self.go_on_with_goals(core, now) {
            self.give_up_page(error);
        }
        let page = &self.games.page;
        let again = page.at.is_none_or(|at| at + AGAIN <= now);
        let Some(app) = page.app.filter(|_| page.is_due || page.scans || again) else {
            return;
        };
        self.games.page.is_due = false;
        self.games.page.at = Some(now);
        let new = self.read_page(core, app).unwrap_or_else(|error| {
            self.give_up_page(error);
            Vec::new()
        });
        let sent = &mut self.games.page.sent;
        if new == *sent {
            return;
        }
        {
            let mut desk = lock(&self.shared.desk);
            // A `PlayMsg` can hold a private text, so it is made twice and not copied.
            for msg in new.iter().filter(|msg| !sent.contains(msg)) {
                desk.post(HostMsg::Play(copy(msg)));
            }
        }
        *sent = new;
        self.post(CONTENT_CHANGED);
    }

    fn give_up_page(&mut self, error: CoreError) {
        let (op, code) = match error {
            CoreError::Os { op, code } => (op, code),
            _ => (error.park().code(), error.detail().into()),
        };
        log!(Error, "play.blocked", op = Code(op), code = Os(code));
        self.games.page.off = true;
        self.games.page.goals = None;
    }

    fn read_page(&mut self, core: &mut dyn Core, app: u32) -> Result<Vec<PlayMsg>, CoreError> {
        let mut can = 0;
        let (mut why, mut cloud, mut options) = (PlayWhy::Unsupported, Cloud::Unknown, Vec::new());
        if let Some(play) = core.play() {
            let facts = play.play_facts(app)?;
            (why, cloud) = (facts.why, facts.cloud);
            let options_of = facts.options.into_iter().map(|option| PlayOption {
                number: option.number,
                text: option.text,
            });
            options = options_of.collect();
            if facts.can {
                let hurdle = self.start_hurdle(core, app);
                why = hurdle;
                can |= u8::from(hurdle == PlayWhy::None) * CAN_PLAY;
            }
        }
        self.games.page.scans = why == PlayWhy::Busy && !self.games.has_run();
        let in_steam = self.steam_hurdle(core, app) == PlayWhy::None;
        can |= u8::from(in_steam) * CAN_IN_STEAM;
        can |= u8::from(self.games.machine.can_stop(app)) * CAN_STOP;

        let mut text = (TextState::Unknown, Secret::with_capacity(0));
        let mut licences = Vec::new();
        let open_page = self.shared.licence_open();
        if let Some(extras) = core.extras().filter(|_| !self.games.page.off) {
            text = match extras.launch_text(app) {
                LaunchText::Unknown => text,
                LaunchText::Known(text) => (TextState::Known, text),
                LaunchText::OnlyShown(text) => (TextState::OnlyShown, text),
            };
            let may_edit = text.0 == TextState::Known && extras.can_set_launch_text();
            can |= u8::from(may_edit) * CAN_EDIT;
            for licence in extras.licences(app)?.into_iter().take(MAX_LICENCES) {
                let id = licence
                    .id
                    .map_or(String::new(), |id| id.as_str().to_owned());
                let is_open = open_page
                    .as_ref()
                    .is_some_and(|page| page.app == app && page.id == id);
                let state = match licence.state {
                    Found::Open if is_open => LicenceState::PageOpen,
                    Found::Open => LicenceState::Open,
                    Found::Accepted => LicenceState::Accepted,
                    Found::InSteam => LicenceState::InSteam,
                };
                can |= u8::from(state == LicenceState::PageOpen) * CAN_ACCEPT;
                licences.push(LicenceRow {
                    id,
                    version: licence.version,
                    state,
                });
            }
        }
        let always = self.games.machine.note().is_always(app);
        Ok(vec![
            PlayMsg::Play {
                app,
                can,
                why,
                cloud,
                always,
                options,
            },
            PlayMsg::LaunchText {
                app,
                state: text.0,
                text: text.1,
            },
            PlayMsg::Licences { app, licences },
        ])
    }

    fn is_page_of(&self, app: u32) -> bool {
        self.games.page.app == Some(app) && !self.games.page.off
    }

    // --- Orders ---

    pub(super) fn set_launch_text(
        &mut self,
        core: &mut dyn Core,
        app: u32,
        text: &Secret,
    ) -> PlayWhy {
        if !self.is_page_of(app) {
            return PlayWhy::Failed;
        }
        let run_open = self.games.has_run();
        let Some(extras) = core.extras() else {
            return PlayWhy::Unsupported;
        };
        let why = extras.set_launch_text(app, text, run_open);
        let why = why.err().unwrap_or(PlayWhy::None);
        log!(
            Info,
            "config.set",
            op = Code("text"),
            ok = why == PlayWhy::None
        );
        why
    }

    /// Only the licence whose page is open in the web window.
    pub(super) fn accept_licence(
        &mut self,
        core: &mut dyn Core,
        app: u32,
        id: &str,
        version: i32,
    ) -> PlayWhy {
        let page = self.shared.licence_open();
        let is_open = page.is_some_and(|page| page.app == app && page.id == id);
        if !self.is_page_of(app) || !is_open {
            return PlayWhy::Licence;
        }
        let Some(extras) = core.extras() else {
            return PlayWhy::Unsupported;
        };
        let why = match extras.accept(app, id, version) {
            Ok(result) => result.err().unwrap_or(PlayWhy::None),
            Err(error) => {
                self.give_up_page(error);
                PlayWhy::Failed
            }
        };
        log!(
            Info,
            "config.set",
            op = Code("licence"),
            ok = why == PlayWhy::None
        );
        // It can be installed now.
        self.content.app_changed(app);
        why
    }

    /// `fs-main` opens the page, if the game has this licence and it can be read there.
    pub(super) fn read_licence(&mut self, core: &mut dyn Core, app: u32, id: String) {
        if !self.is_page_of(app) {
            return;
        }
        let Some(Ok(all)) = core.extras().map(|extras| extras.licences(app)) else {
            return;
        };
        let known = all.iter().any(|licence| {
            let same = licence.id.as_ref().is_some_and(|of| of.as_str() == id);
            same && licence.state != Found::InSteam
        });
        if known {
            self.shared.want_licence(LicencePage { app, id });
            self.post(OPEN_LICENCE);
        }
    }

    pub(super) fn see(&mut self, core: &mut dyn Core, what: See, app: u32) {
        const FAILED: u8 = PART_FIRST | PART_LAST | PART_FAILED;
        let out = match what {
            See::Groups => vec![HostMsg::Play(PlayMsg::Groups {
                flags: FAILED,
                kind: GroupKind::Favourites,
                name: String::new(),
                apps: Vec::new(),
            })],
            _ if !self.is_page_of(app) => return,
            See::Goals => {
                let begun = core.extras().and_then(|e| e.goals(app, Instant::now()));
                self.games.page.goals = begun.map(|goals| Loading {
                    goals,
                    app,
                    begun: false,
                });
                match self.games.page.goals {
                    Some(_) => return,
                    None => vec![goals(app, FAILED, Vec::new())],
                }
            }
            See::Dlc => match core.extras().map(|extras| extras.dlc(app)) {
                Some(Ok(Some(all))) => {
                    let rows = all.into_iter().map(|dlc| DlcRow {
                        id: dlc.id,
                        installed: dlc.installed,
                        name: dlc.name,
                    });
                    let parts = split_dlc(rows.collect());
                    let last = parts.len() - 1;
                    let parts = parts.into_iter().enumerate();
                    parts
                        .map(|(at, rows)| dlc(app, flag(at == 0, at == last), rows))
                        .collect()
                }
                Some(Err(error)) => {
                    self.give_up_page(error);
                    vec![dlc(app, FAILED, Vec::new())]
                }
                _ => vec![dlc(app, FAILED, Vec::new())],
            },
        };
        self.post_all(out);
    }

    fn post_all(&self, out: Vec<HostMsg>) {
        {
            let mut desk = lock(&self.shared.desk);
            out.into_iter().for_each(|msg| desk.post(msg));
        }
        self.post(CONTENT_CHANGED);
    }

    fn go_on_with_goals(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        let Some(loading) = &mut self.games.page.goals else {
            return Ok(());
        };
        let (app, begun) = (loading.app, loading.begun);
        let look = match core.extras() {
            Some(extras) => extras.look(&mut loading.goals, now),
            None => Ok(Look::Nothing),
        };
        let error = look.as_ref().err().copied();
        let (found, last, failed) = match look {
            Ok(Look::Wait) => return Ok(()),
            Ok(Look::Some { goals, last }) => (goals, last, 0),
            Ok(Look::Nothing) | Err(_) => (Vec::new(), true, PART_FAILED),
        };
        loading.begun = true;
        if last {
            self.games.page.goals = None;
        }
        let rows = found.into_iter().map(|goal| GoalRow {
            achieved: goal.achieved,
            hidden: goal.hidden,
            time: goal.time,
            name: goal.name,
            text: goal.text,
        });
        let parts = split_goals(rows.collect());
        let end = parts.len() - 1;
        let out = parts.into_iter().enumerate().map(|(at, rows)| {
            let flags = flag(at == 0 && !begun, at == end && last) | failed;
            goals(app, flags, rows)
        });
        self.post_all(out.collect());
        error.map_or(Ok(()), Err)
    }

    /// Only the folder of the game that the page is about. The window names no path.
    pub(super) fn open_folder(&mut self, core: &mut dyn Core, app: u32) -> PlayWhy {
        let path = core.facts(app).map(|facts| facts.path).unwrap_or_default();
        if path.is_empty() {
            return PlayWhy::NotInstalled;
        }
        // The folders of a mock do not exist.
        let code = if self.games.is_mock {
            Some(0)
        } else if is_plain_folder(Path::new(&path)) {
            let shown = spawn::show_folder(Path::new(&path)).err();
            Some(shown.map_or(0, |e| e.raw_os_error().unwrap_or(1)))
        } else {
            None
        };
        let Some(code) = code else {
            return PlayWhy::Folder;
        };
        log!(
            Info,
            "host.open",
            what = Code("folder"),
            code = Os(code as u32)
        );
        match code {
            0 => PlayWhy::None,
            _ => PlayWhy::Failed,
        }
    }
}

fn is_plain_folder(path: &Path) -> bool {
    path.is_absolute()
        && fs::symlink_metadata(path).is_ok_and(|data| {
            data.is_dir() && data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        })
}

/// Of the three messages of a page.
fn copy(msg: &PlayMsg) -> PlayMsg {
    match msg {
        PlayMsg::Play {
            app,
            can,
            why,
            cloud,
            always,
            options,
        } => PlayMsg::Play {
            app: *app,
            can: *can,
            why: *why,
            cloud: *cloud,
            always: *always,
            options: options.clone(),
        },
        PlayMsg::LaunchText { app, state, text } => PlayMsg::LaunchText {
            app: *app,
            state: *state,
            text: Secret::from_vec(text.as_bytes().to_vec()),
        },
        PlayMsg::Licences { app, licences } => PlayMsg::Licences {
            app: *app,
            licences: licences.clone(),
        },
        _ => unreachable!("not a message of a page"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_without_a_link_is_opened() {
        let folder = std::env::temp_dir().join(format!("hushwisp-page-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("x");
        fs::write(&file, "").unwrap();
        assert!(is_plain_folder(&folder) && !is_plain_folder(&file));
        assert!(!is_plain_folder(&folder.join("y")) && !is_plain_folder(Path::new("x")));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn parts_of_a_list() {
        assert_eq!([flag(true, false), flag(false, false)], [PART_FIRST, 0]);
        assert_eq!(flag(true, true), PART_FIRST | PART_LAST);
    }
}
