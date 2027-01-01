//! All text that this program picks at run time. Fixed labels stand in the `.slint` files.

use hushwisp_ipc::{
    Act, Denial, Entry, Mood, Note, Part, Presence, Relation, SayWhy, Shown, Social, SocialReach,
    Step, Trust, UpdateWhy, WebState, WebWhy, Why, MAY_ANNOUNCE, WAY_APP_CODE, WAY_EMAIL_CODE,
    WAY_EMAIL_LINK, WAY_PHONE,
};

pub const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));

pub const LOOKING: &str = "Looking for a new version...";
pub const NOTHING_NEWER: &str = "No newer version was found.";
pub const WHAT_IS_NEW: &str = "What is new";
pub const DOWNLOAD_PAGE: &str = "Open the download page";

pub const STARTING: &str = "Starting Steam core";
pub const READY: &str = "Steam core running";
pub const WAITING_FOR_GAME: &str = "Waiting for a running game to close";
pub const STOPPING: &str = "Closing Steam core";
pub const STOCK_STEAM: &str =
    "Steam is open. hushwisp and Steam cannot run at the same time. Close Steam, then choose Resume.";
pub const STEAM_NOT_STARTED: &str = "Steam could not be started";
pub const NO_INSTALL: &str = "Steam is not installed for this user";
pub const REFUSED: &str = "This Steam version is not supported";
pub const NOT_VERIFIED: &str = "Steam's files could not be verified. Start Steam once so that it \
     can repair them, then choose Resume (code 9).";
pub const BUSY: &str = "Another user or program is using this Steam install";
pub const FAILED: &str = "The core could not start";
pub const LOST: &str = "The core has stopped";
pub const RESTART_FAILED: &str = "hushwisp could not be started.";

pub const SIGNING_IN: &str = "Signing in...";
pub const SIGNING_OUT: &str = "Signing out...";
pub const READING: &str = "Reading your games...";
pub const UNAVAILABLE: &str = "The library cannot be read with this Steam version.";
pub const CONNECTION_LOST: &str = "Connection lost. Steam is trying again.";
pub const WAITING: &str = "Not connected to Steam.";
pub const TRIES_AGAIN: &str = "hushwisp tries again from time to time.";
pub const SIGNED_OUT_HERE: &str = "You are signed out here. Steam on this PC may still use \
     the same sign-in. If you remove the device 'hushwisp' in Steam Guard, Steam may ask you to \
     sign in again.";

pub const NOT_SIGNED_IN: &str = "Not signed in";
pub const CONNECTED: &str = "Connected to Steam.";
pub const CONNECTING: &str = "Connecting to Steam...";

pub const TRY_AGAIN: &str = "Try again";
pub const USE_SAVED: &str = "Use saved sign-in";
pub const SIGN_OUT: &str = "Sign out";

pub const NO_GAMES: &str = "This account has no games.";
pub const NO_DETAILS: &str = "Steam has not loaded the details of your games yet.";
pub const NO_MATCH: &str = "No game matches your search.";
pub const NOTHING_HERE: &str = "No game fits this filter.";

pub const UNKNOWN: &str = "Unknown";
pub const OTHER_CONTENT: &str = "Other Steam content";
pub const PAUSED: &str = "Paused";
pub const GAME_RUNS: &str = "Waiting until the game is closed";
pub const JOBS_WAIT: &str = "Waiting";
pub const NO_DOWNLOAD: &str = "Nothing is downloading";
pub const PAUSE_ALL: &str = "Pause all";
pub const RESUME: &str = "Resume";
pub const LIMIT_OF_STEAM: &str = "As set in Steam";
pub const HELD: &str = "Steam wanted to update something by itself. hushwisp stopped it.";
pub const NO_CHANGE: &str = "Installing does not work with this Steam version yet.";
pub const NO_BRAKE: &str = "Steam's core may update games by itself.";
pub const UNFINISHED: &str = "Updates and unfinished installs";
pub const NOTHING_UNFINISHED: &str = "Nothing to update.";
pub const MAY_BE_OLD: &str =
    "This list can be out of date. Steam looks for updates only while it is open.";
pub const STOP: &str = "Stop";
pub const UPDATE_ALL: &str = "Update all";
pub const UPDATE: &str = "Update";
pub const CONTINUE: &str = "Continue";
pub const FOLDERS: &str = "Library folders";
pub const FOLDERS_IN_STEAM: &str = "Add or remove folders in Steam.";

