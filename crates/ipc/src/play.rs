//! Starting games and the page of a game (docs/phase5/SPEC.md, section 11).
//!
//! These messages are not a part of `HostMsg` and `UiMsg` yet, and their kinds are free there. Until
//! then `tests/play.rs` is the only one that reads this file.
//!
//! Nothing here prints an id or a text: all of it says which games somebody has.

use std::fmt;
use std::io::{self, Read, Write};
use std::ops::RangeInclusive;

use crate::social::silent_enum;
use crate::wire::{read_message, write_message, Fields, Frame, MAX_BODY};
use crate::{ReadError, Secret};

silent_enum!(
    /// What this build of the Steam core allows.
    PlayReach {
        None = 0,
        Full = 1,
    }
);

silent_enum!(
    /// Where the newest saves are. Only shown, no decision uses it.
    Cloud {
        Unknown = 0,
        /// This game has none.
        None = 1,
        Off = 2,
        Same = 3,
        Here = 4,
        There = 5,
        Conflict = 6,
        Busy = 7,
    }
);

silent_enum!(RunStep {
    Idle = 0,
    Preparing = 1,
    Cloud = 2,
    Starting = 3,
    Running = 4,
    Saving = 5,
    Ended = 6,
    Unsaved = 7,
});

silent_enum!(
    /// Why a game was not started, or its save is not in the cloud.
    PlayWhy {
        None = 0,
        Gate = 1,
        SignedOut = 2,
        GameRuns = 3,
        Busy = 4,
        Update = 5,
        NotInstalled = 6,
        AntiCheat = 7,
        Online = 8,
        Kind = 9,
        Licence = 10,
        Option = 11,
        CloudUnknown = 12,
        Conflict = 13,
        OtherDevice = 14,
        CloudFailed = 15,
        Folder = 16,
        Script = 17,
        Prepare = 18,
        OtherSession = 19,
        NotStarted = 20,
        /// With a number of Valve's error list.
        Steam = 21,
        Blocked = 22,
        Cancelled = 23,
        Disk = 24,
        Offline = 25,
        Foreign = 26,
        Crashed = 27,
        Always = 28,
        Account = 29,
        Unsupported = 30,
        Failed = 31,
    }
);

silent_enum!(RunAct {
    Stop = 1,
    Cancel = 2,
    InSteam = 3,
    SaveAgain = 4,
    DoneInSteam = 5,
    AlwaysOn = 6,
    AlwaysOff = 7,
    OpenFolder = 8,
});

silent_enum!(TextState {
    Unknown = 0,
    Known = 1,
    /// Too long or too strange to be changed here. The text may be cut off.
    OnlyShown = 2,
});

silent_enum!(LicenceState {
    Open = 0,
    Accepted = 1,
    /// It can only be accepted in Steam.
    InSteam = 2,
    /// Its page is open in the web window.
    PageOpen = 3,
});

silent_enum!(GroupKind {
    Favourites = 0,
    Hidden = 1,
    Collection = 2,
    /// Only Steam can work out its games.
    Dynamic = 3,
});

silent_enum!(See {
    Goals = 1,
    Dlc = 2,
    Groups = 3,
});

// Bits of `PlayMsg::Play::can`.
pub const CAN_PLAY: u8 = 1;
pub const CAN_IN_STEAM: u8 = 2;
pub const CAN_STOP: u8 = 4;
pub const CAN_ACCEPT: u8 = 8;
pub const CAN_EDIT: u8 = 16;
const ALL_CAN_PLAY: u8 = 31;

// Flags of `Run`.
const RUN_FOREIGN: u8 = 1;
const RUN_STAYS: u8 = 2;

// Flags of `Goals`, `Extras` and `Groups`.
pub const PART_FIRST: u8 = 1;
pub const PART_LAST: u8 = 2;
pub const PART_FAILED: u8 = 4;
/// Goes on with the group of the last frame. Only for `Groups`.
pub const PART_GOES_ON: u8 = 8;
const ALL_PART: u8 = PART_FIRST | PART_LAST | PART_FAILED;

const MAX_OPTIONS: usize = 16;
const MAX_OPTION_TEXT: usize = 64;
/// 32 games, and one line that says that the list was damaged.
const MAX_UNSAVED: usize = 33;
pub const MAX_LAUNCH_TEXT: usize = 1024;
const MAX_LICENCES: usize = 10;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 128;
const MAX_GOAL_TEXT: usize = 255;
/// Apps in one frame of a group.
pub const MAX_GROUP_APPS: usize = 900;

