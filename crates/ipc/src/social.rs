//! Friends, chat and what hushwisp shows about its user.
//!
//! Nothing here has a `Debug`, not even the enums: all of it says something about people.

use std::io::{self, Write};

use crate::wire::{header, Fields, HOST_CHAT, HOST_FRIEND_ROWS, MAX_BODY};
use crate::{Secret, WebState, WebWhy};

/// A byte-sized enum that cannot be printed.
macro_rules! silent_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$note:meta])* $variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[repr(u8)]
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$note])* $variant = $value),+
        }

        impl $name {
            pub const fn from_u8(v: u8) -> Option<Self> {
                match v {
                    $($value => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
pub(crate) use silent_enum;

silent_enum!(
    /// What this build of the Steam core allows.
    SocialReach {
        None = 0,
        /// The friends list only.
        Read = 1,
        Full = 2,
    }
);

impl SocialReach {
    /// For the log.
    pub const fn code(self) -> &'static str {
        match self {
            SocialReach::None => "none",
            SocialReach::Read => "read",
            SocialReach::Full => "full",
        }
    }
}

silent_enum!(
    /// The state that the user has chosen.
    Presence {
        Unset = 0,
        Online = 1,
        Invisible = 2,
        Offline = 3,
    }
);

silent_enum!(
    /// The state that was announced last.
    Shown {
        Nothing = 0,
        Online = 1,
        Away = 2,
        Snooze = 3,
        Invisible = 4,
        Offline = 5,
    }
);

silent_enum!(
    /// The connection on which messages arrive.
    LinkState {
        Off = 0,
        Waiting = 1,
        Ready = 2,
        Failed = 3,
    }
);

silent_enum!(
    /// What a notice may say.
    Notify {
        Off = 0,
        /// Without a name.
        Plain = 1,
        Name = 2,
    }
);

silent_enum!(Relation {
    /// Removes the row.
    None = 0,
    Friend = 1,
    Incoming = 2,
    Outgoing = 3,
});

silent_enum!(Mood {
    Offline = 0,
    Online = 1,
    Busy = 2,
    Away = 3,
    Snooze = 4,
});

silent_enum!(LineKind {
    Text = 0,
    Invite = 1,
    Other = 2,
});

silent_enum!(
    /// What became of a text.
    SayWhy {
        Sent = 0,
        /// Not possible with this build, or with the state that the user has chosen.
        Off = 1,
        SignedOut = 2,
        NotFriend = 3,
        TooFast = 4,
        Limited = 5,
        /// It may have arrived.
        Unknown = 6,
        Failed = 7,
    }
);

// What may be sent, as bits of `Social::can`.
pub const MAY_ANNOUNCE: u8 = 1;
pub const MAY_SAY: u8 = 2;

// Flags of `HostMsg::FriendRows`.
pub const ROWS_FIRST: u8 = 1;
pub const ROWS_LAST: u8 = 2;
/// The core has no list. Only together with the other two, and without rows.
pub const ROWS_NO_LIST: u8 = 4;

// Flags of `HostMsg::Chat`.
/// Drops the lines that the window has.
pub const CHAT_RESET: u8 = 1;
/// Older lines exist. Says something only together with `CHAT_COMPLETE`.
pub const CHAT_OLDER: u8 = 2;
/// The end of the answer to a `Look` or an `Older`.
pub const CHAT_COMPLETE: u8 = 4;
pub const CHAT_FAILED: u8 = 8;
pub(crate) const ALL_CHAT: u8 = CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE | CHAT_FAILED;

const MAX_FRIENDS: u32 = 2_500;
/// Longest name and nickname.
const MAX_NAME: usize = 128;
const MAX_GAME: usize = 64;
/// A row without its three texts.
pub(crate) const FRIEND_FIXED: usize = 33;
pub(crate) const MAX_FRIEND: usize = FRIEND_FIXED + 2 * MAX_NAME + MAX_GAME;

/// `Chat` without its lines, and a line without its text.
pub(crate) const CHAT_FIXED: usize = 6;
const LINE_FIXED: usize = 13;
/// More text than this of one message does not fit into a frame.
const MAX_PART: usize = MAX_BODY - CHAT_FIXED - LINE_FIXED;
/// Above this a message is cut.
const MAX_MESSAGE: usize = 16 * 1024;
const CUT: &str = "...";

/// Everything that the window shows about this part of the host.
#[derive(Clone, Copy, PartialEq)]
pub struct Social {
    pub reach: SocialReach,
    /// `MAY_ANNOUNCE` and `MAY_SAY`.
    pub can: u8,
    pub own: Presence,
    pub shown: Shown,
    pub link: LinkState,
    pub notify: Notify,
    /// Steam has other news.
    pub news: bool,
    pub web: WebState,
    pub web_why: WebWhy,
    /// The sign-in of the web view stays on the disk.
    pub keep: bool,
}

impl Social {
    pub const START: Social = Social {
        reach: SocialReach::None,
        can: 0,
        own: Presence::Unset,
        shown: Shown::Nothing,
        link: LinkState::Off,
        notify: Notify::Plain,
        news: false,
        web: WebState::Closed,
        web_why: WebWhy::None,
        keep: false,
    };

    pub(crate) fn to_bytes(self) -> [u8; 10] {
        [
            self.reach as u8,
            self.can,
            self.own as u8,
            self.shown as u8,
            self.link as u8,
            self.notify as u8,
            self.news as u8,
            self.web as u8,
            self.web_why as u8,
            self.keep as u8,
        ]
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        Some(Social {
            reach: SocialReach::from_u8(f.u8()?)?,
            can: f.bits(MAY_ANNOUNCE | MAY_SAY)?,
            own: Presence::from_u8(f.u8()?)?,
            shown: Shown::from_u8(f.u8()?)?,
            link: LinkState::from_u8(f.u8()?)?,
            notify: Notify::from_u8(f.u8()?)?,
            news: f.bool()?,
            web: WebState::from_u8(f.u8()?)?,
            web_why: WebWhy::from_u8(f.u8()?)?,
            keep: f.bool()?,
        })
    }
}

/// A friend, or somebody with an open request.
#[derive(Clone, Copy, PartialEq)]
pub struct FriendRow<'a> {
    /// The account id. Never 0.
    pub id: u32,
    pub relation: Relation,
    pub mood: Mood,
    /// 0 if the friend plays nothing that is known.
    pub app: u32,
    /// Zeros if there is no picture.
    pub avatar: [u8; 20],
    pub name: &'a str,
    pub nick: &'a str,
    pub game: &'a str,
}

/// One line of a chat.
#[derive(PartialEq)]
pub struct Line {
    /// Unix seconds.
    pub time: u32,
    /// Tells lines of the same second apart.
    pub ordinal: u32,
    pub from_me: bool,
    pub kind: LineKind,
    /// The next line belongs to the same message.
    pub goes_on: bool,
    pub text: Secret,
}

/// What the window has to open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Show {
    Friends,
    Chat(u32),
    /// The page of an app.
    Game(u32),
    Downloads,
    Games,
}

impl Show {
    pub(crate) fn parts(self) -> (u8, u32) {
        match self {
            Show::Friends => (1, 0),
            Show::Chat(friend) => (2, friend),
            Show::Game(app) => (3, app),
            Show::Downloads => (4, 0),
            Show::Games => (5, 0),
        }
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        match (f.u8()?, f.u32()?) {
            (1, 0) => Some(Show::Friends),
            (2, friend @ 1..) => Some(Show::Chat(friend)),
            (3, app) => Some(Show::Game(app)),
            (4, 0) => Some(Show::Downloads),
            (5, 0) => Some(Show::Games),
            _ => None,
        }
    }
}

/// Which page about friends the window shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Nothing,
    Friends,
    Chat(u32),
}

