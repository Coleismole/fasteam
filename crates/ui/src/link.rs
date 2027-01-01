//! The two pipes to the host.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::AsHandle;

use hushwisp_ipc::{
    friend_rows, read_host, rows, write_ui, AppInfo, AuthView, Denial, Downloads, Folder, HostMsg,
    LibGap, Line, Pc, PlayMsg, ReadError, SayWhy, Show, Snapshot, Social, UiMsg, Update, Why,
    BUILD_ID, PROTO, ROWS_FIRST, ROWS_LAST, ROWS_NO_LIST,
};
use hushwisp_log::{log, Code};

use crate::friends::{sorted, Friend};
use crate::library::{Table, TableBuilder};

/// Limits of the host for one library.
const MAX_ROWS: usize = 20_000;
const MAX_LOAD: usize = 4 * 1024 * 1024;
/// Limit of the host for one friends list.
const MAX_FRIENDS: usize = 2_500;

/// What the reader thread tells the UI thread.
pub enum Event {
    /// `same`: the host is from the same build.
    Hello {
        mock: bool,
        same: bool,
    },
    State(Snapshot),
    Auth(AuthView),
    Library(Box<Table>),
    Gap(LibGap),
    Downloads(Downloads),
    Folders(Vec<Folder>),
    App(AppInfo),
    RowState {
        id: u32,
        flags: u8,
    },
    /// The answer to one `Change`.
    Done {
        request: u32,
        why: Why,
        code: u8,
    },
    Social(Social),
    /// `None`: the core has no list.
    Friends(Option<Vec<Friend>>),
    Friend(Friend),
    Unread(Vec<(u32, u16)>),
    Chat {
        friend: u32,
        flags: u8,
        lines: Vec<Line>,
    },
    /// The answer to one `Say`.
    Said {
        request: u32,
        friend: u32,
        why: SayWhy,
        code: i32,
    },
    Show(Show),
    Update(Update),
    Pc(Pc),
    /// Starting games, and the page of a game.
    Play(PlayMsg),
    Denied(Denial),
    Focus,
    Bye,
    /// The host sent something malformed.
    Broken,
    /// The host is gone without a goodbye.
    Lost,
}

/// The way to the host, for the UI thread only.
///
/// Not `io::Stdout`: its buffer would keep a copy of a password that nobody overwrites.
pub struct Link(RefCell<File>);

impl Link {
    pub fn stdout() -> io::Result<Self> {
        let pipe = io::stdout().as_handle().try_clone_to_owned()?;
        Ok(Self::new(pipe.into()))
    }

    pub fn new(pipe: File) -> Self {
        Link(RefCell::new(pipe))
    }

    /// An error means that the host is gone, which the reader reports.
    pub fn send(&self, msg: &UiMsg) {
        let _ = write_ui(&mut *self.0.borrow_mut(), msg);
    }

    pub fn hello(&self) {
        self.send(&UiMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
        });
    }
}

/// Runs on `fs-win-rx` until the host says goodbye or is gone. The last event is one of `Bye`,
/// `Broken` and `Lost`, or a `Hello` from another build.
pub fn read_loop(pipe: &mut impl Read, post: impl Fn(Event)) {
    let mut greeted = false;
    let mut load = Loads::default();
    loop {
        let event = match read_host(pipe) {
            Ok(Some(HostMsg::Hello { proto, build, mock })) if !greeted => {
                greeted = true;
                let same = (proto, build) == (PROTO, BUILD_ID);
                post(Event::Hello { mock, same });
                if !same {
                    log!(Error, "ui.mismatch");
                    return;
                }
                continue;
            }
            Ok(Some(msg)) if greeted => match take(msg, &mut load) {
                Some(Taken::Event(event)) => event,
                Some(Taken::Part) => continue,
                None => Event::Broken,
            },
            Ok(Some(_)) | Err(ReadError::Protocol) => Event::Broken,
            Ok(None) | Err(ReadError::Io(_)) => Event::Lost,
        };
        let last = match event {
            Event::Bye => true,
            Event::Broken => {
                log!(Error, "ui.protocol_error");
                true
            }
            Event::Lost => {
                log!(Warn, "ui.host_lost");
                true
            }
            _ => false,
        };
        post(event);
        if last {
            return;
        }
    }
}

/// What has begun and is not complete.
#[derive(Default)]
struct Loads {
    library: Option<Load>,
    friends: Option<Vec<Friend>>,
}

/// A library of which the end is still missing.
#[derive(Default)]
struct Load {
    table: TableBuilder,
    bytes: usize,
}

enum Taken {
    Event(Event),
    /// Part of a library or a friends list. There is nothing to show yet.
    Part,
}