/// One way to start a game.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayOption {
    pub number: u32,
    pub text: String,
}

/// A save that is not in the cloud.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UnsavedApp {
    /// 0 only with `PlayWhy::Disk`: the list itself was damaged.
    pub app: u32,
    pub why: PlayWhy,
    /// fasteam can try it again.
    pub again: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct LicenceRow {
    /// Empty if it has a form that we do not know. Then it is `InSteam`.
    pub id: String,
    pub version: i32,
    pub state: LicenceState,
}

/// An achievement.
#[derive(Clone, PartialEq, Eq)]
pub struct GoalRow {
    pub achieved: bool,
    /// If it is not achieved either, name and text are empty.
    pub hidden: bool,
    /// Unix seconds, or 0.
    pub time: u32,
    pub name: String,
    pub text: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DlcRow {
    pub id: u32,
    pub installed: bool,
    pub name: String,
}

/// Host to window.
#[derive(PartialEq)]
pub enum PlayMsg {
    Play {
        app: u32,
        /// `CAN_PLAY` and the others.
        can: u8,
        why: PlayWhy,
        cloud: Cloud,
        /// The user wants to start it in Steam.
        always: bool,
        options: Vec<PlayOption>,
    },
    Run {
        app: u32,
        step: RunStep,
        why: PlayWhy,
        code: u8,
        /// fasteam has not started it.
        foreign: bool,
        /// Nothing of its saves comes from the cloud or goes there in this step.
        stays: bool,
    },
    /// Always the complete list.
    Unsaved(Vec<UnsavedApp>),
    LaunchText {
        app: u32,
        state: TextState,
        text: Secret,
    },
    Licences {
        app: u32,
        licences: Vec<LicenceRow>,
    },
    Goals {
        app: u32,
        flags: u8,
        goals: Vec<GoalRow>,
    },
    Extras {
        app: u32,
        flags: u8,
        dlc: Vec<DlcRow>,
    },
    Groups {
        flags: u8,
        kind: GroupKind,
        name: String,
        apps: Vec<u32>,
    },
    Answer {
        request: u32,
        app: u32,
        why: PlayWhy,
        code: u8,
    },
    /// Directly after a `Run` or `Unsaved` that names a conflict. Both are Unix seconds.
    Clash {
        app: u32,
        here: u32,
        cloud: u32,
    },
}

/// Window to host.
#[derive(PartialEq)]
pub enum PlayOrder {
    Start {
        request: u32,
        app: u32,
        option: u32,
    },
    Act {
        request: u32,
        /// 0 only for `DoneInSteam`.
        app: u32,
        what: RunAct,
    },
    SetText {
        request: u32,
        app: u32,
        text: Secret,
    },
    Accept {
        request: u32,
        app: u32,
        version: i32,
        id: String,
    },
    ReadLicence {
        app: u32,
        id: String,
    },
    /// The app is 0 for `See::Groups`.
    See {
        what: See,
        app: u32,
    },
}

/// Host to web program: open the page of this licence.
#[derive(PartialEq)]
pub struct LicencePage {
    pub app: u32,
    pub id: String,
}

/// The variant name only, as for the other messages.
impl fmt::Debug for PlayMsg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PlayMsg::Play { .. } => "Play",
            PlayMsg::Run { .. } => "Run",
            PlayMsg::Unsaved(_) => "Unsaved",
            PlayMsg::LaunchText { .. } => "LaunchText",
            PlayMsg::Licences { .. } => "Licences",
            PlayMsg::Goals { .. } => "Goals",
            PlayMsg::Extras { .. } => "Extras",
            PlayMsg::Groups { .. } => "Groups",
            PlayMsg::Answer { .. } => "Answer",
            PlayMsg::Clash { .. } => "Clash",
        })
    }
}

impl fmt::Debug for PlayOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PlayOrder::Start { .. } => "Start",
            PlayOrder::Act { .. } => "Act",
            PlayOrder::SetText { .. } => "SetText",
            PlayOrder::Accept { .. } => "Accept",
            PlayOrder::ReadLicence { .. } => "ReadLicence",
            PlayOrder::See { .. } => "See",
        })
    }
}

impl fmt::Debug for LicencePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LicencePage")
    }
}

