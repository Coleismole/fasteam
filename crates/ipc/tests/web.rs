//! The messages between the host and the web program.

use std::io::{ErrorKind, Read};

use hushwisp_ipc::*;

fn to(m: &ToWeb) -> Vec<u8> {
    let mut out = Vec::new();
    write_to_web(&mut out, m).unwrap();
    out
}

fn from(m: &FromWeb) -> Vec<u8> {
    let mut out = Vec::new();
    write_from_web(&mut out, m).unwrap();
    out
}

fn to_reads(frame: &[u8]) -> bool {
    matches!(read_to_web(&mut &frame[..]), Ok(Some(_)))
}

fn from_reads(frame: &[u8]) -> bool {
    matches!(read_from_web(&mut &frame[..]), Ok(Some(_)))
}

fn all_to() -> Vec<ToWeb> {
    let mut all = vec![
        ToWeb::Hello {
            proto: PROTO,
            build: 0x1122_3344_5566_7788,
            mock: true,
            keep: false,
        },
        ToWeb::Focus,
        ToWeb::Bye,
    ];
    all.extend((1..=12).map(|v| {
        let page = Page::from_u8(v).unwrap();
        let id = match page {
            Page::StoreApp | Page::Profile | Page::Workshop => u32::MAX,
            _ => 0,
        };
        ToWeb::Open { page, id }
    }));
    all
}

fn all_from() -> Vec<FromWeb> {
    let mut all = vec![
        FromWeb::Hello {
            proto: PROTO,
            build: BUILD_ID,
        },
        FromWeb::Page(Show::Friends),
        FromWeb::Page(Show::Game(10)),
        FromWeb::Licence(10),
    ];
    for state in [WebState::Open, WebState::Payment, WebState::Failed] {
        all.extend((0..6).map(|v| FromWeb::State {
            state,
            why: WebWhy::from_u8(v).unwrap(),
        }));
    }
    all
}

#[test]
fn golden_vectors() {
    let open = ToWeb::Open {
        page: Page::StoreApp,
        id: 10,
    };
    let want = [5, 0, 2, 0, 2, 10, 0, 0, 0];
    assert_eq!(to(&open), want);
    assert_eq!(read_to_web(&mut &want[..]).unwrap(), Some(open));

    let failed = FromWeb::State {
        state: WebState::Failed,
        why: WebWhy::NoRuntime,
    };
    let want = [2, 0, 0x82, 0, 4, 1];
    assert_eq!(from(&failed), want);
    assert_eq!(read_from_web(&mut &want[..]).unwrap(), Some(failed));
}

#[test]
fn every_message_round_trips() {
    let stream: Vec<u8> = all_to().iter().flat_map(to).collect();
    let mut r = &stream[..];
    for m in all_to() {
        assert_eq!(read_to_web(&mut r).unwrap(), Some(m));
    }
    assert_eq!(read_to_web(&mut r).unwrap(), None);

    let stream: Vec<u8> = all_from().iter().flat_map(from).collect();
    let mut r = &stream[..];
    for m in all_from() {
        assert_eq!(read_from_web(&mut r).unwrap(), Some(m));
    }
    assert_eq!(read_from_web(&mut r).unwrap(), None);
}

#[test]
fn debug_shows_the_name_only() {
    let names = all_to()
        .iter()
        .map(|m| format!("{m:?}"))
        .collect::<Vec<_>>();
    let from = all_from()
        .iter()
        .map(|m| format!("{m:?}"))
        .collect::<Vec<_>>();
    for name in names.iter().chain(&from) {
        assert!(name.bytes().all(|b| b.is_ascii_alphabetic()), "{name}");
    }
}

/// The spec counts on the window and the web program not taking the messages of each other.
#[test]
fn window_and_web_program_do_not_understand_each_other() {
    let hello = HostMsg::Hello {
        proto: PROTO,
        build: BUILD_ID,
        mock: true,
    };
    let mut for_window = Vec::new();
    write_host(&mut for_window, &hello).unwrap();
    assert!(!to_reads(&for_window), "the first message already");
    let host_reads = |frame: &[u8]| matches!(read_host(&mut &frame[..]), Ok(Some(_)));
    let ui_reads = |frame: &[u8]| matches!(read_ui(&mut &frame[..]), Ok(Some(_)));
    // `Focus` looks the same for both. It carries nothing, and it never comes first.
    for m in all_to() {
        assert_eq!(host_reads(&to(&m)), m == ToWeb::Focus, "{m:?}");
    }
    // So does the answer to the greeting. The host knows whom it has started.
    for m in all_from() {
        let greeting = matches!(m, FromWeb::Hello { .. });
        assert_eq!(ui_reads(&from(&m)), greeting, "{m:?}");
    }
    for m in all_to() {
        assert!(!from_reads(&to(&m)));
    }
    for m in all_from() {
        assert!(!to_reads(&from(&m)));
    }

    // Messages with a private text or an id of the window.
    let line = Line {
        time: 1,
        ordinal: 0,
        from_me: false,
        kind: LineKind::Text,
        goes_on: false,
        text: Secret::from_vec(b"Hi".to_vec()),
    };
    for m in [
        HostMsg::Social(Social::START),
        HostMsg::Unread(vec![(10, 1)]),
        HostMsg::Chat {
            friend: 10,
            flags: 0,
            lines: vec![line],
        },
        HostMsg::Show(Show::Friends),
        HostMsg::State(Snapshot::START),
        HostMsg::Denied(Denial::Payment),
        HostMsg::Bye(ByeReason::Quit),
    ] {
        let mut frame = Vec::new();
        write_host(&mut frame, &m).unwrap();
        assert!(!to_reads(&frame), "{m:?}");
    }
    for m in [
        UiMsg::Resume,
        UiMsg::Quit,
        UiMsg::Look(Look::Friends),
        UiMsg::Seen { friend: 10 },
        UiMsg::Web {
            page: Page::Store,
            id: 0,
        },
    ] {
        let mut frame = Vec::new();
        write_ui(&mut frame, &m).unwrap();
        assert!(!from_reads(&frame), "{m:?}");
    }
}

