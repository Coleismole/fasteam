//! Which games fasteam starts, and what a start needs (docs/phase5/SPEC.md, sections 5 and 6).
//!
//! Tables and decisions only. Whatever is not known here is a no.

use crate::cloud::{Disk, Kind, Listing};
use crate::content::{
    STATE_INSTALLED, STATE_PAUSED, STATE_RUNNING, STATE_STARTED, STATE_UNINSTALLING, STATE_UPDATE,
};
use crate::social::clean;
use std::path::{Path, PathBuf};
use std::time::Instant;

// The numbers are those of section 11. These four move to `fasteam-ipc` with its new messages.

/// What this build may do with games.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PlayReach {
    None = 0,
    Full = 1,
}

/// How the saves of a game are, only to show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Cloud {
    Unknown = 0,
    None = 1,
    Off = 2,
    Same = 3,
    Here = 4,
    There = 5,
    Conflict = 6,
    Busy = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RunStep {
    Idle = 0,
    Preparing = 1,
    Cloud = 2,
    Starting = 3,
    Running = 4,
    Saving = 5,
    Ended = 6,
    Unsaved = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PlayWhy {
    None = 0,
    Gate = 1,
    SignedOut = 2,
    GameRuns = 3,
    Busy = 4,
    Update = 5,
    NotInstalled = 6,
    AntiCheat = 7,
    Online = 8,
    Kind = 9,
    Licence = 10,
    Option = 11,
    CloudUnknown = 12,
    Conflict = 13,
    OtherDevice = 14,
    CloudFailed = 15,
    Folder = 16,
    Script = 17,
    Prepare = 18,
    OtherSession = 19,
    NotStarted = 20,
    Steam = 21,
    Blocked = 22,
    Cancelled = 23,
    Disk = 24,
    Offline = 25,
    Foreign = 26,
    Crashed = 27,
    Always = 28,
    Account = 29,
    Unsupported = 30,
    Failed = 31,
}

impl PlayWhy {
    pub fn from_u8(n: u8) -> Option<Self> {
        const ALL: [PlayWhy; 32] = [
            PlayWhy::None,
            PlayWhy::Gate,
            PlayWhy::SignedOut,
            PlayWhy::GameRuns,
            PlayWhy::Busy,
            PlayWhy::Update,
            PlayWhy::NotInstalled,
            PlayWhy::AntiCheat,
            PlayWhy::Online,
            PlayWhy::Kind,
            PlayWhy::Licence,
            PlayWhy::Option,
            PlayWhy::CloudUnknown,
            PlayWhy::Conflict,
            PlayWhy::OtherDevice,
            PlayWhy::CloudFailed,
            PlayWhy::Folder,
            PlayWhy::Script,
            PlayWhy::Prepare,
            PlayWhy::OtherSession,
            PlayWhy::NotStarted,
            PlayWhy::Steam,
            PlayWhy::Blocked,
            PlayWhy::Cancelled,
            PlayWhy::Disk,
            PlayWhy::Offline,
            PlayWhy::Foreign,
            PlayWhy::Crashed,
            PlayWhy::Always,
            PlayWhy::Account,
            PlayWhy::Unsupported,
            PlayWhy::Failed,
        ];
        ALL.get(usize::from(n)).copied()
    }
}

/// One way to start a game. No `Debug`: the text tells which game it is.
#[derive(Clone, PartialEq, Eq)]
pub struct LaunchOption {
    /// The number of the entry, never its place in the list.
    pub number: u32,
    pub text: String,
}

/// More launch options than this are none that we can offer.
pub(crate) const MAX_OPTIONS: usize = 16;
const MAX_OPTION_TEXT: usize = 64;

const SINGLE_PLAYER: u8 = 2;
/// A game in one of these is never ours, whatever the list below says.
const ONLINE: [u8; 10] = [
    1,  // multiplayer
    8,  // Valve Anti-Cheat
    9,  // co-op
    24, // shared or split screen
    27, // cross-platform multiplayer
    36, // online versus
    38, // online co-op
    39, // shared or split screen co-op
    48, // LAN co-op
    49, // versus
];
/// Categories that need nothing we lack. The numbers are common knowledge and were not yet compared
/// with store pages: that has to happen before `PROVEN_PLAY` opens.
///
/// Out on purpose: purchases in the game, Workshop, Remote Play Together, VR.
const HARMLESS: [u8; 13] = [
    13, // captions
    14, // commentary
    15, // stats
    18, // partial controller support
    22, // achievements
    23, // Steam Cloud
    25, // leaderboards
    28, // full controller support
    29, // trading cards
    41, // Remote Play on phone
    42, // Remote Play on tablet
    43, // Remote Play on TV
    62, // family sharing
];
/// The category of games with cloud saves.
pub(crate) const HAS_CLOUD: u8 = 23;

/// Beginnings of the names of anti-cheat programs, in lower case. Never complete, so the categories
/// have to carry the weight.
const ANTI_CHEAT: [&str; 16] = [
    "easyanticheat",
    "easyanticheat_eos",
    "start_protected_game",
    "battleye",
    "beservice",
    "eaanticheat",
    "vgk",
    "vgc",
    "punkbuster",
    "pbsvc",
    "nprotect",
    "gameguard",
    "xigncode",
    "faceit",
    "ricochet",
    "mhyprot",
];

/// Well-known games with an anti-cheat, by their public numbers.
const PROTECTED_APPS: [u32; 16] = [
    440, 570, 730, 107_410, 221_100, 252_490, 271_590, 359_550, 381_210, 578_080, 1_085_660,
    1_172_470, 1_172_620, 1_240_440, 1_245_620, 1_938_090,
];

/// Any of these, and the game is not ready.
const NOT_READY: u32 =
    STATE_UPDATE | STATE_RUNNING | STATE_PAUSED | STATE_STARTED | STATE_UNINSTALLING;

/// A launch option as the app data has it.
#[derive(Clone)]
pub(crate) struct Entry {
    pub number: u32,
    pub kind: String,
    pub text: String,
    pub program: String,
}

impl Entry {
    fn offered(&self) -> bool {
        let kind = self.kind.to_ascii_lowercase();
        let plain = matches!(
            kind.as_str(),
            "" | "none" | "default" | "safemode" | "option1" | "option2" | "option3"
        );
        plain && !self.program.is_empty() && !self.program.contains("://")
    }

    fn protected(&self) -> bool {
        [&self.kind, &self.text, &self.program]
            .iter()
            .any(|text| names_anti_cheat(text))
    }
}

/// What the core and the disk say about a game.
#[derive(Clone)]
pub(crate) struct Found {
    pub app: u32,
    /// `common/type`.
    pub kind: String,
    /// Every category that is there.
    pub categories: Vec<u8>,
    /// `None`: more than we take, or not to be read.
    pub entries: Option<Vec<Entry>>,
    /// A look at all files has found nothing.
    pub clean: bool,
    pub licences_accepted: bool,
    pub state: Option<u32>,
    pub up_to_date: bool,
    /// The install folder may be ours to delete, and all folders are on fixed drives.
    pub folders_ok: bool,
    /// `None` if it is unknown.
    pub cloud: Option<Kind>,
    /// What the core remembers of the last sync.
    pub last_state: i32,
}

/// Rules 2 to 12. The others are about this PC and not about the game, so the host has them.
pub(crate) fn judge(found: &Found) -> PlayWhy {
    if !found.kind.eq_ignore_ascii_case("game") {
        return PlayWhy::Kind;
    }
    if !plain_single_player(&found.categories) {
        return PlayWhy::Online;
    }
    // Without entries, rule 7 says no.
    let entries = found.entries.as_deref().unwrap_or(&[]);
    if !found.clean || entries.iter().any(Entry::protected) || PROTECTED_APPS.contains(&found.app) {
        return PlayWhy::AntiCheat;
    }
    if offered(found).is_empty() {
        return PlayWhy::Option;
    }
    if !found.licences_accepted {
        return PlayWhy::Licence;
    }
    match found.state {
        Some(state) if state & STATE_INSTALLED == 0 => return PlayWhy::NotInstalled,
        Some(state) if state & NOT_READY == 0 && found.up_to_date => {}
        _ => return PlayWhy::Update,
    }
    if !found.folders_ok {
        return PlayWhy::Folder;
    }
    match found.cloud {
        None => PlayWhy::CloudUnknown,
        // Never synced on this PC: only Steam makes the first start.
        Some(Kind::On) if !matches!(found.last_state, 2 | 4..=7) => PlayWhy::CloudUnknown,
        Some(_) => PlayWhy::None,
    }
}

fn plain_single_player(categories: &[u8]) -> bool {
    categories.contains(&SINGLE_PLAYER)
        && categories
            .iter()
            .all(|n| *n == SINGLE_PLAYER || HARMLESS.contains(n) && !ONLINE.contains(n))
}

/// The launch options that we can start.
pub(crate) fn offered(found: &Found) -> Vec<LaunchOption> {
    let entries = found.entries.as_deref().unwrap_or(&[]);
    let entries = entries.iter().filter(|entry| entry.offered());
    entries
        .map(|entry| LaunchOption {
            number: entry.number,
            text: short(&entry.text),
        })
        .collect()
}

fn short(text: &str) -> String {
    let text = clean(text.as_bytes(), false);
    let mut text = String::from_utf8_lossy(text.as_bytes()).into_owned();
    text.truncate(text.floor_char_boundary(MAX_OPTION_TEXT));
    text
}

/// Is this the name of a file or folder of an anti-cheat?
fn is_anti_cheat(name: &str) -> bool {
    let name = name.to_lowercase();
    ANTI_CHEAT.iter().any(|known| name.starts_with(known))
}

/// In a text a name can stand anywhere.
fn names_anti_cheat(text: &str) -> bool {
    let text = text.to_lowercase();
    ANTI_CHEAT.iter().any(|known| text.contains(known))
}

const MAX_ENTRIES: u32 = 20_000;
/// The files right in the install folder have depth 1.
const MAX_DEPTH: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scanned {
    NotYet,
    Clean,
    /// Something of an anti-cheat, or something that we could not look at.
    Hit,
}

/// A look at all names in the install folder, a slice at a time.
pub(crate) struct Scan {
    /// Folders that are still to come.
    folders: Vec<(PathBuf, u32)>,
    open: Option<(PathBuf, u32, Listing)>,
    entries: u32,
    result: Scanned,
}

impl Scan {
    pub fn new(folder: &Path) -> Self {
        Self {
            folders: vec![(folder.to_owned(), 1)],
            open: None,
            entries: 0,
            result: Scanned::NotYet,
        }
    }

    pub fn result(&self) -> Scanned {
        self.result
    }

    pub fn go(&mut self, disk: &dyn Disk, until: Instant) -> Scanned {
        while self.result == Scanned::NotYet {
            self.one(disk);
            // Asking for the time costs less than one name.
            if Instant::now() >= until {
                break;
            }
        }
        self.result
    }

    fn one(&mut self, disk: &dyn Disk) {
        let Some((folder, depth, listing)) = &mut self.open else {
            self.result = match self.folders.pop() {
                None => Scanned::Clean,
                Some((folder, depth)) => match disk.list(&folder) {
                    Ok(listing) => {
                        self.open = Some((folder, depth, listing));
                        Scanned::NotYet
                    }
                    Err(_) => Scanned::Hit,
                },
            };
            return;
        };
        let Some(item) = listing.next() else {
            self.open = None;
            return;
        };
        self.entries += 1;
        // A link hides what is behind it, so it counts like a folder that we cannot read.
        let fine = item.as_ref().is_some_and(|item| {
            !item.link
                && !is_anti_cheat(&item.name)
                && self.entries <= MAX_ENTRIES
                && *depth <= MAX_DEPTH
        });
        match item {
            Some(item) if fine => {
                if item.folder {
                    self.folders.push((folder.join(item.name), *depth + 1));
                }
            }
            _ => self.result = Scanned::Hit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::Real;
    use crate::testing::TempDir;
    use std::time::Duration;

    fn entry(number: u32, kind: &str, program: &str) -> Entry {
        Entry {
            number,
            kind: kind.to_owned(),
            text: format!("Text {number}"),
            program: program.to_owned(),
        }
    }

    fn good() -> Found {
        Found {
            app: 2_000_000_060,
            kind: "game".to_owned(),
            categories: vec![2, 22, 23],
            entries: Some(vec![entry(0, "", "game.exe")]),
            clean: true,
            licences_accepted: true,
            state: Some(STATE_INSTALLED),
            up_to_date: true,
            folders_ok: true,
            cloud: Some(Kind::On),
            last_state: 2,
        }
    }

    fn after(change: impl FnOnce(&mut Found)) -> PlayWhy {
        let mut found = good();
        change(&mut found);
        judge(&found)
    }

    #[test]
    fn numbers_and_reasons_belong_together() {
        for n in 0..=255 {
            let why = PlayWhy::from_u8(n);
            assert_eq!(why.map(|why| why as u8), (n < 32).then_some(n));
        }
        assert_eq!(PlayWhy::from_u8(13), Some(PlayWhy::Conflict));
    }

    #[test]
    fn each_rule_fails_alone() {
        assert_eq!(judge(&good()), PlayWhy::None);
        assert_eq!(after(|f| f.kind = "Game".into()), PlayWhy::None);
        for kind in ["", "demo", "tool", "games"] {
            assert_eq!(after(|f| f.kind = kind.into()), PlayWhy::Kind);
        }
        assert_eq!(after(|f| f.clean = false), PlayWhy::AntiCheat);
        assert_eq!(after(|f| f.app = 730), PlayWhy::AntiCheat);
        assert_eq!(after(|f| f.entries = None), PlayWhy::Option);
        assert_eq!(after(|f| f.entries = Some(vec![])), PlayWhy::Option);
        assert_eq!(after(|f| f.licences_accepted = false), PlayWhy::Licence);
        assert_eq!(after(|f| f.folders_ok = false), PlayWhy::Folder);
        assert_eq!(after(|f| f.cloud = None), PlayWhy::CloudUnknown);
    }

    #[test]
    fn every_anti_cheat_name_in_a_launch_option_counts() {
        for name in ANTI_CHEAT {
            let upper = name.to_uppercase();
            for place in 0..3 {
                let why = after(|f| {
                    let entry = &mut f.entries.as_mut().unwrap()[0];
                    let text = format!("bin\\{upper}_x64.exe");
                    match place {
                        0 => entry.program = text,
                        1 => entry.text = text,
                        _ => entry.kind = text,
                    }
                });
                assert_eq!(why, PlayWhy::AntiCheat, "{name} {place}");
            }
        }
    }

    #[test]
    fn states_of_an_install() {
        for (state, up_to_date, why) in [
            (None, true, PlayWhy::Update),
            (Some(0), true, PlayWhy::NotInstalled),
            (Some(1), true, PlayWhy::NotInstalled),
            (Some(2), true, PlayWhy::NotInstalled),
            (Some(4), false, PlayWhy::Update),
            (Some(4 | 0x40), true, PlayWhy::None),
            (Some(4 | 2), true, PlayWhy::Update),
            (Some(4 | 0x100), true, PlayWhy::Update),
            (Some(4 | 0x200), true, PlayWhy::Update),
            (Some(4 | 0x400), true, PlayWhy::Update),
            (Some(4 | 0x800), true, PlayWhy::Update),
        ] {
            let found = after(|f| (f.state, f.up_to_date) = (state, up_to_date));
            assert_eq!(found, why, "{state:?}");
        }
    }

    #[test]
    fn a_first_start_on_this_pc_is_left_to_steam() {
        for state in -1..10 {
            let known = matches!(state, 2 | 4 | 5 | 6 | 7);
            let why = after(|f| f.last_state = state);
            assert_eq!(why == PlayWhy::None, known, "{state}");
            for cloud in [Kind::None, Kind::Off] {
                let why = after(|f| (f.last_state, f.cloud) = (state, Some(cloud)));
                assert_eq!(why, PlayWhy::None);
            }
        }
    }

    #[test]
    fn every_category_alone_and_with_single_player() {
        for n in 0..=255 {
            let alone = after(|f| f.categories = vec![n]);
            assert_eq!(alone == PlayWhy::None, n == 2, "{n}");
            let both = after(|f| f.categories = vec![2, n]);
            assert_eq!(
                both == PlayWhy::None,
                n == 2 || HARMLESS.contains(&n),
                "{n}"
            );
            assert!(both == PlayWhy::None || both == PlayWhy::Online);
        }
        assert_eq!(after(|f| f.categories.clear()), PlayWhy::Online);
        assert!(!ONLINE.iter().any(|n| HARMLESS.contains(n)));
    }

    #[test]
    fn a_game_that_nothing_is_known_about_is_refused() {
        let nothing = Found {
            app: 0,
            kind: String::new(),
            categories: Vec::new(),
            entries: None,
            clean: false,
            licences_accepted: false,
            state: None,
            up_to_date: false,
            folders_ok: false,
            cloud: None,
            last_state: 0,
        };
        assert_eq!(judge(&nothing), PlayWhy::Kind);
    }

    #[test]
    fn only_plain_entries_are_offered_by_their_number() {
        let mut found = good();
        found.entries = Some(vec![
            entry(0, "", "a.exe"),
            entry(2, "vr", "b.exe"),
            entry(3, "option1", ""),
            entry(4, "Default", "steam://open"),
            entry(5, "server", "c.exe"),
            entry(6, "other", "c.exe"),
            entry(7, "SafeMode", "d.exe"),
        ]);
        found.entries.as_mut().unwrap()[0].text = format!("A\n\u{202E}{}", "\u{fc}".repeat(60));
        let offered = offered(&found);
        assert!(offered.iter().map(|o| o.number).eq([0, 7]));
        assert_eq!(offered[0].text, format!("A{}", "\u{fc}".repeat(31)));
        assert_eq!(judge(&found), PlayWhy::None);
    }

    fn scan(folder: &Path) -> Scanned {
        let later = Instant::now() + Duration::from_secs(60);
        Scan::new(folder).go(&Real, later)
    }

    #[test]
    fn anti_cheat_files_are_found_at_every_allowed_depth() {
        for name in [
            "EASYANTICHEAT",
            "BEService_x64.exe",
            "start_protected_game.exe",
        ] {
            for depth in 1..=6 {
                let dir = TempDir::new();
                let mut folder = dir.clone();
                for n in 1..depth {
                    folder.push(format!("level{n}"));
                }
                std::fs::create_dir_all(&folder).unwrap();
                assert_eq!(scan(&dir), Scanned::Clean);
                std::fs::write(folder.join(name), b"").unwrap();
                assert_eq!(scan(&dir), Scanned::Hit, "{name} {depth}");
            }
        }
    }

    #[test]
    fn what_we_cannot_look_at_is_a_hit() {
        let dir = TempDir::new();
        assert_eq!(scan(&dir.join("missing")), Scanned::Hit);
        let deep = dir.join("1\\2\\3\\4\\5\\6");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(scan(&dir), Scanned::Clean);
        // Depth 7.
        std::fs::write(deep.join("file"), b"").unwrap();
        assert_eq!(scan(&dir), Scanned::Hit);

        let dir = TempDir::new();
        std::fs::create_dir(dir.join("target")).unwrap();
        assert_eq!(scan(&dir), Scanned::Clean);
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([dir.join("link"), dir.join("target")])
            .stdout(std::process::Stdio::null())
            .status();
        assert!(made.unwrap().success());
        assert_eq!(scan(&dir), Scanned::Hit);
    }

    /// Many names without a disk.
    struct Many(u32);
    impl Disk for Many {
        fn list(&self, _: &Path) -> Result<Listing, bool> {
            let item = |n| {
                Some(crate::cloud::Item {
                    name: format!("f{n}"),
                    folder: false,
                    link: false,
                })
            };
            Ok(Box::new((0..self.0).map(item)))
        }
        fn id(&self, _: &Path) -> Option<crate::cloud::FolderId> {
            None
        }
        fn is_fixed(&self, _: &Path) -> bool {
            false
        }
        fn made(&self, _: &Path) -> Option<u64> {
            None
        }
        fn known(&self, _: crate::cloud::Root) -> Option<PathBuf> {
            None
        }
    }

    #[test]
    fn a_scan_has_a_limit_and_works_in_slices() {
        let folder = Path::new("C:\\none");
        let later = Instant::now() + Duration::from_secs(60);
        let all = |n| Scan::new(folder).go(&Many(n), later);
        assert_eq!(all(20_000), Scanned::Clean);
        assert_eq!(all(20_001), Scanned::Hit);

        // A slice without time still moves on.
        let mut scan = Scan::new(folder);
        let mut slices = 0;
        while scan.go(&Many(10), Instant::now()) == Scanned::NotYet {
            slices += 1;
            assert!(slices < 100);
        }
        assert!(slices >= 10);
        assert_eq!(scan.go(&Many(10), later), Scanned::Clean);
    }
}
