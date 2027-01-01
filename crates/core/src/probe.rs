//! Extra answers for the live tests with the owner. Only with the feature `attended`, which is
//! never part of a shipped build.
//!
//! The result holds no name, id or number of games: only yes or no, whole percentages, and
//! callback numbers with the length of their payload.

use crate::content::{
    Live, STATE_BEGUN, STATE_INSTALLED, STATE_RUNNING, STATE_STARTED, STATE_UNINSTALLED,
    STATE_UPDATE, TEST_APPS,
};
use crate::guard::{self, Acf, Ask};
use crate::library::Library;
use crate::real::Obj;
use crate::{AppRead, CoreError};
use hushwisp_ipc::{art_path_ok, Folder, Row, Why, MINUTES_KNOWN};
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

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
    /// `None` before the first `read_content`.
    pub content: Option<ContentShares>,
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

/// What the core says about installed apps, against the files on the disk. Shares are in whole
/// percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentShares {
    /// Of the installed apps: the folder is the one that the app's own file names.
    pub folder_equal: u8,
    /// Of the installed apps: the same size.
    pub size_equal: u8,
    /// For every installed app all lists of its files are there and whole.
    pub manifests_whole: bool,
    /// Of the installed apps: the app data names the same folder as the app's own file.
    pub folder_named: u8,
    /// At least one app is installed without work to do, and for each of those an uninstall would
    /// pass all checks of the disk. Without the shared redistributables: other apps need them, so
    /// that they can never go is right.
    pub all_removable: bool,
    /// Why one of the others may not go.
    pub refused_shared: bool,
    pub refused_files: bool,
    pub refused_folder: bool,
    /// At least one app that was read has a licence agreement, without its DLC.
    pub licence_found: bool,
    /// At least one app that was read has DLC. If not, the next one says nothing.
    pub dlc_found: bool,
    /// At least one DLC of them has a licence agreement, owned or not.
    pub dlc_licence_found: bool,
    /// Of the apps that are not installed: the state is 0 or 1.
    pub idle: u8,
    /// The longest time that one app took, as for `facts`.
    pub longest_ms: u32,
    /// The longest time for the checks of the disk before an uninstall.
    pub longest_removable_ms: u32,
}

/// The largest test app.
const TEST_SIZE: u64 = 500_000_000;

#[derive(Default)]
pub(crate) struct ContentTally {
    installed: u32,
    folder_equal: u32,
    size_equal: u32,
    whole: u32,
    named: u32,
    ready: u32,
    removable: u32,
    refused: [bool; 3],
    licence: bool,
    dlc: bool,
    dlc_licence: bool,
    others: u32,
    idle: u32,
    longest: Duration,
    longest_removable: Duration,
}

impl ContentTally {
    /// Makes the checks although their gates are shut.
    pub fn read(&mut self, app: u32, ask: &Live) -> Result<(), CoreError> {
        let start = Instant::now();
        self.licence |= ask.app_has_licence(app)?;
        ask.has_licence(app)?;
        let state = ask.state(app)?.unwrap_or(0);
        if state & STATE_INSTALLED == 0 {
            self.others += 1;
            self.idle += u32::from(matches!(state, 0 | STATE_UNINSTALLED));
            ask.needed(app)?;
        } else {
            self.installed += 1;
            let on_disk = ask.on_disk(app)?;
            let dir = ask.install_dir(app)?;
            if let Some(library) = ask.library_of(app)? {
                let apps = Path::new(&library.path).join("steamapps");
                let acf = Acf::read(&apps.join(guard::acf_name(app)));
                let name = acf.as_ref().and_then(|acf| acf.text("installdir"));
                let want = name.map(|name| apps.join("common").join(name));
                let same = want.zip(dir).is_some_and(|(want, dir)| {
                    want.to_string_lossy().to_lowercase() == dir.to_lowercase()
                });
                self.folder_equal += u32::from(same);
                let named = ask.folder_name(app)?.to_lowercase();
                self.named += u32::from(name.is_some_and(|name| name.to_lowercase() == named));
                let size = acf.as_ref().and_then(|acf| acf.number("SizeOnDisk"));
                self.size_equal += u32::from(size == Some(on_disk));
                let whole = name.and_then(|name| guard::files_known(ask.steam(), &apps, name, app));
                self.whole += u32::from(whole.is_some());
            }
            // Only for the time. What it says is counted below.
            if let Err(guard::No::Core(error)) = ask.removable(app, false) {
                return Err(error);
            }
        }
        self.longest = self.longest.max(start.elapsed());

        if state & STATE_INSTALLED != 0 && state & guard::NO_UNINSTALL == 0 && app != REDIST {
            self.ready += 1;
            let start = Instant::now();
            match ask.removable(app, true) {
                Ok(()) => self.removable += 1,
                Err(guard::No::Why(why)) => {
                    let known = [Why::Shared, Why::Files, Why::Folder];
                    for (refused, one) in self.refused.iter_mut().zip(known) {
                        *refused |= why == one;
                    }
                }
                Err(guard::No::Core(error)) => return Err(error),
            }
            self.longest_removable = self.longest_removable.max(start.elapsed());
        }
        // One is enough, and there can be thousands.
        if !self.dlc_licence {
            let (dlc, licence) = ask.dlc(app)?;
            self.dlc |= dlc;
            self.dlc_licence = licence;
        }
        Ok(())
    }