pub const NO_FRIENDS: &str = "No friends yet.";
pub const NO_FRIENDS_LIST: &str = "Steam has not loaded your friends list yet.";
pub const NO_FRIEND_MATCH: &str = "No friend matches your search.";
pub const READING_FRIENDS: &str = "Reading your friends...";
pub const SENDING_OFF: &str =
    "Sending is still switched off in hushwisp, or does not work with this Steam version.";
pub const CHOOSE_TO_CHAT: &str = "Choose Online or Invisible to chat.";
pub const INVITED: &str = "Invited you to a game. hushwisp cannot start games.";
pub const INVITED_BY_ME: &str = "You sent an invitation to a game.";
pub const SENDING: &str = "Sending...";
pub const LOAD_EARLIER: &str = "Load earlier messages";
pub const LOADING_CHAT: &str = "Loading messages...";
pub const NO_LINES: &str = "No messages yet.";
pub const CHAT_FAILED: &str = "Steam did not send the messages.";
pub const TOO_LONG: &str =
    "That is too long. A message can have at most 2,000 bytes. Nothing was added.";

const APP_AND_PHONE: &str = "Approve it on your phone, or enter the code from the app.";
const APP_CODE: &str = "Enter the code from the Steam app.";
const PHONE: &str = "Approve the sign-in in the Steam app on your phone.";
const EMAIL_LINK: &str = "Open the link in the email from Steam.";
pub const SEEN: &str = "Your phone has opened the request. Approve it there.";

pub fn trust(trust: Trust) -> &'static str {
    match trust {
        Trust::Unknown => "",
        Trust::Tested => "This Steam version was tested with hushwisp.",
        Trust::Compatible => "This Steam version is new to hushwisp but passed all checks.",
    }
}

pub const STILL_STARTING: &str = "The start is being stopped. Quit again in a moment.";
pub const STILL_SAVING: &str =
    "Your save is being copied to the Steam cloud. Try again in a moment.";
/// For a game whose cloud is off.
pub const STILL_BUSY: &str = "hushwisp is looking after the save of a game. Try again in a moment.";

pub const LIST_DAMAGED: &str = "The list of saves that are only on this PC was damaged.";

/// What could be lost sight of at a Quit.
#[derive(Default)]
pub struct Saves {
    pub only_here: usize,
    /// Nobody knows what was on the list.
    pub damaged: bool,
    /// One is being sent. After a minute the host lets a Quit stop that.
    pub on_its_way: bool,
}

/// What is asked before a Quit or a Sign out. Empty if there is nothing to ask.
pub fn leaving(downloads: bool, saves: Saves) -> String {
    const DOWNLOADS: &str = "There are unfinished downloads. They stop now, and Steam or hushwisp \
                             can continue them later.";
    const SENDING: &str =
        "A save is still being copied to the Steam cloud. If that is stopped, it \
                           may stay only on this PC.";
    let only_here = match saves.only_here {
        0 => String::new(),
        1 => "One save is only on this PC.".to_owned(),
        n => format!("{n} saves are only on this PC."),
    };
    let all = [
        (saves.on_its_way, SENDING),
        (saves.only_here > 0, &only_here),
        (saves.damaged, LIST_DAMAGED),
        (downloads, DOWNLOADS),
    ];
    let all: Vec<_> = all.iter().filter(|one| one.0).map(|one| one.1).collect();
    all.join(" ")
}

pub fn denied(denial: Denial) -> &'static str {
    match denial {
        Denial::GamesRunning => "A game is running. Close it first, then try again.",
        Denial::NotNow => "That is not possible right now.",
        Denial::Busy => "A game is being uninstalled. Wait until it has finished.",
        Denial::Payment => "A payment page is open. Finish or close it first.",
        // `State` has the words that fit what happens.
        Denial::Saving => STILL_SAVING,
    }
}

/// What this program was made from. Only the builds of the project name both.
pub fn build() -> String {
    match (option_env!("HUSHWISP_DATE"), option_env!("HUSHWISP_BUILD")) {
        (Some(date), Some(commit)) => built(date, commit),
        _ => "Built on a PC of a developer".to_owned(),
    }
}

fn built(date: &str, commit: &str) -> String {
    let commit: String = commit.chars().take(12).collect();
    match date.as_bytes().try_into().ok().and_then(long_date) {
        Some(date) => format!("Of {date}, commit {commit}"),
        None => format!("Commit {commit}"),
    }
}