impl Look {
    pub(crate) fn parts(self) -> (u8, u32) {
        match self {
            Look::Nothing => (0, 0),
            Look::Friends => (1, 0),
            Look::Chat(friend) => (2, friend),
        }
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        match (f.u8()?, f.u32()?) {
            (0, 0) => Some(Look::Nothing),
            (1, 0) => Some(Look::Friends),
            (2, friend @ 1..) => Some(Look::Chat(friend)),
            _ => None,
        }
    }
}

/// A choice of the user.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// Not `Unset`.
    State(Presence),
    Notices(Notify),
    KeepWeb(bool),
}

impl Own {
    pub(crate) fn to_bytes(self) -> [u8; 2] {
        match self {
            Own::State(state) => [1, state as u8],
            Own::Notices(notify) => [2, notify as u8],
            Own::KeepWeb(keep) => [3, keep as u8],
        }
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        match f.u8()? {
            1 => Presence::from_u8(f.u8()?)
                .filter(|&state| state != Presence::Unset)
                .map(Own::State),
            2 => Notify::from_u8(f.u8()?).map(Own::Notices),
            3 => f.bool().map(Own::KeepWeb),
            _ => None,
        }
    }
}

// ---- rows ----

/// The part of a text that the window accepts: up to `max` bytes, whole characters, no NUL.
fn fitting(text: &str, max: usize) -> &str {
    let text = &text[..text.floor_char_boundary(max)];
    text.split('\0').next().unwrap_or_default()
}