/// `None` if the message is not allowed at this point.
fn take(msg: HostMsg, loads: &mut Loads) -> Option<Taken> {
    Some(Taken::Event(match msg {
        HostMsg::Hello { .. } => return None,
        HostMsg::State(snapshot) => {
            log!(Info, "ui.state", state = Code(snapshot.state.code()));
            Event::State(snapshot)
        }
        HostMsg::Auth(view) => {
            log!(
                Info,
                "ui.auth",
                stage = Code(view.stage.code()),
                note = Code(view.note.code())
            );
            Event::Auth(view)
        }
        HostMsg::Focus => Event::Focus,
        HostMsg::Denied(denial) => Event::Denied(denial),
        HostMsg::Bye(_) => Event::Bye,
        HostMsg::LibNone(gap) => {
            loads.library = None;
            Event::Gap(gap)
        }
        HostMsg::Downloads(downloads) => Event::Downloads(downloads),
        HostMsg::Folders(folders) => Event::Folders(folders),
        HostMsg::App(info) => Event::App(info),
        HostMsg::RowState { id, flags } => Event::RowState { id, flags },
        HostMsg::Done {
            request, why, code, ..
        } => Event::Done { request, why, code },
        HostMsg::LibStart => {
            loads.library = Some(Load::default());
            return Some(Taken::Part);
        }
        HostMsg::Rows(body) => {
            let load = loads.library.as_mut()?;
            load.bytes += body.len();
            rows(&body)?.for_each(|row| load.table.push(&row));
            if load.table.len() > MAX_ROWS || load.bytes > MAX_LOAD {
                return None;
            }
            return Some(Taken::Part);
        }
        HostMsg::LibEnd {
            count,
            unknown,
            utc_offset_min,
        } => {
            let table = loads.library.take()?.table;
            if table.len() != count as usize {
                return None;
            }
            Event::Library(Box::new(table.finish(unknown, utc_offset_min)))
        }
        HostMsg::Social(social) => Event::Social(social),
        HostMsg::FriendRows { flags, rows } => {
            if flags & ROWS_NO_LIST != 0 {
                loads.friends = None;
                return Some(Taken::Event(Event::Friends(None)));
            }
            if flags & ROWS_FIRST != 0 {
                loads.friends = Some(Vec::new());
            }
            let friends = loads.friends.as_mut()?;
            friends.extend(friend_rows(rows.as_bytes())?.map(|row| Friend::new(&row)));
            if friends.len() > MAX_FRIENDS {
                return None;
            }
            if flags & ROWS_LAST == 0 {
                return Some(Taken::Part);
            }
            Event::Friends(loads.friends.take().map(sorted))
        }
        HostMsg::Friend(row) => {
            let row = friend_rows(row.as_bytes())?.next()?;
            Event::Friend(Friend::new(&row))
        }
        HostMsg::Unread(counts) => Event::Unread(counts),
        HostMsg::Chat {
            friend,
            flags,
            lines,
        } => Event::Chat {
            friend,
            flags,
            lines,
        },
        HostMsg::Said {
            request,
            friend,
            why,
            code,
        } => Event::Said {
            request,
            friend,
            why,
            code,
        },
        HostMsg::Show(show) => Event::Show(show),
        HostMsg::Update(update) => Event::Update(update),
        HostMsg::Pc(pc) => Event::Pc(pc),
        HostMsg::Play(msg) => Event::Play(msg),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_ipc::{
        pack_friend, write_host, ByeReason, FriendList, FriendRow, Kind, LoadBuilder, Mood,
        Relation, Row,
    };

    fn hello() -> HostMsg {
        HostMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
            mock: true,
        }
    }

    fn load(count: u32) -> Vec<u8> {
        let mut builder = LoadBuilder::new();
        for id in 0..count {
            assert!(builder.push(&Row {
                id,
                kind: Kind::Game,
                flags: 0,
                minutes: 0,
                last_played: 0,
                art_time: 0,
                name: "A made-up name",
                art: "",
            }));
        }
        let mut out = Vec::new();
        builder.finish(2, 60).write_to(&mut out).unwrap();
        out
    }

    fn bytes(messages: &[HostMsg]) -> Vec<u8> {
        let mut out = Vec::new();
        for msg in messages {
            write_host(&mut out, msg).unwrap();
        }
        out
    }

    /// One word per event.
    fn events(input: &[u8]) -> Vec<String> {
        let out = RefCell::new(Vec::new());
        read_loop(&mut &*input, |event| {
            out.borrow_mut().push(match event {
                Event::Hello { mock, same } => format!("hello {mock} {same}"),
                Event::State(_) => "state".to_owned(),
                Event::Auth(_) => "auth".to_owned(),
                Event::Library(table) => format!("library {}", table.unknown),
                Event::Gap(gap) => format!("gap {}", gap.code()),
                Event::Downloads(_) => "downloads".to_owned(),
                Event::Folders(folders) => format!("folders {}", folders.len()),
                Event::App(_) => "app".to_owned(),
                Event::RowState { flags, .. } => format!("row {flags}"),
                Event::Done { request, why, .. } => format!("done {request} {}", why.code()),
                Event::Social(_) => "social".to_owned(),
                Event::Update(_) => "update".to_owned(),
                Event::Pc(_) => "pc".to_owned(),
                Event::Play(_) => "play".to_owned(),
                Event::Friends(None) => "no friends list".to_owned(),
                Event::Friends(Some(friends)) => format!("friends {}", friends.len()),
                Event::Friend(_) => "friend".to_owned(),
                Event::Unread(counts) => format!("unread {}", counts.len()),
                Event::Chat { lines, .. } => format!("chat {}", lines.len()),
                Event::Said { request, .. } => format!("said {request}"),
                Event::Show(_) => "show".to_owned(),
                Event::Denied(_) => "denied".to_owned(),
                Event::Focus => "focus".to_owned(),
                Event::Bye => "bye".to_owned(),
                Event::Broken => "broken".to_owned(),
                Event::Lost => "lost".to_owned(),
            });
        });
        out.into_inner()
    }

    #[test]
    fn a_normal_life() {
        let mut input = bytes(&[
            hello(),
            HostMsg::State(Snapshot::START),
            HostMsg::Focus,
            HostMsg::LibNone(LibGap::Reading),
        ]);
        input.extend(load(300));
        input.extend(bytes(&[
            HostMsg::Folders(Vec::new()),
            HostMsg::RowState { id: 1, flags: 5 },
            HostMsg::Done {
                request: 7,
                app: 1,
                why: Why::Busy,
                code: 0,
            },
        ]));
        input.extend(bytes(&[HostMsg::Bye(ByeReason::Refresh), HostMsg::Focus]));
        let want = [
            "hello true true",
            "state",
            "focus",
            "gap reading",
            "library 2",
            "folders 0",
            "row 5",
            "done 7 busy",
            "bye",
        ];
        assert_eq!(events(&input), want);
    }

    #[test]
    fn the_first_message_is_hello_and_only_the_first() {
        assert_eq!(events(&bytes(&[HostMsg::Focus])), ["broken"]);
        assert_eq!(events(&[]), ["lost"]);
        assert_eq!(events(&bytes(&[hello(), hello()]))[1], "broken");
        let other = HostMsg::Hello {
            proto: PROTO,
            build: BUILD_ID ^ 1,
            mock: false,
        };
        assert_eq!(
            events(&bytes(&[other, HostMsg::Focus])),
            ["hello false false"]
        );
    }

    #[test]
    fn a_friends_list_is_complete_or_not_there() {
        let row = |id| FriendRow {
            id,
            relation: Relation::Friend,
            mood: Mood::Online,
            app: 0,
            avatar: [1; 20],
            name: "A made-up name that is rather long, so that some frames are needed",
            nick: "",
            game: "",
        };
        let mut list = FriendList::new();
        (1..=900).for_each(|id| assert!(list.push(&row(id))));
        let mut whole = bytes(&[hello()]);
        let start = whole.len();
        list.finish().write_to(&mut whole).unwrap();
        assert_eq!(events(&whole)[1..], ["friends 900", "lost"]);

        let frame = |flags| HostMsg::FriendRows {
            flags,
            rows: pack_friend(&row(1)),
        };
        // The end without a start, and a new start before the end.
        assert_eq!(events(&bytes(&[hello(), frame(ROWS_LAST)]))[1], "broken");
        let again = [hello(), frame(ROWS_FIRST), frame(ROWS_FIRST | ROWS_LAST)];
        assert_eq!(events(&bytes(&again))[1..], ["friends 1", "lost"]);
        // The core has none. That is something else than an empty one.
        let mut none = whole[..start].to_vec();
        FriendList::missing().write_to(&mut none).unwrap();
        FriendList::new().finish().write_to(&mut none).unwrap();
        assert_eq!(events(&none)[1..], ["no friends list", "friends 0", "lost"]);
        // More than the host may send.
        let mut many = whole[..start].to_vec();
        for part in 0..3 {
            let mut list = FriendList::new();
            (1..=900).for_each(|id| assert!(list.push(&row(part * 900 + id))));
            let from = many.len();
            list.finish().write_to(&mut many).unwrap();
            // Joined to one list: only the first frame starts it, and none ends it.
            let mut at = from;
            while at < many.len() {
                let len = usize::from(u16::from_le_bytes([many[at], many[at + 1]]));
                many[at + 4] = u8::from(part == 0 && at == from);
                at += 4 + len;
            }
        }
        assert_eq!(events(&many)[1..], ["broken"]);
    }

    #[test]
    fn a_library_is_complete_or_not_there() {
        let greeting = bytes(&[hello()]);
        let after = |parts: &[&[u8]]| {
            events(&[&greeting, parts.concat().as_slice()].concat())[1..].to_vec()
        };
        let whole = load(300);
        let end = whole.len() - 14;
        assert_eq!(after(&[&whole]), ["library 2", "lost"]);
        // Cut off, then started again.
        assert_eq!(after(&[&whole[..end], &whole]), ["library 2", "lost"]);
        // No start, another count, a gap in the middle.
        assert_eq!(after(&[&whole[4..]]), ["broken"]);
        assert_eq!(
            after(&[&load(299)[..load(299).len() - 14], &whole[end..]]),
            ["broken"]
        );
        let gap = bytes(&[HostMsg::LibNone(LibGap::SignedOut)]);
        assert_eq!(
            after(&[&whole[..end], &gap, &whole[end..]]),
            ["gap signed-out", "broken"]
        );
    }
}
