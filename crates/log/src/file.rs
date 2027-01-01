use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A log file that moves itself to `<name>.1` when it is full.
pub struct LogFile {
    path: PathBuf,
    limit: u64,
    file: Option<File>,
}

impl LogFile {
    pub fn open(path: PathBuf, limit: u64) -> Option<Self> {
        let file = Some(append(&path).ok()?);
        Some(LogFile { path, limit, file })
    }

    /// Errors are ignored: the log must never stop the app. The next line tries again.
    pub fn write_line(&mut self, line: &[u8]) {
        let extra = line.len() as u64;
        if !self.file.as_ref().is_some_and(|f| self.fits(f, extra)) {
            // Close before renaming.
            self.file = None;
            self.file = self.file_with_room(extra).ok();
        }
        if let Some(file) = &mut self.file {
            let _ = file.write_all(line);
        }
    }

    /// Asks the file, because a second start of the same program may write to it as well.
    fn fits(&self, file: &File, extra: u64) -> bool {
        file.metadata().is_ok_and(|m| m.len() + extra <= self.limit)
    }

    fn file_with_room(&self, extra: u64) -> io::Result<File> {
        // Another process may have rotated already. Then our handle was the old file and the
        // current one still has room.
        let file = append(&self.path)?;
        if self.fits(&file, extra) {
            return Ok(file);
        }
        drop(file);

        let mut old = self.path.clone().into_os_string();
        old.push(".1");
        if fs::rename(&self.path, old).is_err() {
            // Something blocks the old file. Empty this one to stay within the disk limit.
            File::create(&self.path)?;
        }
        append(&self.path)
    }
}

fn append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fresh folder, removed at the end of the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let dir = std::env::temp_dir().join(format!("hushwisp-log-{id}-{name}"));
            fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name)).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rotates_only_when_a_line_would_pass_the_limit() {
        let dir = Folder::new("limit");
        let mut log = LogFile::open(dir.0.join("t.log"), 10).unwrap();
        log.write_line(b"1234\n");
        log.write_line(b"5678\n");
        assert_eq!(dir.read("t.log"), "1234\n5678\n");
        assert!(!dir.0.join("t.log.1").exists());

        log.write_line(b"9\n");
        assert_eq!(dir.read("t.log"), "9\n");
        assert_eq!(dir.read("t.log.1"), "1234\n5678\n");

        log.write_line(b"abcdefgh\n");
        assert_eq!(dir.read("t.log"), "abcdefgh\n");
        assert_eq!(dir.read("t.log.1"), "9\n");
    }

    #[test]
    fn counts_what_was_in_the_file_before() {
        let dir = Folder::new("reopen");
        fs::write(dir.0.join("t.log"), "12345678\n").unwrap();
        let mut log = LogFile::open(dir.0.join("t.log"), 10).unwrap();
        log.write_line(b"ab\n");
        assert_eq!(dir.read("t.log"), "ab\n");
        assert_eq!(dir.read("t.log.1"), "12345678\n");
    }

    #[test]
    fn two_writers_do_not_rotate_twice() {
        let dir = Folder::new("two");
        let mut a = LogFile::open(dir.0.join("t.log"), 10).unwrap();
        let mut b = LogFile::open(dir.0.join("t.log"), 10).unwrap();
        a.write_line(b"aaaa\n");
        b.write_line(b"bbbb\n");
        a.write_line(b"a2\n");
        // `b` still holds the rotated file. It must move over, not rotate `a`'s line away.
        b.write_line(b"b2\n");
        assert_eq!(dir.read("t.log"), "a2\nb2\n");
        assert_eq!(dir.read("t.log.1"), "aaaa\nbbbb\n");
    }

    #[test]
    fn stays_within_the_limit_when_the_old_file_is_blocked() {
        let dir = Folder::new("blocked");
        // A folder with that name cannot be replaced by a file.
        fs::create_dir(dir.0.join("t.log.1")).unwrap();
        let mut log = LogFile::open(dir.0.join("t.log"), 10).unwrap();
        log.write_line(b"1234\n");
        log.write_line(b"5678\n");
        log.write_line(b"9\n");
        assert_eq!(dir.read("t.log"), "9\n");
    }
}
