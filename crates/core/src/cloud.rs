//! Cloud saves around a game (docs/phase5/SPEC.md, section 7).
//!
//! The rule behind everything here: no save may be lost. The core compares the files at the end of
//! a game with those at its start, and deletes in the cloud and on the other PCs what is missing. So
//! nothing is ordered unless all is known.

use crate::play_rules::HAS_CLOUD;
use crate::wide;
use hushwisp_ipc::{Cloud, PlayWhy};
use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::core::GUID;
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetDriveTypeW, GetFileInformationByHandleEx, GetVolumePathNameW,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_RoamingAppData,
    FOLDERID_SavedGames, SHGetKnownFolderPath,
};

/// What kind of cloud a game has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// None at all. The core would answer "failed" for such a game, so it is never asked.
    None,
    /// Switched off for the account or for the game.
    Off,
    On,
}

/// What the core says about the cloud of a game.
#[derive(Clone)]
pub(crate) struct Sources {
    /// The core has the app data.
    pub loaded: bool,
    /// The text of `ufs/quota`. Empty if it is missing.
    pub quota: String,
    /// Both numbers of `GetQuota`. `None` if it answered no.
    pub stored: Option<(u64, u64)>,
    pub categories: Vec<u8>,
    /// Root and path of each entry of `ufs/savefiles`.
    pub saves: Vec<(String, String)>,
    /// There are more entries than we ask for, or rules that change them.
    pub strange: bool,
    pub account_on: bool,
    pub app_on: bool,
}

/// `None` if it is unknown, which means no start.
pub(crate) fn kind(of: &Sources) -> Option<Kind> {
    if !of.loaded || of.strange {
        return None;
    }
    let quota: u64 = match of.quota.trim() {
        "" => 0,
        text => text.parse().ok()?,
    };
    // Which of the two is the total is not settled yet.
    let stored = of.stored.is_some_and(|(a, b)| a != 0 || b != 0);
    let named = of.categories.contains(&HAS_CLOUD);
    match (quota != 0, stored, named) {
        (false, false, false) if of.saves.is_empty() => Some(Kind::None),
        (true, true, true) if of.account_on && of.app_on => Some(Kind::On),
        (true, true, true) => Some(Kind::Off),
        _ => None,
    }
}

/// Numbers of the core for the state of a sync.
pub(crate) mod state {
    pub const SAME: i32 = 2;
    pub const RUNNING: i32 = 3;
    pub const THERE: i32 = 4;
    pub const HERE: i32 = 5;
    pub const BOTH: i32 = 6;
    pub const CONFLICT: i32 = 7;
}
use state::{BOTH, CONFLICT, HERE, RUNNING, SAME, THERE};

/// Only to show it.
pub(crate) fn shown(kind: Option<Kind>, last_state: i32) -> Cloud {
    match (kind, last_state) {
        (None, _) => Cloud::Unknown,
        (Some(Kind::None), _) => Cloud::None,
        (Some(Kind::Off), _) => Cloud::Off,
        (_, SAME) => Cloud::Same,
        (_, HERE) => Cloud::Here,
        (_, THERE) => Cloud::There,
        (_, BOTH | CONFLICT) => Cloud::Conflict,
        (_, RUNNING) => Cloud::Busy,
        _ => Cloud::Unknown,
    }
}

/// The only five orders. No function takes a mode or a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// Before a start: download, and note the files.
    Down,
    /// Before a start: only note the files.
    Note,
    /// After the end: look for what has changed, and upload it.
    Up,
    /// After the end: only look for what has changed.
    Look,
    /// Once more an upload whose look has happened already.
    Again,
}

impl Order {
    /// Mode and flags for `SynchronizeApp`.
    pub fn form(self) -> (u32, u64) {
        match self {
            Order::Down => (1, 2),
            Order::Note => (4, 2),
            Order::Up => (2, 4),
            Order::Look => (4, 4),
            Order::Again => (2, 0),
        }
    }
}

/// Results of a sync.
const OK: i32 = 1;
const CLASH: i32 = 60;
const OTHER_DEVICE: i32 = 108;

/// How the order before a start stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Down {
    Wait,
    Good,
    Bad(PlayWhy),
}

