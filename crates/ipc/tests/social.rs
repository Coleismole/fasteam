//! Friends, chat and the messages for them. What holds for every message is tested in `wire.rs`.

use std::io::{self, ErrorKind};

use hushwisp_ipc::*;

/// Spaces are only for reading.
fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn host_bytes(m: &HostMsg) -> Vec<u8> {
    let mut out = Vec::new();
    write_host(&mut out, m).unwrap();
    out
}

fn ui_bytes(m: &UiMsg) -> Vec<u8> {
    let mut out = Vec::new();
    write_ui(&mut out, m).unwrap();
    out
}

fn load_bytes(load: &SocialLoad) -> Vec<u8> {
    let mut out = Vec::new();
    load.write_to(&mut out).unwrap();
    out
}

fn host_reads(frame: &[u8]) -> bool {
    match read_host(&mut &frame[..]) {
        Ok(msg) => msg.is_some(),
        Err(ReadError::Protocol) => false,
        Err(ReadError::Io(e)) => panic!("{e}"),
    }
}

fn ui_reads(frame: &[u8]) -> bool {
    matches!(read_ui(&mut &frame[..]), Ok(Some(_)))
}

/// An error, no output, and nothing about the content in the error.
fn refused(write: impl Fn(&mut Vec<u8>) -> io::Result<()>) {
    let mut out = Vec::new();
    let error = write(&mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(error.get_ref().is_none(), "carries a text");
    assert!(out.is_empty());
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u16).to_le_bytes();
    [&[len[0], len[1], kind, 0], body].concat()
}

/// The values that this byte of a good frame can have.
fn allowed(good: &[u8], at: usize, reads: fn(&[u8]) -> bool) -> Vec<u8> {
    let mut frame = good.to_vec();
    (0..=u8::MAX)
        .filter(|&v| {
            frame[at] = v;
            reads(&frame)
        })
        .collect()
}

fn secret(text: &str) -> Secret {
    Secret::from_vec(text.into())
}

const ROW: FriendRow = FriendRow {
    id: 10,
    relation: Relation::Friend,
    mood: Mood::Online,
    app: 0,
    avatar: [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19,
    ],
    name: "Ab",
    nick: "",
    game: "",
};

fn line(time: u32, text: &str) -> Line {
    Line {
        time,
        ordinal: 1,
        from_me: false,
        kind: LineKind::Text,
        goes_on: false,
        text: secret(text),
    }
}

fn say(text: Secret) -> UiMsg {
    UiMsg::Say {
        request: 7,
        friend: 10,
        text,
    }
}

const SOCIAL: Social = Social {
    reach: SocialReach::Full,
    can: MAY_ANNOUNCE | MAY_SAY,
    own: Presence::Online,
    shown: Shown::Online,
    link: LinkState::Ready,
    notify: Notify::Plain,
    news: false,
    web: WebState::Closed,
    web_why: WebWhy::None,
    keep: false,
};

