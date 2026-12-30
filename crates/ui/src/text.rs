//! All text that this program picks at run time. Fixed labels stand in the `.slint` files.

use fasteam_ipc::{Denial, Note, Trust, WAY_APP_CODE, WAY_EMAIL_CODE, WAY_EMAIL_LINK, WAY_PHONE};

pub const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));

pub const STARTING: &str = "Starting Steam core";
pub const READY: &str = "Steam core running";
pub const WAITING_FOR_GAME: &str = "Waiting for a running game to close";
pub const STOPPING: &str = "Closing Steam core";
pub const STOCK_STEAM: &str =
    "Steam is open. fasteam and Steam cannot run at the same time. Close Steam, then choose Resume.";
pub const NO_INSTALL: &str = "Steam is not installed for this user";
pub const REFUSED: &str = "This Steam version is not supported";
pub const NOT_VERIFIED: &str = "Steam's files could not be verified. Start Steam once so that it \
     can repair them, then choose Resume (code 9).";
pub const BUSY: &str = "Another user or program is using this Steam install";
pub const FAILED: &str = "The core could not start";
pub const LOST: &str = "The core has stopped";
pub const RESTART_FAILED: &str = "fasteam could not be started.";

pub const SIGNING_IN: &str = "Signing in...";
pub const SIGNING_OUT: &str = "Signing out...";
pub const READING: &str = "Reading your games...";
pub const UNAVAILABLE: &str = "The library cannot be read with this Steam version.";
pub const CONNECTION_LOST: &str = "Connection lost. Steam is trying again.";
pub const WAITING: &str = "Not connected to Steam.";
pub const TRIES_AGAIN: &str = "fasteam tries again from time to time.";
pub const SIGNED_OUT_HERE: &str = "You are signed out here. Steam on this PC may still use \
     the same sign-in. If you remove the device 'fasteam' in Steam Guard, Steam may ask you to \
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

const APP_AND_PHONE: &str = "Approve it on your phone, or enter the code from the app.";
const APP_CODE: &str = "Enter the code from the Steam app.";
const PHONE: &str = "Approve the sign-in in the Steam app on your phone.";
const EMAIL_LINK: &str = "Open the link in the email from Steam.";
pub const SEEN: &str = "Your phone has opened the request. Approve it there.";

pub fn trust(trust: Trust) -> &'static str {
    match trust {
        Trust::Unknown => "",
        Trust::Tested => "This Steam version was tested with fasteam.",
        Trust::Compatible => "This Steam version is new to fasteam but passed all checks.",
    }
}

pub fn denied(denial: Denial) -> &'static str {
    match denial {
        Denial::GamesRunning => "A game is running. Close it first, then try again.",
        Denial::NotNow => "That is not possible right now.",
        Denial::Busy => "A game is being uninstalled. Wait until it has finished.",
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
            "This account needs a sign-in method that fasteam does not support. Use the QR code."
        }
        Note::BadAnswer => "Steam sent an answer that fasteam does not understand.",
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
