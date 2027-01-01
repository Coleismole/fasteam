//! `hushwisp-setup.exe`: installs, updates, repairs and uninstalls hushwisp for one user.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod args;
mod data;
mod dialog;
mod files;
mod hook;
mod host;
mod install;
mod journal;
mod list;
mod payload;
mod place;
mod rights;
mod sha;
mod shell;
mod uninstall;
mod wide;

use std::process::ExitCode;

use hushwisp_ipc::brand;
use hushwisp_log::{log, Count, Proc};
use windows_sys::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use args::{Args, Then};
use dialog::Question;
use install::Job;
use payload::Payload;
use place::Place;
use rights::Rights;
use uninstall::Left;

const NAME: &str = brand::PRODUCT;

/// How it ended. Several of them have the same exit code but another text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Done,
    Failed,
    /// Uninstalling did not get to its end, but can be done again.
    NotRemoved,
    /// Neither version is whole.
    Broken,
    /// The program folder is a link, belongs to something else, or others may write into it.
    Folder,
    OldWindows,
    BadArgs,
    NotClosed,
    OtherSetup,
    Newer,
    NoSpace,
    Blocked,
    Cancelled,
    Rights,
}

impl End {
    pub fn code(self) -> u8 {
        match self {
            End::Done => 0,
            End::Failed | End::NotRemoved | End::Broken | End::Folder | End::OldWindows => 1,
            End::BadArgs => 2,
            End::NotClosed => 3,
            End::OtherSetup => 4,
            End::Newer => 5,
            End::NoSpace => 6,
            End::Blocked => 7,
            End::Cancelled => 8,
            End::Rights => 9,
        }
    }

    /// Heading and text of the last window. `None`: there is nothing to say.
    fn text(self) -> Option<(String, String)> {
        let unchanged = "Nothing was changed.";
        let (main, text) = match self {
            End::Done | End::BadArgs | End::Cancelled => return None,
            End::Failed => (
                "That did not work.".to_owned(),
                format!(
                    "If {NAME} was installed before, that version is still there. The file \
                     setup.log in its folder for logs has the details."
                ),
            ),
            End::NotRemoved => (
                format!("{NAME} could not be removed completely."),
                format!(
                    "Something still uses one of its files, or Windows refused a step. Please \
                     remove {NAME} once more, if needed after signing in to Windows again."
                ),
            ),
            End::Broken => (
                format!("{NAME} is damaged."),
                format!(
                    "Please install {NAME} again. You find it at {}",
                    brand::RELEASES
                ),
            ),
            End::Folder => (
                format!("The folder for {NAME} cannot be used."),
                format!(
                    "It is missing, is a link, holds files of something else, or other users of \
                     this PC may write into it. {unchanged}"
                ),
            ),
            End::OldWindows => (
                format!("{NAME} needs Windows 10 or 11."),
                unchanged.to_owned(),
            ),
            End::NotClosed => (
                format!("{NAME} could not be closed."),
                format!(
                    "A game, a payment or a removal may still be running. Quit {NAME} yourself, \
                     then try again. {unchanged}"
                ),
            ),
            End::OtherSetup => (
                format!("Another setup of {NAME} is running."),
                "Please wait until it is done.".to_owned(),
            ),
            End::Newer => (
                format!("A newer version of {NAME} is installed."),
                format!("{unchanged} To go back to this version, uninstall the newer one first."),
            ),
            End::NoSpace => (
                "There is not enough space on the drive.".to_owned(),
                unchanged.to_owned(),
            ),
            End::Blocked => (
                "Windows did not let the new version run.".to_owned(),
                format!(
                    "Smart App Control, a virus scanner or a rule of your company can be the \
                     reason. {unchanged}"
                ),
            ),
            End::Rights => (
                "Please start it without admin rights.".to_owned(),
                format!(
                    "{NAME} is installed for the user who is signed in to Windows, and needs no \
                     admin rights. {unchanged}"
                ),
            ),
        };
        Some((main, text))
    }
}

fn main() -> ExitCode {
    // Before any DLL is loaded by name: we may lie in a folder full of downloads.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return End::Failed.code().into();
    }
    // It also keeps no folder from being deleted then.
    let Some(system) = shell::system_folder() else {
        return End::Failed.code().into();
    };
    if std::env::set_current_dir(system).is_err() {
        return End::Failed.code().into();
    }
    let payload = Payload::load();
    let Some(args) = Args::parse(std::env::args_os().skip(1), payload.is_some()) else {
        return End::BadArgs.code().into();
    };
    if args.version {
        return ExitCode::SUCCESS;
    }
    if args.mock.is_none() {
        shell::set_app_id();
    }
    let may_start = match rights::look() {
        Rights::Normal => true,
        Rights::OnlyThese => false,
        // The second start shows all windows and does everything.
        Rights::TooMany => match rights::again_without() {
            Some(code) => return ExitCode::from(u8::try_from(code).unwrap_or(1)),
            None => return finish(&args, End::Rights),
        },
        Rights::OtherUser => return finish(&args, End::Rights),
    };
    let Some(place) = Place::new(args.mock.as_deref()) else {
        return finish(&args, End::Failed);
    };
    let end = match payload {
        Some(payload) => install_with_windows(&args, &place, &payload, may_start),
        None if args.uninstall => uninstall_with_windows(&args, &place),
        None => recover_with_windows(&args, &place, may_start),
    };
    log!(Info, "setup.end", code = Count(end.code().into()));
    finish(&args, end)
}

