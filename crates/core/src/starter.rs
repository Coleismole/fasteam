//! Stock Steam as a program that the host starts (docs/phase5/SPEC.md, section 9), and the accounts
//! that have used it on this PC (8.5). Everything here only reads.

use crate::{signature, CoreError, Mode, Site};
use std::fs::File;
use std::path::{Path, PathBuf};

const EXE: &str = "steam.exe";

/// Checked as the core is, and nobody can replace the file while this is alive. No `Debug`: it holds
/// a path.
pub struct Starter {
    dir: PathBuf,
    _file: File,
}

impl Starter {
    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXE)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Site {
    /// `None` for a mock, which has nothing to start.
    pub fn starter(&self) -> Result<Option<Starter>, CoreError> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        Ok(Some(Starter {
            dir: dir.clone(),
            _file: signature::hold_one(dir, EXE)?,
        }))
    }
}

/// Whether this account, and no other one, has used Steam on this PC. Only the names of the folders
/// are read. Whatever cannot be read is a no.
pub fn is_only_account(site: &Site, mode: &Mode, account: u32) -> bool {
    match (&site.dir, mode) {
        (Some(dir), Mode::Real) => is_only_folder(&dir.join("userdata"), account),
        (None, Mode::Mock(spec)) => spec.play.accounts == 1,
        _ => false,
    }
}

fn is_only_folder(folder: &Path, account: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    let mut found = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name();
        let digits = |name: &&str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
        let Some(name) = name.to_str().filter(digits) else {
            continue;
        };
        if name == "0" || !entry.path().is_dir() {
            continue;
        }
        if name != account.to_string() {
            return false;
        }
        found = true;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn one_account_and_no_other() {
        let dir = TempDir::new();
        let users = dir.join("userdata");
        assert!(!is_only_folder(&users, 7), "no folder at all");
        let make = |name: &str| std::fs::create_dir_all(users.join(name)).unwrap();
        make("0");
        make("anonymous");
        assert!(!is_only_folder(&users, 7), "nobody yet");
        make("7");
        assert!(is_only_folder(&users, 7) && !is_only_folder(&users, 8));
        // A file is no account.
        std::fs::write(users.join("9"), "").unwrap();
        assert!(is_only_folder(&users, 7));
        make("8");
        assert!(!is_only_folder(&users, 7) && !is_only_folder(&users, 8));
    }

    #[test]
    fn a_file_that_is_not_from_valve_is_not_started() {
        let dir = TempDir::new();
        assert!(signature::hold_one(&dir, EXE).is_err());
        std::fs::copy(std::env::current_exe().unwrap(), dir.join(EXE)).unwrap();
        assert!(signature::hold_one(&dir, EXE).is_err());
    }
}