/// The body of `HostMsg::Friend`. Cuts texts that are too long.
pub fn pack_friend(row: &FriendRow) -> Secret {
    let name = fitting(row.name, MAX_NAME);
    let nick = fitting(row.nick, MAX_NAME);
    let game = fitting(row.game, MAX_GAME);
    let mut out = Secret::with_capacity(MAX_FRIEND);
    out.push(&row.id.to_le_bytes());
    out.push(&[row.relation as u8, row.mood as u8]);
    out.push(&row.app.to_le_bytes());
    out.push(&row.avatar);
    out.push(&[name.len() as u8, nick.len() as u8, game.len() as u8]);
    for text in [name, nick, game] {
        out.push(text.as_bytes());
    }
    out
}

/// The rows of a `FriendRows` or a `Friend`. `None` if one is malformed: all are checked before
/// the first one is returned.
pub fn friend_rows(body: &[u8]) -> Option<impl Iterator<Item = FriendRow<'_>>> {
    let mut check = Fields(body);
    while !check.0.is_empty() {
        next_friend(&mut check)?;
    }
    let mut rest = Fields(body);
    Some(std::iter::from_fn(move || next_friend(&mut rest)))
}

fn next_friend<'a>(f: &mut Fields<'a>) -> Option<FriendRow<'a>> {
    let id = f.friend()?;
    let relation = Relation::from_u8(f.u8()?)?;
    let mood = Mood::from_u8(f.u8()?)?;
    let app = f.u32()?;
    let avatar = f.array()?;
    let [name, nick, game] = f.array()?.map(|len: u8| usize::from(len));
    if name > MAX_NAME || nick > MAX_NAME || game > MAX_GAME {
        return None;
    }
    Some(FriendRow {
        id,
        relation,
        mood,
        app,
        avatar,
        name: f.plain_text(name)?,
        nick: f.plain_text(nick)?,
        game: f.plain_text(game)?,
    })
}

/// Ready-made frames that belong together: a whole friends list, or lines of one chat.
pub struct SocialLoad(Secret);

impl SocialLoad {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(self.0.as_bytes())?;
        w.flush()
    }
}

/// Packs a whole friends list into frames.
pub struct FriendList {
    frames: Secret,
    /// Rows that are not in a frame yet.
    open: Secret,
    count: u32,
}

impl Default for FriendList {
    fn default() -> Self {
        Self::new()
    }
}

impl FriendList {
    pub fn new() -> Self {
        FriendList {
            frames: Secret::with_capacity(0),
            open: Secret::with_capacity(MAX_BODY),
            count: 0,
        }
    }

    /// False if the row was not taken: above 2,500 rows, or an id of 0.
    pub fn push(&mut self, row: &FriendRow) -> bool {
        if self.count == MAX_FRIENDS || row.id == 0 {
            return false;
        }
        let row = pack_friend(row);
        if 1 + self.open.as_bytes().len() + row.as_bytes().len() > MAX_BODY {
            self.close(0);
        }
        self.open.push(row.as_bytes());
        self.count += 1;
        true
    }

    /// Makes a frame of the open rows.
    fn close(&mut self, last: u8) {
        let first = match self.frames.as_bytes() {
            [] => ROWS_FIRST,
            _ => 0,
        };
        let rows = std::mem::replace(&mut self.open, Secret::with_capacity(MAX_BODY));
        let rows = rows.as_bytes();
        self.frames.push(&header(HOST_FRIEND_ROWS, 1 + rows.len()));
        self.frames.push(&[first | last]);
        self.frames.push(rows);
    }