/// `result` is that of our download, `busy`: a sync of this app still runs, `now` is its state.
pub(crate) fn after_down(kind: Kind, result: Option<i32>, busy: bool, now: i32) -> Down {
    match (kind, result) {
        (Kind::None, _) => Down::Good,
        (Kind::Off, _) if busy => Down::Wait,
        (Kind::Off, _) => Down::Good,
        (Kind::On, None) => Down::Wait,
        (Kind::On, Some(CLASH)) => Down::Bad(PlayWhy::Conflict),
        (Kind::On, Some(OTHER_DEVICE)) => Down::Bad(PlayWhy::OtherDevice),
        // As long as it runs, the state says nothing.
        (Kind::On, Some(_)) if busy => Down::Wait,
        (Kind::On, Some(_)) if matches!(now, BOTH | CONFLICT) => Down::Bad(PlayWhy::Conflict),
        (Kind::On, Some(OK)) if matches!(now, SAME | HERE) => Down::Good,
        (Kind::On, Some(_)) => Down::Bad(PlayWhy::CloudFailed),
    }
}

/// What the core says about the saves of a game after an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    /// A sync of this game still runs.
    pub busy: bool,
    /// A sync of any game still runs.
    pub any: bool,
    /// Valve's number.
    pub state: i32,
    /// The core has found new files since the last run of this game.
    pub found: bool,
}

impl Saved {
    /// This PC has nothing that the cloud does not have.
    pub fn same(self) -> bool {
        !self.busy && !self.any && self.state == SAME
    }

    /// After `Closed::Upload` and `Again::Sent`. `result` is that of our upload.
    pub fn judge(self, result: Option<i32>) -> Down {
        match result {
            _ if self.busy => Down::Wait,
            Some(CLASH) => Down::Bad(PlayWhy::Conflict),
            Some(_) if matches!(self.state, BOTH | CONFLICT) => Down::Bad(PlayWhy::Conflict),
            Some(OK) if self.same() => Down::Good,
            // The state may need a moment. The host has a limit for it.
            Some(OK) | None => Down::Wait,
            Some(_) => Down::Bad(PlayWhy::CloudFailed),
        }
    }
}

/// Where a game may keep its saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Root {
    Documents,
    SavedGames,
    Roaming,
    Local,
    LocalLow,
}

/// How many entries of `ufs/savefiles` are asked for. The numbers can have gaps.
pub(crate) const MAX_SAVES: u32 = 32;

/// The folders of all entries. `None` if we do not understand one of them.
pub(crate) fn folders(
    saves: &[(String, String)],
    install: &Path,
    disk: &dyn Disk,
) -> Option<Vec<PathBuf>> {
    let mut folders: Vec<PathBuf> = Vec::new();
    for (root, path) in saves {
        let part = fixed_part(path)?;
        let base = match root.to_ascii_lowercase().as_str() {
            "gameinstall" => install.to_owned(),
            // All programs keep something there, so the folder alone would say nothing about the
            // saves of this one.
            _ if part.as_os_str().is_empty() => return None,
            "winmydocuments" => disk.known(Root::Documents)?,
            "winsavedgames" => disk.known(Root::SavedGames)?,
            "winappdataroaming" => disk.known(Root::Roaming)?,
            "winappdatalocal" => disk.known(Root::Local)?,
            "winappdatalocallow" => disk.known(Root::LocalLow)?,
            _ => return None,
        };
        let folder = base.join(part);
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    Some(folders)
}

/// The folders in front of the first wildcard or variable.
fn fixed_part(path: &str) -> Option<PathBuf> {
    let path = path.replace('/', "\\");
    let path = match path.find(['*', '?', '{']) {
        // A name that is only partly known is no folder.
        Some(at) => path[..at].rsplit_once('\\').map_or("", |(front, _)| front),
        None => path.as_str(),
    };
    let mut out = PathBuf::new();
    for part in path.split('\\') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ if part.contains([':', '%', '}', '\0']) => return None,
            _ if part.ends_with(['.', ' ']) => return None,
            _ => out.push(part),
        }
    }
    Some(out)
}

/// A folder and the drive that it is on. It is another one after somebody has made it anew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FolderId {
    pub volume: u64,
    pub file: [u8; 16],
}

pub(crate) struct Item {
    pub name: String,
    pub folder: bool,
    pub link: bool,
}