const HOST_PLAY: u8 = 0x17;
const HOST_RUN: u8 = 0x18;
const HOST_UNSAVED: u8 = 0x19;
const HOST_LAUNCH_TEXT: u8 = 0x1A;
const HOST_LICENCES: u8 = 0x1B;
const HOST_GOALS: u8 = 0x1C;
const HOST_EXTRAS: u8 = 0x1D;
const HOST_GROUPS: u8 = 0x1E;
const HOST_ANSWER: u8 = 0x1F;
const HOST_CLASH: u8 = 0x20;
const UI_START: u8 = 0x93;
const UI_RUN_ACT: u8 = 0x94;
const UI_SET_TEXT: u8 = 0x95;
const UI_ACCEPT: u8 = 0x96;
const UI_READ_LICENCE: u8 = 0x97;
const UI_SEE: u8 = 0x98;
const TO_WEB_LICENCE: u8 = 0x05;

/// `InvalidInput` for a message that breaks a limit of the format. Nothing is written then.
pub fn write_play<W: Write>(w: &mut W, m: &PlayMsg) -> io::Result<()> {
    write_message(w, |f| encode_play(f, m), play_body_len, decode_play)
}

/// As `write_play`.
pub fn write_order<W: Write>(w: &mut W, m: &PlayOrder) -> io::Result<()> {
    write_message(w, |f| encode_order(f, m), order_body_len, decode_order)
}

/// As `write_play`.
pub fn write_licence_page<W: Write>(w: &mut W, m: &LicencePage) -> io::Result<()> {
    write_message(w, |f| encode_page(f, m), page_body_len, decode_page)
}

/// `Ok(None)` only on EOF at a frame boundary.
pub fn read_play<R: Read>(r: &mut R) -> Result<Option<PlayMsg>, ReadError> {
    read_message(r, play_body_len, decode_play)
}

/// As `read_play`.
pub fn read_order<R: Read>(r: &mut R) -> Result<Option<PlayOrder>, ReadError> {
    read_message(r, order_body_len, decode_order)
}

/// As `read_play`.
pub fn read_licence_page<R: Read>(r: &mut R) -> Result<Option<LicencePage>, ReadError> {
    read_message(r, page_body_len, decode_page)
}

/// Splits rows so that each part fits into one frame. Never empty: an empty list is one frame, too.
fn split<T>(rows: Vec<T>, size: fn(&T) -> usize) -> Vec<Vec<T>> {
    // App, flags and count.
    const FIXED: usize = 6;
    let mut parts = vec![Vec::new()];
    let mut used = FIXED;
    for row in rows {
        let more = size(&row);
        let last = parts.last_mut().filter(|part| part.len() < 255);
        match last.filter(|_| used + more <= MAX_BODY) {
            Some(part) => part.push(row),
            None => {
                parts.push(vec![row]);
                used = FIXED;
            }
        }
        used += more;
    }
    parts
}

pub fn split_goals(goals: Vec<GoalRow>) -> Vec<Vec<GoalRow>> {
    split(goals, |goal| 7 + goal.name.len() + goal.text.len())
}

pub fn split_dlc(dlc: Vec<DlcRow>) -> Vec<Vec<DlcRow>> {
    split(dlc, |dlc| 6 + dlc.name.len())
}

// The lengths, encoders and decoders are what wire.rs and web.rs will call for these kinds.

pub(crate) fn play_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        HOST_PLAY => Some(9..=9 + MAX_OPTIONS * (5 + MAX_OPTION_TEXT)),
        HOST_RUN => Some(8..=8),
        HOST_UNSAVED => Some(1..=1 + MAX_UNSAVED * 6),
        HOST_LAUNCH_TEXT => Some(7..=7 + MAX_LAUNCH_TEXT),
        HOST_LICENCES => Some(5..=5 + MAX_LICENCES * (6 + MAX_ID)),
        HOST_GOALS | HOST_EXTRAS => Some(6..=MAX_BODY),
        HOST_GROUPS => Some(5..=5 + MAX_NAME + 4 * MAX_GROUP_APPS),
        HOST_ANSWER => Some(10..=10),
        HOST_CLASH => Some(12..=12),
        _ => None,
    }
}

pub(crate) fn order_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        UI_START => Some(12..=12),
        UI_RUN_ACT => Some(9..=9),
        UI_SET_TEXT => Some(10..=10 + MAX_LAUNCH_TEXT),
        UI_ACCEPT => Some(14..=13 + MAX_ID),
        UI_READ_LICENCE => Some(6..=5 + MAX_ID),
        UI_SEE => Some(5..=5),
        _ => None,
    }
}

