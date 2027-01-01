//! Messages between `hushwisp.exe` and its two other programs, `hushwisp-ui.exe` and
//! `hushwisp-web.exe`, and names shared with the bench.
#![forbid(unsafe_code)]

pub mod brand;
mod content;
pub mod control;
mod library;
pub mod pb;
mod play;
mod secret;
mod social;
mod types;
mod update;
mod web;
mod wire;

pub use content::{
    Act, AppInfo, Downloads, Entry, Folder, Part, Reach, Run, Step, Watch, Why, CAN_INSTALL,
    CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, LIMIT_OF_STEAM,
};
pub use library::{
    art_path_ok, cover_key, rows, LibraryLoad, LoadBuilder, Row, INSTALLED, INSTALL_KNOWN,
    MINUTES_KNOWN, PARTLY, PLAYED_KNOWN, UPDATE_NEEDED,
};
pub use play::{
    split_dlc, split_goals, Cloud, DlcRow, GoalRow, GroupKind, LicencePage, LicenceRow,
    LicenceState, PlayMsg, PlayOption, PlayOrder, PlayReach, PlayWhy, RunAct, RunStep, See,
    TextState, UnsavedApp, CAN_ACCEPT, CAN_EDIT, CAN_IN_STEAM, CAN_PLAY, CAN_STOP, MAX_GROUP_APPS,
    MAX_LAUNCH_TEXT, PART_FAILED, PART_FIRST, PART_GOES_ON, PART_LAST,
};
pub use secret::Secret;
pub use social::{
    chat_load, friend_rows, pack_friend, FriendList, FriendRow, Line, LineKind, LinkState, Look,
    Mood, Notify, Own, Presence, Relation, SayWhy, Show, Shown, Social, SocialLoad, SocialReach,
    CHAT_COMPLETE, CHAT_FAILED, CHAT_OLDER, CHAT_RESET, MAY_ANNOUNCE, MAY_SAY, ROWS_FIRST,
    ROWS_LAST, ROWS_NO_LIST,
};
pub use types::{
    AuthView, ByeReason, CodeKind, CoreState, Denial, HostMsg, Kind, LibGap, Logon, Note,
    ParkReason, Snapshot, Stage, Trust, UiMsg, WAY_APP_CODE, WAY_EMAIL_CODE, WAY_EMAIL_LINK,
    WAY_PHONE,
};
pub use update::{
    Link, Pc, Release, Update, UpdateAct, UpdateChoice, UpdateState, UpdateWhy, WELCOME,
};
pub use web::{
    read_from_web, read_to_web, write_from_web, write_to_web, FromWeb, Page, ToWeb, WebState,
    WebWhy,
};
pub use wire::{read_host, read_ui, write_host, write_ui, ReadError, MAX_BODY};

/// Version of the wire format.
pub const PROTO: u16 = 7;

/// Tells two builds apart, so a host never talks to a window from another build.
pub const BUILD_ID: u64 = {
    let hash = fnv1a(FNV_OFFSET, env!("CARGO_PKG_VERSION").as_bytes());
    let hash = fnv1a(hash, b"|");
    let build = match option_env!("HUSHWISP_BUILD") {
        Some(build) => build,
        None => "local",
    };
    fnv1a(hash, build.as_bytes())
};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64. Pass the previous result as `hash` to continue over more bytes.
const fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u64).wrapping_mul(FNV_PRIME);
        i += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_published_vectors() {
        assert_eq!(fnv1a(FNV_OFFSET, b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(FNV_OFFSET, b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(FNV_OFFSET, b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn build_id_covers_version_and_build() {
        let build = option_env!("HUSHWISP_BUILD").unwrap_or("local");
        let text = format!("{}|{build}", env!("CARGO_PKG_VERSION"));
        assert_eq!(BUILD_ID, fnv1a(FNV_OFFSET, text.as_bytes()));
    }
}
