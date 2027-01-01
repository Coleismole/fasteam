//! `play.bin`: the games whose saves may be only on this PC, and those that always start in Steam
//! (docs/phase5/SPEC.md, 8.5). App numbers and nothing else: no name, no path, no account, no time.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use hushwisp_ipc::PlayWhy;
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

use crate::spawn::wide;

const FILE: &str = "play.bin";
const NEW_FILE: &str = "play.tmp";
const BAD_FILE: &str = "play.bad";
const MAGIC: &[u8] = b"FSP1";
const VERSION: u8 = 1;
pub const MAX_UNSAVED: usize = 32;
pub const MAX_ALWAYS: usize = 1024;
/// More than the largest one that we write.
const MAX_FILE: u64 = 8192;

/// How far a run was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Stage {
    /// Before the order for the download.
    Opened = 1,
    /// Before the game was started. From here on there may be files that nobody has registered.
    Started = 2,
    /// The core knows all files of the run. Only then may an upload be tried again.
    Closed = 3,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Unsaved {
    pub app: u32,
    pub stage: Stage,
    pub why: PlayWhy,
}

/// No `Debug`: it names games.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Note {
    unsaved: Vec<Unsaved>,
    always: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Broken {
    /// Of a newer hushwisp.
    Version,
    Damaged,
}

impl Note {
    pub fn unsaved(&self) -> &[Unsaved] {
        &self.unsaved
    }

    pub fn get(&self, app: u32) -> Option<Unsaved> {
        self.unsaved.iter().copied().find(|entry| entry.app == app)
    }

    /// More entries than the file can hold stay in memory: they still stop a start.
    pub fn set(&mut self, app: u32, stage: Stage, why: PlayWhy) {
        let new = Unsaved { app, stage, why };
        match self.unsaved.iter_mut().find(|entry| entry.app == app) {
            Some(entry) => *entry = new,
            None => self.unsaved.push(new),
        }
    }

    pub fn remove(&mut self, app: u32) {
        self.unsaved.retain(|entry| entry.app != app);
    }

    pub fn is_full(&self) -> bool {
        self.unsaved.len() >= MAX_UNSAVED
    }

    /// For another account no later try may ever act.
    pub fn no_more_tries(&mut self) {
        for entry in &mut self.unsaved {
            entry.stage = entry.stage.min(Stage::Started);
        }
    }

    pub fn is_always(&self, app: u32) -> bool {
        self.always.contains(&app)
    }

    /// False if there are too many.
    pub fn set_always(&mut self, app: u32, on: bool) -> bool {
        self.always.retain(|known| *known != app);
        if on {
            self.always.push(app);
        }
        self.always.len() <= MAX_ALWAYS
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut data = MAGIC.to_vec();
        let unsaved = &self.unsaved[..self.unsaved.len().min(MAX_UNSAVED)];
        data.extend([VERSION, unsaved.len() as u8]);
        for entry in unsaved {
            data.extend(entry.app.to_le_bytes());
            data.extend([entry.stage as u8, entry.why as u8]);
        }
        let always = &self.always[..self.always.len().min(MAX_ALWAYS)];
        data.extend((always.len() as u16).to_le_bytes());
        data.extend(always.iter().flat_map(|app| app.to_le_bytes()));
        data
    }

    fn from_bytes(data: &[u8]) -> Result<Self, Broken> {
        let data = data.strip_prefix(MAGIC).ok_or(Broken::Damaged)?;
        let (version, data) = data.split_first().ok_or(Broken::Damaged)?;
        if *version != VERSION {
            return Err(Broken::Version);
        }
        Self::content(data).ok_or(Broken::Damaged)
    }

