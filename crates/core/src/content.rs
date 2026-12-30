//! Downloads and installed files.
//!
//! These methods change what is on the disk, so a name alone is not enough: a method that kept its
//! name but takes other parameters must be noticed before the first call. Every wrapper writes two
//! numbers of its own around its arguments. As far as we know they belong to one form of the
//! method, so we look for both of them.

use crate::pe::Image;
use crate::real::{function, Obj};
use crate::CoreError;
use fasteam_ipc::{Part, Reach, Trust, Why, INSTALLED, INSTALL_KNOWN, PARTLY, UPDATE_NEEDED};
use std::collections::HashMap;
use windows_sys::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_NOT_SUPPORTED};

/// How far a job of the core has come. No `Debug`: a size can tell which game it is.
#[derive(Clone, Copy, PartialEq)]
pub struct Progress {
    pub part: Part,
    /// Bytes.
    pub done: u64,
    pub total: u64,
    /// Number of Valve's error list.
    pub error: u8,
}

/// What can be done with an app, and why not more. No `Debug`: it holds a path.
#[derive(Clone, PartialEq)]
pub struct Facts {
    /// Bits of the install state.
    pub state: u32,
    pub why: Why,
    /// `CAN_*` of `fasteam-ipc`.
    pub can: u8,
    pub needed: u64,
    pub on_disk: u64,
    /// Complete, or empty if unknown.
    pub path: String,
}

/// The number is an app, or kbit/s for `Limit`.
#[derive(Clone, Copy, PartialEq)]
pub enum Order {
    Install {
        app: u32,
        folder: u16,
    },
    /// Update, or go on with what was begun.
    Go(u32),
    Verify(u32),
    Uninstall(u32),
    Limit(u32),
}

/// `Sent` only says that the core has taken it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Sent,
    /// With a number of Valve's error list, or 0.
    No(Why, u8),
}

/// A method of IClientAppManager and how to recognise its form.
pub(crate) struct Method {
    pub name: &'static str,
    /// The numbers that its wrapper writes before and after the arguments.
    pub marks: [u32; 2],
    /// Size of the structure that it fills, if there is one.
    pub size: Option<u32>,
}

const fn of(name: &'static str, before: u32, after: u32) -> Method {
    Method {
        name,
        marks: [before, after],
        size: None,
    }
}

const fn filling(name: &'static str, before: u32, after: u32, size: u32) -> Method {
    Method {
        name,
        marks: [before, after],
        size: Some(size),
    }
}

/// All that can only stop something or ask for it.
pub(crate) const HOLD: [Method; 2] = [
    of("SetDownloadingEnabled", 0xC5C0_57CD, 0xC803_F66F),
    of("GetDownloadingAppID", 0xAE86_F2E8, 0xB0CC_4A91),
];
type SetDownloadingEnabled = unsafe extern "system" fn(Obj, u8) -> u8;
type GetDownloadingAppId = unsafe extern "system" fn(Obj) -> u32;

/// `Reach::Change` needs these as well.
pub(crate) const CHANGE: [Method; 13] = [
    of("InstallApp", 0xDD9A_F16D, 0xDFC0_8995),
    of("ChangeAppDownloadQueuePlacement", 0x9BD9_43AA, 0x9E23_C668),
    of("StartValidatingApp", 0x5078_03D3, 0x52A7_7423),
    of("UninstallApp", 0x4505_E2C8, 0x4731_2407),
    of("SetDownloadThrottleRateKbps", 0x7BDD_20A3, 0x7E39_D9AB),
    of("GetDownloadThrottleRateKbps", 0x1F58_5F34, 0x21B5_573D),
    filling("GetUpdateInfo", 0x27B7_A56B, 0x29EB_83CD, 0xF8),
    filling("GetDownloadStats", 0x5AF3_472C, 0x5D37_E1D2, 0x21C),
    of("GetAppContentInfo", 0xF3C5_DFD0, 0xF5E6_8BE4),
    of("GetAppInstallDir", 0x369A_58D4, 0x38C4_DD10),
    of("GetNumLibraryFolders", 0xAB50_EB23, 0xADA5_C40B),
    of("GetLibraryFolderPath", 0xF27C_5D44, 0xF4D2_7131),
    of("BIsLibraryFolderMounted", 0xE13F_518F, 0xE396_DF82),
];

/// How much of a wrapper is searched. Today everything lies within the first 0x160 bytes.
const SEARCHED: usize = 1024;

