//! Replacing the files of hushwisp so that one whole version is there at every moment.

use std::io;
use std::path::Path;

use hushwisp_log::{log, Code, Os};
use windows_sys::Win32::Foundation::{ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL};

use crate::args::Then;
use crate::files::{self, Lock};
use crate::hook::reach;
use crate::host::{self, Held, Was};
use crate::journal::{plan, File, Journal, Phase, Plan, Seen, Version};
use crate::list::{FILES, HOST, SETUP};
use crate::payload::Payload;
use crate::place::Place;
use crate::sha::sha256;
use crate::{shell, End};

/// The payload, the copy of the old version, and room for the user.
const SPACE_FACTOR: u64 = 3;
const PROGRAMS: [&str; 4] = [HOST, "hushwisp-ui.exe", "hushwisp-web.exe", SETUP];

pub struct Job<'a> {
    pub place: &'a Place,
    pub then: Option<Then>,
    pub autostart: bool,
    /// False with admin rights: nothing may get them from us.
    pub may_start: bool,
}

/// Makes the program folder if there is none, and keeps other setups out of it. A new folder is
/// deleted again by `leave` if nothing came of it.
pub fn enter(place: &Place) -> Result<Lock, End> {
    if let Some(parent) = place.programs.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    match files::is_folder(&place.programs).map_err(failed)? {
        None => std::fs::create_dir(&place.programs).map_err(failed)?,
        Some(true) if is_ours(place).map_err(failed)? => {}
        Some(_) => {
            log!(Error, "setup.folder_refused", why = Code("foreign"));
            return Err(End::Folder);
        }
    }
    if files::others_may_write(&place.programs) {
        log!(Error, "setup.folder_refused", why = Code("rights"));
        leave(place);
        return Err(End::Folder);
    }
    lock(place)
}

pub fn lock(place: &Place) -> Result<Lock, End> {
    match Lock::take(&place.lock()) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(End::OtherSetup),
        Err(e) => Err(failed(e)),
    }
}

/// In the result for the host, and no exit code: the new version was tried and did not start. The
/// host does not offer it again. After any other failure it does.
const NOT_STARTED: u8 = 10;

/// Does nothing unless the folder is empty.
pub fn leave(place: &Place) {
    let _ = files::remove_empty(&place.programs);
}

/// Empty, an installed hushwisp, or what an interrupted first install leaves.
pub fn is_ours(place: &Place) -> io::Result<bool> {
    let mut all_known = true;
    for entry in std::fs::read_dir(&place.programs)? {
        let path = entry?.path();
        if path == place.setup() {
            return Ok(true);
        }
        let ours = [
            place.new_files(),
            place.old_files(),
            place.journal(),
            place.journal_draft(),
            place.lock(),
        ];
        all_known &= ours.contains(&path) || FILES.iter().any(|name| place.file(name) == path);
    }
    Ok(all_known)
}

fn failed(e: io::Error) -> End {
    let code = e.raw_os_error().unwrap_or(0) as u32;
    log!(Error, "setup.file_failed", code = Os(code));
    match code {
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => End::NoSpace,
        _ => End::Failed,
    }
}

/// Installs, updates or repairs.
pub fn install(job: &Job, payload: &Payload, lock: Lock) -> Result<(), End> {
    let place = job.place;
    let mut closed = None;
    if let Err(end) = settle(place, payload.version, &mut closed) {
        // The files may be a mix now. Without a running setup hushwisp has that repaired first.
        drop(lock);
        if closed.is_some() {
            start_old(job, closed.as_ref());
        }
        return Err(end);
    }
    let new_host = place.new_files().join(HOST);
    let ready = check_and_unpack(place, payload).and_then(|from| {
        let (was, held) = host::quit(place, &[&place.host(), &new_host], false)?;
        Ok((from, was, held))
    });
    let (from, was, held) = match ready {
        Ok(ready) => ready,
        Err(end) => {
            tidy(place);
            // Only if we closed it. Otherwise it still runs.
            if closed.is_some() {
                start_old(job, closed.as_ref());
            }
            return Err(end);
        }
    };
    let was = was.or(closed);
    reach("closed");
    let journal = match prepare(place, payload, from) {
        Ok(journal) => journal,
        Err(e) => {
            let end = failed(e);
            tidy(place);
            drop(held);
            start_old(job, was.as_ref());
            return Err(end);
        }
    };
    reach("journal");
    let names = journal.files.iter().map(|file| file.name).collect();
    forward(job, journal, names, was, held)
}

