//! `update.state` beside our program: the setup is replacing our files, or was interrupted while it
//! did. Only its first lines matter here; the setup reads the rest.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

const FILE: &str = "update.state";
const LOCK: &str = "setup.lock";
pub const SETUP: &str = "hushwisp-setup.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Start,
    /// The setup needs our file and starts us later.
    Leave,
    /// Nobody finishes the update, so the setup has to be started again.
    Recover,
}

pub fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// The setup holds this file for as long as it works, and nobody else can open it then.
pub fn setup_runs(folder: &Path) -> bool {
    let opened = fs::File::open(folder.join(LOCK));
    opened.is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32))
}

pub fn look(folder: &Path) -> Next {
    let read = || match fs::read(path(folder)) {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        text => Some(is_trial(&text)),
    };
    let Some(trial) = read() else {
        return Next::Start;
    };
    let runs = setup_runs(folder);
    // It may have finished between the two looks.
    if !runs && read().is_none() {
        return Next::Start;
    }
    decide(trial, runs)
}

/// All files are new, and the setup waits for our answer.
fn is_trial(text: &io::Result<Vec<u8>>) -> bool {
    text.as_ref()
        .is_ok_and(|text| text.split(|b| *b == b'\n').nth(1) == Some(b"phase trying"))
}

fn decide(trial: bool, setup_runs: bool) -> Next {
    match (setup_runs, trial) {
        (false, _) => Next::Recover,
        (true, true) => Next::Start,
        (true, false) => Next::Leave,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn every_phase_with_and_without_a_setup() {
        let folder = std::env::temp_dir().join(format!("hushwisp-journal-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(look(&folder), Next::Start);
        let hold = || {
            let mut options = fs::OpenOptions::new();
            let options = options.write(true).create(true).share_mode(0);
            options.open(folder.join(LOCK)).unwrap()
        };
        let lock = hold();
        assert_eq!(look(&folder), Next::Start, "it has not begun or is done");
        drop(lock);
        for (text, held) in [
            ("hushwisp-journal 1\nphase replacing\nfrom", Next::Leave),
            ("hushwisp-journal 1\nphase back\nfrom", Next::Leave),
            ("hushwisp-journal 1\nphase trying\nfrom", Next::Start),
            // From the future, or damaged.
            ("hushwisp-journal 2\nphase other\n", Next::Leave),
            ("phase trying\n", Next::Leave),
            ("", Next::Leave),
        ] {
            fs::write(path(&folder), text).unwrap();
            // A file that is only left over is no running setup.
            assert_eq!(look(&folder), Next::Recover, "{text}");
            let lock = hold();
            assert_eq!(look(&folder), held, "{text}");
            drop(lock);
        }
        fs::remove_dir_all(&folder).unwrap();
    }
}
