//! The part of `App` about the first page, updates of hushwisp itself, and this PC.

use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use hushwisp_core::{CoreError, Site};
use hushwisp_ipc::{
    brand, CoreState, Denial, HostMsg, Link, Notify, Pc, UpdateAct, UpdateChoice, UpdateState,
    UpdateWhy as Why, WELCOME,
};
use hushwisp_log::{log, Code, Count, Os};
use windows_sys::Win32::Foundation::{HANDLE, LPARAM};
use windows_sys::Win32::System::Threading::GetExitCodeProcess;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::{is_parked, App};
use crate::account::CoreAuth;
use crate::core_thread;
use crate::update::{release, Event, Ready};
use crate::{journal, pc, setup_args, spawn, PRODUCT};

/// For the core to say whether it may be closed.
const ANSWER_LIMIT_MS: u32 = 10_000;
/// For `fs-update` to delete its file.
const END_LIMIT: Duration = Duration::from_millis(500);
/// Rounds of the core thread, about a second each. The file of a setup stays in use for a
/// moment after it has let go of its lock.
const TIDY_TRIES: u32 = 30;

/// What waits for the answer of the core.
pub enum Asked {
    Load,
    Install(Ready),
}

impl App {
    /// Once, before the message loop.
    pub fn begin_updates(&mut self) {
        let outcome = self.updates.take_outcome();
        self.tidy_left = TIDY_TRIES;
        self.shared.clock.set_tidy(true);
        self.tidy();
        self.set_clock();
        let Some(outcome) = outcome else {
            return;
        };
        let [from, to] = [outcome.from, outcome.to];
        if !outcome.good {
            let what = match outcome.not_started {
                true => "did not start on this PC",
                false => "could not be installed",
            };
            let text = format!("Version {to} {what}. Version {from} is back.");
            self.balloon(&text, true);
        } else if self.wants_notices() {
            self.balloon(&format!("{PRODUCT} is now version {to}."), false);
        }
    }

    fn wants_notices(&self) -> bool {
        self.shared.settings().notify != Notify::Off
    }

    fn set_clock(&self) {
        let choice = self.shared.settings().updates;
        self.updates.set_clock(&self.shared.clock, choice);
    }

    // --- For the window ---

    /// Everything that it needs besides the core.
    pub fn show_pc_and_updates(&mut self) {
        self.show_pc();
        self.show_update();
    }

    fn show_pc(&mut self) {
        let instance = self.instance.as_deref();
        self.installed = pc::is_installed(instance);
        let found = Site::new(&self.args.mode());
        let pc = Pc {
            steam: !matches!(found, Err(CoreError::NoInstall)),
            installed: self.installed,
            autostart: pc::autostart(instance),
        };
        self.shared.post(HostMsg::Pc(pc));
        self.content_changed();
    }

    fn show_update(&mut self) {
        let choice = self.shared.settings().updates;
        let hurdle = self.own_hurdle();
        let update = self.updates.view(choice, hurdle);
        self.shared.post(HostMsg::Update(update));
        self.content_changed();
    }

    // --- First page ---