#[test]
fn golden_vectors() {
    let rows = "0A 00 00 00 01 01 00 00 00 00 00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 \
                11 12 13 02 00 00 41 62";
    let chat = || HostMsg::Chat {
        friend: 10,
        flags: CHAT_RESET,
        lines: vec![line(256, "Hi")],
    };
    let said = HostMsg::Said {
        request: 7,
        friend: 10,
        why: SayWhy::Sent,
        code: 0,
    };
    let list = HostMsg::FriendRows {
        flags: ROWS_FIRST | ROWS_LAST,
        rows: pack_friend(&ROW),
    };
    let chat_hex = "15 00 14 00 0A 00 00 00 01 01 00 01 00 00 01 00 00 00 00 00 00 02 00 48 69";
    let list_hex = format!("24 00 11 00 03 {rows}");
    for (msg, want) in [
        (
            HostMsg::Social(SOCIAL),
            "0A 00 10 00 02 03 01 01 02 01 00 00 00 00",
        ),
        (list, &*list_hex),
        (
            HostMsg::Friend(pack_friend(&ROW)),
            &*format!("23 00 12 00 {rows}"),
        ),
        (
            HostMsg::Unread(vec![(10, 3)]),
            "07 00 13 00 01 0A 00 00 00 03 00",
        ),
        (chat(), chat_hex),
        (said, "0D 00 15 00 07 00 00 00 0A 00 00 00 00 00 00 00 00"),
        (HostMsg::Show(Show::Chat(10)), "05 00 16 00 02 0A 00 00 00"),
    ] {
        let want = hex(want);
        assert_eq!(host_bytes(&msg), want);
        assert_eq!(read_host(&mut &want[..]).unwrap(), Some(msg));
    }
    for (msg, want) in [
        (UiMsg::Look(Look::Chat(10)), "05 00 8C 00 02 0A 00 00 00"),
        (
            UiMsg::Own(Own::State(Presence::Invisible)),
            "02 00 8D 00 01 02",
        ),
        (
            say(secret("Hi")),
            "0C 00 8E 00 07 00 00 00 0A 00 00 00 02 00 48 69",
        ),
        (UiMsg::Seen { friend: 10 }, "04 00 8F 00 0A 00 00 00"),
        (UiMsg::Older { friend: 10 }, "04 00 90 00 0A 00 00 00"),
        (
            UiMsg::Web {
                page: Page::StoreApp,
                id: 10,
            },
            "05 00 91 00 02 0A 00 00 00",
        ),
        (UiMsg::WebFront, "00 00 92 00"),
    ] {
        let want = hex(want);
        assert_eq!(ui_bytes(&msg), want);
        assert_eq!(read_ui(&mut &want[..]).unwrap(), Some(msg));
    }

    // The two that make frames themselves come to the same bytes.
    let mut friends = FriendList::new();
    assert!(friends.push(&ROW));
    assert_eq!(load_bytes(&friends.finish()), hex(&list_hex));
    let load = chat_load(10, CHAT_RESET, &[line(256, "Hi")]).unwrap();
    assert_eq!(load_bytes(&load), hex(chat_hex));
}

#[test]
fn every_byte_with_a_meaning_has_its_limits() {
    let upto = |n: u8| (0..n).collect::<Vec<_>>();
    let social = host_bytes(&HostMsg::Social(SOCIAL));
    for (at, count) in [3, 4, 4, 6, 4, 3, 2, 5, 6, 2].into_iter().enumerate() {
        assert_eq!(allowed(&social, 4 + at, host_reads), upto(count), "{at}");
    }
    let friend = host_bytes(&HostMsg::Friend(pack_friend(&ROW)));
    assert_eq!(allowed(&friend, 8, host_reads), upto(4), "relation");
    assert_eq!(allowed(&friend, 9, host_reads), upto(5), "mood");
    let rows = |flags: u8, rows: &[u8]| frame(0x11, &[&[flags], rows].concat());
    let some = rows(0, &friend[4..]);
    assert_eq!(allowed(&some, 4, host_reads), upto(4), "rows and flags");
    assert_eq!(allowed(&rows(0, &[]), 4, host_reads), [0, 1, 2, 3, 7]);

    let chat = host_bytes(&HostMsg::Chat {
        friend: 10,
        flags: 0,
        lines: vec![line(1, "")],
    });
    for (at, count) in [(8, 16), (18, 2), (19, 3), (20, 2)] {
        assert_eq!(allowed(&chat, at, host_reads), upto(count), "chat {at}");
    }
    let said = host_bytes(&HostMsg::Said {
        request: 0,
        friend: 1,
        why: SayWhy::Sent,
        code: 0,
    });
    assert_eq!(allowed(&said, 12, host_reads), upto(8), "why");

    let pair = |kind, id: u8| frame(kind, &[0, id, 0, 0, 0]);
    assert_eq!(allowed(&pair(0x16, 0), 4, host_reads), [1, 3, 4, 5], "show");
    assert_eq!(allowed(&pair(0x16, 9), 4, host_reads), [2, 3], "show");
    assert_eq!(allowed(&pair(0x8C, 0), 4, ui_reads), [0, 1], "look");
    assert_eq!(allowed(&pair(0x8C, 9), 4, ui_reads), [2], "look");
    // Store, Cart, Community, Market, Workshop, Chat, Requests, News, Support, Inventory.
    let without = [1, 3, 4, 6, 7, 8, 9, 10, 11, 12];
    assert_eq!(allowed(&pair(0x91, 0), 4, ui_reads), without);
    assert_eq!(allowed(&pair(0x91, 9), 4, ui_reads), [2, 5, 7]);

    let own = |what| allowed(&frame(0x8D, &[what, 0]), 5, ui_reads);
    assert_eq!(own(1), [1, 2, 3], "a state, but not Unset");
    assert_eq!(own(2), [0, 1, 2]);
    assert_eq!(own(3), [0, 1]);
    assert!([0, 4, 255].iter().all(|&what| own(what).is_empty()));
}

