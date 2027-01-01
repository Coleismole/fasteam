//! Downloads, library folders and the state of one app.
//!
//! Nothing here but the plain enums has a `Debug`: ids, sizes and paths say what somebody owns.

use crate::types::wire_enum;

wire_enum!(
    /// What this build of the Steam core allows.
    Reach {
        None = 0 => "none",
        // Only to stop downloads.
        Hold = 1 => "hold",
        Change = 2 => "change",
    }
);

wire_enum!(
    /// What the queue as a whole does.
    Run {
        Idle = 0 => "idle",
        Running = 1 => "running",
        Paused = 2 => "paused",
        GameRuns = 3 => "game-runs",
    }
);

wire_enum!(
    /// Where one job stands.
    Step {
        Waiting = 0 => "waiting",
        Running = 1 => "running",
        Paused = 2 => "paused",
        Finished = 3 => "finished",
        Failed = 4 => "failed",
    }
);

wire_enum!(
    /// What a running job is busy with.
    Part {
        Download = 0 => "download",
        Finish = 1 => "finish",
        Check = 2 => "check",
        Remove = 3 => "remove",
    }
);

wire_enum!(
    /// The first four are for an app, the others for the queue.
    Act {
        Install = 1 => "install",
        Update = 2 => "update",
        Verify = 3 => "verify",
        Uninstall = 4 => "uninstall",
        Remove = 5 => "remove",
        First = 6 => "first",
        Pause = 7 => "pause",
        Resume = 8 => "resume",
        Limit = 9 => "limit",
    }
);

wire_enum!(
    /// Why something was refused or failed.
    Why {
        None = 0 => "none",
        Eula = 1 => "eula",
        NoSize = 2 => "no-size",
        Files = 3 => "files",
        Busy = 4 => "busy",
        GameRuns = 5 => "game-runs",
        SignedOut = 6 => "signed-out",
        Unsupported = 7 => "unsupported",
        State = 8 => "state",
        Folder = 9 => "folder",
        Space = 10 => "space",
        Blocked = 11 => "blocked",
        QueueFull = 12 => "queue-full",
        Foreign = 13 => "foreign",
        NotStarted = 14 => "not-started",
        StillThere = 15 => "still-there",
        Shared = 16 => "shared",
        // The code beside it says why.
        Steam = 17 => "steam",
        // A game runs, or its save is not in the cloud yet.
        Saving = 18 => "saving",
    }
);

/// As a speed limit: the one that is set in Steam.
pub const LIMIT_OF_STEAM: u32 = u32::MAX;
const MAX_LIMIT_KBPS: u32 = 100_000_000;

// What can be done with an app, as bits of `AppInfo::can`.
pub const CAN_INSTALL: u8 = 1;
pub const CAN_UPDATE: u8 = 2;
pub const CAN_VERIFY: u8 = 4;
pub const CAN_UNINSTALL: u8 = 8;
pub(crate) const ALL_CAN: u8 = CAN_INSTALL | CAN_UPDATE | CAN_VERIFY | CAN_UNINSTALL;

/// One job of the queue.
#[derive(Clone, Copy, PartialEq)]
pub struct Entry {
    pub id: u32,
    pub act: Act,
    pub step: Step,
    pub part: Part,
    pub why: Why,
    /// Number of Valve's error list, 0 if none.
    pub code: u8,
    /// Bytes.
    pub done: u64,
    /// 0 if unknown.
    pub total: u64,
}

#[derive(Clone, PartialEq)]
pub struct Downloads {
    pub reach: Reach,
    pub run: Run,
    /// The core started something by itself in this run, and it was stopped.
    pub held: bool,
    /// Bytes per second.
    pub rate: u32,
    /// Or `LIMIT_OF_STEAM`.
    pub limit_kbps: u32,
    /// At most 32.
    pub entries: Vec<Entry>,
}

/// A library folder.
#[derive(Clone, PartialEq)]
pub struct Folder {
    pub index: u16,
    pub usable: bool,
    pub free: u64,
    pub total: u64,
    /// Sent with at most 120 bytes. A longer one arrives cut in front and begins with `...`.
    pub path: String,
}

#[derive(Clone, PartialEq)]
pub struct AppInfo {
    pub id: u32,
    pub flags: u8,
    pub can: u8,
    pub why: Why,
    pub needed: u64,
    pub on_disk: u64,
    /// Sent with at most 255 bytes, cut like that of a `Folder`.
    pub path: String,
}

/// What the window wants to be told about all the time.
#[derive(Clone, Copy, PartialEq)]
pub enum Watch {
    Nothing,
    Downloads,
    App(u32),
}

/// Whether these numbers make sense for this `act`.
pub(crate) fn change_ok(act: Act, app: u32, arg: u32) -> bool {
    match act {
        // The index of a folder.
        Act::Install => arg <= u16::MAX.into(),
        Act::Update | Act::Verify | Act::Uninstall | Act::Remove | Act::First => arg == 0,
        Act::Pause | Act::Resume => app == 0 && arg == 0,
        Act::Limit => app == 0 && (arg <= MAX_LIMIT_KBPS || arg == LIMIT_OF_STEAM),
    }
}

/// The end of a path says more than its start, so that is what stays.
pub(crate) fn cut_path(path: &str, max: usize) -> String {
    if path.len() <= max {
        return path.to_owned();
    }
    let start = path.ceil_char_boundary(path.len() - (max - 3));
    format!("...{}", &path[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_spec() {
        let codes = |from_u8: &dyn Fn(u8) -> Option<&'static str>| {
            (0..=u8::MAX).filter_map(from_u8).collect::<Vec<_>>()
        };
        assert_eq!(
            codes(&|v| Reach::from_u8(v).map(Reach::code)),
            ["none", "hold", "change"]
        );
        assert_eq!(
            codes(&|v| Act::from_u8(v).map(Act::code)).join(" "),
            "install update verify uninstall remove first pause resume limit"
        );
        assert_eq!(
            codes(&|v| Why::from_u8(v).map(Why::code)).join(" "),
            "none eula no-size files busy game-runs signed-out unsupported state folder space \
             blocked queue-full foreign not-started still-there shared steam saving"
        );
    }

    #[test]
    fn long_paths_lose_their_start() {
        assert_eq!(cut_path("", 8), "");
        assert_eq!(cut_path(r"D:\Games", 8), r"D:\Games");
        assert_eq!(cut_path(r"D:\Games2", 8), "...ames2");
        // Two bytes per character: the cut would be in the middle of one.
        assert_eq!(
            cut_path("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 8),
            "...\u{e9}\u{e9}"
        );
    }
}