    fn content(data: &[u8]) -> Option<Self> {
        let mut note = Self::default();
        let (count, mut data) = data.split_first()?;
        if usize::from(*count) > MAX_UNSAVED {
            return None;
        }
        for _ in 0..*count {
            let ([a, b, c, d, stage, why], rest) = data.split_first_chunk()?;
            data = rest;
            let app = u32::from_le_bytes([*a, *b, *c, *d]);
            let stage = match stage {
                1 => Stage::Opened,
                2 => Stage::Started,
                3 => Stage::Closed,
                _ => return None,
            };
            let why = PlayWhy::from_u8(*why).filter(|why| *why != PlayWhy::None)?;
            if app == 0 || note.get(app).is_some() {
                return None;
            }
            note.set(app, stage, why);
        }
        let (count, data) = data.split_first_chunk()?;
        let count = usize::from(u16::from_le_bytes(*count));
        let (apps, []) = data.as_chunks::<4>() else {
            return None;
        };
        if count > MAX_ALWAYS || apps.len() != count {
            return None;
        }
        for app in apps {
            let app = u32::from_le_bytes(*app);
            if app == 0 || note.is_always(app) {
                return None;
            }
            note.set_always(app, true);
        }
        Some(note)
    }
}

/// Why no game may be started, whatever the note says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    None,
    /// The file is not ours to touch: of a newer hushwisp, or not to be read.
    Closed,
    /// An earlier file was damaged. It may have named a save that is only on this PC.
    Bad,
}

/// Where the note is kept.
pub trait Keep {
    fn trouble(&self) -> Trouble;
    /// True once it is safely on the disk.
    fn write(&mut self, note: &Note) -> bool;
    /// For when `write` has failed and the disk says less than we know: the next process must not
    /// trust it. The next `write` that works takes this back.
    fn spoil(&mut self);
    /// The user has looked after his saves. True if the damaged file is gone.
    fn forget_bad(&mut self) -> bool;
}

pub struct NoteFile {
    /// `None` if this user has no folder for our data. Then no game is started.
    folder: Option<PathBuf>,
    trouble: Trouble,
    /// The damaged file is one that we have only called so.
    spoiled: bool,
}

impl NoteFile {
    pub fn open(folder: Option<PathBuf>) -> (Self, Note) {
        let (note, trouble) = match &folder {
            Some(folder) => load(folder),
            None => (Note::default(), Trouble::Closed),
        };
        let mut file = Self {
            folder,
            trouble,
            spoiled: false,
        };
        // `spoil` needs a file, and later the disk may have no room for one.
        if trouble == Trouble::None && note == Note::default() {
            file.write(&note);
        }
        (file, note)
    }
}

fn read(folder: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let file = File::open(folder.join(name))?;
    file.take(MAX_FILE).read_to_end(&mut data)?;
    Ok(data)
}

fn load(folder: &Path) -> (Note, Trouble) {
    let none = Note::default();
    let mut note = match read(folder, FILE) {
        Ok(data) => match Note::from_bytes(&data) {
            Ok(note) => note,
            Err(Broken::Version) => return (none, Trouble::Closed),
            // As long as it cannot be put aside, nothing may be written over it.
            Err(Broken::Damaged) if !replace(folder, FILE, BAD_FILE) => {
                return (none, Trouble::Closed);
            }
            Err(Broken::Damaged) => none,
        },
        // One that was spoiled is old, but what it names is still right.
        Err(e) if e.kind() == ErrorKind::NotFound => read(folder, BAD_FILE)
            .ok()
            .and_then(|data| Note::from_bytes(&data).ok())
            .unwrap_or_default(),
        Err(_) => return (none, Trouble::Closed),
    };
    let bad = match fs::symlink_metadata(folder.join(BAD_FILE)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Trouble::None,
        _ => Trouble::Bad,
    };
    if bad == Trouble::Bad {
        // A stage can be too high as well.
        note.no_more_tries();
    }
    (note, bad)
}

/// Returns only when the new name is on the disk, so that a power cut finds it.
fn replace(folder: &Path, from: &str, to: &str) -> bool {
    let [from, to] = [from, to].map(|name| wide(folder.join(name)));
    let how = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    // SAFETY: two zero-terminated paths.
    unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), how) != 0 }
}