/// Everything that can fail before a running hushwisp is closed. Returns the installed version.
fn check_and_unpack(place: &Place, payload: &Payload) -> Result<Option<Version>, End> {
    let from = shell::version_of(&place.host());
    if from.is_some_and(|from| from > payload.version) {
        return Err(End::Newer);
    }
    clean(place).map_err(failed)?;
    reach("cleaned");
    unpack(place, payload)?;
    reach("checked");
    Ok(from)
}

/// Ends the replacing that an earlier setup began, without trying any version: another one comes
/// right after this. So it goes back if it can, because only the old version is known to start. If
/// neither is whole, the new installation is the repair. `closed`: what it had to close.
fn settle(place: &Place, next: Version, closed: &mut Option<Was>) -> Result<(), End> {
    let Some(text) = files::read(&place.journal()).map_err(failed)? else {
        return Ok(());
    };
    let journal = String::from_utf8(text).ok();
    let Some(mut journal) = journal.and_then(|text| Journal::parse(&text)) else {
        log!(Warn, "setup.journal_unreadable");
        return Ok(());
    };
    // Going back would make room for a version that is older than the one that may already run.
    if journal.phase != Phase::Back && journal.to > next {
        return Err(End::Newer);
    }
    let seen = look(place, &journal).map_err(failed)?;
    let phase = journal.phase;
    let first = is_first(&journal);
    // A first version has nothing to go back to. It is taken away, unless it runs and so is good.
    if !(first && phase == Phase::Trying && host::answers(place)) {
        journal.phase = Phase::Back;
    }
    let mut way = plan(&journal, &seen);
    if way == Plan::Neither {
        journal.phase = phase;
        way = plan(&journal, &seen);
    }
    let (names, back) = match way {
        Plan::Forward(names) => (names, false),
        Plan::Back(names) => (names, true),
        Plan::Neither => return Ok(()),
    };
    log!(Info, "setup.settle", back = back);
    if !names.is_empty() {
        let new_host = place.new_files().join(HOST);
        let (was, _held) = host::quit(place, &[&place.host(), &new_host], false)?;
        *closed = was;
        for name in names {
            let done = match back {
                true => put_back(place, &journal, name),
                false => files::replace(&place.new_files().join(name), &place.file(name)),
            };
            done.map_err(failed)?;
        }
    }
    if let Some(from) = journal.from.filter(|_| back) {
        // The interrupted setup may have written the new version there.
        let _ = shell::write_entry(place, from, installed_size(place));
    }
    if first && back {
        separate(place);
        let _ = files::remove_now(&place.setup());
    }
    files::remove(&place.journal()).map_err(failed)
}

/// Empties `new` and `old`. If something foreign is in one of them, neither is touched.
fn clean(place: &Place) -> io::Result<()> {
    let folders = [place.new_files(), place.old_files()];
    for folder in &folders {
        match files::is_folder(folder)? {
            None => continue,
            Some(false) => return Err(io::ErrorKind::NotADirectory.into()),
            Some(true) => {}
        }
        for entry in std::fs::read_dir(folder)? {
            let name = entry?.file_name();
            if !FILES.iter().any(|known| name == *known) {
                return Err(io::ErrorKind::DirectoryNotEmpty.into());
            }
        }
    }
    for folder in &folders {
        files::remove_known(folder, |name| FILES.contains(&name))?;
    }
    files::remove(&place.journal_draft())
}

/// The same where a failure changes nothing: the next setup does it.
fn tidy(place: &Place) {
    if clean(place).is_err() {
        log!(Warn, "setup.not_tidy");
    }
}

/// Writes the new files beside the old ones and tries whether Windows lets them run.
fn unpack(place: &Place, payload: &Payload) -> Result<(), End> {
    let free = files::free_space(&place.programs).map_err(failed)?;
    if free < payload.size() * SPACE_FACTOR {
        return Err(End::NoSpace);
    }
    let new = place.new_files();
    std::fs::create_dir(&new).map_err(failed)?;
    for (name, bytes, hash) in &payload.files {
        files::write_checked(&new.join(name), bytes, hash).map_err(failed)?;
        reach("written");
    }
    if !PROGRAMS.iter().all(|name| host::runs(&new.join(name))) {
        return Err(End::Blocked);
    }
    Ok(())
}