#[test]
fn nobody_is_not_a_friend() {
    let nobody = FriendRow { id: 0, ..ROW };
    let mut list = FriendList::new();
    assert!(!list.push(&nobody));
    assert!(chat_load(0, 0, &[]).is_none());
    for msg in [
        HostMsg::Friend(pack_friend(&nobody)),
        HostMsg::FriendRows {
            flags: 0,
            rows: pack_friend(&nobody),
        },
        HostMsg::Unread(vec![(10, 1), (0, 1)]),
        HostMsg::Chat {
            friend: 0,
            flags: 0,
            lines: vec![],
        },
        HostMsg::Said {
            request: 1,
            friend: 0,
            why: SayWhy::Sent,
            code: 0,
        },
        HostMsg::Show(Show::Chat(0)),
    ] {
        refused(|out| write_host(out, &msg));
    }
    for msg in [
        UiMsg::Look(Look::Chat(0)),
        UiMsg::Say {
            request: 1,
            friend: 0,
            text: secret("a"),
        },
        UiMsg::Seen { friend: 0 },
        UiMsg::Older { friend: 0 },
        UiMsg::Web {
            page: Page::Profile,
            id: 0,
        },
    ] {
        refused(|out| write_ui(out, &msg));
    }
    for (kind, body) in [(0x8F, &[0; 4][..]), (0x90, &[0; 4])] {
        assert!(!ui_reads(&frame(kind, body)));
    }
}

#[test]
fn limits_hold_for_the_writer() {
    let two = [pack_friend(&ROW).as_bytes(), pack_friend(&ROW).as_bytes()].concat();
    let rows = |flags, rows: Vec<u8>| HostMsg::FriendRows {
        flags,
        rows: Secret::from_vec(rows),
    };
    let chat = |lines| HostMsg::Chat {
        friend: 10,
        flags: 0,
        lines,
    };
    for msg in [
        HostMsg::Social(Social { can: 4, ..SOCIAL }),
        HostMsg::Friend(Secret::from_vec(two.clone())),
        HostMsg::Friend(secret("")),
        rows(8, vec![]),
        rows(ROWS_NO_LIST, vec![]),
        rows(ROWS_FIRST | ROWS_LAST | ROWS_NO_LIST, two.clone()),
        rows(0, two[1..].to_vec()),
        rows(0, two.repeat(100)),
        HostMsg::Unread(vec![(10, 0)]),
        HostMsg::Unread(vec![(10, 1000)]),
        HostMsg::Unread(vec![(10, 1); 256]),
        HostMsg::Chat {
            friend: 10,
            flags: 16,
            lines: vec![],
        },
        chat((0..256).map(|n| line(n, "")).collect()),
        chat(vec![line(1, &"x".repeat(4078))]),
        chat(vec![line(1, &"x".repeat(70_000))]),
        chat(vec![line(1, "a\0b")]),
        chat(vec![Line {
            text: Secret::from_vec(vec![0xff]),
            ..line(1, "")
        }]),
    ] {
        refused(|out| write_host(out, &msg));
    }
    for msg in [
        UiMsg::Own(Own::State(Presence::Unset)),
        say(secret("")),
        say(secret(&"x".repeat(2001))),
        say(secret(&"x".repeat(70_000))),
        say(secret("a\0b")),
        say(Secret::from_vec(vec![0xff])),
        UiMsg::Web {
            page: Page::Cart,
            id: 1,
        },
        UiMsg::Web {
            page: Page::StoreApp,
            id: 0,
        },
    ] {
        refused(|out| write_ui(out, &msg));
    }
}

