//! The first page. The host opens nothing of Steam before the user has read it.

use std::rc::Rc;

use hushwisp_ipc::{Link, UiMsg, UpdateChoice, WELCOME};
use slint::ComponentHandle;

use crate::view::State;
use crate::{App, ThisPc, Updates};

impl App {
    pub fn connect_welcome(self: &Rc<Self>) {
        let on = |f: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            }
        };
        let this_pc = self.window.global::<ThisPc>();
        this_pc.on_get_steam(on(|app| app.link.send(&UiMsg::Open(Link::GetSteam))));
        this_pc.on_find_steam(on(|app| app.link.send(&UiMsg::FindSteam)));
        this_pc.on_open_project(on(|app| app.link.send(&UiMsg::Open(Link::Project))));
        this_pc.on_open_licences(on(|app| app.link.send(&UiMsg::Open(Link::Licences))));
        this_pc.on_understood_changed(on(App::refresh_welcome));
        this_pc.on_start(on(App::accept));
        this_pc.on_decide_later(on(|app| {
            app.state.borrow_mut().decide_later();
            app.refresh();
        }));
        let app = Rc::downgrade(self);
        this_pc.on_set_autostart(move |on| {
            if let Some(app) = app.upgrade() {
                app.link.send(&UiMsg::SetAutostart(on));
            }
        });
    }

    /// The choices of the page were sent when they were made.
    fn accept(&self) {
        if self.may_start() {
            self.upkeep.borrow_mut().accepted = true;
            self.state.borrow_mut().acted();
            self.link.send(&UiMsg::Accept { text: WELCOME });
            self.refresh();
        }
    }

    fn may_start(&self) -> bool {
        let updates = self.window.global::<Updates>();
        let chosen = !updates.get_on() || updates.get_choice() != UpdateChoice::Unset as i32;
        let understood = self.window.global::<ThisPc>().get_understood();
        understood && chosen && !self.upkeep.borrow().accepted
    }

    pub fn refresh_welcome(&self) {
        if !self.state.borrow().welcomes() {
            self.upkeep.borrow_mut().accepted = false;
            self.window.global::<ThisPc>().set_understood(false);
        }
        let may_start = self.may_start();
        self.window.global::<ThisPc>().set_can_start(may_start);
    }
}

impl State {
    /// The first page is due.
    pub fn welcomes(&self) -> bool {
        self.page() == crate::Page::Welcome
    }
}
