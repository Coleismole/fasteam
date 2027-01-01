//! Removing hushwisp. Nothing of Steam is touched here.

use std::io;
use std::path::PathBuf;

use hushwisp_log::{log, Code, Os};

use crate::files::{self, Lock};
use crate::hook::reach;
use crate::list::{FILES, SETUP};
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

/// Everything up to the move of the setup can be repeated from "Installed apps".
pub fn uninstall(place: &Place, lock: Lock, delete_data: bool) -> Result<Left, End> {
    let (_, _held) = host::quit(place, &[&place.host()], true)?;
    reach("closed");
    // Before anything is deleted: without such a place it could never be finished.
    let away = place_to_move(place).map_err(|e| failed("place", &e))?;
    let mut left = Left::default();
    remove_programs(place).map_err(|e| failed("programs", &e))?;
    reach("removed");
    for folder in [place.new_files(), place.old_files()] {
        // Something foreign in it keeps the program folder from being empty, which is found below.
        let _ = files::remove_known(&folder, |name| FILES.contains(&name));
    }
    let _ = files::remove(&place.journal());
    let _ = files::remove(&place.journal_draft());
    if delete_data {
        if let Some(other) = &place.data_elsewhere {
            log!(Warn, "setup.data_elsewhere");
            left.two_places = Some([place.data.clone(), other.clone()]);
        } else if !data::remove(place).map_err(|_| End::NotRemoved)? {
            left.folders.push(place.data.clone());
        }
    }
    reach("data");
    match &away {
        // It runs, so it cannot be deleted.
        Some(away) => files::move_new(&place.setup(), away),
        None => files::remove(&place.setup()),
    }
    .map_err(|e| failed("setup", &e))?;
    reach("moved");
    drop(lock);
    let empty = files::remove_empty(&place.programs).is_ok();
    if !empty {
        left.folders.insert(0, place.programs.clone());
    }
    let entry = shell::remove_entry(place);
    log!(
        Info,
        "setup.uninstalled",
        entry = entry.is_ok(),
        empty = empty
    );
    if let Some(away) = away {
        // Windows may refuse this for a running program. Then it stays until the folder is cleaned.
        let _ = files::remove_now(&away);
    }
    entry.map(|()| left).map_err(|_| End::NotRemoved)
}

/// hushwisp.exe first, so that nobody can start half a program, and so that nothing has changed if it
/// is still in use. The setup is not among them: until the end it can be started once more.
fn remove_programs(place: &Place) -> io::Result<()> {
    files::remove(&place.host())?;
    shell::remove_autostart(place)?;
    shell::remove_link(place)?;
    FILES
        .iter()
        .filter(|name| **name != SETUP)
        .try_for_each(|name| files::remove(&place.file(name)))
}

fn failed(step: &'static str, e: &io::Error) -> End {
    let code = Os(e.raw_os_error().unwrap_or(0) as u32);
    log!(Error, "setup.remove_failed", step = Code(step), code = code);
    End::NotRemoved
}

/// Where `hushwisp-setup.exe` can go, tried with an empty file. `None`: it is not the running program
/// and can be deleted.
fn place_to_move(place: &Place) -> io::Result<Option<PathBuf>> {
    let own = std::env::current_exe()?;
    let runs_here = own
        .parent()
        .is_some_and(|at| same_folder(at, &place.programs));
    if !runs_here {
        return Ok(None);
    }
    // Without the ending, so that nobody starts it by mistake.
    let name = format!("hushwisp-setup-{}.old", std::process::id());
    let probe = place.journal_draft();
    files::remove(&probe)?;
    files::write_new(&probe, b"")?;
    let mut last = Err(io::ErrorKind::NotFound.into());
    for folder in &place.away {
        let to = folder.join(&name);
        last = files::move_new(&probe, &to).map(|()| Some(to));
        if last.is_ok() {
            break;
        }
    }
    match &last {
        Ok(Some(to)) => files::remove(to)?,
        _ => files::remove(&probe)?,
    }
    last
}

/// The folder must be there, and must be ours. Who may write into it does not matter any more.
pub fn enter(place: &Place) -> Result<Lock, End> {
    let ours = files::is_folder(&place.programs)
        .and_then(|folder| Ok(folder == Some(true) && install::is_ours(place)?));
    match ours {
        Ok(true) => install::lock(place),
        _ => Err(End::Folder),
    }
}