/// "1 February 2027" for `2027-02-01`.
fn long_date(date: &[u8; 10]) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let number = |from: usize, to: usize| -> Option<usize> {
        std::str::from_utf8(&date[from..to]).ok()?.parse().ok()
    };
    let month = MONTHS.get(number(5, 7)?.checked_sub(1)?)?;
    let day = number(8, 10).filter(|day| *day > 0)?;
    Some(format!("{day} {month} {}", number(0, 4)?))
}

pub fn release(version: [u16; 3]) -> String {
    let [major, minor, patch] = version;
    format!("{major}.{minor}.{patch}")
}

pub fn found(version: &str, date: &[u8; 10]) -> String {
    match long_date(date) {
        Some(date) => format!("Version {version} of {date} is available."),
        None => format!("Version {version} is available."),
    }
}

pub fn loading(version: &str) -> String {
    format!("Loading version {version} of hushwisp from GitHub.")
}

pub fn restarting(version: &str) -> String {
    format!("hushwisp closes now and starts again as version {version}.")
}

pub fn not_updated(version: &str) -> String {
    format!("Version {version} was not installed.")
}

pub fn ask_update(version: &str, size: u32, web_open: bool) -> String {
    let web = if web_open {
        " The web window closes."
    } else {
        ""
    };
    format!(
        "Update to version {version}? hushwisp loads {} MB from GitHub, closes, and starts again. A \
         running download stops, and the list of downloads is lost.{web}",
        size.div_ceil(1_000_000)
    )
}

/// Why an update was not found, not installed or not begun. `version` is the new one.
pub fn update_why(why: UpdateWhy, version: &str) -> String {
    match why {
        UpdateWhy::None => "",
        UpdateWhy::Net => {
            "GitHub could not be reached, or the connection broke off. Check your internet \
             connection, then try again."
        }
        UpdateWhy::NoText => {
            "GitHub has no news about versions that this version of hushwisp understands. The page \
             of the project shows whether there is a new one."
        }
        UpdateWhy::Signature => {
            "The new version is not signed by us. It was not installed. Please do not install it by \
             hand either, and look at the project page."
        }
        UpdateWhy::Key => {
            "The new version is signed with a key that this version does not know. It was not \
             installed. The project page says whether the key was changed."
        }
        UpdateWhy::Size => "The file on GitHub does not have the size that was signed.",
        UpdateWhy::Disk => {
            "A file could not be written or replaced. Check the free disk space and close other \
             programs, then try again."
        }
        UpdateWhy::Blocked => {
            "Windows did not let it run. Smart App Control, a virus scanner or a rule of your \
             company can be the reason."
        }
        UpdateWhy::NotClosed => {
            "hushwisp could not be closed for it. A game, a payment or a removal may still be \
             running."
        }
        UpdateWhy::GameRuns => "A game is running. Close it first, then try again.",
        UpdateWhy::Busy => {
            "A sign-in, a change to a game or another setup has to finish first. Then try again."
        }
        UpdateWhy::Payment => "A payment page is open. Finish or close it first, then try again.",
        UpdateWhy::WentBack => {
            return format!(
                "Version {version} did not start on this PC. Version {} was put back.",
                env!("CARGO_PKG_VERSION")
            );
        }
        UpdateWhy::NotInstalled => {
            "This copy was not installed by the setup, so it cannot replace itself."
        }
        UpdateWhy::Rights => {
            "hushwisp runs as administrator. Start it normally to update it."
        }
        UpdateWhy::CoreStuck => {
            "The Steam core does not answer. Quit hushwisp and start it again, then try once more."
        }
    }
    .to_owned()
}

/// Both in Unix time. A last look in the future comes from a clock that was changed.
pub fn last_look(last: u64, now: u64) -> String {
    let hours = now.saturating_sub(last) / 3600;
    match (last, hours) {
        (0, _) => "hushwisp has never looked for a new version.".to_owned(),
        (_, 0) => "Last look: less than an hour ago".to_owned(),
        (_, 1) => "Last look: 1 hour ago".to_owned(),
        (_, 2..48) => format!("Last look: {hours} hours ago"),
        _ => format!("Last look: {} days ago", hours / 24),
    }
}

/// `text`, and the number for a bug report if there is one.
pub fn with_code(text: &str, code: i32) -> String {
    match code {
        0 => text.to_owned(),
        _ => format!("{text} (code {code})"),
    }
}

