//! The two settings of a game that hushwisp reads, and may change, in the store that it shares with
//! stock Steam (docs/phase5/SPEC.md, sections 10.1 and 10.2).
//!
//! No function takes a key. Each builds its own, and none removes one.

use crate::content::{of, Method};
use crate::extras::Gates;
use crate::licence::LicenceId;
use crate::pe::Image;
use crate::play::{Known, PlayWhy};
use crate::real::{function, Obj};
use crate::social::clean;
use hushwisp_ipc::Secret;
use std::ffi::{c_char, CString};

/// Opens after R-1 and G-10 of the live tests. Until then the launch text is only read.
pub(crate) const PROVEN_TEXT: bool = false;

/// Slot of the engine. Read out of the DLL of the tested build: its getter returns the field +98h,
/// into which the constructor puts an object of the class below.
pub(crate) const GET_CONFIG_IFACE: usize = 44;
pub(crate) const CONFIG_CLASS: &str = "IClientConfigStoreMap";

// Nothing else of this interface is ever looked up. The forms of the two setters were read twice,
// with two disassemblers.
pub(crate) const METHODS: [Method; 4] = [
    of("GetInt", 0xFED4_66A8, 0x0244_078C),
    of("SetInt", 0x9DA5_8962, 0xA11D_4967),
    of("GetString", 0x51D8_6408, 0x5548_C1EF),
    of("SetString", 0xB94B_F8CA, 0xBCC4_75D2),
];

pub(crate) type GetInt = unsafe extern "system" fn(Obj, i32, *const c_char, i32) -> i32;
pub(crate) type SetInt = unsafe extern "system" fn(Obj, i32, *const c_char, i32) -> u8;
pub(crate) type GetString =
    unsafe extern "system" fn(Obj, i32, *const c_char, *const c_char) -> *const c_char;
pub(crate) type SetString = unsafe extern "system" fn(Obj, i32, *const c_char, *const c_char) -> u8;

/// Never written, by nobody. No `LicenceId` has this form.
const NEVER_SET: &str = "hushwisp-never-set";
/// What belongs to this user on this PC.
const STORE: i32 = 3;
pub(crate) const MAX_TEXT: usize = 1024;

/// Options that the user has written for a game. They can hold a password.
#[derive(Debug, PartialEq)]
pub enum LaunchText {
    Unknown,
    Known(Secret),
    /// Too long or too strange to be changed here. It may be cut off.
    OnlyShown(Secret),
}

/// A setter is only there if its gate is open.
pub(crate) struct Config {
    this: Obj,
    get_int: Option<GetInt>,
    set_int: Option<SetInt>,
    get_string: Option<GetString>,
    set_string: Option<SetString>,
}

impl Config {
    /// # Safety
    /// As for `Extras::new`.
    pub unsafe fn new(image: &Image, this: Obj, gates: Gates) -> Self {
        let methods = image.methods_of(this, CONFIG_CLASS);
        let find = |n: usize, open: bool| {
            let open = open && gates.read;
            open.then(|| METHODS[n].find(image, &methods)).flatten()
        };
        Self {
            this,
            get_int: find(0, true).map(|a| function(a)),
            set_int: find(1, gates.accept).map(|a| function(a)),
            get_string: find(2, true).map(|a| function(a)),
            set_string: find(3, gates.text).map(|a| function(a)),
        }
    }

    /// The store of the mock, so that it has the same checks in front of it. No gate counts there.
    ///
    /// # Safety
    /// The methods must be those of `this`, which has to stay valid as long as the result is used.
    pub unsafe fn of_mock(
        this: Obj,
        (get_int, set_int): (GetInt, SetInt),
        (get_string, set_string): (GetString, SetString),
    ) -> Self {
        Self {
            this,
            get_int: Some(get_int),
            set_int: Some(set_int),
            get_string: Some(get_string),
            set_string: Some(set_string),
        }
    }

    /// Whether `set_text` can work at all.
    pub fn can_set_text(&self) -> bool {
        self.set_string.is_some()
    }

    /// Whether `accept` can work at all.
    pub fn can_accept(&self) -> bool {
        self.get_int.is_some() && self.set_int.is_some()
    }

    /// The accepted version, -1 if there is none. Without an id: whether the licence of the older
    /// kind was shown, which is a number above 0. `None` if the core did not answer.
    pub fn accepted(&self, app: u32, id: Option<&LicenceId>) -> Option<i32> {
        let name = id.map_or("ViewedLaunchEULA", LicenceId::as_str);
        let number = self.number(app, name)?;
        // The core also says 0 if the call fails. So a 0 counts only if the core can say -1, and
        // then says 0 again.
        let sure = || self.number(app, NEVER_SET) == Some(-1) && self.number(app, name) == Some(0);
        (number != 0 || sure()).then_some(number)
    }

