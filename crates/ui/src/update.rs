//! What the window shows about new versions of hushwisp: the line above every tab, the question
//! before an update, and the tab About. The host looks, checks and loads.

use std::rc::Rc;
use std::time::SystemTime;

use hushwisp_ipc::{
    brand, Pc, Release, UiMsg, Update, UpdateAct, UpdateChoice, UpdateState, UpdateWhy, WebState,
};
use slint::ComponentHandle;

use crate::{text, App, ThisPc, Updates};

/// What the host has said about this copy of hushwisp and this PC, and what was clicked since.
pub struct Upkeep {
    update: Update,
    pc: Option<Pc>,
    /// The version that the open question names.
    asked: Option<Release>,
    /// The user has read the line and does not want to see it again.
    closed: bool,
    /// "Look now" was clicked, and the look has not begun yet.
    clicked: bool,
    /// The last look was one of the user, so he wants to hear that there is nothing new.
    by_user: bool,
    /// "Start hushwisp" was clicked. A second time would be refused.
    pub accepted: bool,
    shown: Strip,
}

impl Default for Upkeep {
    fn default() -> Self {
        Upkeep {
            update: Update::OFF,
            pc: None,
            asked: None,
            closed: false,
            clicked: false,
            by_user: false,
            accepted: false,
            shown: Strip::default(),
        }
    }
}

impl Upkeep {
    fn set(&mut self, new: Update) {
        let old = std::mem::replace(&mut self.update, new);
        if (old.state, old.why, old.version) != (new.state, new.why, new.version) {
            self.closed = false;
        }
        if new.state == UpdateState::Looking && old.state != UpdateState::Looking {
            self.by_user = std::mem::take(&mut self.clicked);
        }
        // A question about another version, or one that came too late, must not be answered.
        let open = strip(&new).is_some_and(|strip| !strip.install.is_empty());
        self.asked = self.asked.filter(|asked| open && *asked == new.version);
    }

    fn result(&self) -> String {
        let u = &self.update;
        let version = text::release(u.version);
        match (u.state, u.why) {
            (UpdateState::Looking, _) => text::LOOKING.to_owned(),
            (UpdateState::Found, _) => text::found(&version, &u.date),
            (UpdateState::Failed, why) => text::update_why(why, &version),
            (UpdateState::Idle, UpdateWhy::None) if self.by_user => text::NOTHING_NEWER.to_owned(),
            (UpdateState::Idle, UpdateWhy::None) => String::new(),
            (UpdateState::Idle, why) => text::update_why(why, &version),
            (UpdateState::Off | UpdateState::Loading | UpdateState::Starting, _) => String::new(),
        }
    }
}

/// The line above every tab with its buttons. An empty text or label means that there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Strip {
    text: String,
    percent: String,
    install: &'static str,
    page: &'static str,
    project: bool,
    skip: bool,
    cancel: bool,
    close: bool,
}

/// `None` if there is nothing that has to be said everywhere.
fn strip(update: &Update) -> Option<Strip> {
    let version = text::release(update.version);
    let why = text::update_why(update.why, &version);
    Some(match (update.state, update.why) {
        (UpdateState::Found, reason) => {
            let found = text::found(&version, &update.date);
            // These never go away by themselves, so there is no use in another click.
            let never = matches!(reason, UpdateWhy::NotInstalled | UpdateWhy::Rights);
            Strip {
                text: match reason {
                    UpdateWhy::None => found,
                    _ => format!("{found} {why}"),
                },
                install: if never { "" } else { text::UPDATE },
                page: match reason {
                    UpdateWhy::NotInstalled => text::DOWNLOAD_PAGE,
                    _ => text::WHAT_IS_NEW,
                },
                skip: true,
                ..Strip::default()
            }
        }
        (UpdateState::Loading, _) => Strip {
            text: text::loading(&version),
            percent: format!("{}%", update.percent),
            cancel: true,
            ..Strip::default()
        },
        (UpdateState::Starting, _) => Strip {
            text: text::restarting(&version),
            ..Strip::default()
        },
        (UpdateState::Failed, UpdateWhy::Signature | UpdateWhy::Key) => Strip {
            text: why,
            project: true,
            close: true,
            ..Strip::default()
        },
        (UpdateState::Failed, UpdateWhy::WentBack) => Strip {
            text: why,
            close: true,
            ..Strip::default()
        },
        // After a click on Update. A look that failed is told where it was started.
        (UpdateState::Failed, _) if update.version != [0; 3] => Strip {
            text: format!("{} {why}", text::not_updated(&version)),
            install: text::TRY_AGAIN,
            page: text::WHAT_IS_NEW,
            close: true,
            ..Strip::default()
        },
        (UpdateState::Off | UpdateState::Idle | UpdateState::Looking | UpdateState::Failed, _) => {
            return None;
        }
    })
}