/// The names in a folder. `None` for one that could not be read.
pub(crate) type Listing = Box<dyn Iterator<Item = Option<Item>>>;

/// The questions about files. Nothing here changes one.
pub(crate) trait Disk {
    /// `Err(true)`: there is no such folder.
    fn list(&self, folder: &Path) -> Result<Listing, bool>;
    fn id(&self, folder: &Path) -> Option<FolderId>;
    /// Is it on a drive that cannot be taken out? It need not exist yet.
    fn is_fixed(&self, folder: &Path) -> bool;
    /// When it was made, in seconds since 1970.
    fn made(&self, folder: &Path) -> Option<u64>;
    fn known(&self, root: Root) -> Option<PathBuf>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Missing,
    Empty,
    Files,
}

/// How far the search for a first file goes.
const MAX_LOOK: u32 = 20_000;

/// Is there a file, at any depth? `None` if we cannot say.
fn look(disk: &dyn Disk, folder: &Path) -> Option<Look> {
    let mut left = MAX_LOOK;
    let mut found = Look::Missing;
    // A link may be a file that is only in the cloud of another program.
    let mut links = false;
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let listing = match disk.list(&folder) {
            Ok(listing) => listing,
            Err(true) if found == Look::Missing => return Some(Look::Missing),
            Err(_) => return None,
        };
        found = Look::Empty;
        for item in listing {
            let item = item?;
            left = left.checked_sub(1)?;
            match item {
                Item { link: true, .. } => links = true,
                Item { folder: false, .. } => return Some(Look::Files),
                Item { name, .. } => folders.push(folder.join(name)),
            }
        }
    }
    (!links).then_some(found)
}

/// What was there at the start of a game, and has to be there at its end. No `Debug`: paths.
#[derive(Clone)]
pub(crate) struct Places {
    install: PathBuf,
    id: FolderId,
    saves: Vec<Save>,
}

#[derive(Clone)]
struct Save {
    folder: PathBuf,
    was_there: bool,
    had_files: bool,
}

impl Places {
    /// `None` if one of the folders cannot be read.
    pub fn new(install: PathBuf, saves: Vec<PathBuf>, disk: &dyn Disk) -> Option<Self> {
        let id = disk.id(&install)?;
        let saves = saves.into_iter().map(|folder| Save {
            folder,
            was_there: false,
            had_files: false,
        });
        let saves = saves.collect();
        let mut places = Self { install, id, saves };
        places.note(disk).then_some(places)
    }

    /// Adds what is there now. Nothing that was noted before is taken back. False if one of the
    /// folders cannot be read.
    pub fn note(&mut self, disk: &dyn Disk) -> bool {
        self.saves.iter_mut().all(|save| {
            let look = look(disk, &save.folder);
            save.was_there |= matches!(look, Some(Look::Empty | Look::Files));
            save.had_files |= look == Some(Look::Files);
            look.is_some()
        })
    }

    /// Is everything still there? The core would take whatever is missing for deleted.
    pub fn complete(&self, disk: &dyn Disk) -> bool {
        disk.id(&self.install) == Some(self.id)
            && self
                .saves
                .iter()
                .all(|save| match look(disk, &save.folder) {
                    Some(Look::Files) => true,
                    Some(Look::Empty) => !save.had_files,
                    Some(Look::Missing) => !save.was_there,
                    None => false,
                })
    }

    /// Are they at the same places?
    pub fn same_as(&self, other: &Self) -> bool {
        let folders = |places: &Self| -> Vec<PathBuf> {
            let saves = places.saves.iter();
            saves.map(|save| save.folder.clone()).collect()
        };
        self.install == other.install && folders(self) == folders(other)
    }

    /// For a try in a process that has not seen the game: then every folder must hold something.
    pub fn all_hold_files(&self) -> bool {
        self.saves.iter().all(|save| save.had_files)
    }

    pub fn all_fixed(&self, disk: &dyn Disk) -> bool {
        disk.is_fixed(&self.install) && self.saves.iter().all(|save| disk.is_fixed(&save.folder))
    }
}

/// The disk of this PC.
pub(crate) struct Real;

