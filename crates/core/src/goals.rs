//! The achievements of a game. They are only read (docs/phase5/SPEC.md, 10.3).

use crate::config::{copied, cut};
use crate::content::{of, Method};
use crate::library::Buffer;
use crate::pe::Image;
use crate::real::{function, Obj};
use crate::social::clean;
use crate::CoreError;
use std::ffi::{c_char, CStr, CString};
use std::time::{Duration, Instant};

/// Slot of the engine. Read out of the DLL of the tested build: its getter returns the field +58h,
/// into which the constructor puts an object of the class below.
pub(crate) const GET_STATS_IFACE: usize = 21;
pub(crate) const STATS_CLASS: &str = "IClientUserStatsMap";

// Nothing that changes an achievement is ever looked up.
pub(crate) const METHODS: [Method; 5] = [
    of("RequestCurrentStats", 0x2770_122A, 0x2A38_D2EF),
    of("GetNumAchievements", 0xBA52_364A, 0xBD1A_3A0C),
    of("GetAchievementName", 0x1447_DBA8, 0x1710_1E6B),
    of("GetAchievement", 0x26BA_179F, 0x298B_7587),
    of("GetAchievementDisplayAttribute", 0xB46E_22BB, 0xB74D_48DB),
];

type Request = unsafe extern "system" fn(Obj, u32, u32) -> u8;
type Number = unsafe extern "system" fn(Obj, u32) -> i32;
type Name = unsafe extern "system" fn(Obj, u32, i32) -> *const c_char;
type Got = unsafe extern "system" fn(Obj, u32, *const c_char, *mut u8, *mut u32) -> u8;
type Attribute =
    unsafe extern "system" fn(Obj, u32, *const c_char, *const c_char, u8) -> *const c_char;

/// What Valve's window sends. Its meaning is unknown.
const REQUEST: u32 = 3;
const PATIENCE: Duration = Duration::from_secs(10);
const MAX_GOALS: i32 = 1000;
/// For one look. Each needs up to five calls.
pub(crate) const AT_ONCE: i32 = 50;
/// Longer than any name that is known. One that does not fit is not used.
const MAX_ID: usize = 256;
const MAX_NAME: usize = 128;
const MAX_TEXT: usize = 255;

/// No `Debug`: it tells what the user has done.
#[derive(Clone, PartialEq, Eq)]
pub struct Goal {
    pub achieved: bool,
    /// If it is not achieved either, name and text are empty.
    pub hidden: bool,
    /// Seconds since 1970, or 0.
    pub time: u32,
    pub name: String,
    pub text: String,
}

pub enum Look {
    Wait,
    /// The next ones, in the order of the core.
    Some {
        goals: Vec<Goal>,
        last: bool,
    },
    /// There are none, or the core did not answer.
    Nothing,
}

/// One walk through the achievements of a game.
pub struct Goals {
    app: u32,
    since: Instant,
    number: Option<i32>,
    pub(crate) next: i32,
}

impl Goals {
    pub(crate) fn new(app: u32, now: Instant) -> Self {
        Self {
            app,
            since: now,
            number: None,
            next: 0,
        }
    }

    fn wait(&self, now: Instant) -> Look {
        let late = now.saturating_duration_since(self.since) >= PATIENCE;
        if late {
            Look::Nothing
        } else {
            Look::Wait
        }
    }
}

pub(crate) struct Stats {
    this: Obj,
    request: Request,
    number: Number,
    name: Name,
    got: Got,
    attribute: Attribute,
}

impl Stats {
    /// # Safety
    /// As for `Extras::new`.
    pub unsafe fn new(image: &Image, this: Obj) -> Option<Self> {
        let methods = image.methods_of(this, STATS_CLASS);
        let find = |n: usize| METHODS[n].find(image, &methods);
        Some(Self {
            this,
            request: function(find(0)?),
            number: function(find(1)?),
            name: function(find(2)?),
            got: function(find(3)?),
            attribute: function(find(4)?),
        })
    }

    /// Asks the core for the achievements of this game.
    pub fn start(&self, app: u32, now: Instant) -> Option<Goals> {
        if app == 0 {
            return None;
        }
        // What it returns is no proof.
        // SAFETY: see `Extras::new`. The same holds for all calls below.
        unsafe { (self.request)(self.this, app, REQUEST) };
        Some(Goals::new(app, now))
    }

    /// Once in each step, until there is no `Wait` and no more to come.
    pub fn look(&self, goals: &mut Goals, now: Instant) -> Result<Look, CoreError> {
        let number = match goals.number {
            Some(number) => number,
            None => {
                // SAFETY: as above.
                let number = unsafe { (self.number)(self.this, goals.app) };
                if number <= 0 {
                    return Ok(goals.wait(now));
                }
                *goals.number.insert(number.min(MAX_GOALS))
            }
        };
        let end = number.min(goals.next + AT_ONCE);
        let mut found = Vec::new();
        for index in goals.next..end {
            found.extend(self.goal(goals.app, index)?);
        }
        // The number can be there before the core knows the rest.
        if goals.next == 0 && found.is_empty() {
            return Ok(goals.wait(now));
        }
        goals.next = end;
        Ok(Look::Some {
            goals: found,
            last: end == number,
        })
    }

    /// `None` also if the core does not say whether it is achieved: then it must not look as if it
    /// were not.
    fn goal(&self, app: u32, index: i32) -> Result<Option<Goal>, CoreError> {
        // SAFETY: as above. Every text is copied before the next call.
        let id = unsafe { copied((self.name)(self.this, app, index), MAX_ID) };
        let id = id.filter(|id| (1..MAX_ID).contains(&id.as_bytes().len()));
        let Some(id) = id.and_then(|id| CString::new(id.as_bytes()).ok()) else {
            return Ok(None);
        };
        let mut achieved = Buffer::<u8>::new(1);
        let mut time = Buffer::<u32>::new(1);
        // SAFETY: as above.
        let known = unsafe {
            (self.got)(
                self.this,
                app,
                id.as_ptr(),
                achieved.as_mut_ptr(),
                time.as_mut_ptr(),
            )
        } != 0;
        let (achieved, time) = (achieved.checked()?[0], time.checked()?[0]);
        if !known {
            return Ok(None);
        }
        let achieved = achieved != 0;
        let attribute = |key: &CStr, max: usize| {
            // SAFETY: as above. A text may be four times as long before it is cut.
            let text = unsafe {
                copied(
                    (self.attribute)(self.this, app, id.as_ptr(), key.as_ptr(), 0),
                    max * 4,
                )
            }?;
            Some(cut(&clean(text.as_bytes(), false), max).to_owned())
        };
        // If this is unknown, the text could tell the user what he does not want to know yet.
        let hidden = !matches!(attribute(c"hidden", 8).as_deref(), Some("" | "0"));
        let mut goal = Goal {
            achieved,
            hidden,
            time: if achieved { time } else { 0 },
            name: String::new(),
            text: String::new(),
        };
        if achieved || !hidden {
            goal.name = attribute(c"name", MAX_NAME).unwrap_or_default();
            goal.text = attribute(c"desc", MAX_TEXT).unwrap_or_default();
        }
        Ok(Some(goal))
    }
}