pub fn note(note: Note) -> &'static str {
    match note {
        Note::None => "",
        Note::BadPassword => "The account name or password is not correct.",
        Note::BadCode => "That code is not correct. Check it and try again.",
        Note::Expired => "This sign-in took too long. Start again.",
        Note::Declined => "The sign-in was declined on your phone.",
        Note::Limited => "Steam is limiting sign-in attempts. Wait a while before you try again.",
        Note::ServiceDown => "Steam's sign-in service is not available. Try again later.",
        Note::NoNetwork => "No connection to Steam. Check your internet connection.",
        Note::Tls => {
            "A secure connection to Steam could not be made. Check the date and time of this PC."
        }
        Note::Agreement => {
            "Steam wants you to accept an agreement first. Sign in to Steam itself, accept it, \
             then come back."
        }
        Note::UnsupportedGuard => {
            "This account needs a sign-in method that hushwisp does not support. Use the QR code."
        }
        Note::BadAnswer => "Steam sent an answer that hushwisp does not understand.",
        Note::Disabled => "Steam has disabled this account. Contact Steam Support.",
        Note::SavedInvalid => "Your saved sign-in is no longer valid. Sign in again.",
        Note::NotStored => {
            "Your sign-in could not be saved on this PC. Check the free disk space, then try again."
        }
        Note::UsedElsewhere => "This account is in use by Steam somewhere else.",
        Note::Interrupted => "The last sign-in did not finish.",
        Note::Rejected => "Steam did not accept your saved sign-in.",
        Note::NotSupported => "Sign-in does not work with this Steam version yet.",
        Note::Other => "Sign-in failed.",
        Note::NotRemoved => {
            "The saved sign-in could not be deleted. Close other programs, then choose Sign out."
        }
        Note::OldKept => {
            "The new sign-in could not be saved. The earlier one is still stored on this PC."
        }
    }
}

/// What to do for each set of ways to confirm. `hint` is the domain of the e-mail address.
pub fn guard(ways: u8, hint: &str) -> String {
    let has = |way| ways & way != 0;
    if has(WAY_APP_CODE) && has(WAY_PHONE) {
        APP_AND_PHONE.to_owned()
    } else if has(WAY_APP_CODE) {
        APP_CODE.to_owned()
    } else if has(WAY_EMAIL_CODE) && hint.is_empty() {
        "Steam sent a code to your email address.".to_owned()
    } else if has(WAY_EMAIL_CODE) {
        format!("Steam sent a code to an address at {hint}.")
    } else if has(WAY_PHONE) {
        PHONE.to_owned()
    } else if has(WAY_EMAIL_LINK) {
        EMAIL_LINK.to_owned()
    } else {
        String::new()
    }
}

pub fn signed_in_as(account: &str) -> String {
    format!("Signed in as {account}")
}

pub fn expires(days: i16) -> String {
    match days {
        0 => "You will have to sign in again today.".to_owned(),
        1 => "You will have to sign in again in 1 day.".to_owned(),
        _ => format!("You will have to sign in again in {days} days."),
    }
}

pub fn no_details(unknown: u32) -> String {
    match unknown {
        1 => "1 entry has no details yet.".to_owned(),
        _ => format!("{unknown} entries have no details yet."),
    }
}

/// Why something was refused or has failed. `code` is Valve's number and counts only for `Steam`.
pub fn why(why: Why, code: u8) -> String {
    let text = match why {
        Why::None => "",
        Why::Eula => {
            "This game has a licence agreement. Install it once in Steam, where you can read and \
             accept it."
        }
        Why::NoSize => "Steam has not told the size yet. Try again in a moment.",
        Why::Files => {
            "hushwisp cannot tell which files belong to this game. Verify it, or uninstall it in \
             Steam."
        }
        Why::Busy => "This game is already in the list, or something else has to finish first.",
        Why::GameRuns => "Close the running game first.",
        Why::SignedOut => "Not connected to Steam. Sign in, or wait until the connection is back.",
        Why::Unsupported => "This does not work with this Steam version yet.",
        Why::State => "Steam does not allow this at the moment.",
        Why::Folder => "The folder of this game or library cannot be used.",
        Why::Space => "Not enough free space on this drive.",
        Why::Blocked => "Something went wrong with a download. Quit hushwisp and start it again.",
        Why::QueueFull => "The list is full.",
        Why::Foreign => "Steam keeps starting another update. Open Steam to finish it.",
        Why::NotStarted => "Steam did not start this download.",
        Why::StillThere => "The game is still installed. Look at it in Steam.",
        Why::Shared => {
            "Other Steam content uses these files, or this game's. Uninstall it in Steam."
        }
        Why::Steam => return format!("{} (code {code})", steam_error(code)),
        Why::Saving => {
            "A game runs, or its save is not in the cloud yet. Look after the save first."
        }
    };
    text.to_owned()
}