    pub fn accept(&mut self, text: u8) {
        let choice = self.shared.settings().updates;
        let chosen = !self.updates.is_on() || choice != UpdateChoice::Unset;
        if !self.welcome || text != WELCOME || !chosen {
            return self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        log!(Info, "host.accepted", text = Count(text.into()));
        self.shared.change_settings(|s| s.welcome = text);
        self.welcome = false;
        self.resume();
    }

    pub fn find_steam(&mut self) {
        self.show_pc();
    }

    pub fn set_autostart(&mut self, on: bool) {
        let instance = self.instance.as_deref();
        // Another copy would be gone or moved one day.
        if on && !pc::is_installed(instance) {
            self.send_ui(HostMsg::Denied(Denial::NotNow));
        } else {
            let code = pc::set_autostart(instance, on).err();
            let code = code.map_or(0, |e| e.raw_os_error().unwrap_or(-1));
            log!(Info, "host.autostart", on = on, code = Os(code as u32));
        }
        self.show_pc();
    }

    pub fn open_link(&mut self, link: Link) {
        let mock = self.args.mock.is_some();
        match link {
            Link::GetSteam => pc::open(hushwisp_net::GET_STEAM, link.code(), mock),
            Link::Project => pc::open(brand::PROJECT, link.code(), mock),
            Link::Licences => {
                if let Ok(folder) = spawn::own_folder() {
                    pc::open(folder.join("THIRD-PARTY.txt"), link.code(), mock);
                }
            }
        }
    }

    // --- Updates ---

    pub fn set_updates(&mut self, choice: UpdateChoice) {
        self.shared.change_settings(|s| s.updates = choice);
        if choice != UpdateChoice::Daily {
            self.updates.cancel_own_look();
        }
        self.set_clock();
        self.show_update();
    }

    pub fn update_act(&mut self, act: UpdateAct) {
        log!(Info, "update.act", act = Code(act.code()));
        let offer = self.updates.offer();
        let is_offered = |version| offer.map(release) == Some(version);
        let done = match act {
            UpdateAct::Look => self.asked.is_none() && self.updates.look(true, &self.shared.clock),
            UpdateAct::Install(version) => {
                let ready = is_offered(version) && self.asked.is_none() && !self.updates.is_busy();
                if ready {
                    self.ask_core(Asked::Load);
                }
                ready
            }
            UpdateAct::Cancel => {
                self.drop_asked();
                self.updates.cancel();
                true
            }
            UpdateAct::Skip(version) => {
                let ready = is_offered(version) && self.asked.is_none() && !self.updates.is_busy();
                if let Some(version) = offer.filter(|_| ready) {
                    self.updates.skip(version);
                }
                ready
            }
            UpdateAct::OpenPage => {
                let page = match offer {
                    Some(version) => format!("{}tag/v{version}", brand::RELEASES),
                    None => brand::RELEASES.to_owned(),
                };
                pc::open(page, act.code(), self.args.mock.is_some());
                true
            }
        };
        if !done {
            self.send_ui(HostMsg::Denied(Denial::NotNow));
        }
        self.show_update();
    }

    /// Of this copy, whatever else happens.
    fn own_hurdle(&self) -> Why {
        if self.admin {
            Why::Rights
        } else if !self.installed {
            Why::NotInstalled
        } else {
            Why::None
        }
    }

    /// Everything that `fs-main` knows. The rest comes from the core.
    fn hurdle(&self) -> Why {
        let own = self.own_hurdle();
        let snapshot = self.shared.snapshot();
        let signing = self.sign_in.number().is_some()
            || matches!(
                self.shared.auth(),
                CoreAuth::Connecting(hushwisp_ipc::Note::None, _) | CoreAuth::Leaving
            );
        if own != Why::None {
            own
        } else if self.quit_pending || self.quit_unanswered {
            Why::CoreStuck
        } else if snapshot.games > 0 {
            Why::GameRuns
        } else if self.web.is_payment() {
            Why::Payment
        } else if matches!(snapshot.state, CoreState::Starting | CoreState::Stopping) || signing {
            Why::Busy
        } else {
            Why::None
        }
    }

    /// Before the loading and once more after it, as that can take minutes.
    fn ask_core(&mut self, asked: Asked) {
        self.installed = pc::is_installed(self.instance.as_deref());
        self.asked = Some(asked);
        let why = self.hurdle();
        if why != Why::None || is_parked(self.shared) {
            return self.may_update(why);
        }
        self.shared.send(core_thread::MAY_UPDATE);
        unsafe { SetTimer(self.hwnd, super::TIMER_UPDATE_ANSWER, ANSWER_LIMIT_MS, None) };
    }

    pub fn update_answered(&mut self, why: LPARAM) {
        if self.asked.is_none() {
            return;
        }
        // Something may have begun while the core made up its mind.
        let why = match self.hurdle() {
            Why::None => Why::from_u8(why as u8).unwrap_or(Why::Busy),
            why => why,
        };
        self.may_update(why);
    }

    pub fn update_unanswered(&mut self) {
        self.shared.withdraw(core_thread::MAY_UPDATE);
        self.may_update(Why::CoreStuck);
    }

    fn may_update(&mut self, why: Why) {
        unsafe { KillTimer(self.hwnd, super::TIMER_UPDATE_ANSWER) };
        match self.asked.take() {
            None => return,
            Some(Asked::Load) if why == Why::None => self.updates.load(),
            Some(Asked::Install(ready)) if why == Why::None => self.start_setup(ready),
            Some(asked) => {
                if let Asked::Install(ready) = asked {
                    ready.discard();
                }
                self.updates.refuse(why);
            }
        }
        self.show_update();
    }

    /// The core stops, so nothing may be begun. A loading ends as well; its file is deleted.
    pub fn stop_updates(&mut self) {
        self.drop_asked();
        self.updates.cancel();
        self.show_update();
    }

    fn drop_asked(&mut self) {
        unsafe { KillTimer(self.hwnd, super::TIMER_UPDATE_ANSWER) };
        if let Some(Asked::Install(ready)) = self.asked.take() {
            ready.discard();
            self.updates.refuse(Why::None);
        }
    }

    pub fn end_updates(&mut self) {
        self.drop_asked();
        self.updates.end(END_LIMIT);
        self.shared.catch_up_settings();
    }

    /// The setup asks us to quit when it needs that.
    fn start_setup(&mut self, ready: Ready) {
        let then = match &self.link {
            _ if is_parked(self.shared) => "parked",
            Some(_) => "window",
            None => "tray",
        };
        let args = setup_args("--update", then, self.instance.as_deref());
        match spawn::start_setup(&ready.path, &args) {
            Ok(child) => {
                log!(Info, "update.setup", then = Code(then));
                self.setup = Some(child.process);
                self.updates.setup_started();
                // `ready` ends here. Windows keeps the file of a running program from any change.
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0) as u32;
                log!(Error, "update.setup_refused", code = Os(code));
                ready.discard();
                self.updates.fail(Why::Blocked);
            }
        }
    }