pub(crate) fn page_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    (kind == TO_WEB_LICENCE).then_some(6..=5 + MAX_ID)
}

fn put_u32(f: &mut Frame, n: u32) -> Option<()> {
    f.put(&n.to_le_bytes())
}

fn put_count(f: &mut Frame, count: usize) -> Option<()> {
    f.put(&[u8::try_from(count).ok()?])
}

fn put_text8(f: &mut Frame, text: &str) -> Option<()> {
    put_count(f, text.len())?;
    f.put(text.as_bytes())
}

fn put_text16(f: &mut Frame, text: &Secret) -> Option<()> {
    let text = text.as_bytes();
    f.put(&u16::try_from(text.len()).ok()?.to_le_bytes())?;
    f.put(text)
}

pub(crate) fn encode_play(f: &mut Frame, m: &PlayMsg) -> Option<()> {
    match m {
        PlayMsg::Play {
            app,
            can,
            why,
            cloud,
            always,
            options,
        } => {
            f.kind(HOST_PLAY);
            put_u32(f, *app)?;
            f.put(&[*can, *why as u8, *cloud as u8, *always as u8])?;
            put_count(f, options.len())?;
            options.iter().try_for_each(|option| {
                put_u32(f, option.number)?;
                put_text8(f, &option.text)
            })
        }
        PlayMsg::Run {
            app,
            step,
            why,
            code,
            foreign,
            stays,
        } => {
            f.kind(HOST_RUN);
            put_u32(f, *app)?;
            let flags = (*foreign as u8 * RUN_FOREIGN) | (*stays as u8 * RUN_STAYS);
            f.put(&[*step as u8, *why as u8, *code, flags])
        }
        PlayMsg::Unsaved(apps) => {
            f.kind(HOST_UNSAVED);
            put_count(f, apps.len())?;
            apps.iter().try_for_each(|unsaved| {
                put_u32(f, unsaved.app)?;
                f.put(&[unsaved.why as u8, unsaved.again as u8])
            })
        }
        PlayMsg::LaunchText { app, state, text } => {
            f.kind(HOST_LAUNCH_TEXT);
            put_u32(f, *app)?;
            f.put(&[*state as u8])?;
            put_text16(f, text)
        }
        PlayMsg::Licences { app, licences } => {
            f.kind(HOST_LICENCES);
            put_u32(f, *app)?;
            put_count(f, licences.len())?;
            licences.iter().try_for_each(|licence| {
                put_text8(f, &licence.id)?;
                f.put(&licence.version.to_le_bytes())?;
                f.put(&[licence.state as u8])
            })
        }
        PlayMsg::Goals { app, flags, goals } => {
            f.kind(HOST_GOALS);
            put_u32(f, *app)?;
            f.put(&[*flags])?;
            put_count(f, goals.len())?;
            goals.iter().try_for_each(|goal| {
                f.put(&[goal.achieved as u8 | (goal.hidden as u8) << 1])?;
                put_u32(f, goal.time)?;
                put_text8(f, &goal.name)?;
                put_text8(f, &goal.text)
            })
        }
        PlayMsg::Extras { app, flags, dlc } => {
            f.kind(HOST_EXTRAS);
            put_u32(f, *app)?;
            f.put(&[*flags])?;
            put_count(f, dlc.len())?;
            dlc.iter().try_for_each(|dlc| {
                put_u32(f, dlc.id)?;
                f.put(&[dlc.installed as u8])?;
                put_text8(f, &dlc.name)
            })
        }
        PlayMsg::Groups {
            flags,
            kind,
            name,
            apps,
        } => {
            f.kind(HOST_GROUPS);
            f.put(&[*flags, *kind as u8])?;
            put_text8(f, name)?;
            f.put(&u16::try_from(apps.len()).ok()?.to_le_bytes())?;
            apps.iter().try_for_each(|app| put_u32(f, *app))
        }
        PlayMsg::Answer {
            request,
            app,
            why,
            code,
        } => {
            f.kind(HOST_ANSWER);
            put_u32(f, *request)?;
            put_u32(f, *app)?;
            f.put(&[*why as u8, *code])
        }
        PlayMsg::Clash { app, here, cloud } => {
            f.kind(HOST_CLASH);
            put_u32(f, *app)?;
            put_u32(f, *here)?;
            put_u32(f, *cloud)
        }
    }
}

