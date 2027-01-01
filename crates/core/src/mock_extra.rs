//! What the page of a game shows with the mock: licences, launch options, achievements and DLC.
//!
//! Licences and launch options have the real checks in front of a made-up store.

use crate::config::{Config, LaunchText};
use crate::extras::{Dlc, ExtraCore};
use crate::goals::{Goal, Goals, Look, AT_ONCE};
use crate::licence::{self, Licence};
use crate::mock::hang;
use crate::mock_play::Journal;
use crate::play::{Known, PlayWhy};
use crate::real::Obj;
use crate::CoreError;
use hushwisp_ipc::Secret;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::rc::Rc;
use std::time::Instant;

pub(crate) const MAX_GOALS: u32 = 1000;
pub(crate) const MAX_DLC: u32 = 512;

struct Store {
    numbers: HashMap<CString, i32>,
    texts: HashMap<CString, CString>,
    /// What `GetString` returns when there is nothing.
    nothing: CString,
    journal: Journal,
    /// A setter never returns.
    hangs: bool,
}

pub(crate) struct MockExtra {
    /// `config` points to it.
    _store: Rc<RefCell<Store>>,
    config: Config,
    pages: &'static str,
    goals: u32,
    dlc: u32,
}

impl MockExtra {
    pub fn new(goals: u32, dlc: u32, hangs: bool, journal: Journal) -> Self {
        let store = Rc::new(RefCell::new(Store {
            numbers: HashMap::new(),
            texts: HashMap::new(),
            nothing: CString::default(),
            journal,
            hangs,
        }));
        let this = Rc::as_ptr(&store).cast_mut().cast();
        Self {
            // SAFETY: the functions below are made for this store, which lives as long as `config`.
            config: unsafe { Config::of_mock(this, (get_int, set_int), (get_string, set_string)) },
            _store: store,
            pages: "",
            goals,
            dlc,
        }
    }

    pub fn pages(&self) -> &'static str {
        self.pages
    }

    /// Everything of this belongs to a game of the mock. `known` is the rest of the mock.
    pub fn with<'a>(&'a mut self, known: &'a dyn Known) -> Pages<'a> {
        Pages { extra: self, known }
    }
}

/// `app` and the last part of a key.
fn parts(key: &CStr) -> (u32, &str) {
    let mut parts = key.to_str().unwrap_or_default().rsplit('\\');
    let name = parts.next().unwrap_or_default();
    let app = parts.next().and_then(|app| app.parse().ok());
    (app.unwrap_or(0), name)
}

/// # Safety
/// `this` must come from `MockExtra::new`, and `key` must be a C string.
unsafe fn store<'a>(this: Obj, key: *const c_char) -> (&'a RefCell<Store>, &'a CStr) {
    (&*this.cast::<RefCell<Store>>(), CStr::from_ptr(key))
}

extern "system" fn get_int(this: Obj, _: i32, key: *const c_char, or: i32) -> i32 {
    // SAFETY: only `Config` calls this, with the store from `new`. The same holds below.
    let (store, key) = unsafe { store(this, key) };
    store.borrow().numbers.get(key).copied().unwrap_or(or)
}

extern "system" fn set_int(this: Obj, _: i32, key: *const c_char, value: i32) -> u8 {
    // SAFETY: as above.
    let (store, key) = unsafe { store(this, key) };
    let mut store = store.borrow_mut();
    store.journal.order("SetInt", parts(key).0, "");
    if store.hangs {
        hang();
    }
    store.numbers.insert(key.to_owned(), value);
    1
}

extern "system" fn get_string(
    this: Obj,
    _: i32,
    key: *const c_char,
    _: *const c_char,
) -> *const c_char {
    // SAFETY: as above.
    let (store, key) = unsafe { store(this, key) };
    let store = store.borrow();
    store.texts.get(key).unwrap_or(&store.nothing).as_ptr()
}

extern "system" fn set_string(this: Obj, _: i32, key: *const c_char, text: *const c_char) -> u8 {
    // SAFETY: as above, and `text` is a C string as well.
    let ((store, key), text) = unsafe { (store(this, key), CStr::from_ptr(text)) };
    let mut store = store.borrow_mut();
    store.journal.order("SetString", parts(key).0, "");
    if store.hangs {
        hang();
    }
    store.texts.insert(key.to_owned(), text.to_owned());
    1
}

/// The calls for the host.
pub(crate) struct Pages<'a> {
    extra: &'a mut MockExtra,
    known: &'a dyn Known,
}

impl ExtraCore for Pages<'_> {
    fn licence_pages(&mut self, pages: &'static str) {
        self.extra.pages = pages;
    }

    fn licences(&mut self, app: u32) -> Result<Vec<Licence>, CoreError> {
        licence::licences(&self.extra.config, self.extra.pages, self.known, app)
    }

    fn accept(
        &mut self,
        app: u32,
        id: &str,
        version: i32,
    ) -> Result<Result<(), PlayWhy>, CoreError> {
        let MockExtra { config, pages, .. } = &*self.extra;
        licence::accept(config, pages, self.known, app, id, version)
    }

    fn launch_text(&mut self, app: u32) -> LaunchText {
        self.extra.config.text(app)
    }

    fn can_set_launch_text(&self) -> bool {
        self.extra.config.can_set_text()
    }
    fn set_launch_text(&mut self, app: u32, text: &Secret, run_open: bool) -> Result<(), PlayWhy> {
        self.extra.config.set_text(app, text, self.known, run_open)
    }

    fn goals(&mut self, app: u32, now: Instant) -> Option<Goals> {
        (app != 0).then(|| Goals::new(app, now))
    }

    fn look(&mut self, goals: &mut Goals, _now: Instant) -> Result<Look, CoreError> {
        let number = self.extra.goals as i32;
        if number == 0 {
            return Ok(Look::Nothing);
        }
        let end = number.min(goals.next + AT_ONCE);
        let some = (goals.next..end).map(goal).collect();
        goals.next = end;
        Ok(Look::Some {
            goals: some,
            last: end == number,
        })
    }

    fn dlc(&mut self, app: u32) -> Result<Option<Vec<Dlc>>, CoreError> {
        let dlc = |n: u32| Dlc {
            id: app + 1 + n,
            installed: n.is_multiple_of(2),
            name: format!("Sample Addition {n}"),
        };
        Ok(Some((0..self.extra.dlc).map(dlc).collect()))
    }
}

/// Every second one is achieved, and every fifth one is hidden.
fn goal(n: i32) -> Goal {
    let (achieved, hidden) = (n % 2 == 0, n % 5 == 4);
    let shown = achieved || !hidden;
    let text = |text: String| if shown { text } else { String::new() };
    Goal {
        achieved,
        hidden,
        time: if achieved {
            1_700_000_000 + n as u32
        } else {
            0
        },
        name: text(format!("Sample Goal {n}")),
        text: text(format!("Do it {n} times")),
    }
}
