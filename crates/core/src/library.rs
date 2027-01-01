//! Reads the list of games from the core.
//!
//! Only reads. The names below are the only ones that are ever looked up, and a method that this
//! build does not have makes one value unknown, or the whole library unavailable.

use crate::content::{row_flags, STATE_INSTALLED};
use crate::pe::Image;
use crate::real::{function, Obj};
use crate::{AppRead, CoreError};
use hushwisp_ipc::{art_path_ok, Kind, Row, MINUTES_KNOWN, PLAYED_KNOWN};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, CStr};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NOT_SUPPORTED};

// Methods of IClientUser. The class is checked by the caller.
pub(crate) const USER_METHODS: [&str; 3] = [
    "GetSubscribedApps",
    "BGetAppMinutesPlayed",
    "GetAppLastPlayedTime",
];
type GetSubscribedApps = unsafe extern "system" fn(Obj, *mut u32, u32, u8) -> u32;
type GetMinutesPlayed = unsafe extern "system" fn(Obj, u32, *mut u32, *mut u32) -> u8;
type GetLastPlayed = unsafe extern "system" fn(Obj, u32) -> u32;

pub(crate) const APPS_CLASS: &str = "IClientAppsMap";
pub(crate) const APPS_METHODS: [&str; 1] = ["GetAppData"];
type GetAppData = unsafe extern "system" fn(Obj, u32, *const c_char, *mut u8, i32) -> i32;

pub(crate) const MANAGER_CLASS: &str = "IClientAppManagerMap";
pub(crate) const MANAGER_METHODS: [&str; 2] = ["GetAppInstallState", "GetInstalledApps"];
type GetInstallState = unsafe extern "system" fn(Obj, u32) -> u32;
type GetInstalledApps = unsafe extern "system" fn(Obj, *mut u32, u32) -> u32;

const NAME: &CStr = c"common/name";
const TYPE: &CStr = c"common/type";
const ART: &CStr = c"common/library_assets_full/library_capsule/image/english";
const ART_TIME: &CStr = c"common/store_asset_mtime";

const LICENCE_KEYS: [&CStr; 20] = [
    c"common/eulas/0/id",
    c"common/eulas/0/url",
    c"common/eulas/1/id",
    c"common/eulas/1/url",
    c"common/eulas/2/id",
    c"common/eulas/2/url",
    c"common/eulas/3/id",
    c"common/eulas/3/url",
    c"common/eulas/4/id",
    c"common/eulas/4/url",
    c"common/eulas/5/id",
    c"common/eulas/5/url",
    c"common/eulas/6/id",
    c"common/eulas/6/url",
    c"common/eulas/7/id",
    c"common/eulas/7/url",
    c"common/eulas/8/id",
    c"common/eulas/8/url",
    c"common/eulas/9/id",
    c"common/eulas/9/url",
];

/// The numbers of the DLC, with commas between them.
const DLC: &CStr = c"extended/listofdlc";
const INSTALL_DIR: &CStr = c"config/installdir";
/// An app that the core uninstalls when this one is installed or updated.
const REPLACES: &CStr = c"config/replaceinstalledappid";

/// Sizes that we tell the core.
const MAX_TEXT: usize = 512;
const MAX_DLC_TEXT: usize = 65_536;
const MAX_IDS: usize = 65_536;
/// What we really allocate behind them, in bytes.
const SPARE: usize = 4096;

pub(crate) trait Cell: Copy + PartialEq {
    const ZERO: Self;
    /// Unlikely to be written by accident.
    const PATTERN: Self;
}
impl Cell for u8 {
    const ZERO: u8 = 0;
    const PATTERN: u8 = 0xA5;
}
impl Cell for u32 {
    const ZERO: u32 = 0;
    const PATTERN: u32 = 0xA5A5_A5A5;
}
impl Cell for u64 {
    const ZERO: u64 = 0;
    const PATTERN: u64 = 0xA5A5_A5A5_A5A5_A5A5;
}

/// Memory for the core to write to. It is larger than we say, with a pattern in the extra part.
/// If a method changed its parameters and writes too much, we notice instead of being damaged.
pub(crate) struct Buffer<T> {
    cells: Vec<T>,
    announced: usize,
}

impl<T: Cell> Buffer<T> {
    pub fn new(announced: usize) -> Self {
        let mut cells = vec![T::ZERO; announced];
        cells.resize(announced + SPARE / size_of::<T>(), T::PATTERN);
        Self { cells, announced }
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.cells.as_mut_ptr()
    }