fn steam_error(code: u8) -> &'static str {
    match code {
        5 => "Your account does not own this.",
        6 | 7 | 21 => "No connection to Steam's download servers.",
        10 | 11 | 37 => "The disk could not be read or written.",
        12 | 43 => "Not enough free space on this drive.",
        13 | 31 | 36 | 42 => "Files are damaged. Verify the game.",
        15 | 30 | 38 | 39 => "Windows does not allow writing to this folder, or a file is in use.",
        16 => "The game is running.",
        20 => "Steam is still busy with this game.",
        24 | 25 | 26 | 40 => "This is not available for you at the moment.",
        45 => "Family settings do not allow this.",
        _ => "Steam reported an error.",
    }
}

/// Name of what a job does.
pub fn act(act: Act) -> &'static str {
    match act {
        Act::Install => "Install",
        Act::Update => UPDATE,
        Act::Verify => "Verify",
        Act::Uninstall => "Uninstall",
        // These are for the queue and never the work of a job.
        Act::Remove | Act::First | Act::Pause | Act::Resume | Act::Limit => "",
    }
}

/// What a job does now, for the middle of a sentence.
pub fn step(job: &Entry) -> &'static str {
    match (job.step, job.part) {
        (Step::Waiting, _) => "in the queue",
        (Step::Paused, _) => "paused",
        (Step::Finished, _) => "finished",
        (Step::Failed, _) => "failed",
        (Step::Running, Part::Download) => "downloading",
        (Step::Running, Part::Finish) => "finishing",
        (Step::Running, Part::Check) => "checking files",
        (Step::Running, Part::Remove) => "uninstalling",
    }
}

/// The same in place of the install state of a row. `None` once the job has ended.
pub fn row_state(job: &Entry) -> Option<&'static str> {
    match (job.step, job.part) {
        (Step::Finished | Step::Failed, _) => None,
        (Step::Waiting | Step::Paused, _) => Some("In the queue"),
        (Step::Running, Part::Download | Part::Finish) => Some("Downloading"),
        (Step::Running, Part::Check) => Some("Checking files"),
        (Step::Running, Part::Remove) => Some("Uninstalling"),
    }
}

/// What hushwisp announces about its user. What others see, it does not know.
pub fn own_state(social: &Social) -> &'static str {
    if social.can & MAY_ANNOUNCE == 0 {
        // After an error he stays announced until the sign-in ends.
        return match social.shown {
            Shown::Online => {
                "hushwisp shows you as online. Friends and chat have stopped. Sign out or quit \
                 hushwisp to be shown as offline."
            }
            Shown::Away => {
                "hushwisp shows you as away. Friends and chat have stopped. Sign out or quit \
                 hushwisp to be shown as offline."
            }
            Shown::Snooze => {
                "hushwisp shows you as away for a long time. Friends and chat have stopped. Sign \
                 out or quit hushwisp to be shown as offline."
            }
            Shown::Invisible => {
                "Invisible. hushwisp shows you as offline. Friends and chat have stopped. Sign out \
                 or quit hushwisp to be shown as offline."
            }
            Shown::Nothing | Shown::Offline => {
                "hushwisp shows nothing about you. Choosing a state is still switched off, or does \
                 not work with this Steam version."
            }
        };
    }
    match (social.shown, social.own) {
        (Shown::Online, _) => "hushwisp shows you as online.",
        (Shown::Away, _) => "hushwisp shows you as away.",
        (Shown::Snooze, _) => "hushwisp shows you as away for a long time.",
        (Shown::Invisible, _) => "Invisible. hushwisp shows you as offline.",
        (Shown::Nothing | Shown::Offline, Presence::Offline) => {
            "Offline in hushwisp. Messages do not arrive here."
        }
        (Shown::Nothing | Shown::Offline, Presence::Unset) => {
            "hushwisp shows nothing about you. Choose how your friends see you."
        }
        (Shown::Nothing | Shown::Offline, _) => "Not announced yet.",
    }
}

