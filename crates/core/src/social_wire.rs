//! The messages to and from Valve for friends and chat. Pure: nothing here calls anything.
//!
//! This is a closed list. What is not in it cannot be written, and a finished message is read
//! back and compared before anybody gets it, because the core does not check it.

use crate::social::{clean, Push, Session};
use hushwisp_ipc::pb::{put_bytes, put_fixed64, put_int, read, Value, LIST_FIELDS};
use hushwisp_ipc::{Line, LineKind, Secret, Shown};
use std::ffi::CStr;

/// A method of Valve's servers, with the numbers of the only fields that we write and read.
struct Method {
    name: &'static CStr,
    writes: &'static [u32],
    reads: &'static [u32],
    /// Of the messages in the first field of the answer.
    reads_inside: &'static [u32],
}

const SESSIONS: Method = Method {
    name: c"FriendMessages.GetActiveMessageSessions#1",
    writes: &[2],
    reads: &[1],
    reads_inside: &[1, 4],
};
const HISTORY: Method = Method {
    name: c"FriendMessages.GetRecentMessages#1",
    writes: &[1, 2, 3, 8, 9],
    reads: &[1, 4],
    reads_inside: &[1, 2, 3, 4],
};
const SAY: Method = Method {
    name: c"FriendMessages.SendMessage#1",
    writes: &[1, 2, 3, 4, 8],
    reads: &[1, 2, 3, 4],
    reads_inside: &[],
};
const MARK_READ: Method = Method {
    name: c"FriendMessages.AckMessage#1",
    writes: &[1, 2],
    reads: &[],
    reads_inside: &[],
};
const NEW_MESSAGE: Method = Method {
    name: c"FriendMessagesClient.IncomingMessage#1",
    writes: &[],
    reads: &[1, 2, 4, 5, 6, 7, 8, 9],
    reads_inside: &[],
};
const READ_ELSEWHERE: Method = Method {
    name: c"FriendMessagesClient.NotifyAckMessageEcho#1",
    writes: &[],
    reads: &[1, 2],
    reads_inside: &[],
};
const NEWS: Method = Method {
    name: c"SteamNotificationClient.NotificationsReceived#1",
    writes: &[],
    reads: &[],
    reads_inside: &[],
};

/// What we ask the server to push.
pub(crate) const PUSHED: [&CStr; 3] = [NEW_MESSAGE.name, READ_ELSEWHERE.name, NEWS.name];

/// Longest text that may be sent, in bytes.
const MAX_SAY: usize = 2_000;
/// Lines of one page of a chat.
const PAGE: u64 = 50;
/// More of one friend cannot be shown.
const MAX_UNREAD: u64 = 999;
/// Number for "this is a text" among the types of messages.
const TYPE_TEXT: u64 = 1;
const TYPE_INVITE: u64 = 3;
/// "Is typing" and "has left the chat".
const SILENT_TYPES: [u64; 2] = [2, 6];

/// A person in the public universe. Every friend is one.
const PERSON: u32 = 0x0110_0001;

pub(crate) fn steam_id(account: u32) -> u64 {
    u64::from(PERSON) << 32 | u64::from(account)
}

/// The account id, if this is the SteamID of a person.
pub(crate) fn person(steam_id: u64) -> Option<u32> {
    let id = steam_id as u32;
    (steam_id >> 32 == u64::from(PERSON) && id != 0).then_some(id)
}

// ---- requests ----

/// A complete message, ready to be sent. Only this module can make one.
pub(crate) struct Message {
    name: &'static CStr,
    body: Secret,
}