impl Method {
    /// Its address, if the code there has the form that we know.
    ///
    /// # Safety
    /// `methods` must come from `image`.
    unsafe fn find(&self, image: &Image, methods: &HashMap<String, usize>) -> Option<usize> {
        let start = *methods.get(self.name)?;
        let has = |bytes: &[u8]| image.code_contains(start, SEARCHED, bytes);
        let marked = self.marks.iter().all(|mark| has(&mark.to_le_bytes()));
        // `mov r8d, size`
        let sized = self.size.is_none_or(|size| {
            let [a, b, c, d] = size.to_le_bytes();
            has(&[0x41, 0xB8, a, b, c, d])
        });
        (marked && sized).then_some(start)
    }
}

pub(crate) struct Content {
    manager: Obj,
    brake: Option<(SetDownloadingEnabled, GetDownloadingAppId)>,
    reach: Reach,
}

impl Content {
    /// `methods` are those of `manager`.
    ///
    /// # Safety
    /// As for `Library::new`.
    pub unsafe fn new(
        image: &Image,
        manager: Obj,
        methods: &HashMap<String, usize>,
        trust: Trust,
    ) -> Self {
        let [set, get] = HOLD.map(|method| method.find(image, methods));
        let brake = set
            .zip(get)
            .map(|(set, get)| (function(set), function(get)));
        let complete = CHANGE
            .iter()
            .all(|method| method.find(image, methods).is_some());
        Self {
            manager,
            brake,
            reach: match brake {
                None => Reach::None,
                Some(_) if complete && trust == Trust::Tested => Reach::Change,
                Some(_) => Reach::Hold,
            },
        }
    }

    pub fn reach(&self) -> Reach {
        self.reach
    }

    /// Switches downloads off. We never switch them on this way: that would also lift the block
    /// while a game runs.
    ///
    /// # Safety
    /// On the thread that owns the core, while its user exists.
    pub unsafe fn hold(&self) -> Result<(), CoreError> {
        let (set, _) = self.brake.ok_or(unsupported())?;
        // The core never refuses a 0, so "no" means that the call did not get through.
        if set(self.manager, 0) == 0 {
            return Err(CoreError::Os {
                op: "hold",
                code: ERROR_GEN_FAILURE,
            });
        }
        Ok(())
    }

    /// The app whose update job is alive, or 0. After `hold` it stays until that job has ended.
    ///
    /// # Safety
    /// As for `hold`.
    pub unsafe fn downloading(&self) -> Result<u32, CoreError> {
        let (_, get) = self.brake.ok_or(unsupported())?;
        Ok(get(self.manager))
    }
}

pub(crate) fn unsupported() -> CoreError {
    CoreError::Os {
        op: "content",
        code: ERROR_NOT_SUPPORTED,
    }
}

// Bits of the install state.
const UPDATE_REQUIRED: u32 = 2;
pub(crate) const STATE_INSTALLED: u32 = 4;
const UPDATE_PAUSED: u32 = 0x200;
const UPDATE_STARTED: u32 = 0x400;

/// The flags of a row that come from the install state. The only place that reads them from it.
pub fn row_flags(state: u32) -> u8 {
    let mut flags = INSTALL_KNOWN;
    if state & STATE_INSTALLED != 0 {
        flags |= INSTALLED;
    } else if state & (UPDATE_REQUIRED | UPDATE_PAUSED | UPDATE_STARTED) != 0 {
        flags |= PARTLY;
    }
    if state & UPDATE_REQUIRED != 0 {
        flags |= UPDATE_NEEDED;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_flags_of_every_kind_of_state() {
        for (state, want) in [
            (0, 0),
            (1, 0),
            (4, INSTALLED),
            (4 | 2, INSTALLED | UPDATE_NEEDED),
            (4 | 0x200, INSTALLED),
            (4 | 2 | 0x100 | 0x400, INSTALLED | UPDATE_NEEDED),
            (2, UPDATE_NEEDED | PARTLY),
            (0x200, PARTLY),
            (0x400, PARTLY),
            (1 | 2 | 0x400, UPDATE_NEEDED | PARTLY),
            // Neither installed nor begun.
            (0x10 | 0x40 | 0x100 | 0x800, 0),
        ] {
            assert_eq!(row_flags(state), INSTALL_KNOWN | want, "{state:#x}");
        }
    }
}