    pub fn shares(&self) -> Option<ContentShares> {
        (self.installed + self.others > 0).then(|| ContentShares {
            folder_equal: percent(self.folder_equal, self.installed),
            size_equal: percent(self.size_equal, self.installed),
            manifests_whole: self.whole == self.installed,
            folder_named: percent(self.named, self.installed),
            all_removable: self.ready > 0 && self.removable == self.ready,
            refused_shared: self.refused[0],
            refused_files: self.refused[1],
            refused_folder: self.refused[2],
            licence_found: self.licence,
            dlc_found: self.dlc,
            dlc_licence_found: self.dlc_licence,
            idle: percent(self.idle, self.others),
            longest_ms: self.longest.as_millis() as u32,
            longest_removable_ms: self.longest_removable.as_millis() as u32,
        })
    }
}

/// `owned`: the apps of the account, without those of others that are only installed here.
pub(crate) fn find_test_app(owned: &[u32], ask: &dyn Ask) -> Result<Option<u32>, CoreError> {
    for app in TEST_APPS {
        if is_test_app(app, false, owned, ask)? {
            return Ok(Some(app));
        }
    }
    Ok(None)
}

/// `ours`: an earlier test has installed it, so it may be there already.
pub(crate) fn is_test_app(
    app: u32,
    ours: bool,
    owned: &[u32],
    ask: &dyn Ask,
) -> Result<bool, CoreError> {
    Ok(TEST_APPS.contains(&app)
        && owned.contains(&app)
        && ask.type_known(app)?
        && !ask.has_licence(app)?
        && match ask.state(app)? {
            Some(0 | STATE_UNINSTALLED) => (1..TEST_SIZE).contains(&ask.needed(app)?),
            state => ours && state.is_some(),
        })
}

/// The shared redistributables. An install can update them.
const REDIST: u32 = 228_980;

/// Everything that is installed, as the files in the library folders say. No `Debug`: only what
/// `compare` makes of two of these may be written down.
pub struct Installed {
    /// Every folder and every file could be read.
    complete: bool,
    folders: Vec<String>,
    apps: HashMap<(usize, u32), App>,
    /// The folders of the games and when something directly in them was last changed.
    dirs: HashMap<(usize, String), SystemTime>,
}

#[derive(PartialEq)]
struct App {
    state: u64,
    /// Build, folder and depots.
    content: (u64, String, Vec<(u32, u64)>),
}