    fn number(&self, app: u32, name: &str) -> Option<i32> {
        let key = key(app, name)?;
        // SAFETY: see `Extras::new`. The same holds for all calls below.
        Some(unsafe { self.get_int?(self.this, STORE, key.as_ptr(), -1) })
    }

    /// Only for `licence::accept`, which makes the checks. True once the core says the same.
    pub fn accept(&self, app: u32, id: &LicenceId, version: i32) -> bool {
        let (Some(set), true, Some(key)) = (self.set_int, self.can_accept(), key(app, id.as_str()))
        else {
            return false;
        };
        // What it returns is no proof.
        // SAFETY: as above.
        unsafe { set(self.this, STORE, key.as_ptr(), version) };
        self.accepted(app, Some(id)) == Some(version)
    }

    pub fn text(&self, app: u32) -> LaunchText {
        let (Some(get), Some(key)) = (self.get_string, text_key(app)) else {
            return LaunchText::Unknown;
        };
        // SAFETY: as above. The text is copied before the core is asked anything else.
        let text = unsafe {
            copied(
                get(self.this, STORE, key.as_ptr(), c"".as_ptr()),
                MAX_TEXT + 1,
            )
        };
        let Some(text) = text else {
            return LaunchText::Unknown;
        };
        if may_be_written(&text) {
            return LaunchText::Known(text);
        }
        let shown = clean(text.as_bytes(), false);
        LaunchText::OnlyShown(Secret::from_vec(cut(&shown, MAX_TEXT).as_bytes().to_vec()))
    }

    /// Writes the text for stock Steam too. `run_open`: a start of a game is not yet over.
    pub fn set_text(
        &self,
        app: u32,
        text: &Secret,
        known: &dyn Known,
        run_open: bool,
    ) -> Result<(), PlayWhy> {
        let (Some(set), Some(key)) = (self.set_string, text_key(app)) else {
            return Err(PlayWhy::Unsupported);
        };
        if !known.signed_in() {
            return Err(PlayWhy::SignedOut);
        }
        if run_open {
            return Err(PlayWhy::Busy);
        }
        // Also if the number is unknown.
        if known.games() != Some(0) {
            return Err(PlayWhy::GameRuns);
        }
        if !may_be_written(text) {
            return Err(PlayWhy::Failed);
        }
        match self.text(app) {
            LaunchText::Known(now) if now == *text => return Ok(()),
            LaunchText::Known(_) => {}
            LaunchText::Unknown | LaunchText::OnlyShown(_) => return Err(PlayWhy::Unsupported),
        }
        let mut ended = Secret::with_capacity(text.as_bytes().len() + 1);
        ended.push(text.as_bytes());
        ended.push(b"\0");
        // SAFETY: as above. A text that may be written has no zero in it.
        unsafe {
            set(
                self.this,
                STORE,
                key.as_ptr(),
                ended.as_bytes().as_ptr().cast(),
            )
        };
        match self.text(app) {
            LaunchText::Known(now) if now == *text => Ok(()),
            _ => Err(PlayWhy::Failed),
        }
    }
}

fn text_key(app: u32) -> Option<CString> {
    key(app, "LaunchOptions")
}

fn key(app: u32, name: &str) -> Option<CString> {
    if app == 0 {
        return None;
    }
    CString::new(format!("Software\\Valve\\Steam\\Apps\\{app}\\{name}")).ok()
}

/// Short enough, and nothing in it that the user would not see.
fn may_be_written(text: &Secret) -> bool {
    text.as_bytes().len() <= MAX_TEXT && clean(text.as_bytes(), false) == *text && is_utf8(text)
}

/// `clean` keeps a replacement character, so it alone does not show that a text was broken.
fn is_utf8(text: &Secret) -> bool {
    std::str::from_utf8(text.as_bytes()).is_ok()
}

/// At most `max` bytes of what `clean` has returned.
pub(crate) fn cut(text: &Secret, max: usize) -> &str {
    let text = std::str::from_utf8(text.as_bytes()).unwrap_or_default();
    &text[..text.floor_char_boundary(max)]
}

/// At most `max` bytes of a text of the core. `None` for a null.
///
/// # Safety
/// `text` must be null or a C string.
pub(crate) unsafe fn copied(text: *const c_char, max: usize) -> Option<Secret> {
    if text.is_null() {
        return None;
    }
    let text = text.cast::<u8>();
    let len = (0..max).position(|i| *text.add(i) == 0).unwrap_or(max);
    let mut copy = Secret::with_capacity(len);
    copy.push(std::slice::from_raw_parts(text, len));
    Some(copy)
}