#[test]
fn limits_hold_for_the_reader() {
    let row = |name: &[u8], nick: &[u8], game: &[u8]| {
        let mut body = pack_friend(&ROW).as_bytes()[..30].to_vec();
        body.extend([name.len() as u8, nick.len() as u8, game.len() as u8]);
        body.extend([name, nick, game].concat());
        host_reads(&frame(0x12, &body))
    };
    let x = [b'x'; 129];
    assert!(row(&x[..128], &x[..128], &x[..64]));
    assert!(!row(&x, b"", b""));
    assert!(!row(b"", &x, b""));
    assert!(!row(b"", b"", &x[..65]));
    for bad in [&b"\0"[..], b"\xff"] {
        assert!(!row(bad, b"", b"") && !row(b"", bad, b"") && !row(b"", b"", bad));
    }

    let unread = |n: u8, count: u16| {
        let one = [&[10, 0, 0, 0], &count.to_le_bytes()[..]].concat();
        host_reads(&frame(0x13, &[&[n], &one.repeat(n.into())[..]].concat()))
    };
    assert!(unread(0, 1) && unread(255, 1) && unread(1, 999));
    assert!(!unread(1, 0) && !unread(1, 1000));

    let say = |len: u16, text: &[u8]| {
        let head = [7, 0, 0, 0, 10, 0, 0, 0];
        ui_reads(&frame(
            0x8E,
            &[&head, &len.to_le_bytes()[..], text].concat(),
        ))
    };
    assert!(say(1, b"a") && say(2000, &[b'x'; 2000]));
    assert!(!say(0, b"") && !say(0, b"a") && !say(2001, &[b'x'; 2001]));
    assert!(!say(2, b"a") && !say(1, b"ab"));
    assert!(!say(1, b"\0") && !say(1, b"\xff"));
}

#[test]
fn rows_cut_at_every_byte_are_malformed() {
    let one = pack_friend(&ROW);
    let one = one.as_bytes();
    let body = one.repeat(3);
    for cut in 0..=body.len() {
        let count = friend_rows(&body[..cut]).map(Iterator::count);
        let want = (cut % one.len() == 0).then_some(cut / one.len());
        assert_eq!(count, want, "cut at {cut}");
    }
    // The last row is bad, so not even the first one is returned.
    let mut bad = body.clone();
    bad[2 * one.len() + 4] = 4;
    assert!(friend_rows(&bad).is_none());
}

/// The flags of each frame, and all rows as the bytes they were packed to.
fn read_list(load: &SocialLoad) -> (Vec<u8>, Vec<Vec<u8>>) {
    let bytes = load_bytes(load);
    let mut stream = &bytes[..];
    let (mut all_flags, mut all_rows) = (Vec::new(), Vec::new());
    while let Some(msg) = read_host(&mut stream).unwrap() {
        let HostMsg::FriendRows { flags, rows } = msg else {
            panic!("{msg:?}");
        };
        all_flags.push(flags);
        let rows = friend_rows(rows.as_bytes()).unwrap();
        all_rows.extend(rows.map(|row| pack_friend(&row).as_bytes().to_vec()));
    }
    (all_flags, all_rows)
}

#[test]
fn a_list_arrives_whole_and_in_order() {
    let text = "n".repeat(128);
    let mut list = FriendList::new();
    let mut want = Vec::new();
    for n in 1..=2500u32 {
        let row = FriendRow {
            id: n.wrapping_mul(0x9E37_79B9),
            relation: Relation::from_u8((n % 3 + 1) as u8).unwrap(),
            mood: Mood::from_u8((n % 5) as u8).unwrap(),
            app: n,
            avatar: [n as u8; 20],
            name: &text[..n as usize % 129],
            nick: &text[..n as usize * 7 % 129],
            game: &text[..n as usize % 65],
        };
        assert!(list.push(&row));
        want.push(pack_friend(&row).as_bytes().to_vec());
    }
    assert!(!list.push(&ROW), "row 2,501");
    let (flags, rows) = read_list(&list.finish());
    assert!(rows == want);
    let (last, others) = flags.split_last().unwrap();
    assert_eq!((others[0], *last), (ROWS_FIRST, ROWS_LAST));
    assert!(others[1..].iter().all(|&flags| flags == 0));
}