impl Message {
    pub fn name(&self) -> &'static CStr {
        self.name
    }

    pub fn body(&self) -> &[u8] {
        self.body.as_bytes()
    }

    /// `None` if a field is not in the list of the method, or if the result does not say exactly
    /// what was wanted.
    fn new(method: &Method, fields: &[(u32, Value)]) -> Option<Self> {
        let size = |value: &Value| match value {
            Value::Bytes(v) => v.len(),
            _ => 0,
        };
        let size = fields.iter().map(|(_, value)| 16 + size(value)).sum();
        let mut body = Secret::with_capacity(size);
        for &(field, value) in fields {
            match value {
                Value::Int(v) => put_int(&mut body, field, v),
                Value::Fixed64(v) => put_fixed64(&mut body, field, v),
                Value::Bytes(v) => put_bytes(&mut body, field, v),
                Value::Fixed32(_) => return None,
            }
        }
        let is_listed = fields
            .iter()
            .all(|(field, _)| method.writes.contains(field));
        (is_listed && says(body.as_bytes(), fields)).then_some(Self {
            name: method.name,
            body,
        })
    }
}

/// Whether a message holds exactly these fields, in this order.
fn says(body: &[u8], fields: &[(u32, Value)]) -> bool {
    let mut wanted = fields.iter();
    let read = read(body, fields.len(), |field, value| {
        let &(want, other) = wanted.next()?;
        let same = match (value, other) {
            (Value::Int(a), Value::Int(b)) | (Value::Fixed64(a), Value::Fixed64(b)) => a == b,
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            _ => false,
        };
        (field == want && same).then_some(())
    });
    read.is_some() && wanted.next().is_none()
}

fn id_of(account: u32) -> Option<Value<'static>> {
    (account != 0).then_some(Value::Fixed64(steam_id(account)))
}

/// The chats with unread messages.
pub(crate) fn sessions() -> Option<Message> {
    Message::new(&SESSIONS, &[(2, Value::Int(1))])
}

/// The newest lines, or those before the given time and ordinal.
pub(crate) fn history(own: u32, friend: u32, before: Option<(u32, u32)>) -> Option<Message> {
    let mut fields = vec![(1, id_of(own)?), (2, id_of(friend)?), (3, Value::Int(PAGE))];
    if let Some((time, ordinal)) = before {
        fields.push((8, Value::Int(time.into())));
        fields.push((9, Value::Int(ordinal.into())));
    }
    Message::new(&HISTORY, &fields)
}

/// `id` names this one text. The server returns it to other devices of the user.
pub(crate) fn say(friend: u32, text: &[u8], id: [u8; 8]) -> Option<Message> {
    let is_plain = str::from_utf8(text).is_ok() && !text.contains(&0);
    if !is_plain || !(1..=MAX_SAY).contains(&text.len()) {
        return None;
    }
    let digit = |half: u8| b"0123456789abcdef"[usize::from(half)];
    let id: Vec<u8> = id
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .map(digit)
        .collect();
    let fields = [
        (1, id_of(friend)?),
        (2, Value::Int(TYPE_TEXT)),
        (3, Value::Bytes(text)),
        (4, Value::Int(0)),
        (8, Value::Bytes(&id)),
    ];
    Message::new(&SAY, &fields)
}

pub(crate) fn mark_read(friend: u32, time: u32) -> Option<Message> {
    let fields = [(1, id_of(friend)?), (2, Value::Int(time.into()))];
    Message::new(&MARK_READ, &fields)
}

// ---- answers ----

/// `read` for a message of which only some fields are our business. The others are not looked at.
fn read_listed<'a>(
    body: &'a [u8],
    listed: &[u32],
    mut on: impl FnMut(u32, Value<'a>) -> Option<()>,
) -> Option<()> {
    read(body, LIST_FIELDS, |field, value| {
        match listed.contains(&field) {
            true => on(field, value),
            false => Some(()),
        }
    })
}

fn small(value: Value) -> Option<u32> {
    value.int()?.try_into().ok()
}

pub(crate) fn read_sessions(body: &[u8]) -> Option<Vec<Session>> {
    let mut sessions = Vec::new();
    read_listed(body, SESSIONS.reads, |_, value| {
        let (mut friend, mut unread) = (0, 0);
        read_listed(value.bytes()?, SESSIONS.reads_inside, |field, value| {
            match field {
                1 => friend = small(value)?,
                _ => unread = value.int()?.min(MAX_UNREAD) as u16,
            }
            Some(())
        })?;
        if friend != 0 && unread != 0 {
            sessions.push(Session { friend, unread });
        }
        Some(())
    })?;
    Some(sessions)
}

