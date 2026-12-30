//! Extra answers for the live tests with the owner. Only with the feature `attended`, which is
//! never part of a shipped build.
//!
//! The result holds no name, id or number of games: only yes or no, whole percentages, and
//! callback numbers with the length of their payload.

use crate::library::Library;
use crate::real::Obj;
use crate::{AppRead, CoreError};
use fasteam_ipc::{art_path_ok, Row, MINUTES_KNOWN};
use std::ffi::{c_char, CStr};

pub(crate) const USER_METHODS: [&str; 1] = ["BHasCachedCredentials"];
pub(crate) type HasCachedCredentials = unsafe extern "system" fn(Obj, *const c_char) -> u8;
pub(crate) const MANAGER_METHODS: [&str; 1] = ["GetNumInstalledApps"];
pub(crate) type NumInstalledApps = unsafe extern "system" fn(Obj) -> u32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    /// Whether the core keeps a sign-in of the given account. `None` if it was not asked.
    pub cached_credentials: Option<bool>,
    /// Whether the core counts as many installed apps as we found. `None` before a full read.
    pub installed_total_equal: Option<bool>,
    /// Whether the core lists an app as installed whose state says no. `None` without a list.
    pub installed_unsure: Option<bool>,
    /// `None` before any app was read.
    pub shares: Option<Shares>,
    /// Every callback seen so far: number and payload length, each pair once.
    pub callbacks: Vec<(i32, i32)>,
}

/// Whole percentages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shares {
    /// Of all apps that were read.
    pub name: u8,
    pub kind: u8,
    /// Of the apps that we list.
    pub minutes: u8,
    pub last_played: u8,
    /// Art path with a folder of 40 hex digits.
    pub art_hashed: u8,
    pub art_plain: u8,
    /// There was a path, but `art_path_ok` said no.
    pub art_refused: u8,
}

/// Counts while the host reads the library, so that a probe costs no second read.
#[derive(Default)]
pub(crate) struct Tally {
    owned: u32,
    read: u32,
    name: u32,
    kind: u32,
    installed: u32,
    listed: u32,
    minutes: u32,
    last_played: u32,
    art_hashed: u32,
    art_plain: u32,
    art_refused: u32,
}

impl Tally {
    pub fn new(owned: usize) -> Self {
        Self {
            owned: owned as u32,
            ..Self::default()
        }
    }

    /// `Library::read_app`, with every step counted.
    ///
    /// # Safety
    /// As for `Library::owned`.
    pub unsafe fn read_app(
        &mut self,
        library: &Library,
        id: u32,
        with: &mut dyn FnMut(&Row),
    ) -> Result<AppRead, CoreError> {
        let [name, kind, art] = library.raw_texts(id)?;
        self.read += 1;
        self.name += u32::from(!name.is_empty());
        self.kind += u32::from(!kind.is_empty());
        // Also for kinds that we do not list, because the core counts those as well.
        self.installed += u32::from(library.is_installed(id));
        library.read_app(id, &mut |row| {
            self.listed += 1;
            self.minutes += u32::from(row.flags & MINUTES_KNOWN != 0);
            // 0 is what the core says for "never", and perhaps for "unknown".
            self.last_played += u32::from(row.last_played != 0);
            if !art_path_ok(&art) {
                self.art_refused += u32::from(!art.is_empty());
            } else if art.contains('/') {
                self.art_hashed += 1;
            } else {
                self.art_plain += 1;
            }
            with(row);
        })
    }

    pub fn shares(&self) -> Option<Shares> {
        let of_all = |n| percent(n, self.read);
        let of_listed = |n| percent(n, self.listed);
        (self.read > 0).then(|| Shares {
            name: of_all(self.name),
            kind: of_all(self.kind),
            minutes: of_listed(self.minutes),
            last_played: of_listed(self.last_played),
            art_hashed: of_listed(self.art_hashed),
            art_plain: of_listed(self.art_plain),
            art_refused: of_listed(self.art_refused),
        })
    }

    /// `total`: what the core says.
    pub fn installed_total_equal(&self, total: Option<u32>) -> Option<bool> {
        let complete = self.read > 0 && self.read == self.owned;
        total.filter(|_| complete).map(|t| t == self.installed)
    }
}

fn percent(part: u32, whole: u32) -> u8 {
    (u64::from(part) * 100)
        .checked_div(whole.into())
        .unwrap_or(0) as u8
}

/// # Safety
/// `call` must be that method of `user`.
pub(crate) unsafe fn has_cached_credentials(
    user: Obj,
    call: Option<HasCachedCredentials>,
    account: Option<&CStr>,
) -> Option<bool> {
    Some(call?(user, account?.as_ptr()) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_whole_and_never_divide_by_zero() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(999, 1000), 99, "100 means all");
        assert_eq!(percent(u32::MAX, u32::MAX), 100);
    }
}
