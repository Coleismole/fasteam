use std::io::{self, Cursor, ErrorKind, Read, Write};

use fasteam_ipc::*;

const HELLO_GOLDEN: [u8; 15] = [
    0x0B, 0x00, 0x01, 0x00, 0x01, 0x00, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0x01,
];
const STATE_GOLDEN: [u8; 12] = [
    0x08, 0x00, 0x02, 0x00, 0x03, 0x03, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00,
];

/// Every variant with every enum value at least once.
fn host_messages() -> Vec<HostMsg> {
    let mut all = vec![
        HostMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
            mock: false,
        },
        HostMsg::Hello {
            proto: u16::MAX,
            build: u64::MAX,
            mock: true,
        },
        HostMsg::State(Snapshot::START),
        HostMsg::Focus,
    ];
    let start = Snapshot::START;
    all.extend((0..4).map(|v| {
        HostMsg::State(Snapshot {
            state: CoreState::from_u8(v).unwrap(),
            detail: 0x1234,
            ..start
        })
    }));
    all.extend((0..6).map(|v| {
        HostMsg::State(Snapshot {
            park: ParkReason::from_u8(v).unwrap(),
            games: 0xFEDC,
            ..start
        })
    }));
    all.extend((0..3).map(|v| {
        HostMsg::State(Snapshot {
            trust: Trust::from_u8(v).unwrap(),
            logon: Logon::from_u8(v).unwrap(),
            ..start
        })
    }));
    all.extend((0..2).map(|v| HostMsg::Denied(Denial::from_u8(v).unwrap())));
    all.extend((0..2).map(|v| HostMsg::Bye(ByeReason::from_u8(v).unwrap())));
    all
}

fn ui_messages() -> Vec<UiMsg> {
    vec![
        UiMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
        },
        UiMsg::Hello {
            proto: 0x0102,
            build: 0x1122_3344_5566_7788,
        },
        UiMsg::Resume,
        UiMsg::Quit,
    ]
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

fn host_rejects(bytes: &[u8]) -> bool {
    matches!(read_host(&mut &bytes[..]), Err(ReadError::Protocol))
}

fn ui_rejects(bytes: &[u8]) -> bool {
    matches!(read_ui(&mut &bytes[..]), Err(ReadError::Protocol))
}

/// Hands out `first` bytes, then one interruption, then the rest.
struct Split<'a> {
    parts: [&'a [u8]; 2],
    interrupted: bool,
}

impl<'a> Split<'a> {
    fn new(bytes: &'a [u8], first: usize) -> Self {
        let (a, b) = bytes.split_at(first);
        Split {
            parts: [a, b],
            interrupted: false,
        }
    }
}

impl Read for Split<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.parts[0].is_empty() {
            return self.parts[0].read(buf);
        }
        if !self.interrupted {
            self.interrupted = true;
            return Err(ErrorKind::Interrupted.into());
        }
        self.parts[1].read(buf)
    }
}

/// Hands out one byte per call.
struct OneByte<'a>(&'a [u8]);

impl Read for OneByte<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(1);
        self.0.read(&mut buf[..n])
    }
}

#[test]
fn every_message_round_trips() {
    // All in one stream, so a frame that reads too much or too little shows up.
    let mut stream = Vec::new();
    for m in host_messages() {
        write_host(&mut stream, &m).unwrap();
    }
    let mut r = Cursor::new(stream);
    for m in host_messages() {
        assert_eq!(read_host(&mut r).unwrap(), Some(m));
    }
    assert_eq!(read_host(&mut r).unwrap(), None);

    let mut stream = Vec::new();
    for m in ui_messages() {
        write_ui(&mut stream, &m).unwrap();
    }
    let mut r = Cursor::new(stream);
    for m in ui_messages() {
        assert_eq!(read_ui(&mut r).unwrap(), Some(m));
    }
    assert_eq!(read_ui(&mut r).unwrap(), None);
}