    /// The announced part.
    pub fn checked(&self) -> Result<&[T], CoreError> {
        let (announced, spare) = self.cells.split_at(self.announced);
        if spare.iter().any(|c| *c != T::PATTERN) {
            return Err(CoreError::Os {
                op: "overrun",
                code: ERROR_BUFFER_OVERFLOW,
            });
        }
        Ok(announced)
    }
}

/// An interface object of the core and one method of it.
struct Method<F> {
    this: Obj,
    call: F,
}

pub(crate) struct Library {
    subscribed: Option<Method<GetSubscribedApps>>,
    minutes: Option<Method<GetMinutesPlayed>>,
    last_played: Option<Method<GetLastPlayed>>,
    data: Option<Method<GetAppData>>,
    install_state: Option<Method<GetInstallState>>,
    installed: Option<Method<GetInstalledApps>>,
}

impl Library {
    /// The methods are those of the object before them. `apps` may be anything that the engine
    /// returned for its slot.
    ///
    /// # Safety
    /// The objects must be null or readable, and stay valid as long as the result is used.
    pub unsafe fn new(
        image: &Image,
        user: Obj,
        user_methods: &HashMap<String, usize>,
        apps: Obj,
        manager: Obj,
        manager_methods: &HashMap<String, usize>,
    ) -> Self {
        let apps_methods = image.methods_of(apps, APPS_CLASS);
        let [subscribed, minutes, last_played] =
            USER_METHODS.map(|name| user_methods.get(name).copied());
        let [data] = APPS_METHODS.map(|name| apps_methods.get(name).copied());
        let [install_state, installed] =
            MANAGER_METHODS.map(|name| manager_methods.get(name).copied());
        Self {
            subscribed: method(user, subscribed),
            minutes: method(user, minutes),
            last_played: method(user, last_played),
            data: method(apps, data),
            install_state: method(manager, install_state),
            installed: method(manager, installed),
        }
    }

    /// The apps of the account, then the installed ones that it does not own, for example those
    /// of a family member. Empty as long as the core does not know the account's own apps.
    ///
    /// # Safety
    /// On the thread that owns the core, while its user exists.
    pub unsafe fn owned(&self, out: &mut Vec<u32>) -> Result<(), CoreError> {
        out.clear();
        if self.data.is_none() {
            return Err(unavailable());
        }
        out.append(&mut self.subscribed()?);
        if !out.is_empty() {
            let known: HashSet<u32> = out.iter().copied().collect();
            let mut installed = self.installed()?;
            // The state has the last word, so a list that we misread adds nothing.
            installed.retain(|&id| !known.contains(&id) && self.is_installed(id));
            installed.sort_unstable();
            installed.dedup();
            installed.truncate(MAX_IDS - out.len());
            out.append(&mut installed);
        }
        Ok(())
    }