/// Copies the old files, replaces the setup and writes the journal.
fn prepare(place: &Place, payload: &Payload, from: Option<Version>) -> io::Result<Journal> {
    let old = place.old_files();
    std::fs::create_dir(&old)?;
    let mut journal = Journal {
        phase: Phase::Replacing,
        from,
        to: payload.version,
        files: Vec::new(),
    };
    for (name, _, new) in payload.files.iter().filter(|file| file.0 != SETUP) {
        let hash = match files::read(&place.file(name))? {
            Some(bytes) => {
                let hash = sha256(&bytes)?;
                files::write_checked(&old.join(name), &bytes, &hash)?;
                Some(hash)
            }
            None => None,
        };
        journal.files.push(File {
            name,
            old: hash,
            new: *new,
        });
    }
    reach("copied");
    // Never put back, so the journal is always read by a program that knows its format. After an
    // update that went back, a newer one than ours can be there. It stays.
    if shell::version_of(&place.setup()).is_none_or(|version| version <= payload.version) {
        files::replace(&place.new_files().join(SETUP), &place.setup())?;
    }
    reach("setup");
    write_journal(place, &journal)?;
    Ok(journal)
}

fn write_journal(place: &Place, journal: &Journal) -> io::Result<()> {
    files::write_text(&place.journal_draft(), &place.journal(), &journal.to_text())
}

/// The first install has nothing to go back to.
fn is_first(journal: &Journal) -> bool {
    journal.files.last().is_none_or(|host| host.old.is_none())
}

/// Moves the new files into place and tries the new version.
fn forward(
    job: &Job,
    mut journal: Journal,
    names: Vec<&str>,
    was: Option<Was>,
    held: Held,
) -> Result<(), End> {
    let place = job.place;
    let first = is_first(&journal);
    let moved: io::Result<()> = (|| {
        for name in names {
            files::replace(&place.new_files().join(name), &place.file(name))?;
            reach(&format!("moved {name}"));
        }
        journal.phase = Phase::Trying;
        write_journal(place, &journal)?;
        // Before the start, so that hushwisp finds out that it is installed.
        if first {
            integrate(job, journal.to)?;
        }
        Ok(())
    })();
    if let Err(e) = moved {
        failed(e);
        return Err(back(job, journal, was, Some(held), End::Failed.code()));
    }
    reach("trying");
    write_result(place, &journal, End::Done.code());
    let args = host::arguments(place, job.then, was.as_ref()).filter(|_| job.may_start);
    let good = match args {
        Some(args) => {
            drop(held);
            host::start_and_wait(place, &args)
        }
        None => {
            let runs = host::runs(&place.host());
            drop(held);
            runs
        }
    };
    if !good {
        return Err(back(job, journal, was, None, NOT_STARTED));
    }
    reach("answered");
    if !first {
        // Not worth going back for.
        if let Err(e) = integrate(job, journal.to) {
            failed(e);
        }
    }
    reach("entry");
    if let Err(e) = files::remove(&place.journal()) {
        failed(e); // the next start of hushwisp finds it and does the rest
        return Ok(());
    }
    reach("no journal");
    tidy(place);
    log!(Info, "setup.done", first = first);
    Ok(())
}

/// Puts the old version back and starts it. `result` is for the host.
fn back(job: &Job, mut journal: Journal, was: Option<Was>, held: Option<Held>, result: u8) -> End {
    let place = job.place;
    log!(Warn, "setup.back");
    let first = is_first(&journal);
    let Some(held) = held.or_else(|| Held::take(place, host::MUTEX_LIMIT)) else {
        // Somebody started a hushwisp that does not answer. The journal stays, so the next start
        // looks after it.
        return End::Failed;
    };
    journal.phase = Phase::Back;
    let moved: io::Result<()> = (|| {
        // Without it the next start still finds the way by the hashes.
        if let Err(e) = write_journal(place, &journal) {
            failed(e);
        }
        reach("back");
        let Plan::Back(names) = plan(&journal, &look(place, &journal)?) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        for name in names {
            put_back(place, &journal, name)?;
            reach("one back");
        }
        Ok(())
    })();
    if let Err(e) = moved {
        let broken = e.kind() == io::ErrorKind::InvalidData;
        failed(e);
        return if broken { End::Broken } else { End::Failed };
    }
    if first {
        separate(place);
    } else if let Some(from) = journal.from {
        // An interrupted setup may have written the new version there.
        let _ = shell::write_entry(place, from, installed_size(place));
    }
    write_result(place, &journal, result);
    if let Err(e) = files::remove(&place.journal()) {
        failed(e);
        return End::Failed;
    }
    tidy(place);
    drop(held);
    if first {
        // Fails if it is the running program. Then the folder counts as ours next time.
        let _ = files::remove_now(&place.setup());
    } else {
        start_old(job, was.as_ref());
    }
    End::Failed
}