/// The lines, oldest first, and whether there are older ones.
pub(crate) fn read_history(body: &[u8], own: u32, friend: u32) -> Option<(Vec<Line>, bool)> {
    let mut lines = Vec::new();
    let mut more = false;
    read_listed(body, HISTORY.reads, |field, value| {
        if field == 4 {
            more = value.int()? != 0;
            return Some(());
        }
        let (mut from, mut time, mut ordinal, mut text) = (0, 0, 0, &[][..]);
        read_listed(value.bytes()?, HISTORY.reads_inside, |field, value| {
            match field {
                1 => from = small(value)?,
                2 => time = small(value)?,
                3 => text = value.bytes()?,
                _ => ordinal = small(value)?,
            }
            Some(())
        })?;
        // Invites and the like have no text here, and no type that would tell what they are.
        if [own, friend].contains(&from) && !text.is_empty() {
            lines.push(Line {
                time,
                ordinal,
                from_me: from == own,
                kind: LineKind::Text,
                goes_on: false,
                text: clean(text, true),
            });
        }
        Some(())
    })?;
    lines.sort_by_key(|line| (line.time, line.ordinal));
    // Without a line nobody could ask for the ones before it.
    more &= !lines.is_empty();
    Some((lines, more))
}

/// Time, ordinal, and what the friend got, if the server says so.
pub(crate) fn read_said(body: &[u8]) -> Option<(u32, u32, Option<Secret>)> {
    let (mut time, mut ordinal, mut changed, mut plain) = (0, 0, &[][..], &[][..]);
    read_listed(body, SAY.reads, |field, value| {
        match field {
            1 => changed = value.bytes()?,
            2 => time = small(value)?,
            3 => ordinal = small(value)?,
            _ => plain = value.bytes()?,
        }
        Some(())
    })?;
    let text = [plain, changed].into_iter().find(|text| !text.is_empty());
    Some((time, ordinal, text.map(|text| clean(text, true))))
}

// ---- frames of the shared connection ----

/// Marks a frame whose header is a protobuf message.
const PROTOBUF: u32 = 0x8000_0000;
/// The numbers under which the server calls a method of ours.
const PUSHES: [u32; 2] = [146, 147];
/// Name of the method in the header of a frame.
const HEADER_NAME: u32 = 12;
/// The only frame that we ever send.
const CHANGE_STATUS: u32 = 716;

/// What a pushed frame is about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    Message,
    Read,
    News,
}

/// Its number. `None` if it is too short to have one.
pub(crate) fn number(frame: &[u8]) -> Option<u32> {
    let (number, _) = frame.split_first_chunk()?;
    Some(u32::from_le_bytes(*number) & !PROTOBUF)
}

/// Reads the header only. `None`: not for us.
pub(crate) fn topic(frame: &[u8]) -> Option<(Topic, &[u8])> {
    let (number, rest) = frame.split_first_chunk()?;
    let (size, rest) = rest.split_first_chunk()?;
    if u32::from_le_bytes(*number) & PROTOBUF == 0 {
        return None;
    }
    let size = u32::from_le_bytes(*size).try_into().ok()?;
    let (header, body) = rest.split_at_checked(size)?;
    let mut name = &[][..];
    read_listed(header, &[HEADER_NAME], |_, value| {
        name = value.bytes()?;
        Some(())
    })?;
    let topics = [Topic::Message, Topic::Read, Topic::News];
    let at = PUSHED.iter().position(|p| p.to_bytes() == name)?;
    Some((topics[at], body))
}

/// `None`: nothing that anybody has to know. The caller still has to check that it is a friend.
pub(crate) fn read_push(frame: &[u8]) -> Option<Push> {
    if !PUSHES.contains(&number(frame)?) {
        return None;
    }
    let (topic, body) = topic(frame)?;
    match topic {
        // A message that we cannot read is a lost one.
        Topic::Message => read_message(body).unwrap_or(Some(Push::Gap)),
        Topic::Read => {
            let (mut friend, mut time) = (0, 0);
            read_listed(body, READ_ELSEWHERE.reads, |field, value| {
                match field {
                    1 => friend = value.fixed64()?,
                    _ => time = small(value)?,
                }
                Some(())
            })?;
            let friend = person(friend)?;
            Some(Push::Read { friend, time })
        }
        Topic::News => Some(Push::News),
    }
}