#[test]
fn an_empty_list_is_not_a_missing_one() {
    let empty = FriendList::new().finish();
    assert_eq!(read_list(&empty), (vec![3], vec![]));
    assert_eq!(read_list(&FriendList::missing()), (vec![7], vec![]));
}

#[test]
fn texts_of_a_row_are_cut_to_what_the_window_accepts() {
    let long = "\u{20ac}".repeat(100);
    let packed = pack_friend(&FriendRow {
        name: &long,
        nick: "a\0b",
        game: &long,
        ..ROW
    });
    let row = friend_rows(packed.as_bytes()).unwrap().next().unwrap();
    // Three bytes per character.
    assert_eq!((row.name.len(), row.nick, row.game.len()), (126, "a", 63));
    assert!(long.starts_with(row.name) && long.starts_with(row.game));
}

/// The flags of each frame, and all lines.
fn read_chat(load: &SocialLoad) -> (Vec<u8>, Vec<Line>) {
    let bytes = load_bytes(load);
    let mut stream = &bytes[..];
    let (mut all_flags, mut all_lines) = (Vec::new(), Vec::new());
    while let Some(msg) = read_host(&mut stream).unwrap() {
        let HostMsg::Chat {
            friend: 10,
            flags,
            lines,
        } = msg
        else {
            panic!("{msg:?}");
        };
        all_flags.push(flags);
        all_lines.extend(lines);
    }
    (all_flags, all_lines)
}

/// Puts the parts of each message together again.
fn messages(lines: &[Line]) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut open = false;
    for line in lines {
        let text = str::from_utf8(line.text.as_bytes()).unwrap();
        match out.last_mut() {
            Some((time, whole)) if open => {
                assert_eq!(*time, line.time);
                whole.push_str(text);
            }
            _ => out.push((line.time, text.to_owned())),
        }
        open = line.goes_on;
    }
    assert!(!open, "the end is missing");
    out
}

#[test]
fn lines_of_any_number_and_length_arrive_whole() {
    let flags = CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE;
    let many: Vec<Line> = (0..600).map(|n| line(n, "")).collect();
    let (frames, lines) = read_chat(&chat_load(10, flags, &many).unwrap());
    // 255 lines at most, although there is room for more.
    assert_eq!(frames, [CHAT_RESET, 0, CHAT_OLDER | CHAT_COMPLETE]);
    assert!(lines == many);

    // A character of three bytes lies across the end of a frame.
    for len in [4076, 4077, 4078, 8154, 8155, 16_383, 16_384] {
        let text = format!("{}{}", "x".repeat(len % 3), "\u{20ac}".repeat(len / 3));
        let long = [line(1, "a"), line(2, &text), line(3, "b")];
        let (_, lines) = read_chat(&chat_load(10, 0, &long).unwrap());
        let want = [(1, "a".into()), (2, text), (3, "b".into())];
        assert!(messages(&lines) == want, "{len}");
    }
}

#[test]
fn nothing_to_show_is_one_frame() {
    let (frames, lines) = read_chat(&chat_load(10, CHAT_RESET | CHAT_FAILED, &[]).unwrap());
    assert_eq!(frames, [CHAT_RESET | CHAT_FAILED]);
    assert!(lines.is_empty());
}

#[test]
fn a_message_above_16_kib_ends_with_dots() {
    for text in ["x".repeat(16_385), "\u{20ac}".repeat(10_000)] {
        let (_, lines) = read_chat(&chat_load(10, 0, &[line(1, &text)]).unwrap());
        let [(1, got)] = &messages(&lines)[..] else {
            panic!("not one message");
        };
        assert!((16_382..=16_384).contains(&got.len()));
        assert!(text.starts_with(got.strip_suffix("...").unwrap()));
    }
}

#[test]
fn a_chat_that_the_window_would_refuse_is_not_made() {
    assert!(chat_load(10, 16, &[]).is_none());
    assert!(chat_load(10, 0, &[line(1, "a\0b")]).is_none());
    let broken = Line {
        text: Secret::from_vec(vec![b'a', 0xff]),
        ..line(1, "")
    };
    assert!(chat_load(10, 0, &[broken]).is_none());
}