/// Why there is less than everything. Empty if there is not.
pub fn social_reach(reach: SocialReach) -> &'static str {
    match reach {
        SocialReach::Full => "",
        SocialReach::Read => {
            "Chat is still switched off in hushwisp, or does not work with this Steam version. Use \
             Steam's web chat."
        }
        SocialReach::None => "The friends list cannot be read with this Steam version.",
    }
}

/// `blind`: Steam tells us the states of friends only while we announce one (live test S-1).
pub fn mood(mood: Mood, blind: bool) -> &'static str {
    match mood {
        Mood::Offline if blind => "State not known",
        Mood::Offline => "Offline",
        Mood::Online => "Online",
        Mood::Busy => "Busy",
        Mood::Away => "Away",
        Mood::Snooze => "Away for a long time",
    }
}

/// For somebody who is no friend yet.
pub fn request(relation: Relation) -> &'static str {
    match relation {
        Relation::Incoming => "Friend request. Accept or decline it on Steam's page.",
        Relation::Outgoing => "You sent a friend request.",
        Relation::Friend | Relation::None => "",
    }
}

pub fn playing(game: &str) -> String {
    match game {
        "" => "Playing a game".to_owned(),
        _ => format!("Playing {game}"),
    }
}

/// What became of a text. `code` counts only for `Failed`.
pub fn said(why: SayWhy, code: i32) -> String {
    match why {
        SayWhy::Sent => "",
        SayWhy::Off => SENDING_OFF,
        SayWhy::SignedOut => "Not sent. There is no connection to Steam.",
        SayWhy::NotFriend => "Not sent. This person is not on your friends list.",
        SayWhy::TooFast => "Not sent. Wait a moment before the next message.",
        SayWhy::Limited => "Not sent. Steam is limiting your messages. Wait at least a minute.",
        SayWhy::Unknown => {
            "Steam did not answer. The message may have arrived. Check before you send it again."
        }
        SayWhy::Failed => {
            return format!("Not sent. Steam reported an error. (code {code})");
        }
    }
    .to_owned()
}

/// The same in a row of the friends list, for somebody who has left the chat.
pub fn said_short(why: SayWhy) -> &'static str {
    match why {
        SayWhy::Unknown => "Your last message may not have arrived",
        _ => "Your last message was not sent",
    }
}

/// State of the web window. Empty while there is none.
pub fn web(state: WebState, why: WebWhy) -> &'static str {
    match (state, why) {
        (WebState::Closed, _) => "",
        (WebState::Starting, _) => "Opening the web window...",
        (WebState::Open, _) => "A web window is open.",
        (WebState::Payment, _) => "A payment page is open. Close it before you quit.",
        (WebState::Failed, WebWhy::NoRuntime) => {
            "The part \"Microsoft Edge WebView2 Runtime\" is missing in Windows. Install it from \
             Microsoft, or use your browser."
        }
        (WebState::Failed, WebWhy::Crashed) => "The web window has stopped.",
        (WebState::Failed, WebWhy::Disk) => {
            "Files of the last web window could not be deleted. Close other programs, then try \
             again."
        }
        (WebState::Failed, WebWhy::None | WebWhy::Create | WebWhy::Protocol) => {
            "The web window could not be opened."
        }
    }
}

/// Of the text in the field, from 1,800 bytes on.
pub fn bytes_used(bytes: usize) -> String {
    match bytes {
        ..1_800 => String::new(),
        1_800..2_000 => format!("1,{:03} of 2,000 bytes", bytes - 1_000),
        _ => "2,000 of 2,000 bytes".to_owned(),
    }
}

const UNITS: [(u128, &str); 4] = [
    (1 << 10, "KB"),
    (1 << 20, "MB"),
    (1 << 30, "GB"),
    (1 << 40, "TB"),
];

/// The largest unit in which the number is at least 1. As in Windows, 1 KB is 1,024 bytes.
fn unit(bytes: u64) -> (u128, &'static str) {
    let fits = |unit: &&(u128, &str)| in_tenths(bytes, unit.0) >= 10;
    *UNITS.iter().rev().find(fits).unwrap_or(&UNITS[0])
}

fn in_tenths(bytes: u64, unit: u128) -> u128 {
    (u128::from(bytes) * 10 + unit / 2) / unit
}

fn number(bytes: u64, unit: u128) -> String {
    let tenths = in_tenths(bytes, unit);
    format!("{}.{}", tenths / 10, tenths % 10)
}