fn finish(args: &Args, end: End) -> ExitCode {
    if let Some((main, text)) = end.text().filter(|_| !args.quiet) {
        dialog::tell(true, &main, &text);
    }
    end.code().into()
}

/// Does the work, behind a window if there may be one.
fn work<T: Send>(args: &Args, main: &str, work: impl FnOnce() -> T + Send) -> T {
    if args.quiet {
        work()
    } else {
        dialog::while_working(main, work)
    }
}

fn start_log(place: &Place) {
    let logs = place.logs();
    if files::no_links(&[&place.data, &logs]) {
        hushwisp_log::init_in(Proc::Setup, &logs);
    }
}

fn install_with_windows(args: &Args, place: &Place, payload: &Payload, may_start: bool) -> End {
    if !shell::windows_is_new_enough() {
        return End::OldWindows;
    }
    let mut autostart = args.autostart;
    if !args.quiet && !args.update {
        match ask_to_install(place, payload) {
            Some(ticked) => autostart = ticked,
            None => return End::Cancelled,
        }
    }
    let then = match args.then {
        None if !args.quiet => Some(Then::Window),
        then => then,
    };
    let job = Job {
        place,
        then,
        autostart,
        may_start,
    };
    let done = work(args, &format!("{NAME} is being installed."), || {
        let lock = install::enter(place)?;
        start_log(place);
        log!(
            Info,
            "setup.install",
            update = args.update,
            quiet = args.quiet
        );
        let done = install::install(&job, payload, lock);
        install::leave(place);
        done
    });
    match done {
        Ok(()) => {
            if !args.quiet && !may_start {
                dialog::tell(
                    false,
                    &format!("{NAME} is installed."),
                    "Start it from the Start menu.",
                );
            }
            End::Done
        }
        Err(end) => end,
    }
}

/// `None`: cancelled. Otherwise whether hushwisp starts with Windows.
fn ask_to_install(place: &Place, payload: &Payload) -> Option<bool> {
    let new = payload.version;
    let main = match shell::version_of(&place.host()) {
        Some(old) if old != new => format!("Update {NAME} {old} to {new}"),
        _ => format!("Install {NAME} {new}"),
    };
    let text = format!(
        "Unofficial. Not affiliated with or endorsed by Valve. Using it may cost you your Steam \
         account; the program explains this before it starts anything of Steam.\n\n\
         Folder: {}\nSize: {} MB",
        place.programs.display(),
        payload.size().div_ceil(1_000_000)
    );
    // The box can only switch it on. If it is on already, there is nothing to choose.
    let box_text = format!("Start {NAME} when I sign in to Windows");
    let tick = (shell::autostart(place) != Some(true)).then_some((box_text.as_str(), false));
    dialog::ask(&Question {
        main: &main,
        text: &text,
        button: "Install",
        tick,
    })
}

fn uninstall_with_windows(args: &Args, place: &Place) -> End {
    let lock = match uninstall::enter(place) {
        Ok(lock) => lock,
        Err(end) => return end,
    };
    let mut delete_data = args.delete_data;
    if !args.quiet {
        let ticked = dialog::ask(&Question {
            main: &format!("Remove {NAME} from this PC?"),
            text: &format!(
                "Steam and your games stay as they are.\n\nThe device '{NAME}' stays in your \
                   Steam account until you remove it there."
            ),
            button: "Remove",
            tick: Some((
                &format!("Also delete my {NAME} data: sign-in, settings, pictures, logs"),
                args.delete_data,
            )),
        });
        match ticked {
            Some(ticked) => delete_data = ticked,
            None => return End::Cancelled,
        }
    }
    start_log(place);
    log!(
        Info,
        "setup.uninstall",
        data = delete_data,
        quiet = args.quiet
    );
    let done = work(args, &format!("{NAME} is being removed."), || {
        uninstall::uninstall(place, lock, delete_data)
    });
    match done {
        Ok(left) => {
            if !args.quiet {
                dialog::tell(false, &format!("{NAME} was removed."), &describe(&left));
            }
            End::Done
        }
        Err(end) => end,
    }
}

fn describe(left: &Left) -> String {
    let mut parts = Vec::new();
    for folder in &left.folders {
        parts.push(format!(
            "This folder holds something else or is in use, so it stays:\n{}",
            folder.display()
        ));
    }
    if let Some([ours, other]) = &left.two_places {
        parts.push(format!(
            "Your data were not deleted, because this PC names two places for them:\n{}\n{}",
            ours.display(),
            other.display()
        ));
    }
    parts.join("\n\n")
}

fn recover_with_windows(args: &Args, place: &Place, may_start: bool) -> End {
    let job = Job {
        place,
        then: args.then.or(Some(Then::Window)),
        autostart: false,
        may_start,
    };
    let done = work(args, &format!("{NAME} is being repaired."), || {
        let lock = uninstall::enter(place)?;
        start_log(place);
        let done = install::recover(&job);
        drop(lock);
        done
    });
    done.err().unwrap_or(End::Done)
}