    pub fn setup_handle(&self) -> Option<HANDLE> {
        self.setup.as_ref().map(|process| process.as_raw_handle())
    }

    /// It gave up without closing us.
    pub fn setup_exited(&mut self) {
        let Some(process) = self.setup.take() else {
            return;
        };
        let mut code = 1;
        unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
        self.updates.setup_ended(code);
        self.tidy_left = TIDY_TRIES;
        self.shared.clock.set_tidy(true);
        self.show_update();
    }

    pub fn update_news(&mut self) {
        match self.updates.receive() {
            Event::Changed => {}
            Event::New(version) => {
                if self.wants_notices() {
                    self.balloon(&format!("Version {version} is available."), false);
                }
            }
            Event::Loaded(ready) => self.ask_core(Asked::Install(ready)),
        }
        if self.updates.state() != UpdateState::Looking {
            self.set_clock();
        }
        self.show_update();
    }

    pub fn look_due(&mut self) {
        let wanted = self.shared.settings().updates == UpdateChoice::Daily;
        let looks = wanted && self.asked.is_none() && self.updates.look(false, &self.shared.clock);
        if !looks {
            self.set_clock();
        }
        self.show_update();
    }

    /// What has to wait until no setup runs: it works from inside the folder that is deleted here.
    pub fn tidy(&mut self) {
        let folder = spawn::own_folder().ok();
        if folder.as_deref().is_some_and(journal::setup_runs) {
            return;
        }
        self.tidy_left = self.tidy_left.saturating_sub(1);
        // A setup that died leaves its journal, and only the next start repairs that.
        let interrupted = folder.is_some_and(|folder| journal::path(&folder).exists());
        if !interrupted {
            self.shared.catch_up_settings();
        }
        if (!interrupted && self.updates.tidy()) || self.tidy_left == 0 {
            self.shared.clock.set_tidy(false);
        }
    }
}