/// Two `Installed` of the same PC. Yes or no only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changes {
    /// Both could be read in full, with the same library folders. If not, nothing else counts.
    pub readable: bool,
    /// Every other app is still there and installed as before, with the same build and depots.
    pub others_same: bool,
    /// An app appeared that is neither the test app nor the redistributables.
    pub others_added: bool,
    /// Another app has got the mark "update required".
    pub update_required: bool,
    /// Another app has got the mark "started".
    pub started: bool,
    /// The state of another app changed in any other way.
    pub other_state: bool,
    /// No folder of another game is gone or was changed.
    pub folders_same: bool,
    pub redist_same: bool,
    /// The test app is installed or begun in the second one.
    pub test_app: bool,
}

impl Installed {
    /// Reads all `appmanifest_*.acf` below these folders. Needs no core, so it also works after
    /// `Core::close`.
    pub fn read(folders: &[Folder]) -> Self {
        let mut found = Self {
            complete: !folders.is_empty(),
            folders: folders.iter().map(|f| f.path.to_lowercase()).collect(),
            apps: HashMap::new(),
            dirs: HashMap::new(),
        };
        for (i, folder) in folders.iter().enumerate() {
            let apps = Path::new(&folder.path).join("steamapps");
            let ok = found
                .read_apps(i, &apps)
                .and_then(|()| found.read_dirs(i, &apps));
            found.complete &= ok.is_some();
        }
        found
    }

    fn read_apps(&mut self, folder: usize, apps: &Path) -> Option<()> {
        for entry in fs::read_dir(apps).ok()? {
            let entry = entry.ok()?;
            if !guard::is_acf(&entry.file_name().to_string_lossy().to_lowercase()) {
                continue;
            }
            let acf = Acf::read(&entry.path())?;
            // An install that has just begun has no such list yet. That is no reason to compare nothing.
            let mut depots = match acf.has("InstalledDepots") {
                true => acf.depots()?,
                false => Vec::new(),
            };
            depots.sort_unstable();
            let app = App {
                state: acf.number("StateFlags")?,
                content: (
                    acf.number("buildid")?,
                    acf.text("installdir")?.to_lowercase(),
                    depots,
                ),
            };
            let id = u32::try_from(acf.number("appid")?).ok()?;
            if self.apps.insert((folder, id), app).is_some() {
                return None;
            }
        }
        Some(())
    }

    fn read_dirs(&mut self, folder: usize, apps: &Path) -> Option<()> {
        let common = apps.join("common");
        if !common.exists() {
            return Some(());
        }
        for entry in fs::read_dir(common).ok()? {
            let entry = entry.ok()?;
            // Not `entry.metadata`: the list of a folder can hold an old time.
            let changed = fs::metadata(entry.path()).ok()?.modified().ok()?;
            let name = entry.file_name().to_string_lossy().to_lowercase();
            self.dirs.insert((folder, name), changed);
        }
        Some(())
    }

    /// Could be read, and no app has an update that our switch for downloads could start.
    /// `except` is the test app.
    pub fn is_idle(&self, except: Option<u32>) -> bool {
        let busy = u64::from(STATE_BEGUN | STATE_RUNNING | 8);
        let mut apps = self.apps.iter().filter(|((_, id), _)| Some(*id) != except);
        self.complete && apps.all(|(_, app)| app.state & busy == 0)
    }

