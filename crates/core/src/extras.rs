//! What the page of a game shows besides its start: licences, launch options, achievements and DLC
//! (docs/phase5/SPEC.md, section 10).

use crate::config::{cut, Config, LaunchText, PROVEN_TEXT};
use crate::content::{of, Method};
use crate::goals::{Goals, Look, Stats};
use crate::library::Buffer;
use crate::licence::{self, Licence, PROVEN_ACCEPT};
use crate::pe::Image;
use crate::play::{Known, Object, PlayWhy};
use crate::real::{function, Obj};
use crate::social::clean;
use crate::{CoreError, PROVEN_READ};
use hushwisp_ipc::{Secret, Trust};
use std::time::Instant;

pub(crate) const APPS: [Method; 2] = [
    of("GetDLCCount", 0x6EFF_B35C, 0x7117_00D3),
    of("BGetDLCDataByIndex", 0xA688_9CCF, 0xA8A1_644C),
];
pub(crate) const MANAGER: [Method; 1] = [of("IsAppDlcInstalled", 0xCDBD_8C79, 0xCFE6_D5B0)];

type DlcCount = unsafe extern "system" fn(Obj, u32) -> i32;
type DlcData = unsafe extern "system" fn(Obj, u32, i32, *mut u32, *mut u8, *mut u8, i32) -> u8;
type DlcInstalled = unsafe extern "system" fn(Obj, u32, u32) -> u8;

const MAX_DLC: i32 = 512;
const NAME_BUFFER: usize = 512;
const MAX_NAME: usize = 128;

/// `accept` and `text` are of no use without `read`.
#[derive(Clone, Copy)]
pub(crate) struct Gates {
    pub read: bool,
    pub accept: bool,
    pub text: bool,
}

impl Gates {
    pub const PROVEN: Self = Self {
        read: PROVEN_READ,
        accept: PROVEN_ACCEPT,
        text: PROVEN_TEXT,
    };
}

/// The calls for the host, see `Core::extras`.
pub trait ExtraCore {
    /// Where the store shows licences, without the scheme and up to the id. This crate names no
    /// address of Steam. Before this call no licence can be accepted here.
    fn licence_pages(&mut self, pages: &'static str);
    fn licences(&mut self, app: u32) -> Result<Vec<Licence>, CoreError>;
    /// Changes what stock Steam knows, too. Only after the click of the user on this licence, and
    /// only if its page was open.
    fn accept(
        &mut self,
        app: u32,
        id: &str,
        version: i32,
    ) -> Result<Result<(), PlayWhy>, CoreError>;
    fn launch_text(&mut self, app: u32) -> LaunchText;
    /// False as long as the gate for it is shut.
    fn can_set_launch_text(&self) -> bool;
    /// Changes what stock Steam uses, too. Only after the click of the user. `run_open`: a run of a
    /// game is not yet over. Takes any app: the caller checks that it is the one on the open page.
    fn set_launch_text(&mut self, app: u32, text: &Secret, run_open: bool) -> Result<(), PlayWhy>;
    /// Begins to read the achievements. `None` if this build cannot say.
    fn goals(&mut self, app: u32, now: Instant) -> Option<Goals>;
    /// Once in each step, until there is no `Wait` and no more to come.
    fn look(&mut self, goals: &mut Goals, now: Instant) -> Result<Look, CoreError>;
    /// `None` if this build cannot say.
    fn dlc(&mut self, app: u32) -> Result<Option<Vec<Dlc>>, CoreError>;
}

/// No `Debug`: the name belongs to a game of the user.
#[derive(Clone, PartialEq, Eq)]
pub struct Dlc {
    pub id: u32,
    pub installed: bool,
    pub name: String,
}

struct DlcCalls {
    apps: Obj,
    manager: Obj,
    count: DlcCount,
    data: DlcData,
    installed: DlcInstalled,
}

/// A method that is missing, or whose gate is shut, switches off only what needs it.
pub(crate) struct Extras {
    pages: &'static str,
    config: Config,
    stats: Option<Stats>,
    dlc: Option<DlcCalls>,
}

impl Extras {
    /// `None` if this build is not one that we have run. `config` and `stats` are what the engine
    /// returned for their slots.
    ///
    /// # Safety
    /// The objects must be null or readable and stay valid as long as the result is used. All of
    /// it, also `Goals`, may only be used on the thread that owns the core, while its user exists.
    pub unsafe fn new(
        image: &Image,
        trust: Trust,
        apps: Object,
        manager: Object,
        [config, stats]: [Obj; 2],
        gates: Gates,
    ) -> Option<Self> {
        if trust != Trust::Tested {
            return None;
        }
        let dlc = || {
            Some(DlcCalls {
                apps: apps.0,
                manager: manager.0,
                count: function(APPS[0].find(image, apps.1)?),
                data: function(APPS[1].find(image, apps.1)?),
                installed: function(MANAGER[0].find(image, manager.1)?),
            })
        };
        Some(Self {
            pages: "",
            config: Config::new(image, config, gates),
            stats: gates.read.then(|| Stats::new(image, stats)).flatten(),
            dlc: gates.read.then(dlc).flatten(),
        })
    }