fn put_back(place: &Place, journal: &Journal, name: &str) -> io::Result<()> {
    let old = journal.files.iter().find(|file| file.name == name);
    match old.and_then(|file| file.old) {
        Some(_) => files::replace(&place.old_files().join(name), &place.file(name)),
        None => files::remove(&place.file(name)),
    }
}

fn start_old(job: &Job, was: Option<&Was>) {
    let args = host::arguments(job.place, job.then, was).filter(|_| job.may_start);
    if let Some(args) = args {
        let started = host::Process::start(&job.place.host(), &args).is_ok();
        log!(Info, "setup.old_started", ok = started);
    }
}

fn look(place: &Place, journal: &Journal) -> io::Result<Vec<Seen>> {
    // A file that cannot be read counts as a wrong one.
    let hash = |folder: &Path, name: &str| files::hash(&folder.join(name)).unwrap_or(Some([0; 32]));
    let mut seen = Vec::new();
    for file in &journal.files {
        let now = files::hash(&place.file(file.name))?;
        seen.push(Seen {
            now,
            new: hash(&place.new_files(), file.name),
            old: hash(&place.old_files(), file.name),
        });
    }
    Ok(seen)
}

/// Finishes an update that was interrupted.
pub fn recover(job: &Job) -> Result<(), End> {
    let place = job.place;
    let Some(text) = files::read(&place.journal()).map_err(failed)? else {
        // Another setup was faster.
        start_old(job, None);
        return Ok(());
    };
    let journal = String::from_utf8(text).ok();
    let Some(mut journal) = journal.and_then(|text| Journal::parse(&text)) else {
        log!(Error, "setup.journal_unreadable");
        return Err(End::Broken);
    };
    let new_host = place.new_files().join(HOST);
    let (was, held) = host::quit(place, &[&place.host(), &new_host], false)?;
    match plan(&journal, &look(place, &journal).map_err(failed)?) {
        Plan::Forward(names) => {
            log!(Info, "setup.recover", way = Code("forward"));
            // The files may be a mix again until all are moved. If the disk is full, the hashes
            // show the way after a power cut, too.
            if journal.phase != Phase::Replacing {
                journal.phase = Phase::Replacing;
                if let Err(e) = write_journal(place, &journal) {
                    failed(e);
                }
            }
            forward(job, journal, names, was, held)
        }
        Plan::Back(_) => {
            log!(Info, "setup.recover", way = Code("back"));
            // The journal does not say why. If the version is offered again, it is tried again.
            Err(back(job, journal, was, Some(held), End::Failed.code()))
        }
        Plan::Neither => {
            log!(Error, "setup.recover", way = Code("none"));
            Err(End::Broken)
        }
    }
}

// ---- what Windows shows of us ----

fn integrate(job: &Job, version: Version) -> io::Result<()> {
    let place = job.place;
    shell::write_entry(place, version, installed_size(place))?;
    if let Err(e) = shell::write_link(place) {
        log!(Warn, "setup.link_failed", code = Os(e.code().0 as u32));
    }
    if job.autostart {
        shell::write_autostart(place)?;
    }
    Ok(())
}

fn separate(place: &Place) {
    let _ = shell::remove_autostart(place);
    let _ = shell::remove_link(place);
    let _ = shell::remove_entry(place);
}

fn installed_size(place: &Place) -> u64 {
    let size = |name: &&str| std::fs::metadata(place.file(name)).map_or(0, |file| file.len());
    FILES.iter().map(size).sum()
}

/// For the host, which shows it once. A first install has nothing to tell.
fn write_result(place: &Place, journal: &Journal, code: u8) {
    let Some(from) = journal.from else {
        return;
    };
    if !files::no_links(&[&place.data, &place.updates()]) {
        return;
    }
    let to = journal.to;
    let text = format!("hushwisp-result 1\ncode {code}\nfrom {from}\nto {to}\nend\n");
    let written = std::fs::create_dir_all(place.updates())
        .and_then(|()| files::write_text(&place.result_draft(), &place.result(), &text));
    if let Err(e) = written {
        failed(e);
    }
}