    /// Leaves this folder of a game out of every comparison, wherever a folder of that name is.
    pub fn forget_folder(&mut self, dir: &Path) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        self.dirs.retain(|(_, n), _| *n != name.to_lowercase());
    }

    pub fn compare(&self, after: &Installed, test: Option<u32>) -> Changes {
        let own = |id: u32| id == REDIST || Some(id) == test;
        let mut changes = Changes {
            readable: self.complete && after.complete && self.folders == after.folders,
            others_same: true,
            others_added: after
                .apps
                .keys()
                .any(|key| !own(key.1) && !self.apps.contains_key(key)),
            update_required: false,
            started: false,
            other_state: false,
            folders_same: true,
            redist_same: true,
            test_app: after.apps.keys().any(|key| Some(key.1) == test),
        };
        for (key, before) in self.apps.iter().filter(|(key, _)| !own(key.1)) {
            let Some(now) = after.apps.get(key) else {
                changes.others_same = false;
                continue;
            };
            let lost = before.state & !now.state & u64::from(STATE_INSTALLED) != 0;
            changes.others_same &= before.content == now.content && !lost;
            let gained = now.state & !before.state;
            changes.update_required |= gained & u64::from(STATE_UPDATE) != 0;
            changes.started |= gained & u64::from(STATE_STARTED) != 0;
            let expected = u64::from(STATE_UPDATE | STATE_STARTED);
            changes.other_state |= now.state & !expected != before.state & !expected
                || before.state & !now.state & expected != 0;
        }
        let redist = |of: &Self| {
            let mut found: Vec<_> = of
                .apps
                .iter()
                .filter(|(key, _)| key.1 == REDIST)
                .map(|(key, app)| (key.0, app.content.0, app.content.2.clone()))
                .collect();
            found.sort_unstable();
            found
        };
        changes.redist_same = redist(self) == redist(after);
        let mut own_dirs = Vec::new();
        for (key, app) in self.apps.iter().chain(&after.apps) {
            if own(key.1) {
                own_dirs.push((key.0, app.content.1.clone()));
            }
        }
        changes.folders_same = self
            .dirs
            .iter()
            .all(|(key, time)| own_dirs.contains(key) || after.dirs.get(key) == Some(time));
        changes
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
    use crate::testing::TempDir;

    #[test]
    fn percentages_are_whole_and_never_divide_by_zero() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(999, 1000), 99, "100 means all");
        assert_eq!(percent(u32::MAX, u32::MAX), 100);
    }

    /// Two library folders. App 10 is a game, 1007 the test app.
    struct Disk {
        root: TempDir,
        folders: Vec<Folder>,
    }

    impl Disk {
        fn new() -> Self {
            let root = TempDir::new();
            let folders = [0, 1].map(|index| Folder {
                index,
                usable: true,
                free: 0,
                total: 0,
                path: root.join(index.to_string()).to_str().unwrap().to_owned(),
            });
            guard::fake::install(&root.join("0"), 10, "Game");
            guard::fake::install(&root.join("1"), 20, "Second");
            guard::fake::install(&root.join("1"), REDIST, "Shared");
            Disk {
                root,
                folders: folders.into(),
            }
        }

        fn read(&self) -> Installed {
            Installed::read(&self.folders)
        }

        fn edit(&self, file: &str, from: &str, to: &str) {
            let path = self.root.join(file);
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains(from));
            fs::write(path, text.replacen(from, to, 1)).unwrap();
        }
    }

    const SAME: Changes = Changes {
        readable: true,
        others_same: true,
        others_added: false,
        update_required: false,
        started: false,
        other_state: false,
        folders_same: true,
        redist_same: true,
        test_app: false,
    };

    fn changes(damage: impl FnOnce(&Disk)) -> Changes {
        let disk = Disk::new();
        let before = disk.read();
        assert!(before.is_idle(None));
        damage(&disk);
        before.compare(&disk.read(), Some(1007))
    }

    #[test]
    fn only_the_test_app_may_come_and_go() {
        assert_eq!(changes(|_| {}), SAME);
        let test_app = |d: &Disk| guard::fake::install(&d.root.join("0"), 1007, "Test");
        let with = Changes {
            test_app: true,
            ..SAME
        };
        assert_eq!(changes(test_app), with);
        let disk = Disk::new();
        test_app(&disk);
        let before = disk.read();
        fs::remove_file(disk.root.join("0/steamapps/appmanifest_1007.acf")).unwrap();
        fs::remove_dir(disk.root.join("0/steamapps/common/Test")).unwrap();
        assert_eq!(before.compare(&disk.read(), Some(1007)), SAME);
        // Without a test app it is one like any other.
        assert!(!before.compare(&disk.read(), None).others_same);
    }

    #[test]
    fn every_change_of_another_app_is_noticed() {
        const GAME: &str = "0/steamapps/appmanifest_10.acf";
        let state = |to: &str| {
            let to = format!("\"StateFlags\"\t\t\"{to}\"");
            changes(|d| d.edit(GAME, "\"StateFlags\"\t\t\"4\"", &to))
        };
        let update = Changes {
            update_required: true,
            ..SAME
        };
        assert_eq!(state("6"), update);
        let started = Changes {
            started: true,
            ..update
        };
        assert_eq!(state("1030"), started);
        let other = Changes {
            other_state: true,
            ..SAME
        };
        assert_eq!(state("516"), other);
        let gone = Changes {
            others_same: false,
            ..other
        };
        assert_eq!(state("0"), gone);

        let content = Changes {
            others_same: false,
            ..SAME
        };
        for (from, to) in [
            ("\"buildid\"\t\t\"3\"", "\"buildid\"\t\t\"4\""),
            ("\"manifest\"\t\t\"5\"", "\"manifest\"\t\t\"6\""),
            ("\"Game\"", "\"Game2\""),
        ] {
            assert_eq!(changes(|d| d.edit(GAME, from, to)), content, "{from}");
        }
        let removed = changes(|d| fs::remove_file(d.root.join(GAME)).unwrap());
        assert_eq!(removed, content);
        let added = Changes {
            others_added: true,
            ..SAME
        };
        assert_eq!(
            changes(|d| guard::fake::install(&d.root.join("0"), 30, "New")),
            added
        );
        let redist = Changes {
            redist_same: false,
            ..SAME
        };
        let file = format!("1/steamapps/appmanifest_{REDIST}.acf");
        let changed = changes(|d| d.edit(&file, "\"buildid\"\t\t\"3\"", "\"buildid\"\t\t\"4\""));
        assert_eq!(changed, redist);

        let folder = Changes {
            folders_same: false,
            ..SAME
        };
        let game = "0/steamapps/common/Game";
        let gone = changes(|d| fs::remove_dir(d.root.join(game)).unwrap());
        assert_eq!(gone, folder);
        let touched = changes(|d| {
            std::thread::sleep(Duration::from_millis(20));
            fs::write(d.root.join(game).join("x"), "").unwrap();
        });
        assert_eq!(touched, folder);
        let redist_folder = "1/steamapps/common/Shared";
        assert_eq!(
            changes(|d| fs::remove_dir(d.root.join(redist_folder)).unwrap()),
            SAME
        );
    }

    #[test]
    fn an_install_without_a_list_of_depots_can_be_compared() {
        let begun = |d: &Disk| {
            let text =
                "\"AppState\" { \"appid\" \"77\" \"StateFlags\" \"1026\" \"installdir\" \"New\" \
                        \"buildid\" \"0\" }";
            fs::write(d.root.join("1/steamapps/appmanifest_77.acf"), text).unwrap();
        };
        let disk = Disk::new();
        begun(&disk);
        let before = disk.read();
        assert!(!before.is_idle(None) && before.compare(&disk.read(), None).readable);
        assert!(before.compare(&disk.read(), None).others_same);
    }

    #[test]
    fn what_cannot_be_read_is_never_the_same() {
        let broken = changes(|d| {
            fs::write(d.root.join("1/steamapps/appmanifest_20.acf"), "").unwrap();
        });
        assert!(!broken.readable);
        assert!(!changes(|d| fs::remove_dir_all(d.root.join("1")).unwrap()).readable);
        let disk = Disk::new();
        let other = Installed::read(&disk.folders[..1]);
        assert!(!disk.read().compare(&other, None).readable);
        assert!(!Installed::read(&[]).is_idle(None));
    }

    #[test]
    fn idle_means_that_no_app_has_work_to_do() {
        for (state, idle) in [
            (4, true),
            (0x44, true),
            (6, false),
            (12, false),
            (0x104, false),
            (0x204, false),
            (0x404, false),
        ] {
            let disk = Disk::new();
            let to = format!("\"StateFlags\"\t\t\"{state}\"");
            let from = "\"StateFlags\"\t\t\"4\"";
            disk.edit("0/steamapps/appmanifest_10.acf", from, &to);
            assert_eq!(disk.read().is_idle(None), idle, "{state:#x}");
            assert!(disk.read().is_idle(Some(10)));
        }
    }
}