impl Disk for Real {
    fn list(&self, folder: &Path) -> Result<Listing, bool> {
        let missing = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        let entries = fs::read_dir(folder).map_err(missing)?;
        Ok(Box::new(entries.map(|entry| {
            let entry = entry.ok()?;
            // Of a link, this is the link itself.
            let meta = entry.metadata().ok()?;
            Some(Item {
                name: entry.file_name().to_string_lossy().into_owned(),
                folder: meta.is_dir(),
                link: meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
            })
        })))
    }

    fn id(&self, folder: &Path) -> Option<FolderId> {
        let file = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder)
            .ok()?;
        let mut info = FILE_ID_INFO::default();
        // SAFETY: an open handle, and a live structure of the size that we say.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        (ok != 0).then_some(FolderId {
            volume: info.VolumeSerialNumber,
            file: info.FileId.Identifier,
        })
    }

    fn is_fixed(&self, folder: &Path) -> bool {
        const FIXED: u32 = 3;
        // What exists of it, with all links and made-up drive letters followed.
        let Some(real) = folder
            .ancestors()
            .find_map(|path| fs::canonicalize(path).ok())
        else {
            return false;
        };
        let disk = |c: Component| matches!(c, Component::Prefix(p) if matches!(p.kind(), Prefix::VerbatimDisk(_)));
        if !real.components().next().is_some_and(disk) {
            return false;
        }
        let mut volume = [0u16; 1024];
        // SAFETY: a zero-terminated path, and a buffer of the size that we say.
        unsafe {
            GetVolumePathNameW(
                wide(&real.to_string_lossy()).as_ptr(),
                volume.as_mut_ptr(),
                volume.len() as u32,
            ) != 0
                && GetDriveTypeW(volume.as_ptr()) == FIXED
        }
    }

    fn made(&self, folder: &Path) -> Option<u64> {
        let made = fs::metadata(folder).ok()?.created().ok()?;
        Some(made.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())
    }

    fn known(&self, root: Root) -> Option<PathBuf> {
        let id: GUID = match root {
            Root::Documents => FOLDERID_Documents,
            Root::SavedGames => FOLDERID_SavedGames,
            Root::Roaming => FOLDERID_RoamingAppData,
            Root::Local => FOLDERID_LocalAppData,
            Root::LocalLow => FOLDERID_LocalAppDataLow,
        };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: a live id and out parameter. The text ends with a zero, and we free it, also
        // after a failure, as the function asks for.
        let path = unsafe {
            let ok = SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut text) >= 0;
            let path = (ok && !text.is_null()).then(|| {
                let len = (0..).take_while(|&n| *text.add(n) != 0).count();
                String::from_utf16(std::slice::from_raw_parts(text, len)).ok()
            });
            CoTaskMemFree(text.cast());
            path.flatten()
        };
        path.map(PathBuf::from).filter(|path| path.is_absolute())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn on() -> Sources {
        Sources {
            loaded: true,
            quota: "1000".into(),
            stored: Some((1000, 900)),
            categories: vec![2, 23],
            saves: vec![("WinSavedGames".into(), "Sample".into())],
            strange: false,
            account_on: true,
            app_on: true,
        }
    }

    fn none() -> Sources {
        Sources {
            quota: String::new(),
            stored: None,
            categories: vec![2],
            saves: Vec::new(),
            ..on()
        }
    }

    #[test]
    fn a_cloud_is_only_known_if_all_sources_agree() {
        assert_eq!(kind(&on()), Some(Kind::On));
        assert_eq!(kind(&none()), Some(Kind::None));
        assert_eq!(
            kind(&Sources {
                quota: "0".into(),
                stored: Some((0, 0)),
                ..none()
            }),
            Some(Kind::None)
        );
        // A game that stores its saves through the core has no entry.
        assert_eq!(
            kind(&Sources {
                saves: Vec::new(),
                ..on()
            }),
            Some(Kind::On)
        );
        for (account_on, app_on) in [(false, true), (true, false), (false, false)] {
            assert_eq!(
                kind(&Sources {
                    account_on,
                    app_on,
                    ..on()
                }),
                Some(Kind::Off)
            );
            assert_eq!(
                kind(&Sources {
                    account_on,
                    app_on,
                    ..none()
                }),
                Some(Kind::None)
            );
        }
        // Each source alone missing.
        for broken in [
            Sources {
                loaded: false,
                ..on()
            },
            Sources {
                strange: true,
                ..on()
            },
            Sources {
                quota: String::new(),
                ..on()
            },
            Sources {
                quota: "0".into(),
                ..on()
            },
            Sources {
                quota: "many".into(),
                ..on()
            },
            Sources {
                quota: "-1".into(),
                ..on()
            },
            Sources {
                stored: None,
                ..on()
            },
            Sources {
                stored: Some((0, 0)),
                ..on()
            },
            Sources {
                categories: vec![2],
                ..on()
            },
            // And each alone there.
            Sources {
                loaded: false,
                ..none()
            },
            Sources {
                strange: true,
                ..none()
            },
            Sources {
                quota: "5".into(),
                ..none()
            },
            Sources {
                quota: "x".into(),
                ..none()
            },
            Sources {
                stored: Some((5, 0)),
                ..none()
            },
            Sources {
                stored: Some((0, 5)),
                ..none()
            },
            Sources {
                categories: vec![2, 23],
                ..none()
            },
            Sources {
                saves: on().saves,
                ..none()
            },
        ] {
            assert_eq!(kind(&broken), None);
        }
    }

    #[test]
    fn what_is_shown() {
        for (kind, state, cloud) in [
            (None, 2, Cloud::Unknown),
            (Some(Kind::None), 2, Cloud::None),
            (Some(Kind::Off), 2, Cloud::Off),
            (Some(Kind::On), 2, Cloud::Same),
            (Some(Kind::On), 3, Cloud::Busy),
            (Some(Kind::On), 4, Cloud::There),
            (Some(Kind::On), 5, Cloud::Here),
            (Some(Kind::On), 6, Cloud::Conflict),
            (Some(Kind::On), 7, Cloud::Conflict),
            (Some(Kind::On), 8, Cloud::Unknown),
            (Some(Kind::On), 0, Cloud::Unknown),
        ] {
            assert_eq!(shown(kind, state), cloud);
        }
    }

    #[test]
    fn there_are_five_orders_and_only_an_exit_step_has_flag_4() {
        let all = [
            Order::Down,
            Order::Note,
            Order::Up,
            Order::Look,
            Order::Again,
        ];
        let forms = all.map(Order::form);
        assert_eq!(forms, [(1, 2), (4, 2), (2, 4), (4, 4), (2, 0)]);
    }

    #[test]
    fn every_outcome_of_a_download() {
        use PlayWhy::{CloudFailed, Conflict, OtherDevice};
        for state in -1..10 {
            for busy in [false, true] {
                assert_eq!(after_down(Kind::None, None, busy, state), Down::Good);
                let off = if busy { Down::Wait } else { Down::Good };
                assert_eq!(after_down(Kind::Off, None, busy, state), off);
                let on = |result| after_down(Kind::On, result, busy, state);
                assert_eq!(on(None), Down::Wait);
                assert_eq!(on(Some(60)), Down::Bad(Conflict));
                assert_eq!(on(Some(108)), Down::Bad(OtherDevice));
                let want = match state {
                    _ if busy => Down::Wait,
                    2 | 5 => Down::Good,
                    6 | 7 => Down::Bad(Conflict),
                    _ => Down::Bad(CloudFailed),
                };
                assert_eq!(on(Some(1)), want, "{state} {busy}");
                for result in [0, 2, 3, -1, 109] {
                    let good = on(Some(result)) == Down::Good;
                    assert!(!good, "{result} {state} {busy}");
                }
            }
        }
    }

    #[test]
    fn a_save_is_safe_only_if_everything_says_so() {
        for state in -1..10 {
            for (busy, any) in [(false, false), (false, true), (true, true)] {
                let saved = Saved {
                    busy,
                    any,
                    state,
                    found: false,
                };
                for result in [None, Some(0), Some(1), Some(2), Some(60), Some(108)] {
                    let good = result == Some(1) && !any && state == 2;
                    let judged = saved.judge(result);
                    assert_eq!(judged == Down::Good, good, "{saved:?} {result:?}");
                    if busy || result.is_none() {
                        assert_eq!(judged, Down::Wait);
                    } else if result == Some(60) || matches!(state, 6 | 7) {
                        assert_eq!(judged, Down::Bad(PlayWhy::Conflict));
                    } else if result != Some(1) {
                        assert_eq!(judged, Down::Bad(PlayWhy::CloudFailed));
                    }
                }
            }
        }
    }

    #[test]
    fn save_folders_and_their_roots() {
        let install = Path::new("C:\\games\\common\\Sample");
        let ask = |root: &str, path: &str| folders(&[(root.into(), path.into())], install, &Real);
        for (root, known) in [
            ("WinMyDocuments", Root::Documents),
            ("WinSavedGames", Root::SavedGames),
            ("WinAppDataRoaming", Root::Roaming),
            ("winappdatalocal", Root::Local),
            ("WinAppDataLocalLow", Root::LocalLow),
        ] {
            let base = Real.known(known).unwrap();
            assert_eq!(ask(root, "A/B/"), Some(vec![base.join("A\\B")]));
            assert_eq!(ask(root, "A/{64BitSteamID}/B"), Some(vec![base.join("A")]));
            assert_eq!(ask(root, "A/B*/C"), Some(vec![base.join("A")]));
            // The whole folder of the user would always hold something.
            for path in ["", "/", "*", "{64BitSteamID}/A"] {
                assert_eq!(ask(root, path), None);
            }
        }
        assert_eq!(ask("gameinstall", ""), Some(vec![install.to_owned()]));
        assert_eq!(ask("GameInstall", "save"), Some(vec![install.join("save")]));
        for root in ["", "MacHome", "LinuxHome", "WindowsHome", "WinProgramData"] {
            assert_eq!(ask(root, "A"), None);
        }
        for path in [
            "../A",
            "A/../..",
            "C:/A",
            "%APPDATA%/A",
            "A./B",
            "A /B",
            "A:b",
        ] {
            assert_eq!(ask("gameinstall", path), None, "{path}");
        }
        assert_eq!(folders(&[], install, &Real), Some(Vec::new()));
        let twice = ("gameinstall".to_owned(), "a".to_owned());
        assert_eq!(
            folders(&[twice.clone(), twice], install, &Real)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn a_missing_or_emptied_folder_is_noticed() {
        let dir = TempDir::new();
        let [install, save, later] = ["install", "save", "later"].map(|name| dir.join(name));
        for folder in [&install, &save] {
            fs::create_dir(folder).unwrap();
        }
        let deep = save.join("a\\b");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("file"), b"1").unwrap();
        let folders = vec![save.clone(), later.clone()];
        let mut places = Places::new(install.clone(), folders, &Real).unwrap();
        assert!(places.complete(&Real) && !places.all_hold_files());
        assert!(places.all_fixed(&Real));

        // Emptied, and gone.
        fs::remove_file(deep.join("file")).unwrap();
        assert!(!places.complete(&Real));
        fs::remove_dir_all(&save).unwrap();
        assert!(!places.complete(&Real));
        fs::create_dir(&save).unwrap();
        assert!(!places.complete(&Real));
        fs::write(save.join("other"), b"").unwrap();
        assert!(places.complete(&Real));

        // What only the download has made counts as well, once it is noted.
        fs::create_dir(&later).unwrap();
        assert!(places.complete(&Real) && places.note(&Real));
        fs::remove_dir(&later).unwrap();
        assert!(!places.complete(&Real));
        fs::write(&later, b"a file in its place").unwrap();
        assert!(!places.complete(&Real));
        fs::remove_file(&later).unwrap();
        fs::create_dir(&later).unwrap();
        assert!(places.complete(&Real));

        // The same path, but another folder.
        fs::rename(&install, dir.join("old")).unwrap();
        assert!(!places.complete(&Real));
        fs::create_dir(&install).unwrap();
        assert!(!places.complete(&Real));
        fs::remove_dir(&install).unwrap();
        fs::rename(dir.join("old"), &install).unwrap();
        assert!(places.complete(&Real));
        assert!(Places::new(dir.join("none"), Vec::new(), &Real).is_none());
    }

    #[test]
    fn drives_that_can_go_away_are_not_fixed() {
        let dir = TempDir::new();
        assert!(Real.is_fixed(&dir));
        assert!(Real.is_fixed(&dir.join("not\\yet\\there")));
        assert!(!Real.is_fixed(Path::new("relative")));
        assert!(Real.made(&dir).is_some_and(|time| time > 1_700_000_000));
        assert!(Real.made(&dir.join("none")).is_none());
    }
}