    /// See `ExtraCore::licence_pages`.
    pub fn set_pages(&mut self, pages: &'static str) {
        self.pages = pages;
    }

    /// Whether the licence agreement of the app itself is no reason against an install or a start.
    pub fn licences_accepted(&self, known: &dyn Known, app: u32) -> Result<bool, CoreError> {
        Ok(licence::all_accepted(&self.licences(known, app)?))
    }

    pub fn licences(&self, known: &dyn Known, app: u32) -> Result<Vec<Licence>, CoreError> {
        licence::licences(&self.config, self.pages, known, app)
    }

    /// Changes what stock Steam knows, too. Only after the click of the user on this licence.
    pub fn accept(
        &self,
        known: &dyn Known,
        app: u32,
        id: &str,
        version: i32,
    ) -> Result<Result<(), PlayWhy>, CoreError> {
        licence::accept(&self.config, self.pages, known, app, id, version)
    }

    pub fn launch_text(&self, app: u32) -> LaunchText {
        self.config.text(app)
    }

    pub fn can_set_launch_text(&self) -> bool {
        self.config.can_set_text()
    }

    /// Changes what stock Steam uses, too. Only after the click of the user.
    pub fn set_launch_text(
        &self,
        known: &dyn Known,
        app: u32,
        text: &Secret,
        run_open: bool,
    ) -> Result<(), PlayWhy> {
        self.config.set_text(app, text, known, run_open)
    }

    /// `None` if this build cannot say.
    pub fn goals(&self, app: u32, now: Instant) -> Option<Goals> {
        self.stats.as_ref()?.start(app, now)
    }

    pub fn look(&self, goals: &mut Goals, now: Instant) -> Result<Look, CoreError> {
        match &self.stats {
            Some(stats) => stats.look(goals, now),
            None => Ok(Look::Nothing),
        }
    }

    /// `None` if this build cannot say.
    pub fn dlc(&self, app: u32) -> Result<Option<Vec<Dlc>>, CoreError> {
        let Some(calls) = self.dlc.as_ref().filter(|_| app != 0) else {
            return Ok(None);
        };
        // SAFETY: see `new`.
        let count = unsafe { (calls.count)(calls.apps, app) };
        let mut all = Vec::new();
        for index in 0..count.min(MAX_DLC) {
            all.extend(calls.read(app, index)?);
        }
        Ok(Some(all))
    }
}

impl DlcCalls {
    fn read(&self, app: u32, index: i32) -> Result<Option<Dlc>, CoreError> {
        let mut id = Buffer::<u32>::new(1);
        // Whether it can be bought, as far as we know. It is not shown.
        let mut available = Buffer::<u8>::new(1);
        let mut name = Buffer::<u8>::new(NAME_BUFFER);
        // SAFETY: see `Extras::new`. The same holds for the call below.
        let there = unsafe {
            (self.data)(
                self.apps,
                app,
                index,
                id.as_mut_ptr(),
                available.as_mut_ptr(),
                name.as_mut_ptr(),
                NAME_BUFFER as i32,
            )
        } != 0;
        available.checked()?;
        let (id, name) = (id.checked()?[0], name.checked()?);
        if !there || id == 0 {
            return Ok(None);
        }
        let len = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        Ok(Some(Dlc {
            id,
            // SAFETY: as above.
            installed: unsafe { (self.installed)(self.manager, app, id) } != 0,
            name: cut(&clean(&name[..len], false), MAX_NAME).to_owned(),
        }))
    }
}

#[cfg(test)]
pub(crate) mod tests;