    pub fn finish(mut self) -> SocialLoad {
        self.close(ROWS_LAST);
        SocialLoad(self.frames)
    }

    /// Says that the core has no list. An empty list would say that the user has no friends.
    pub fn missing() -> SocialLoad {
        let mut list = Self::new();
        list.close(ROWS_LAST | ROWS_NO_LIST);
        SocialLoad(list.frames)
    }
}

// ---- lines ----

pub(crate) fn line_head(line: &Line, goes_on: bool, len: usize) -> Option<[u8; LINE_FIXED]> {
    let mut head = [0; LINE_FIXED];
    head[..4].copy_from_slice(&line.time.to_le_bytes());
    head[4..8].copy_from_slice(&line.ordinal.to_le_bytes());
    head[8..11].copy_from_slice(&[line.from_me as u8, line.kind as u8, goes_on as u8]);
    head[11..].copy_from_slice(&u16::try_from(len).ok()?.to_le_bytes());
    Some(head)
}

pub(crate) fn next_line(f: &mut Fields) -> Option<Line> {
    Some(Line {
        time: f.u32()?,
        ordinal: f.u32()?,
        from_me: f.bool()?,
        kind: LineKind::from_u8(f.u8()?)?,
        goes_on: f.bool()?,
        text: {
            let len = f.u16()?.into();
            Secret::from_vec(f.plain_text(len)?.as_bytes().to_vec())
        },
    })
}

/// Packs lines of any number and length into frames. `CHAT_RESET` goes into the first frame, the
/// other flags into the last one.
///
/// A long message becomes several lines. `None` for what the window would refuse: the friend 0, an
/// unknown flag, a text that is not UTF-8 or holds a NUL.
pub fn chat_load(friend: u32, flags: u8, lines: &[Line]) -> Option<SocialLoad> {
    if friend == 0 || flags & !ALL_CHAT != 0 {
        return None;
    }
    let mut chat = ChatFrames {
        friend,
        flags: flags & CHAT_RESET,
        frames: Secret::with_capacity(0),
        open: Secret::with_capacity(MAX_BODY),
        count: 0,
    };
    for line in lines {
        let text = str::from_utf8(line.text.as_bytes()).ok()?;
        if text.contains('\0') {
            return None;
        }
        if text.len() <= MAX_MESSAGE {
            chat.message(line, text)?;
        } else {
            let mut short = Secret::with_capacity(MAX_MESSAGE);
            let end = text.floor_char_boundary(MAX_MESSAGE - CUT.len());
            short.push(&text.as_bytes()[..end]);
            short.push(CUT.as_bytes());
            chat.message(line, str::from_utf8(short.as_bytes()).ok()?)?;
        }
    }
    chat.flags |= flags & !CHAT_RESET;
    chat.close();
    Some(SocialLoad(chat.frames))
}

struct ChatFrames {
    friend: u32,
    /// Of the open frame.
    flags: u8,
    frames: Secret,
    /// Lines that are not in a frame yet, and their number.
    open: Secret,
    count: u8,
}

impl ChatFrames {
    fn message(&mut self, line: &Line, mut rest: &str) -> Option<()> {
        loop {
            let (part, tail) = rest.split_at(rest.floor_char_boundary(MAX_PART));
            let more = !tail.is_empty();
            let head = line_head(line, line.goes_on || more, part.len())?;
            let size = CHAT_FIXED + self.open.as_bytes().len() + head.len() + part.len();
            if size > MAX_BODY || self.count == u8::MAX {
                self.close();
            }
            self.open.push(&head);
            self.open.push(part.as_bytes());
            self.count += 1;
            if !more {
                return Some(());
            }
            rest = tail;
        }
    }

    fn close(&mut self) {
        let lines = std::mem::replace(&mut self.open, Secret::with_capacity(MAX_BODY));
        let lines = lines.as_bytes();
        self.frames
            .push(&header(HOST_CHAT, CHAT_FIXED + lines.len()));
        self.frames.push(&self.friend.to_le_bytes());
        self.frames.push(&[self.flags, self.count]);
        self.frames.push(lines);
        (self.flags, self.count) = (0, 0);
    }
}