    /// The apps of the account.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn subscribed(&self) -> Result<Vec<u32>, CoreError> {
        let m = self.subscribed.as_ref().ok_or(unavailable())?;
        let mut ids = Buffer::<u32>::new(MAX_IDS);
        let count = (m.call)(m.this, ids.as_mut_ptr(), MAX_IDS as u32, 0);
        let count = (count as usize).min(MAX_IDS);
        Ok(ids.checked()?[..count].to_vec())
    }

    /// What the core lists as installed. Empty if this build cannot say.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn installed(&self) -> Result<Vec<u32>, CoreError> {
        let Some(m) = &self.installed else {
            return Ok(Vec::new());
        };
        let mut ids = Buffer::<u32>::new(MAX_IDS);
        let count = (m.call)(m.this, ids.as_mut_ptr(), MAX_IDS as u32);
        let count = (count as usize).min(MAX_IDS);
        Ok(ids.checked()?[..count].to_vec())
    }

    /// # Safety
    /// As for `owned`.
    pub unsafe fn is_installed(&self, id: u32) -> bool {
        self.install_state(id)
            .is_some_and(|state| state & STATE_INSTALLED != 0)
    }

    /// # Safety
    /// As for `owned`.
    pub unsafe fn read_app(
        &self,
        id: u32,
        with: &mut dyn FnMut(&Row),
    ) -> Result<AppRead, CoreError> {
        let name = clean(&self.text(id, NAME)?);
        let kind = self.text(id, TYPE)?;
        if kind.is_empty() {
            // Nothing to go by. A name alone does not tell a game from a soundtrack.
            return Ok(AppRead::NoInfo);
        }
        let Some(kind) = listed_kind(&kind) else {
            return Ok(AppRead::Skipped);
        };
        let art = self.text(id, ART)?;
        let art_time = self.text(id, ART_TIME)?;

        let mut flags = 0;
        if let Some(state) = self.install_state(id) {
            flags |= row_flags(state);
        }
        let minutes = self.minutes(id)?;
        if minutes.is_some() {
            flags |= MINUTES_KNOWN;
        }
        let last_played = self.last_played(id);
        if last_played.is_some() {
            flags |= PLAYED_KNOWN;
        }
        with(&Row {
            id,
            kind,
            flags,
            minutes: minutes.unwrap_or(0),
            last_played: last_played.unwrap_or(0),
            art_time: art_time.parse().unwrap_or(0),
            name: &name,
            art: if art_path_ok(&art) { &art } else { "" },
        });
        Ok(AppRead::Listed)
    }

    /// Empty if the core does not know it, or if this build cannot say.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn name(&self, id: u32) -> Result<String, CoreError> {
        match self.data {
            Some(_) => Ok(clean(&self.text(id, NAME)?)),
            None => Ok(String::new()),
        }
    }

    /// One entry of the app data. All zero if the core does not have it.
    unsafe fn entry(&self, id: u32, key: &CStr, size: usize) -> Result<Buffer<u8>, CoreError> {
        let m = self.data.as_ref().ok_or(unavailable())?;
        let mut text = Buffer::<u8>::new(size);
        // The returned number is not used: what it counts was never confirmed. The buffer is
        // zeroed, so the text ends at the first zero or at the end.
        let _ = (m.call)(m.this, id, key.as_ptr(), text.as_mut_ptr(), size as i32);
        text.checked()?;
        Ok(text)
    }

    unsafe fn text(&self, id: u32, key: &CStr) -> Result<String, CoreError> {
        let text = self.entry(id, key, MAX_TEXT)?;
        let text = text.checked()?;
        let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Ok(String::from_utf8_lossy(&text[..len]).into_owned())
    }

    /// One entry of the app data as it is. Empty if the core does not know it, or if this build
    /// cannot say.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn raw(&self, id: u32, key: &CStr) -> Result<String, CoreError> {
        let text = match self.data {
            Some(_) => self.text(id, key)?,
            None => String::new(),
        };
        // The rest may be missing, or a byte was no UTF-8. Then it names another folder than the one
        // that the core uses. No rule takes a path like ".." for a good one.
        let wrong = text.len() >= MAX_TEXT - 1 || text.contains(char::REPLACEMENT_CHARACTER);
        let wrong = wrong && key.to_bytes().starts_with(b"ufs/");
        Ok(if wrong { "..".to_owned() } else { text })
    }

    /// `None` if this build cannot say.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn last_played(&self, id: u32) -> Option<u32> {
        let m = self.last_played.as_ref()?;
        Some((m.call)(m.this, id))
    }

    unsafe fn minutes(&self, id: u32) -> Result<Option<u32>, CoreError> {
        let Some(m) = &self.minutes else {
            return Ok(None);
        };
        let mut total = Buffer::<u32>::new(1);
        let mut recent = Buffer::<u32>::new(1);
        let known = (m.call)(m.this, id, total.as_mut_ptr(), recent.as_mut_ptr()) != 0;
        recent.checked()?;
        let total = total.checked()?[0];
        Ok(known.then_some(total))
    }

    /// # Safety
    /// As for `owned`.
    pub unsafe fn install_state(&self, id: u32) -> Option<u32> {
        let m = self.install_state.as_ref()?;
        Some((m.call)(m.this, id))
    }

    /// Whether the core knows what kind of app this is.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn type_known(&self, id: u32) -> Result<bool, CoreError> {
        Ok(self.data.is_some() && !self.text(id, TYPE)?.is_empty())
    }

    /// Whether the app has a licence agreement. Also true if this build cannot say.
    ///
    /// The numbers of the list do not have to start at 0, so all possible ones are tried. Both
    /// keys, because we do not know that every entry has both.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn has_licence(&self, id: u32) -> Result<bool, CoreError> {
        if self.data.is_none() {
            return Ok(true);
        }
        for key in LICENCE_KEYS {
            // Any byte counts, not only what would make a text.
            let entry = self.entry(id, key, MAX_TEXT)?;
            if entry.checked()?.iter().any(|&b| b != 0) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The DLC of an app. `None` if this build cannot say, or not in a form that we know.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn dlc(&self, id: u32) -> Result<Option<Vec<u32>>, CoreError> {
        if self.data.is_none() {
            return Ok(None);
        }
        let text = self.entry(id, DLC, MAX_DLC_TEXT)?;
        let text = text.checked()?;
        // Without a zero near the end the list may have been cut off.
        let end = text[..MAX_DLC_TEXT - 1].iter().position(|&c| c == 0);
        let text = end.and_then(|end| std::str::from_utf8(&text[..end]).ok());
        Ok(text.and_then(|text| {
            let ids = text.split(',').map(str::trim).filter(|id| !id.is_empty());
            ids.map(|id| id.parse().ok()).collect()
        }))
    }

    /// Whether a DLC that the account owns has a licence agreement. Also true if it cannot be
    /// found out. If the app is not one of the account's own, all its DLC count.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn dlc_has_licence(&self, id: u32) -> Result<bool, CoreError> {
        let Some(dlc) = self.dlc(id)? else {
            return Ok(true);
        };
        if dlc.is_empty() {
            return Ok(false);
        }
        if self.subscribed.is_none() {
            return Ok(true);
        }
        let owned = self.subscribed()?;
        let all = !owned.contains(&id);
        for dlc in dlc {
            let comes = all || owned.contains(&dlc);
            if comes && (!self.type_known(dlc)? || self.has_licence(dlc)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The name of the folder that an install would get. Empty if unknown.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn folder_name(&self, id: u32) -> Result<String, CoreError> {
        match self.data {
            Some(_) => self.text(id, INSTALL_DIR),
            None => Ok(String::new()),
        }
    }

    /// Whether the core uninstalls another app when this one is installed or updated. Also true if
    /// this build cannot say.
    ///
    /// # Safety
    /// As for `owned`.
    pub unsafe fn replaces(&self, id: u32) -> Result<bool, CoreError> {
        Ok(self.data.is_none() || !matches!(self.text(id, REPLACES)?.as_str(), "" | "0"))
    }

    /// The name, the type and the art path as the core has them, for the live tests.
    ///
    /// # Safety
    /// As for `owned`.
    #[cfg(feature = "attended")]
    pub unsafe fn raw_texts(&self, id: u32) -> Result<[String; 3], CoreError> {
        Ok([
            self.text(id, NAME)?,
            self.text(id, TYPE)?,
            self.text(id, ART)?,
        ])
    }
}

/// # Safety
/// `F` must be the type of the method at `address`, and `this` its object.
unsafe fn method<F: Copy>(this: Obj, address: Option<usize>) -> Option<Method<F>> {
    let call = function(address?);
    Some(Method { this, call })
}

fn unavailable() -> CoreError {
    CoreError::Os {
        op: "library",
        code: ERROR_NOT_SUPPORTED,
    }
}

fn listed_kind(text: &str) -> Option<Kind> {
    [
        ("game", Kind::Game),
        ("demo", Kind::Demo),
        ("beta", Kind::Beta),
        ("application", Kind::Application),
        ("tool", Kind::Tool),
    ]
    .into_iter()
    .find_map(|(name, kind)| text.eq_ignore_ascii_case(name).then_some(kind))
}

/// Removes what could break a line or show the text in another order than it is stored.
fn clean(name: &str) -> String {
    let harmful = |c: char| {
        c.is_control()
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    name.replace(harmful, "").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert!(listed_kind("game") == Some(Kind::Game));
        assert!(listed_kind("Demo") == Some(Kind::Demo));
        assert!(listed_kind("BETA") == Some(Kind::Beta));
        assert!(listed_kind("Application") == Some(Kind::Application));
        assert!(listed_kind("tool") == Some(Kind::Tool));
        for other in ["", "music", "dlc", "config", "games", " game"] {
            assert!(listed_kind(other).is_none(), "{other}");
        }
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(
            clean(" A\u{202e}b\u{2066}c\u{2069}\r\n\t\u{7f}\u{85} "),
            "Abc"
        );
        assert_eq!(
            clean("\u{30c6}\u{30b9}\u{30c8} 2\u{2122}"),
            "\u{30c6}\u{30b9}\u{30c8} 2\u{2122}"
        );
        assert_eq!(clean("\u{202d}"), "");
    }

    #[test]
    fn buffers_notice_every_byte_behind_the_announced_part() {
        fn check<T: Cell>(announced: usize) {
            for at in 0..SPARE {
                let mut b = Buffer::<T>::new(announced);
                assert_eq!(
                    size_of_val(b.cells.as_slice()) - announced * size_of::<T>(),
                    SPARE
                );
                assert!(b.checked().unwrap().iter().all(|c| *c == T::ZERO));
                // SAFETY: inside the spare part.
                unsafe { *b.as_mut_ptr().add(announced).cast::<u8>().add(at) = 0 };
                assert!(matches!(
                    b.checked(),
                    Err(CoreError::Os { op: "overrun", .. })
                ));
            }
        }
        check::<u8>(MAX_TEXT);
        check::<u32>(1);
        check::<u64>(31);
    }
}