pub fn size(bytes: u64) -> String {
    let (unit, name) = unit(bytes);
    format!("{} {name}", number(bytes, unit))
}

/// "1.2 of 8.0 GB".
pub fn amount(done: u64, total: u64) -> String {
    let (unit, name) = unit(total);
    let done = number(done.min(total), unit);
    format!("{done} of {} {name}", number(total, unit))
}

/// After "Update all", if more than one was refused. Each reason stands there once.
pub fn refused(reasons: &[&str]) -> String {
    let mut text = format!("{} updates were refused.", reasons.len());
    for (at, reason) in reasons.iter().enumerate() {
        if !reasons[..at].contains(reason) {
            text.push(' ');
            text.push_str(reason);
        }
    }
    text
}

pub fn downloading_at(rate: u32) -> String {
    format!("Downloading at {}/s", size(rate.into()))
}

pub fn free_space(free: u64, total: u64) -> String {
    format!("{} free of {}", size(free), size(total))
}

pub fn needs(needed: u64, free: u64) -> String {
    match needed {
        0 => format!("The size is not known. Free: {}.", size(free)),
        _ => format!("Needs {}. Free: {}.", size(needed), size(free)),
    }
}

pub fn ask_install(name: &str) -> String {
    format!("Install {name}? Files that are already in the game's folder can be replaced.")
}

pub fn ask_verify(name: &str) -> String {
    format!(
        "Check the files of {name}? Changed or missing files are downloaded again. Mods can be \
         lost."
    )
}

pub fn ask_uninstall(name: &str, folder: &str) -> String {
    format!(
        "Uninstall {name}? This deletes the game's files in {folder}. Saves, mods and Workshop \
         content can be lost. Steam also runs the game's own uninstall program, if it has one."
    )
}

