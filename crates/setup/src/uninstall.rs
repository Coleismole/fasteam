//! Removing fasteam. Nothing of Steam is touched here.

use std::io;
use std::path::PathBuf;

use fasteam_log::{log, Os};

use crate::files::{self, Lock};
use crate::hook::reach;
use crate::list::{FILES, HOST, SETUP};
use crate::place::{same_folder, Place};
use crate::{data, host, install, shell, End};

/// What the last window has to name.
#[derive(Default)]
pub struct Left {
    /// Folders with something in them that we do not know.
    pub folders: Vec<PathBuf>,
    /// The data were not deleted, because the environment names the second folder for them.
    pub two_places: Option<[PathBuf; 2]>,
}

pub fn uninstall(place: &Place, lock: Lock, delete_data: bool) -> Result<Left, End> {
    let (_, _held) = host::quit(place, &[&place.host()], true)?;
    reach("closed");
    let mut left = Left::default();
    // fasteam.exe before its parts, so that nobody can start half a program. The setup is not among
    // them: until the end it can be started once more from "Installed apps".
    let programs = [HOST].into_iter().chain(FILES);
    let removed = shell::remove_autostart(place)
        .and_then(|()| shell::remove_link(place))
        .and_then(|()| {
            programs
                .filter(|name| *name != SETUP)
                .try_for_each(|name| files::remove(&place.file(name)))
        });
    if let Err(e) = removed {
        log!(Error, "setup.remove_failed", code = os(&e));
        return Err(End::Failed);
    }
    reach("removed");
    for folder in [place.new_files(), place.old_files()] {
        // Something foreign in it keeps the program folder from being empty, which is found below.
        let _ = files::remove_known(&folder, |name| FILES.contains(&name));
    }
    let _ = files::remove(&place.journal());
    let _ = files::remove(&place.journal_draft());
    let moved = match move_away(place) {
        Ok(moved) => moved,
        Err(e) => {
            log!(Error, "setup.move_failed", code = os(&e));
            return Err(End::Failed);
        }
    };
    reach("moved");
    drop(lock);
    if files::remove_empty(&place.programs).is_err() {
        left.folders.push(place.programs.clone());
    }
    let entry = shell::remove_entry(place);
    log!(
        Info,
        "setup.uninstalled",
        entry = entry.is_ok(),
        empty = left.folders.is_empty()
    );

    if delete_data {
        match &place.data_elsewhere {
            Some(other) => {
                log!(Warn, "setup.data_elsewhere");
                left.two_places = Some([place.data.clone(), other.clone()]);
            }
            None => {
                fasteam_log::close();
                if !data::remove(place) {
                    left.folders.push(place.data.clone());
                }
            }
        }
    }
    if let Some(moved) = moved {
        // Windows may refuse this for a running program. Then it stays until the folder is cleaned.
        let _ = files::remove_now(&moved);
    }
    entry.map(|()| left).map_err(|_| End::Failed)
}

fn os(e: &io::Error) -> Os {
    Os(e.raw_os_error().unwrap_or(0) as u32)
}

/// Takes `fasteam-setup.exe` out of its folder. If it is the running program, it cannot be deleted
/// but moved, and the new path is returned.
fn move_away(place: &Place) -> io::Result<Option<PathBuf>> {
    let own = std::env::current_exe()?;
    let runs_here = own
        .parent()
        .is_some_and(|at| same_folder(at, &place.programs));
    if !runs_here {
        files::remove(&place.setup())?;
        return Ok(None);
    }
    // Without the ending, so that nobody starts it by mistake.
    let name = format!("fasteam-setup-{}.old", std::process::id());
    let mut last = Err(io::ErrorKind::NotFound.into());
    for folder in &place.away {
        let to = folder.join(&name);
        last = files::move_new(&own, &to).map(|()| Some(to));
        if last.is_ok() {
            break;
        }
    }
    last
}

/// The folder must be there, and must be ours.
pub fn enter(place: &Place) -> Result<Lock, End> {
    match files::is_folder(&place.programs) {
        Ok(Some(true)) => install::enter(place),
        _ => Err(End::Folder),
    }
}