#[test]
fn golden_vectors() {
    let hello = HostMsg::Hello {
        proto: 1,
        build: 0x1122_3344_5566_7788,
        mock: true,
    };
    assert_eq!(host_bytes(&hello), HELLO_GOLDEN);
    assert_eq!(read_host(&mut &HELLO_GOLDEN[..]).unwrap(), Some(hello));

    let state = HostMsg::State(Snapshot {
        state: CoreState::Parked,
        park: ParkReason::Refused,
        detail: 0x0102,
        trust: Trust::Unknown,
        logon: Logon::Out,
        games: 0,
    });
    assert_eq!(host_bytes(&state), STATE_GOLDEN);
    assert_eq!(read_host(&mut &STATE_GOLDEN[..]).unwrap(), Some(state));
}

#[test]
fn a_frame_is_one_write_then_a_flush() {
    #[derive(Default)]
    struct Calls(Vec<&'static str>);
    impl Write for Calls {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.push("write");
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.push("flush");
            Ok(())
        }
    }

    for m in host_messages() {
        let mut calls = Calls::default();
        write_host(&mut calls, &m).unwrap();
        assert_eq!(calls.0, ["write", "flush"]);
    }
    for m in ui_messages() {
        let mut calls = Calls::default();
        write_ui(&mut calls, &m).unwrap();
        assert_eq!(calls.0, ["write", "flush"]);
    }
}

#[test]
fn random_buffers_never_panic() {
    // SplitMix64: a fixed seed keeps a failure reproducible.
    let mut seed = 0x5EED_u64;
    let mut next = move || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let kinds = [0x01, 0x02, 0x03, 0x04, 0x05, 0x81, 0x82, 0x83];
    let lengths = [11, 8, 0, 1, 1, 10, 0, 0];
    let mut decoded = 0;

    for i in 0..100_000 {
        let mut buf = vec![0; (next() % 40) as usize];
        buf.fill_with(|| next() as u8);
        // Pure noise almost never passes the header check, so give half of the
        // buffers a valid header.
        if i % 2 == 0 && buf.len() >= 4 {
            let pick = (next() % 8) as usize;
            buf[..4].copy_from_slice(&[lengths[pick], 0, kinds[pick], 0]);
        }

        let mut r = &buf[..];
        while let Ok(Some(m)) = read_host(&mut r) {
            assert_eq!(read_host(&mut &host_bytes(&m)[..]).unwrap(), Some(m));
            decoded += 1;
        }
        let mut r = &buf[..];
        while let Ok(Some(m)) = read_ui(&mut r) {
            assert_eq!(read_ui(&mut &ui_bytes(&m)[..]).unwrap(), Some(m));
            decoded += 1;
        }
    }
    assert!(decoded > 1000, "only {decoded} frames got past the header");
}

#[test]
fn bad_lengths_are_rejected() {
    for good in host_messages().iter().map(host_bytes) {
        for len in 0..=u16::MAX {
            if usize::from(len) == good.len() - 4 {
                continue;
            }
            // Enough bytes follow, so only the length itself can be the reason.
            let mut bad = good.clone();
            bad[..2].copy_from_slice(&len.to_le_bytes());
            let mut r = (&bad[..]).chain(io::repeat(0));
            assert!(matches!(read_host(&mut r), Err(ReadError::Protocol)));
        }
    }
    for good in ui_messages().iter().map(ui_bytes) {
        for len in 0..=u16::MAX {
            if usize::from(len) == good.len() - 4 {
                continue;
            }
            let mut bad = good.clone();
            bad[..2].copy_from_slice(&len.to_le_bytes());
            let mut r = (&bad[..]).chain(io::repeat(0));
            assert!(matches!(read_ui(&mut r), Err(ReadError::Protocol)));
        }
    }
}

#[test]
fn a_bad_header_is_rejected_without_reading_the_body() {
    let header = [0x01, 0x10, 0x01, 0x00]; // 4097 bytes
    let mut r = Cursor::new([&header[..], &[0; 5000]].concat());
    assert!(matches!(read_host(&mut r), Err(ReadError::Protocol)));
    assert_eq!(r.position(), 4);
}