#[test]
fn what_the_format_does_not_allow_is_neither_written_nor_read() {
    for m in [
        FromWeb::Page(Show::Chat(10)),
        FromWeb::Page(Show::Games),
        FromWeb::Licence(0),
        FromWeb::State {
            state: WebState::Closed,
            why: WebWhy::None,
        },
        FromWeb::State {
            state: WebState::Starting,
            why: WebWhy::None,
        },
    ] {
        let mut out = Vec::new();
        let error = write_from_web(&mut out, &m).unwrap_err();
        assert_eq!((error.kind(), out.len()), (ErrorKind::InvalidInput, 0));
    }
    let bad = ToWeb::Open {
        page: Page::Store,
        id: 10,
    };
    assert!(write_to_web(&mut Vec::new(), &bad).is_err());

    for v in 0..=u8::MAX {
        assert_eq!(from_reads(&[2, 0, 0x82, 0, v, 0]), (2..=4).contains(&v));
        assert_eq!(from_reads(&[2, 0, 0x82, 0, 2, v]), v < 6);
        assert_eq!(
            from_reads(&[5, 0, 0x83, 0, v, 0, 0, 0, 0]),
            v == 1 || v == 3
        );
        assert_eq!(from_reads(&[5, 0, 0x83, 0, v, 9, 0, 0, 0]), v == 3);
        let page = [5, 0, 2, 0, v, 0, 0, 0, 0];
        let plain = (1..=12).contains(&v) && v != 2 && v != 5;
        assert_eq!(to_reads(&page), plain, "page {v}");
        let page = [5, 0, 2, 0, v, 9, 0, 0, 0];
        assert_eq!(to_reads(&page), [2, 5, 7].contains(&v), "page {v}");
        let mut hello = to(&all_to()[0]);
        for at in [14, 15] {
            hello[at] = v;
            assert_eq!(to_reads(&hello), v < 2, "byte {at}");
            hello[at] = 0;
        }
    }
}

#[test]
fn cut_long_and_random_frames_are_refused_without_a_panic() {
    let good: Vec<_> = all_to().iter().map(to).collect();
    for frame in &good {
        assert!((1..frame.len()).all(|cut| !to_reads(&frame[..cut])));
    }
    let good: Vec<_> = all_from().iter().map(from).collect();
    for frame in &good {
        assert!((1..frame.len()).all(|cut| !from_reads(&frame[..cut])));
    }
    // A body above the limit is refused before it is read.
    let long = [&[1, 0x10, 1, 0][..], &[0; 5000]].concat();
    let mut r = &long[..];
    assert!(matches!(read_to_web(&mut r), Err(ReadError::Protocol)));
    assert_eq!(r.bytes().count(), 5000);

    // Xorshift: the same numbers in every run.
    let mut seed = 0x5EED_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as u8
    };
    let heads = [
        [12, 0, 1, 0],
        [5, 0, 2, 0],
        [0, 0, 3, 0],
        [10, 0, 0x81, 0],
        [2, 0, 0x82, 0],
        [5, 0, 0x83, 0],
    ];
    let mut decoded = 0;
    for round in 0..100_000 {
        let mut frame: Vec<u8> = (0..16).map(|_| next()).collect();
        if round % 2 == 0 {
            // Small numbers, so that some of the values make sense.
            frame.iter_mut().for_each(|b| *b %= 12);
            frame[..4].copy_from_slice(&heads[round / 2 % heads.len()]);
        }
        if let Ok(Some(m)) = read_to_web(&mut &frame[..]) {
            assert_eq!(read_to_web(&mut &to(&m)[..]).unwrap(), Some(m));
            decoded += 1;
        }
        if let Ok(Some(m)) = read_from_web(&mut &frame[..]) {
            assert_eq!(read_from_web(&mut &from(&m)[..]).unwrap(), Some(m));
            decoded += 1;
        }
    }
    assert!(decoded > 1000, "only {decoded}");
}