pub(crate) fn encode_order(f: &mut Frame, m: &PlayOrder) -> Option<()> {
    match m {
        PlayOrder::Start {
            request,
            app,
            option,
        } => {
            f.kind(UI_START);
            put_u32(f, *request)?;
            put_u32(f, *app)?;
            put_u32(f, *option)
        }
        PlayOrder::Act { request, app, what } => {
            f.kind(UI_RUN_ACT);
            put_u32(f, *request)?;
            put_u32(f, *app)?;
            f.put(&[*what as u8])
        }
        PlayOrder::SetText { request, app, text } => {
            f.kind(UI_SET_TEXT);
            put_u32(f, *request)?;
            put_u32(f, *app)?;
            put_text16(f, text)
        }
        PlayOrder::Accept {
            request,
            app,
            version,
            id,
        } => {
            f.kind(UI_ACCEPT);
            put_u32(f, *request)?;
            put_u32(f, *app)?;
            f.put(&version.to_le_bytes())?;
            put_text8(f, id)
        }
        PlayOrder::ReadLicence { app, id } => {
            f.kind(UI_READ_LICENCE);
            put_u32(f, *app)?;
            put_text8(f, id)
        }
        PlayOrder::See { what, app } => {
            f.kind(UI_SEE);
            f.put_pair((*what as u8, *app))
        }
    }
}

pub(crate) fn encode_page(f: &mut Frame, m: &LicencePage) -> Option<()> {
    f.kind(TO_WEB_LICENCE);
    put_u32(f, m.app)?;
    put_text8(f, &m.id)
}

fn app(f: &mut Fields) -> Option<u32> {
    f.u32().filter(|&app| app != 0)
}

fn version(f: &mut Fields) -> Option<i32> {
    f.array().map(i32::from_le_bytes)
}

fn text8(f: &mut Fields, max: usize) -> Option<String> {
    let len = usize::from(f.u8()?);
    let text = (len <= max).then(|| f.plain_text(len))??;
    Some(text.to_owned())
}

fn text16(f: &mut Fields) -> Option<Secret> {
    let len = usize::from(f.u16()?);
    let text = (len <= MAX_LAUNCH_TEXT).then(|| f.plain_text(len))??;
    Some(Secret::from_vec(text.as_bytes().to_vec()))
}

/// It becomes a part of an address and of a key in Steam's settings.
fn licence_id(f: &mut Fields) -> Option<String> {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    text8(f, MAX_ID).filter(|id| id.bytes().all(good))
}

fn some_licence_id(f: &mut Fields) -> Option<String> {
    licence_id(f).filter(|id| !id.is_empty())
}

fn list<T>(f: &mut Fields, max: usize, item: impl Fn(&mut Fields) -> Option<T>) -> Option<Vec<T>> {
    let count = usize::from(f.u8()?);
    (count <= max).then(|| (0..count).map(|_| item(f)).collect())?
}