#[test]
fn unknown_kinds_and_the_wrong_direction_are_rejected() {
    for kind in 0..=u8::MAX {
        for len in [0, 1, 8, 10, 11] {
            let mut frame = vec![len, 0, kind, 0];
            frame.resize(4 + usize::from(len), 0);
            if !(0x01..=0x05).contains(&kind) {
                assert!(host_rejects(&frame), "host kind {kind:#x}");
            }
            if !(0x81..=0x83).contains(&kind) {
                assert!(ui_rejects(&frame), "ui kind {kind:#x}");
            }
        }
    }
}

#[test]
fn bad_enum_values_and_bools_are_rejected() {
    let state = host_bytes(&HostMsg::State(Snapshot::START));
    let hello = host_bytes(&host_messages()[0]);
    let denied = host_bytes(&HostMsg::Denied(Denial::GamesRunning));
    let bye = host_bytes(&HostMsg::Bye(ByeReason::Quit));
    // Frame, offset of the value in it, number of valid values.
    let cases = [
        (&state, 4, 4),
        (&state, 5, 6),
        (&state, 8, 3),
        (&state, 9, 3),
        (&hello, 14, 2),
        (&denied, 4, 2),
        (&bye, 4, 2),
    ];
    for (good, at, valid) in cases {
        for v in 0..=u8::MAX {
            let mut frame = good.clone();
            frame[at] = v;
            assert_eq!(host_rejects(&frame), v >= valid, "offset {at}, value {v}");
        }
    }
}

#[test]
fn a_non_zero_byte_3_is_rejected() {
    for v in 1..=u8::MAX {
        for mut frame in host_messages().iter().map(host_bytes) {
            frame[3] = v;
            assert!(host_rejects(&frame));
        }
        for mut frame in ui_messages().iter().map(ui_bytes) {
            frame[3] = v;
            assert!(ui_rejects(&frame));
        }
    }
}

#[test]
fn truncated_frames_are_rejected_and_clean_eof_is_none() {
    for frame in host_messages().iter().map(host_bytes) {
        for cut in 1..frame.len() {
            assert!(host_rejects(&frame[..cut]));
        }
    }
    for frame in ui_messages().iter().map(ui_bytes) {
        for cut in 1..frame.len() {
            assert!(ui_rejects(&frame[..cut]));
        }
    }
    assert_eq!(read_host(&mut io::empty()).unwrap(), None);
    assert_eq!(read_ui(&mut io::empty()).unwrap(), None);
}

#[test]
fn frames_split_anywhere_still_decode() {
    for m in host_messages() {
        let frame = host_bytes(&m);
        for at in 0..=frame.len() {
            assert_eq!(read_host(&mut Split::new(&frame, at)).unwrap(), Some(m));
        }
        assert_eq!(read_host(&mut OneByte(&frame)).unwrap(), Some(m));
    }
    for m in ui_messages() {
        let frame = ui_bytes(&m);
        for at in 0..=frame.len() {
            assert_eq!(read_ui(&mut Split::new(&frame, at)).unwrap(), Some(m));
        }
        assert_eq!(read_ui(&mut OneByte(&frame)).unwrap(), Some(m));
    }
}

#[test]
fn io_errors_stay_io_errors() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(ErrorKind::PermissionDenied.into())
        }
    }
    let frame = host_bytes(&HostMsg::State(Snapshot::START));
    for intact in [0, 2, 4, 7] {
        let mut r = (&frame[..intact]).chain(Broken);
        match read_host(&mut r) {
            Err(ReadError::Io(e)) => assert_eq!(e.kind(), ErrorKind::PermissionDenied),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_closed_pipe_is_a_clean_eof() {
    let (mut rx, mut tx) = io::pipe().unwrap();
    write_ui(&mut tx, &UiMsg::Resume).unwrap();
    drop(tx);
    assert_eq!(read_ui(&mut rx).unwrap(), Some(UiMsg::Resume));
    assert_eq!(read_ui(&mut rx).unwrap(), None);
}