/// The outer `None`: malformed.
fn read_message(body: &[u8]) -> Option<Option<Push>> {
    let (mut friend, mut kind, mut time, mut ordinal) = (0, 0, 0, 0);
    let (mut from_me, mut quiet) = (false, false);
    let (mut text, mut plain) = (&[][..], &[][..]);
    read_listed(body, NEW_MESSAGE.reads, |field, value| {
        match field {
            1 => friend = value.fixed64()?,
            2 => kind = value.int()?,
            4 => text = value.bytes()?,
            5 => time = value.fixed32()?,
            6 => ordinal = small(value)?,
            7 => from_me = value.int()? != 0,
            8 => plain = value.bytes()?,
            _ => quiet = value.int()? != 0,
        }
        Some(())
    })?;
    if plain.is_empty() {
        plain = text;
    }
    let (kind, text) = match kind {
        TYPE_INVITE => (LineKind::Invite, &[][..]),
        kind if SILENT_TYPES.contains(&kind) || plain.is_empty() => return Some(None),
        TYPE_TEXT => (LineKind::Text, plain),
        _ => (LineKind::Other, plain),
    };
    Some(person(friend).map(|friend| Push::Message {
        friend,
        line: Line {
            time,
            ordinal,
            from_me,
            kind,
            goes_on: false,
            text: clean(text, true),
        },
        quiet,
    }))
}

/// The frame that tells Valve a state of the user. `None` for `Shown::Nothing`, or if the result
/// does not say exactly what was wanted.
pub(crate) fn announcement(state: Shown, first: bool) -> Option<Secret> {
    let number = match state {
        Shown::Nothing => return None,
        Shown::Offline => 0,
        Shown::Online => 1,
        Shown::Away => 3,
        Shown::Snooze => 4,
        Shown::Invisible => 7,
    };
    let is_idle = matches!(state, Shown::Away | Shown::Snooze);
    let mut frame = Secret::with_capacity(32);
    frame.push(&(CHANGE_STATUS | PROTOBUF).to_le_bytes());
    frame.push(&0u32.to_le_bytes()); // the core fills in the header
    put_int(&mut frame, 1, number);
    // Never 1: the other devices of the user would take over the state.
    put_int(&mut frame, 5, 0);
    put_int(&mut frame, 7, first.into());
    put_int(&mut frame, 8, is_idle.into());
    is_announcement(frame.as_bytes(), number, first, is_idle).then_some(frame)
}

/// Written without any help of `announcement`, so that a mistake there does not repeat here.
fn is_announcement(frame: &[u8], state: u64, first: bool, is_idle: bool) -> bool {
    let Some(body) = frame.strip_prefix(&[0xCC, 0x02, 0x00, 0x80, 0, 0, 0, 0]) else {
        return false;
    };
    let mut seen = Vec::new();
    let read = read(body, 4, |field, value| {
        seen.push((field, value.int()?));
        Some(())
    });
    read.is_some() && seen == [(1, state), (5, 0), (7, first.into()), (8, is_idle.into())]
}