pub(crate) fn decode_play(kind: u8, body: &[u8]) -> Option<PlayMsg> {
    let mut f = Fields(body);
    let f = &mut f;
    let msg = match kind {
        HOST_PLAY => PlayMsg::Play {
            app: app(f)?,
            can: f.bits(ALL_CAN_PLAY)?,
            why: PlayWhy::from_u8(f.u8()?)?,
            cloud: Cloud::from_u8(f.u8()?)?,
            always: f.bool()?,
            options: list(f, MAX_OPTIONS, |f| {
                Some(PlayOption {
                    number: f.u32()?,
                    text: text8(f, MAX_OPTION_TEXT)?,
                })
            })?,
        },
        HOST_RUN => {
            let app = f.u32()?;
            let step = RunStep::from_u8(f.u8()?)?;
            let (why, code) = (PlayWhy::from_u8(f.u8()?)?, f.u8()?);
            let flags = f.bits(RUN_FOREIGN | RUN_STAYS)?;
            PlayMsg::Run {
                app,
                step,
                why,
                code,
                foreign: flags & RUN_FOREIGN != 0,
                stays: flags & RUN_STAYS != 0,
            }
        }
        HOST_UNSAVED => PlayMsg::Unsaved(list(f, MAX_UNSAVED, |f| {
            let (app, why) = (f.u32()?, PlayWhy::from_u8(f.u8()?)?);
            let again = f.bool()?;
            let good = app != 0 || why == PlayWhy::Disk && !again;
            good.then_some(UnsavedApp { app, why, again })
        })?),
        HOST_LAUNCH_TEXT => {
            let (app, state) = (app(f)?, TextState::from_u8(f.u8()?)?);
            let text = text16(f)?;
            if state == TextState::Unknown && !text.as_bytes().is_empty() {
                return None;
            }
            PlayMsg::LaunchText { app, state, text }
        }
        HOST_LICENCES => PlayMsg::Licences {
            app: app(f)?,
            licences: list(f, MAX_LICENCES, |f| {
                let (id, version) = (licence_id(f)?, version(f)?);
                let state = LicenceState::from_u8(f.u8()?)?;
                let good = !id.is_empty() || state == LicenceState::InSteam;
                good.then_some(LicenceRow { id, version, state })
            })?,
        },
        HOST_GOALS => PlayMsg::Goals {
            app: app(f)?,
            flags: f.bits(ALL_PART)?,
            goals: list(f, u8::MAX.into(), |f| {
                let bits = f.bits(3)?;
                let goal = GoalRow {
                    achieved: bits & 1 != 0,
                    hidden: bits & 2 != 0,
                    time: f.u32()?,
                    name: text8(f, MAX_NAME)?,
                    text: text8(f, MAX_GOAL_TEXT)?,
                };
                // The user does not want to know yet.
                let secret = goal.hidden && !goal.achieved;
                let silent = goal.name.is_empty() && goal.text.is_empty();
                (!secret || silent).then_some(goal)
            })?,
        },
        HOST_EXTRAS => PlayMsg::Extras {
            app: app(f)?,
            flags: f.bits(ALL_PART)?,
            dlc: list(f, u8::MAX.into(), |f| {
                Some(DlcRow {
                    id: app(f)?,
                    installed: f.bool()?,
                    name: text8(f, MAX_NAME)?,
                })
            })?,
        },
        HOST_GROUPS => PlayMsg::Groups {
            flags: f.bits(ALL_PART | PART_GOES_ON)?,
            kind: GroupKind::from_u8(f.u8()?)?,
            name: text8(f, MAX_NAME)?,
            apps: {
                let count = usize::from(f.u16()?);
                let apps = || (0..count).map(|_| app(f)).collect::<Option<_>>();
                (count <= MAX_GROUP_APPS).then(apps)??
            },
        },
        HOST_ANSWER => PlayMsg::Answer {
            request: f.u32()?,
            app: f.u32()?,
            why: PlayWhy::from_u8(f.u8()?)?,
            code: f.u8()?,
        },
        HOST_CLASH => PlayMsg::Clash {
            app: app(f)?,
            here: f.u32()?,
            cloud: f.u32()?,
        },
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}

pub(crate) fn decode_order(kind: u8, body: &[u8]) -> Option<PlayOrder> {
    let mut f = Fields(body);
    let f = &mut f;
    let msg = match kind {
        UI_START => PlayOrder::Start {
            request: f.u32()?,
            app: app(f)?,
            option: f.u32()?,
        },
        UI_RUN_ACT => {
            let (request, app) = (f.u32()?, f.u32()?);
            let what = RunAct::from_u8(f.u8()?)?;
            (app != 0 || what == RunAct::DoneInSteam).then_some(PlayOrder::Act {
                request,
                app,
                what,
            })?
        }
        UI_SET_TEXT => PlayOrder::SetText {
            request: f.u32()?,
            app: app(f)?,
            text: text16(f)?,
        },
        UI_ACCEPT => PlayOrder::Accept {
            request: f.u32()?,
            app: app(f)?,
            version: version(f)?,
            id: some_licence_id(f)?,
        },
        UI_READ_LICENCE => PlayOrder::ReadLicence {
            app: app(f)?,
            id: some_licence_id(f)?,
        },
        UI_SEE => {
            let (what, app) = (See::from_u8(f.u8()?)?, f.u32()?);
            ((app == 0) == (what == See::Groups)).then_some(PlayOrder::See { what, app })?
        }
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}

pub(crate) fn decode_page(_: u8, body: &[u8]) -> Option<LicencePage> {
    let mut f = Fields(body);
    let page = LicencePage {
        app: app(&mut f)?,
        id: some_licence_id(&mut f)?,
    };
    f.0.is_empty().then_some(page)
}