pub fn ask_stop(name: &str) -> String {
    format!("Stop {name}? What was downloaded stays on the disk. Steam may finish it later.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_about_an_update_has_its_own_text() {
        let whys = (0..=u8::MAX).filter_map(UpdateWhy::from_u8);
        let mut texts: Vec<_> = whys.map(|why| update_why(why, "9.8.7")).collect();
        assert_eq!(texts.remove(0), "");
        assert!(texts.iter().all(|text| text.ends_with('.')));
        assert!(texts.iter().any(|text| text.contains("Version 9.8.7 did")));
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 15);
    }

    #[test]
    fn versions_and_dates() {
        assert_eq!(
            found("0.6.0", b"2027-02-01"),
            "Version 0.6.0 of 1 February 2027 is available."
        );
        for date in [&[0; 10], b"2027-00-01", b"2027-13-01", b"2027-01-00"] {
            assert_eq!(found("0.6.0", date), "Version 0.6.0 is available.");
        }
        let commit = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            built("2027-12-31", commit),
            "Of 31 December 2027, commit 0123456789ab"
        );
        assert_eq!(built("", commit), "Commit 0123456789ab");
        assert!(ask_update("0.6.0", 12_000_001, false)
            .starts_with("Update to version 0.6.0? hushwisp loads 13 MB from GitHub"));
        assert!(ask_update("0.6.0", 1, true).ends_with("The web window closes."));
    }

    #[test]
    fn the_last_look() {
        const HOUR: u64 = 3600;
        for (last, want) in [
            (0, "hushwisp has never looked for a new version."),
            (100 * HOUR, "Last look: less than an hour ago"),
            (101 * HOUR, "Last look: less than an hour ago"),
            (99 * HOUR, "Last look: 1 hour ago"),
            (53 * HOUR, "Last look: 47 hours ago"),
            (52 * HOUR, "Last look: 2 days ago"),
        ] {
            assert_eq!(last_look(last, 100 * HOUR), want);
        }
    }

    #[test]
    fn every_reason_has_its_own_text() {
        let whys = || (0..=u8::MAX).filter_map(Why::from_u8);
        let mut texts: Vec<_> = whys().map(|w| why(w, 0)).collect();
        assert_eq!(texts.iter().filter(|text| text.is_empty()).count(), 1);
        let count = texts.len();
        texts.sort();
        texts.dedup();
        assert_eq!((texts.len(), count), (19, 19));
    }

    #[test]
    fn every_answer_about_a_text_or_a_web_window_has_words() {
        let mut texts: Vec<String> = (0..=u8::MAX)
            .filter_map(SayWhy::from_u8)
            .map(|why| said(why, 2))
            .collect();
        assert_eq!(texts.remove(0), "");
        assert_eq!(
            texts.last().unwrap(),
            "Not sent. Steam reported an error. (code 2)"
        );
        // Three reasons share one text, and one of them cannot come.
        let whys = (0..=u8::MAX).filter_map(WebWhy::from_u8);
        texts.extend(whys.map(|why| web(WebState::Failed, why).to_owned()));
        assert!(texts.iter().all(|text| !text.is_empty()));
        let count = texts.len();
        texts.sort();
        texts.dedup();
        assert_eq!((texts.len(), count), (7 + 4, 7 + 6));
        assert_eq!(web(WebState::Closed, WebWhy::Disk), "");
    }

    #[test]
    fn own_states() {
        const UNSET: &str = "hushwisp shows nothing about you. Choose how your friends see you.";
        const OFFLINE: &str = "Offline in hushwisp. Messages do not arrive here.";
        const LATER: &str = "Not announced yet.";
        const NOTHING: &str = "hushwisp shows nothing about you. Choosing a state is still \
                               switched off, or does not work with this Steam version.";
        const STOPPED: &str = "Friends and chat have stopped. Sign out or quit hushwisp to be \
                               shown as offline.";
        let text = |can, own, shown| {
            own_state(&Social {
                can,
                own,
                shown,
                ..Social::START
            })
        };
        for (own, shown, want) in [
            (Presence::Unset, Shown::Nothing, UNSET),
            (Presence::Offline, Shown::Nothing, OFFLINE),
            (Presence::Offline, Shown::Offline, OFFLINE),
            (Presence::Online, Shown::Nothing, LATER),
            (Presence::Invisible, Shown::Nothing, LATER),
            (Presence::Online, Shown::Offline, LATER),
            // What was sent counts, not what waits.
            (
                Presence::Invisible,
                Shown::Online,
                "hushwisp shows you as online.",
            ),
            (Presence::Online, Shown::Away, "hushwisp shows you as away."),
            (
                Presence::Online,
                Shown::Snooze,
                "hushwisp shows you as away for a long time.",
            ),
            (
                Presence::Invisible,
                Shown::Invisible,
                "Invisible. hushwisp shows you as offline.",
            ),
        ] {
            assert_eq!(text(MAY_ANNOUNCE, own, shown), want);
            let stopped = match shown {
                Shown::Nothing | Shown::Offline => NOTHING.to_owned(),
                _ => format!("{want} {STOPPED}"),
            };
            assert_eq!(text(0, own, shown), stopped);
        }
    }

    #[test]
    fn the_counter_starts_at_1800() {
        for (bytes, want) in [
            (0, ""),
            (1_799, ""),
            (1_800, "1,800 of 2,000 bytes"),
            (1_999, "1,999 of 2,000 bytes"),
            (2_000, "2,000 of 2,000 bytes"),
        ] {
            assert_eq!(bytes_used(bytes), want);
        }
    }

    #[test]
    fn steam_errors_always_show_their_number() {
        for (code, want) in [
            (0, "Steam reported an error. (code 0)"),
            (12, "Not enough free space on this drive. (code 12)"),
            (21, "No connection to Steam's download servers. (code 21)"),
            (48, "Steam reported an error. (code 48)"),
        ] {
            assert_eq!(why(Why::Steam, code), want);
        }
        assert_eq!(why(Why::Space, 9), "Not enough free space on this drive.");
    }

    #[test]
    fn sizes() {
        const MB: u64 = 1 << 20;
        const GB: u64 = 1 << 30;
        for (bytes, want) in [
            (0, "0.0 KB"),
            (1536, "1.5 KB"),
            (MB - 1, "1.0 MB"),
            (100 * MB, "100.0 MB"),
            (8 * GB, "8.0 GB"),
            (3 * GB * 1024 / 2, "1.5 TB"),
            (u64::MAX, "16777216.0 TB"),
        ] {
            assert_eq!(size(bytes), want);
        }
        assert_eq!(amount(GB * 6 / 5, 8 * GB), "1.2 of 8.0 GB");
        assert_eq!(amount(MB, 8 * GB), "0.0 of 8.0 GB");
        assert_eq!(amount(9 * GB, 8 * GB), "8.0 of 8.0 GB");
        assert_eq!(downloading_at(13_002_342), "Downloading at 12.4 MB/s");
        assert_eq!(needs(0, GB), "The size is not known. Free: 1.0 GB.");
    }
}
