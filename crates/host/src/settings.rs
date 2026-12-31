//! `settings.bin`: the few choices of the user that have to last. No account and no id.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

use fasteam_ipc::{Notify, Presence};
use fasteam_log::{log, Code, Os};

const FILE: &str = "settings.bin";
const NEW_FILE: &str = "settings.tmp";
const MAGIC: [u8; 4] = *b"FSE1";
const VERSION: u8 = 1;

/// No `Debug`: this says something about the user.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub own: Presence,
    pub notify: Notify,
    /// The sign-in of the web view stays on the disk.
    pub keep_web: bool,
}

impl Settings {
    pub const DEFAULT: Self = Self {
        own: Presence::Unset,
        notify: Notify::Plain,
        keep_web: false,
    };

    fn to_bytes(self) -> [u8; 8] {
        let [a, b, c, d] = MAGIC;
        let keep = self.keep_web.into();
        [a, b, c, d, VERSION, self.own as u8, self.notify as u8, keep]
    }

    fn from_bytes(data: &[u8]) -> Option<Self> {
        let &[own, notify, keep] = data.strip_prefix(&MAGIC)?.strip_prefix(&[VERSION])? else {
            return None;
        };
        Some(Self {
            own: Presence::from_u8(own)?,
            notify: Notify::from_u8(notify)?,
            keep_web: match keep {
                0 => false,
                1 => true,
                _ => return None,
            },
        })
    }
}

/// The choices as they count now, and their file.
pub struct Keeper {
    now: Settings,
    /// `None` if this user has no folder for our data. The choices hold for this run then.
    folder: Option<PathBuf>,
}

impl Keeper {
    pub fn new(folder: Option<PathBuf>) -> Self {
        let mut keeper = Self {
            now: Settings::DEFAULT,
            folder,
        };
        keeper.now = keeper.read().ok().flatten().unwrap_or(Settings::DEFAULT);
        keeper
    }

    /// Of a mock only.
    pub fn pretend(&mut self, own: Presence) {
        self.now.own = own;
    }

    pub fn now(&self) -> Settings {
        self.now
    }

    pub fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let old = self.now;
        change(&mut self.now);
        if self.now != old {
            let _ = self.store();
        }
    }

    /// As `change`, for choices that must not count any more. `Err` if the file still holds
    /// others: then nobody else may be signed in.
    pub fn reset(&mut self, change: impl Fn(&mut Settings)) -> io::Result<()> {
        change(&mut self.now);
        // What the file says now, not what it said at the start: it may not have been readable.
        let clean = match self.read() {
            Ok(None) => true,
            Ok(Some(stored)) => {
                let mut wanted = stored;
                change(&mut wanted);
                wanted == stored
            }
            Err(_) => false,
        };
        if clean {
            return Ok(());
        }
        self.store()
    }

    /// `Ok(None)` if there is no file. An `Err` also for one that makes no sense.
    fn read(&self) -> io::Result<Option<Settings>> {
        let Some(folder) = &self.folder else {
            return Ok(None);
        };
        match fs::read(folder.join(FILE)) {
            Ok(data) => match Settings::from_bytes(&data) {
                Some(settings) => Ok(Some(settings)),
                None => Err(ErrorKind::InvalidData.into()),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// If it cannot be written, the file goes, so that no older choice comes back. `Err` if that
    /// fails as well.
    fn store(&self) -> io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        let Err(error) = self.write(folder) else {
            return Ok(());
        };
        log_failure("write", &error);
        let _ = fs::remove_file(folder.join(NEW_FILE));
        match fs::remove_file(folder.join(FILE)) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                log_failure("delete", &e);
                Err(e)
            }
            _ => Ok(()),
        }
    }

    /// The old file stays whole until the new one is safely on the disk.
    fn write(&self, folder: &std::path::Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        let new = folder.join(NEW_FILE);
        let mut file = File::create(&new)?;
        file.write_all(&self.now.to_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, folder.join(FILE))
    }
}

fn log_failure(op: &'static str, e: &io::Error) {
    let code = e.raw_os_error().unwrap_or(0) as u32;
    log!(Warn, "settings.failed", op = Code(op), code = Os(code));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("fasteam-settings-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }
        fn keeper(&self) -> Keeper {
            Keeper::new(Some(self.0.clone()))
        }
        fn file(&self) -> PathBuf {
            self.0.join(FILE)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Nobody can write or delete it meanwhile.
    fn block(file: &Path) -> File {
        let mut options = OpenOptions::new();
        options.read(true).share_mode(1).open(file).unwrap()
    }

    #[test]
    fn round_trip() {
        let folder = Folder::new("round");
        let mut keeper = folder.keeper();
        assert!(keeper.now() == Settings::DEFAULT);
        keeper.change(|s| s.notify = Notify::Plain);
        assert!(!folder.file().exists(), "nothing has changed");
        keeper.change(|s| {
            *s = Settings {
                own: Presence::Invisible,
                notify: Notify::Name,
                keep_web: true,
            }
        });
        assert_eq!(fs::read(folder.file()).unwrap(), b"FSE1\x01\x02\x02\x01");
        assert!(folder.keeper().now() == keeper.now());
        assert!(!folder.0.join(NEW_FILE).exists());
    }

    #[test]
    fn damaged_files_choose_nothing() {
        let folder = Folder::new("damaged");
        fs::create_dir_all(&folder.0).unwrap();
        for bad in [
            &b""[..],
            b"FSE1",
            b"FSE1\x02\x01\x01\x00",
            b"FSE2\x01\x01\x01\x00",
            b"FSE1\x01\x04\x01\x00",
            b"FSE1\x01\x01\x03\x00",
            b"FSE1\x01\x01\x01\x02",
            b"FSE1\x01\x01\x01",
            b"FSE1\x01\x01\x01\x00\x00",
        ] {
            fs::write(folder.file(), bad).unwrap();
            assert!(folder.keeper().now() == Settings::DEFAULT);
        }
    }

    #[test]
    fn a_reset_leaves_the_rest() {
        let folder = Folder::new("reset");
        let mut keeper = folder.keeper();
        assert!(keeper.reset(|s| s.own = Presence::Unset).is_ok());
        assert!(!folder.file().exists());
        keeper.change(|s| (s.own, s.notify) = (Presence::Online, Notify::Off));
        assert!(keeper.reset(|s| s.own = Presence::Unset).is_ok());
        let stored = folder.keeper().now();
        assert!(stored.own == Presence::Unset && stored.notify == Notify::Off);
    }

    #[test]
    fn what_cannot_be_written_does_not_come_back() {
        let folder = Folder::new("stuck");
        let mut keeper = folder.keeper();
        keeper.change(|s| s.own = Presence::Online);
        // The new file cannot be made, but the old one can be deleted.
        fs::create_dir(folder.0.join(NEW_FILE)).unwrap();
        keeper.change(|s| s.own = Presence::Invisible);
        assert!(keeper.now().own == Presence::Invisible && !folder.file().exists());
        fs::remove_dir(folder.0.join(NEW_FILE)).unwrap();

        keeper.change(|s| s.own = Presence::Online);
        let reader = block(&folder.file());
        assert!(keeper.reset(|s| s.own = Presence::Unset).is_err());
        assert!(keeper.now().own == Presence::Unset);
        // Even a run that knows nothing of it notices.
        assert!(folder.keeper().reset(|s| s.own = Presence::Unset).is_err());
        drop(reader);
        assert!(keeper.reset(|s| s.own = Presence::Unset).is_ok());
        assert!(folder.keeper().now().own == Presence::Unset);
    }
}