impl Keep for NoteFile {
    fn trouble(&self) -> Trouble {
        self.trouble
    }

    fn write(&mut self, note: &Note) -> bool {
        let Some(folder) = self
            .folder
            .as_ref()
            .filter(|_| self.trouble != Trouble::Closed)
        else {
            return false;
        };
        let written = fs::create_dir_all(folder).and_then(|()| {
            let mut file = File::create(folder.join(NEW_FILE))?;
            file.write_all(&note.to_bytes())?;
            file.sync_all()
        });
        let written = written.is_ok() && replace(folder, NEW_FILE, FILE);
        if written && self.spoiled {
            self.spoiled = fs::remove_file(folder.join(BAD_FILE)).is_err();
        }
        written
    }

    fn spoil(&mut self) {
        let Some(folder) = &self.folder else {
            return;
        };
        if self.trouble == Trouble::None && !self.spoiled {
            // A new name needs no room.
            self.spoiled =
                replace(folder, FILE, BAD_FILE) || File::create(folder.join(BAD_FILE)).is_ok();
        }
    }

    fn forget_bad(&mut self) -> bool {
        let Some(folder) = &self.folder else {
            return false;
        };
        let gone = match fs::remove_file(folder.join(BAD_FILE)) {
            Ok(()) => true,
            Err(e) => e.kind() == ErrorKind::NotFound,
        };
        if gone && self.trouble == Trouble::Bad {
            self.trouble = Trouble::None;
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("hushwisp-note-{}-{n}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        fn open(&self) -> (NoteFile, Note) {
            NoteFile::open(Some(self.0.clone()))
        }
        fn put(&self, data: &[u8]) {
            fs::write(self.0.join(FILE), data).unwrap();
        }
        fn has(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> Note {
        let mut note = Note::default();
        note.set(10, Stage::Closed, PlayWhy::Offline);
        assert!(note.set_always(20, true));
        note
    }

    const SAMPLE: [u8; 18] = [
        b'F', b'S', b'P', b'1', 1, 1, 10, 0, 0, 0, 3, 25, 1, 0, 20, 0, 0, 0,
    ];

    #[test]
    fn layout_and_round_trip() {
        assert_eq!(sample().to_bytes(), SAMPLE);
        assert!(Note::from_bytes(&SAMPLE) == Ok(sample()));
        let mut full = Note::default();
        for app in 1..=40 {
            full.set(app, Stage::Started, PlayWhy::Crashed);
        }
        for app in 1..=1024 {
            assert!(full.set_always(app, true));
        }
        assert!(!full.clone().set_always(5000, true) && full.is_full());
        let back = Note::from_bytes(&full.to_bytes()).unwrap_or_default();
        assert!(back.unsaved().len() == 32 && back.is_always(1024));
        assert!((full.to_bytes().len() as u64) < MAX_FILE);
    }

    #[test]
    fn whatever_is_not_exactly_right_is_damaged() {
        for end in 0..SAMPLE.len() {
            let bad = Note::from_bytes(&SAMPLE[..end]).err();
            assert_eq!(bad, Some(Broken::Damaged), "{end}");
        }
        let after = |at: usize, byte: u8| {
            let mut data = SAMPLE;
            data[at] = byte;
            Note::from_bytes(&data).err()
        };
        assert_eq!(after(4, 2), Some(Broken::Version));
        // Another mark, no app, no stage, no reason, too many.
        for (at, byte) in [
            (0, 0),
            (6, 0),
            (10, 0),
            (10, 4),
            (11, 0),
            (11, 32),
            (5, 33),
            (14, 0),
        ] {
            assert_eq!(after(at, byte), Some(Broken::Damaged), "{at} {byte}");
        }
        assert!(Note::from_bytes(&[&SAMPLE[..], &[0]].concat()).is_err());
        let mut twice = SAMPLE[..12].to_vec();
        twice[5] = 2;
        twice.extend_from_slice(&SAMPLE[6..]);
        assert!(Note::from_bytes(&twice).is_err());
    }

    #[test]
    fn it_is_kept_and_found_again() {
        let folder = Folder::new();
        let (mut file, note) = folder.open();
        assert!(note == Note::default() && file.trouble() == Trouble::None);
        assert!(file.write(&sample()) && !folder.has(NEW_FILE));
        let (file, note) = folder.open();
        assert!(note == sample() && file.trouble() == Trouble::None);
    }

    #[test]
    fn a_damaged_file_stops_every_start_until_the_user_has_looked() {
        let folder = Folder::new();
        folder.put(&SAMPLE[..9]);
        for _ in 0..2 {
            let (mut file, note) = folder.open();
            assert!(note == Note::default() && file.trouble() == Trouble::Bad);
            assert!(folder.has(BAD_FILE));
            assert!(file.write(&sample()));
            fs::remove_file(folder.0.join(FILE)).unwrap();
        }
        let (mut file, _) = folder.open();
        assert!(file.forget_bad() && file.trouble() == Trouble::None);
        assert!(!folder.has(BAD_FILE));
        assert_eq!(folder.open().0.trouble(), Trouble::None);
    }

    #[test]
    fn a_file_that_says_too_little_is_not_trusted() {
        // Also if nothing was ever written.
        for first in [true, false] {
            let folder = Folder::new();
            let (mut file, _) = folder.open();
            assert!(folder.has(FILE));
            if first {
                assert!(file.write(&sample()));
            } else {
                fs::remove_file(folder.0.join(FILE)).unwrap();
            }
            file.spoil();
            file.spoil();
            assert!(folder.has(BAD_FILE) && !folder.has(FILE));
            for _ in 0..2 {
                let (other, note) = folder.open();
                assert_eq!(other.trouble(), Trouble::Bad);
                // What it still names counts, but no try.
                let stage = note.get(10).map(|entry| entry.stage);
                assert_eq!(stage, first.then_some(Stage::Started));
                assert_eq!(note.is_always(20), first);
            }
            assert!(file.write(&sample()) && !folder.has(BAD_FILE));
            let (other, note) = folder.open();
            assert!(other.trouble() == Trouble::None && note == sample());
        }
        // One that really was damaged stays.
        let folder = Folder::new();
        folder.put(&SAMPLE[..9]);
        let (mut file, _) = folder.open();
        file.spoil();
        assert!(file.write(&sample()) && folder.has(BAD_FILE));
    }

    #[test]
    fn the_file_of_a_newer_version_is_left_alone() {
        let folder = Folder::new();
        let mut data = SAMPLE;
        data[4] = 2;
        folder.put(&data);
        let (mut file, _) = folder.open();
        assert_eq!(file.trouble(), Trouble::Closed);
        assert!(!file.write(&sample()));
        assert_eq!(fs::read(folder.0.join(FILE)).unwrap(), data);
        assert!(!folder.has(BAD_FILE) && !folder.has(NEW_FILE));
    }

    #[test]
    fn what_cannot_be_read_or_written_is_said() {
        let (mut file, _) = NoteFile::open(None);
        assert!(file.trouble() == Trouble::Closed && !file.write(&sample()));
        let folder = Folder::new();
        fs::create_dir(folder.0.join(NEW_FILE)).unwrap();
        let (mut file, _) = folder.open();
        assert!(file.trouble() == Trouble::None && !file.write(&sample()));
        // A folder in the place of the file.
        fs::create_dir(folder.0.join(FILE)).unwrap();
        assert_eq!(folder.open().0.trouble(), Trouble::Closed);
    }

    #[test]
    fn another_account_ends_all_later_tries() {
        let mut note = sample();
        note.set(11, Stage::Opened, PlayWhy::Crashed);
        note.no_more_tries();
        let stages: Vec<_> = note.unsaved().iter().map(|entry| entry.stage).collect();
        assert_eq!(stages, [Stage::Started, Stage::Opened]);
        assert!(note.is_always(20));
    }
}