/// A frame as the server would push it. Only for tests.
#[cfg(test)]
pub(crate) fn pushed_frame(number: u32, name: &[u8], body: &[u8]) -> Vec<u8> {
    let mut header = Secret::with_capacity(0);
    put_fixed64(&mut header, 1, steam_id(7));
    put_bytes(&mut header, HEADER_NAME, name);
    let header = header.as_bytes();
    let size = header.len() as u32;
    [
        &(number | PROTOBUF).to_le_bytes()[..],
        &size.to_le_bytes(),
        header,
        body,
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u32 = 7;
    const FRIEND: u32 = 8;
    const ID: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];

    fn hex(text: &str) -> Vec<u8> {
        let bytes = text.split_whitespace();
        bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    fn body(fill: impl Fn(&mut Secret)) -> Vec<u8> {
        let mut out = Secret::with_capacity(0);
        fill(&mut out);
        out.as_bytes().to_vec()
    }

    /// Section 5.4 of the Phase 4 spec.
    #[test]
    fn names_and_numbers() {
        let table = [
            &SESSIONS,
            &HISTORY,
            &SAY,
            &MARK_READ,
            &NEW_MESSAGE,
            &READ_ELSEWHERE,
            &NEWS,
        ]
        .map(|m| (m.name.to_str().unwrap(), m.writes, m.reads, m.reads_inside));
        type Entry = (&'static str, &'static [u32], &'static [u32], &'static [u32]);
        #[rustfmt::skip]
        let want: [Entry; 7] = [
            ("FriendMessages.GetActiveMessageSessions#1", &[2], &[1], &[1, 4]),
            ("FriendMessages.GetRecentMessages#1", &[1, 2, 3, 8, 9], &[1, 4], &[1, 2, 3, 4]),
            ("FriendMessages.SendMessage#1", &[1, 2, 3, 4, 8], &[1, 2, 3, 4], &[]),
            ("FriendMessages.AckMessage#1", &[1, 2], &[], &[]),
            ("FriendMessagesClient.IncomingMessage#1", &[], &[1, 2, 4, 5, 6, 7, 8, 9], &[]),
            ("FriendMessagesClient.NotifyAckMessageEcho#1", &[], &[1, 2], &[]),
            ("SteamNotificationClient.NotificationsReceived#1", &[], &[], &[]),
        ];
        assert_eq!(table, want);
        assert_eq!(
            PUSHED.map(|p| p.to_str().unwrap()),
            [4, 5, 6].map(|i| want[i].0)
        );
        assert_eq!((PUSHES, CHANGE_STATUS, HEADER_NAME), ([146, 147], 716, 12));
    }

    #[test]
    fn golden_messages() {
        let check = |message: Option<Message>, name: &str, want: &str| {
            let message = message.unwrap();
            assert_eq!(message.name().to_str(), Ok(name));
            assert_eq!(message.body(), hex(want));
        };
        check(
            sessions(),
            "FriendMessages.GetActiveMessageSessions#1",
            "10 01",
        );
        let page = "09 07 00 00 00 01 00 10 01 11 08 00 00 00 01 00 10 01 18 32";
        let name = "FriendMessages.GetRecentMessages#1";
        check(history(OWN, FRIEND, None), name, page);
        let older = format!("{page} 40 80 02 48 03");
        check(history(OWN, FRIEND, Some((256, 3))), name, &older);
        check(
            say(FRIEND, b"Hi", ID),
            "FriendMessages.SendMessage#1",
            "09 08 00 00 00 01 00 10 01 10 01 1A 02 48 69 20 00 42 10 30 31 32 33 34 35 36 37 38 \
             39 61 62 63 64 65 66",
        );
        check(
            mark_read(FRIEND, 256),
            "FriendMessages.AckMessage#1",
            "09 08 00 00 00 01 00 10 01 10 80 02",
        );
    }

    #[test]
    fn what_must_not_be_sent_is_not_written() {
        for text in [&b""[..], b"a\0b", b"\xFF", &[b'a'; 2_001]] {
            assert!(say(FRIEND, text, ID).is_none());
        }
        assert!(say(FRIEND, &[b'a'; 2_000], ID).is_some());
        assert!(say(0, b"Hi", ID).is_none());
        assert!(history(0, FRIEND, None).is_none() && history(OWN, 0, None).is_none());
        assert!(mark_read(0, 1).is_none());
        // A field that is not in the list, for example "low priority" of a text.
        assert!(Message::new(&SAY, &[(6, Value::Int(1))]).is_none());
    }

    #[test]
    fn a_message_must_say_exactly_what_was_wanted() {
        let good = [(1, Value::Int(300)), (2, Value::Bytes(b"ab"))];
        let bytes = hex("08 AC 02 12 02 61 62");
        assert!(says(&bytes, &good));
        for (bytes, fields) in [
            (&bytes[..3], &good[..]),
            (&bytes[..6], &good),
            (&bytes, &good[..1]),
            (&hex("08 AC 02 12 02 61 63"), &good),
            (&hex("08 AD 02 12 02 61 62"), &good),
            (&hex("10 AC 02 12 02 61 62"), &good),
            (&hex("12 02 61 62 08 AC 02"), &good),
            (&hex("08 AC 02 12 02 61 62 18 01"), &good),
            (&hex("08 08"), &[(1, Value::Fixed64(8))]),
        ] {
            assert!(!says(bytes, fields), "{bytes:?}");
        }
    }

    #[test]
    fn golden_frames() {
        let states = [
            (Shown::Offline, "00", "00"),
            (Shown::Online, "01", "00"),
            (Shown::Away, "03", "01"),
            (Shown::Snooze, "04", "01"),
            (Shown::Invisible, "07", "00"),
        ];
        for (state, number, idle) in states {
            for (first, flag) in [(true, "01"), (false, "00")] {
                let frame = announcement(state, first).unwrap();
                let want = format!("CC 02 00 80 00 00 00 00 08 {number} 28 00 38 {flag} 40 {idle}");
                assert_eq!(frame.as_bytes(), hex(&want));
            }
        }
        assert!(announcement(Shown::Nothing, true).is_none());
    }

    #[test]
    fn a_wrong_frame_is_noticed() {
        let good = announcement(Shown::Away, false).unwrap();
        let good = good.as_bytes();
        assert!(is_announcement(good, 3, false, true));
        for at in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.to_vec();
                bad[at] ^= 1 << bit;
                assert!(!is_announcement(&bad, 3, false, true), "byte {at}");
            }
            assert!(!is_announcement(&good[..at], 3, false, true));
        }
        // The public name.
        let named = [good, &[0x12, 1, b'x']].concat();
        assert!(!is_announcement(&named, 3, false, true));
    }

    #[test]
    fn sessions_are_read() {
        let one = |friend: u64, unread: u64| {
            body(|m| {
                put_int(m, 1, friend);
                put_int(m, 2, 99); // not our business
                put_int(m, 4, unread);
            })
        };
        let answer = body(|m| {
            for (friend, unread) in [(8, 3), (9, 0), (0, 5), (10, 1_000_000)] {
                put_bytes(m, 1, &one(friend, unread));
            }
            put_int(m, 2, 12345);
        });
        let read: Vec<_> = read_sessions(&answer)
            .unwrap()
            .iter()
            .map(|s| (s.friend, s.unread))
            .collect();
        assert_eq!(read, [(8, 3), (10, 999)]);
        assert!(read_sessions(b"").is_some_and(|s| s.is_empty()));
        let too_big = body(|m| put_bytes(m, 1, &one(1 << 32, 1)));
        assert!(read_sessions(&too_big).is_none());
        assert!(read_sessions(&body(|m| put_int(m, 1, 1))).is_none());
    }

    fn history_answer() -> Vec<u8> {
        let one = |from: u32, time: u64, ordinal: u64, text: &str| {
            body(|m| {
                put_int(m, 1, from.into());
                put_int(m, 2, time);
                put_bytes(m, 3, text.as_bytes());
                put_int(m, 4, ordinal);
                put_bytes(m, 5, b"a reaction");
            })
        };
        body(|m| {
            // The newest one first.
            put_bytes(m, 1, &one(FRIEND, 300, 1, "d"));
            put_bytes(m, 1, &one(OWN, 300, 0, "c"));
            put_bytes(m, 1, &one(FRIEND, 200, 0, "b\r\n\u{202E}x"));
            put_bytes(m, 1, &one(9, 150, 0, "somebody else"));
            put_bytes(m, 1, &one(FRIEND, 100, 0, ""));
            put_int(m, 4, 1);
        })
    }

    #[test]
    fn a_page_of_a_chat_is_read() {
        let (lines, more) = read_history(&history_answer(), OWN, FRIEND).unwrap();
        assert!(more);
        let seen: Vec<_> = lines
            .iter()
            .map(|l| (l.time, l.ordinal, l.from_me, l.text.as_bytes()))
            .collect();
        let want = [
            (200, 0, false, &b"b\nx"[..]),
            (300, 0, true, b"c"),
            (300, 1, false, b"d"),
        ];
        assert_eq!(seen, want);
        let nothing = body(|m| put_int(m, 4, 1));
        let (lines, more) = read_history(&nothing, OWN, FRIEND).unwrap();
        assert!(lines.is_empty() && !more);
    }

    #[test]
    fn the_answer_to_a_text_is_read() {
        let read = |fields: &[(u32, &str)]| {
            let answer = body(|m| {
                put_int(m, 2, 256);
                put_int(m, 3, 4);
                for (field, text) in fields {
                    put_bytes(m, *field, text.as_bytes());
                }
            });
            let (time, ordinal, text) = read_said(&answer).unwrap();
            assert_eq!((time, ordinal), (256, 4));
            text.map(|text| String::from_utf8(text.as_bytes().to_vec()).unwrap())
        };
        assert_eq!(read(&[]), None);
        assert_eq!(read(&[(1, "[b]a[/b]"), (4, "a")]).as_deref(), Some("a"));
        assert_eq!(read(&[(4, "a"), (1, "[b]a[/b]")]).as_deref(), Some("a"));
        assert_eq!(read(&[(1, "b"), (4, "")]).as_deref(), Some("b"));
        assert_eq!(read(&[(1, "")]), None);
    }

    fn message(kind: u64, text: Option<&str>, plain: Option<&str>, last: [u64; 2]) -> Vec<u8> {
        let mut message = body(|m| {
            put_fixed64(m, 1, steam_id(FRIEND));
            put_int(m, 2, kind);
            put_int(m, 3, 1);
            text.inspect(|text| put_bytes(m, 4, text.as_bytes()));
        });
        message.extend([5 << 3 | 5, 0, 1, 0, 0]); // 256
        message.extend(body(|m| {
            put_int(m, 6, 2);
            put_int(m, 7, last[0]);
            plain.inspect(|text| put_bytes(m, 8, text.as_bytes()));
            put_int(m, 9, last[1]);
        }));
        message
    }

    const INCOMING: &[u8] = b"FriendMessagesClient.IncomingMessage#1";

    #[test]
    fn pushed_messages_are_read() {
        let read = |kind, text, plain, last| {
            let message = message(kind, text, plain, last);
            read_push(&pushed_frame(146, INCOMING, &message)).map(|push| match push {
                Push::Message {
                    friend,
                    line,
                    quiet,
                } => {
                    assert_eq!((friend, line.time, line.ordinal), (FRIEND, 256, 2));
                    assert!(!line.goes_on);
                    let text = String::from_utf8(line.text.as_bytes().to_vec()).unwrap();
                    (line.kind as u8, text, line.from_me, quiet)
                }
                _ => panic!("another push"),
            })
        };
        let line = |kind: LineKind, text: &str, from_me, quiet| {
            Some((kind as u8, text.to_owned(), from_me, quiet))
        };
        let (text, invite, other) = (LineKind::Text, LineKind::Invite, LineKind::Other);
        let (bb, plain) = (Some("[b]a[/b]"), Some("a"));
        assert_eq!(read(1, bb, plain, [0, 0]), line(text, "a", false, false));
        assert_eq!(
            read(1, bb, None, [1, 0]),
            line(text, "[b]a[/b]", true, false)
        );
        assert_eq!(read(1, None, plain, [0, 1]), line(text, "a", false, true));
        assert_eq!(read(3, bb, plain, [0, 0]), line(invite, "", false, false));
        assert_eq!(read(3, None, None, [0, 0]), line(invite, "", false, false));
        assert_eq!(read(11, bb, plain, [0, 0]), line(other, "a", false, false));
        for kind in [2, 6] {
            assert_eq!(read(kind, bb, plain, [0, 0]), None);
        }
        for kind in [0, 1, 10] {
            assert_eq!(read(kind, None, None, [0, 0]), None);
        }
    }

    #[test]
    fn other_pushes() {
        let echo = b"FriendMessagesClient.NotifyAckMessageEcho#1";
        let news = b"SteamNotificationClient.NotificationsReceived#1";
        let read_mark = |id| {
            body(|m| {
                put_fixed64(m, 1, id);
                put_int(m, 2, 256);
            })
        };
        let frame = pushed_frame(147, echo, &read_mark(steam_id(FRIEND)));
        let push = read_push(&frame);
        assert!(matches!(
            push,
            Some(Push::Read {
                friend: FRIEND,
                time: 256
            })
        ));
        // A group.
        let group = pushed_frame(147, echo, &read_mark(0x0170_0000_0000_0008));
        assert!(read_push(&group).is_none());
        // What it says is not our business.
        let frame = pushed_frame(146, news, b"\xFF\xFF");
        assert!(matches!(read_push(&frame), Some(Push::News)));

        let good = message(1, None, Some("a"), [0, 0]);
        // A message that cannot be read is a lost one.
        let cut = pushed_frame(146, INCOMING, &good[..good.len() - 1]);
        assert!(matches!(read_push(&cut), Some(Push::Gap)));
        // Another number, another name, no mark for protobuf, a header that is too long.
        assert!(read_push(&pushed_frame(5501, INCOMING, &good)).is_none());
        let typing = b"FriendMessagesClient.IncomingMessage#2";
        assert!(read_push(&pushed_frame(146, typing, &good)).is_none());
        let mut frame = pushed_frame(146, INCOMING, &good);
        assert!(read_push(&frame).is_some());
        frame[3] = 0;
        assert!(read_push(&frame).is_none());
        frame[3] = 0x80;
        frame[4..8].fill(0xFF);
        assert!(read_push(&frame).is_none());
        assert_eq!(number(&frame), Some(146));
        assert_eq!(number(&frame[..3]), None);
    }

    fn read_all(bytes: &[u8]) {
        read_sessions(bytes);
        read_history(bytes, OWN, FRIEND);
        read_said(bytes);
        read_push(bytes);
        for name in PUSHED {
            read_push(&pushed_frame(146, name.to_bytes(), bytes));
        }
    }

    #[test]
    fn a_cut_at_any_byte_is_harmless() {
        let history = history_answer();
        let whole = read_history(&history, OWN, FRIEND).unwrap().0.len();
        for cut in 0..history.len() {
            read_all(&history[..cut]);
            if let Some((lines, _)) = read_history(&history[..cut], OWN, FRIEND) {
                assert!(lines.len() <= whole);
            }
        }
        let message = message(1, Some("[b]a[/b]"), Some("a"), [0, 1]);
        let frame = pushed_frame(146, INCOMING, &message);
        for cut in 0..frame.len() {
            read_all(&frame[..cut]);
        }
    }

    #[test]
    fn random_answers_and_pushes_are_harmless() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let samples = [
            history_answer(),
            message(1, Some("[b]a[/b]"), Some("a"), [0, 1]),
            pushed_frame(146, INCOMING, &message(3, None, None, [0, 0])),
        ];
        for round in 0..100_000 {
            let bytes: Vec<u8> = if round % 2 == 0 {
                let len = random() % 64;
                (0..len).map(|_| random() as u8).collect()
            } else {
                // Almost right gets further than noise.
                let mut bytes = samples[random() as usize % samples.len()].clone();
                for _ in 0..1 + random() % 3 {
                    let at = random() as usize % bytes.len();
                    bytes[at] = random() as u8;
                }
                bytes
            };
            read_all(&bytes);
        }
    }

    #[test]
    fn only_people_are_people() {
        assert_eq!(steam_id(8), 0x0110_0001_0000_0008);
        assert_eq!(person(steam_id(8)), Some(8));
        assert_eq!(person(steam_id(u32::MAX)), Some(u32::MAX));
        for other in [
            0,
            8,
            steam_id(0),
            0x0170_0000_0000_0008,
            0x0110_0002_0000_0008,
        ] {
            assert_eq!(person(other), None);
        }
    }
}