fn unix_now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

impl App {
    pub fn connect_updates(self: &Rc<Self>) {
        let on = |f: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            }
        };
        let updates = self.window.global::<Updates>();
        updates.on_look(on(|app| {
            app.upkeep.borrow_mut().clicked = true;
            app.update_act(UpdateAct::Look);
        }));
        updates.on_ask(on(|app| {
            let mut upkeep = app.upkeep.borrow_mut();
            // It failed before this start of the host, which has to find the version again first.
            let look = upkeep.update.size == 0;
            if look {
                upkeep.clicked = true;
            } else {
                upkeep.asked = Some(upkeep.update.version);
            }
            drop(upkeep);
            if look {
                app.update_act(UpdateAct::Look);
            } else {
                app.refresh_updates();
            }
        }));
        updates.on_yes(on(|app| {
            let asked = app.upkeep.borrow_mut().asked.take();
            if let Some(version) = asked {
                app.update_act(UpdateAct::Install(version));
            }
        }));
        updates.on_no(on(|app| {
            app.upkeep.borrow_mut().asked = None;
            app.refresh_updates();
        }));
        updates.on_open_page(on(|app| app.update_act(UpdateAct::OpenPage)));
        updates.on_skip(on(|app| {
            let version = app.upkeep.borrow().update.version;
            app.update_act(UpdateAct::Skip(version));
        }));
        updates.on_cancel(on(|app| app.update_act(UpdateAct::Cancel)));
        updates.on_close(on(|app| {
            app.upkeep.borrow_mut().closed = true;
            app.refresh_updates();
        }));
        let app = Rc::downgrade(self);
        updates.on_choose(move |choice| {
            let choice = u8::try_from(choice).ok().and_then(UpdateChoice::from_u8);
            // The host takes no message that takes the choice back.
            let choice = choice.filter(|choice| *choice != UpdateChoice::Unset);
            if let (Some(app), Some(choice)) = (app.upgrade(), choice) {
                app.window.global::<Updates>().set_choice(choice as i32);
                app.link.send(&UiMsg::SetUpdates(choice));
                app.refresh_updates();
            }
        });
        let this_pc = self.window.global::<ThisPc>();
        this_pc.set_project(brand::PROJECT.trim_start_matches("https://").into());
        self.connect_welcome();
    }

    fn update_act(&self, act: UpdateAct) {
        self.state.borrow_mut().acted();
        self.link.send(&UiMsg::Update(act));
        self.refresh();
    }

    // ---- what the host sends ----

    pub fn set_update(&self, update: Update) {
        self.upkeep.borrow_mut().set(update);
        // Only here: until the host answers, the page shows what was clicked.
        let updates = self.window.global::<Updates>();
        updates.set_choice(update.choice as i32);
        self.refresh_updates();
    }

    pub fn set_pc(&self, pc: Pc) {
        self.upkeep.borrow_mut().pc = Some(pc);
        self.window
            .global::<ThisPc>()
            .set_autostart(pc.installed && pc.autostart);
        self.refresh_updates();
    }

    // ---- what the window shows ----

    pub fn refresh_updates(&self) {
        let lost = self.state.borrow().lost();
        let web = self.web_state();
        let updates = self.window.global::<Updates>();
        let mut upkeep = self.upkeep.borrow_mut();
        let update = upkeep.update;
        updates.set_on(update.state != UpdateState::Off);
        let works = matches!(
            update.state,
            UpdateState::Looking | UpdateState::Loading | UpdateState::Starting
        );
        updates.set_can_look(!lost && !works);
        updates.set_result(upkeep.result().into());
        updates.set_last_look(text::last_look(update.last_look, unix_now()).into());

        let hidden = lost || upkeep.closed;
        let new = strip(&update).filter(|_| !hidden).unwrap_or_default();
        let asking = upkeep.asked.is_some() && !new.text.is_empty();
        let old = std::mem::replace(&mut upkeep.shown, new.clone());
        let was_asking = updates.get_asking();
        // Everything below the line moves with it.
        let same_text = old.text == new.text && was_asking == asking;
        let same_buttons = was_asking == asking
            && Strip {
                text: new.text.clone(),
                percent: new.percent.clone(),
                ..old
            } == new;
        if asking {
            let web_open = !matches!(web, WebState::Closed | WebState::Failed);
            let version = text::release(update.version);
            updates.set_question(text::ask_update(&version, update.size, web_open).into());
        }
        updates.set_strip(new.text.into());
        updates.set_percent(new.percent.into());
        updates.set_install_text(new.install.into());
        updates.set_page_text(new.page.into());
        updates.set_can_project(new.project);
        updates.set_can_skip(new.skip);
        updates.set_can_cancel(new.cancel);
        updates.set_can_close(new.close);
        updates.set_asking(asking);
        if !same_buttons {
            updates.set_changes(updates.get_changes().wrapping_add(1));
        }

        let this_pc = self.window.global::<ThisPc>();
        this_pc.set_known(upkeep.pc.is_some());
        this_pc.set_steam(upkeep.pc.is_some_and(|pc| pc.steam));
        this_pc.set_installed(upkeep.pc.is_some_and(|pc| pc.installed));
        drop(upkeep);
        if !same_text || !same_buttons {
            self.content.borrow_mut().moved_now();
        }
        self.refresh_welcome();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(state: UpdateState, why: UpdateWhy, version: Release) -> Update {
        Update {
            state,
            why,
            version,
            date: *b"2027-02-01",
            size: 12_900_000,
            percent: 45,
            ..Update::OFF
        }
    }

    const NEW: Release = [0, 6, 0];

    #[test]
    fn the_line_for_each_state() {
        use UpdateState::*;
        let line = |state, why, version| {
            let strip = strip(&update(state, why, version))?;
            let mut buttons = vec![strip.install, strip.page];
            for (shown, name) in [
                (strip.project, "project"),
                (strip.skip, "skip"),
                (strip.cancel, "cancel"),
                (strip.close, "close"),
            ] {
                buttons.push(if shown { name } else { "" });
            }
            buttons.retain(|name| !name.is_empty());
            Some((strip.text, buttons.join(", ")))
        };
        let none = UpdateWhy::None;
        for state in [Off, Idle, Looking] {
            assert_eq!(line(state, none, [0; 3]), None);
        }
        // Told in the tab About.
        assert_eq!(line(Failed, UpdateWhy::Net, [0; 3]), None);
        assert_eq!(line(Idle, UpdateWhy::WentBack, NEW), None);
        for (state, why, start, buttons) in [
            (
                Found,
                none,
                "Version 0.6.0 of 1 February 2027 is available.",
                "Update, What is new, skip",
            ),
            (
                Found,
                UpdateWhy::GameRuns,
                "Version 0.6.0 of 1 February 2027 is available. A game is running.",
                "Update, What is new, skip",
            ),
            (
                Found,
                UpdateWhy::NotInstalled,
                "Version 0.6.0 of 1 February 2027 is available. This copy",
                "Open the download page, skip",
            ),
            (
                Found,
                UpdateWhy::Rights,
                "Version 0.6.0 of 1 February 2027 is available. hushwisp runs as administrator.",
                "What is new, skip",
            ),
            (Loading, none, "Loading version 0.6.0", "cancel"),
            (Starting, none, "hushwisp closes now", ""),
            (
                Failed,
                UpdateWhy::NotClosed,
                "Version 0.6.0 was not installed. hushwisp could not be closed",
                "Try again, What is new, close",
            ),
            (
                Failed,
                UpdateWhy::Signature,
                "The new version is not signed by us.",
                "project, close",
            ),
            (
                Failed,
                UpdateWhy::WentBack,
                "Version 0.6.0 did not start",
                "close",
            ),
        ] {
            let (text, found) = line(state, why, NEW).unwrap();
            assert!(text.starts_with(start), "{text}");
            assert_eq!(found, buttons, "{text}");
        }
    }

    #[test]
    fn a_question_is_about_one_version() {
        let mut upkeep = Upkeep::default();
        let found = update(UpdateState::Found, UpdateWhy::None, NEW);
        upkeep.set(found);
        upkeep.asked = Some(NEW);
        upkeep.set(found);
        assert_eq!(upkeep.asked, Some(NEW));
        upkeep.set(update(UpdateState::Found, UpdateWhy::None, [0, 7, 0]));
        assert_eq!(upkeep.asked, None);
        upkeep.set(found);
        upkeep.asked = Some(NEW);
        upkeep.set(update(UpdateState::Looking, UpdateWhy::None, NEW));
        assert_eq!(upkeep.asked, None);
    }

    #[test]
    fn nothing_newer_is_only_said_after_a_click() {
        let mut upkeep = Upkeep::default();
        let looking = update(UpdateState::Looking, UpdateWhy::None, [0; 3]);
        let idle = update(UpdateState::Idle, UpdateWhy::None, [0; 3]);
        upkeep.set(idle);
        assert_eq!(upkeep.result(), "");
        upkeep.clicked = true;
        upkeep.set(looking);
        assert_eq!(upkeep.result(), text::LOOKING);
        upkeep.set(idle);
        assert_eq!(upkeep.result(), text::NOTHING_NEWER);
        // One that came by itself.
        upkeep.set(looking);
        upkeep.set(idle);
        assert_eq!(upkeep.result(), "");
    }
}
