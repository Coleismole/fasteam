use std::io::{self, Cursor, ErrorKind, Read, Write};

use hushwisp_ipc::*;

const HELLO_GOLDEN: [u8; 15] = [
    0x0B, 0x00, 0x01, 0x00, 0x06, 0x00, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0x01,
];
const STATE_GOLDEN: [u8; 12] = [
    0x08, 0x00, 0x02, 0x00, 0x03, 0x03, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00,
];

const ROWS_GOLDEN: [u8; 31] = [
    0x1B, 0x00, 0x08, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x0D, 0x5A, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x04, 0x03, 0x02, 0x01, 0x02, 0x05, 0x41, 0x62, 0x61, 0x2E, 0x6A, 0x70, 0x67,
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
            ..start
        })
    }));
    all.extend((0..4).map(|v| {
        HostMsg::State(Snapshot {
            logon: Logon::from_u8(v).unwrap(),
            ..start
        })
    }));
    all.extend((0..4).map(|v| HostMsg::Denied(Denial::from_u8(v).unwrap())));
    all.extend((0..3).map(|v| HostMsg::Bye(ByeReason::from_u8(v).unwrap())));
    all.extend((0..9).map(|v| {
        HostMsg::Auth(AuthView {
            stage: Stage::from_u8(v).unwrap(),
            ways: v,
            ..no_view()
        })
    }));
    all.extend((0..22).map(|v| {
        HostMsg::Auth(AuthView {
            note: Note::from_u8(v).unwrap(),
            code: -i32::from(v),
            ..no_view()
        })
    }));
    all.push(HostMsg::Auth(longest_view()));
    all.push(HostMsg::LibStart);
    all.push(HostMsg::Rows(ROWS_GOLDEN[4..].to_vec()));
    all.push(HostMsg::Rows(
        [&ROWS_GOLDEN[4..], &ROWS_GOLDEN[4..]].concat(),
    ));
    all.push(HostMsg::LibEnd {
        count: u32::MAX,
        unknown: 7,
        utc_offset_min: i16::MIN,
    });
    all.extend((0..3).map(|v| HostMsg::LibNone(LibGap::from_u8(v).unwrap())));
    all.extend(content_messages());
    all.extend(social_messages());
    all.push(HostMsg::Update(Update::OFF));
    all.push(HostMsg::Update(UPDATE));
    all.push(HostMsg::Pc(Pc {
        steam: true,
        installed: false,
        autostart: true,
    }));
    all
}

const UPDATE: Update = Update {
    state: UpdateState::Found,
    why: UpdateWhy::CoreStuck,
    version: [0, 6, u16::MAX],
    date: *b"2027-02-01",
    size: 13_631_488,
    percent: 100,
    choice: UpdateChoice::Daily,
    last_look: 0x0102_0304_0506_0708,
};

/// The enums are run through value by value in `social.rs`.
fn social_messages() -> Vec<HostMsg> {
    let text = "\u{20ac}".repeat(128);
    let row = |id, name| {
        pack_friend(&FriendRow {
            id,
            relation: Relation::Friend,
            mood: Mood::Online,
            app: 0,
            avatar: [7; 20],
            name,
            nick: name,
            game: name,
        })
    };
    let two = [row(10, "Ab").as_bytes(), row(u32::MAX, &text).as_bytes()].concat();
    let rows = |flags, rows| HostMsg::FriendRows {
        flags,
        rows: Secret::from_vec(rows),
    };
    let line = |text: &str| Line {
        time: 256,
        ordinal: 1,
        from_me: true,
        kind: LineKind::Text,
        goes_on: false,
        text: Secret::from_vec(text.into()),
    };
    let chat = |lines| HostMsg::Chat {
        friend: 10,
        flags: CHAT_RESET | CHAT_COMPLETE,
        lines,
    };
    vec![
        HostMsg::Social(Social::START),
        rows(ROWS_FIRST, two),
        rows(ROWS_FIRST | ROWS_LAST, vec![]),
        rows(ROWS_FIRST | ROWS_LAST | ROWS_NO_LIST, vec![]),
        HostMsg::Friend(row(10, "")),
        HostMsg::Friend(row(10, &text)),
        HostMsg::Unread(vec![]),
        HostMsg::Unread(vec![(u32::MAX, 999); 255]),
        chat(vec![]),
        chat(vec![line("Hi"), line("")]),
        chat(vec![line(&"x".repeat(4077))]),
        HostMsg::Said {
            request: u32::MAX,
            friend: 10,
            why: SayWhy::Failed,
            code: -2,
        },
        HostMsg::Show(Show::Friends),
        HostMsg::Show(Show::Chat(10)),
        HostMsg::Show(Show::Game(u32::MAX)),
        HostMsg::Show(Show::Downloads),
        HostMsg::Show(Show::Games),
    ]
}

fn content_messages() -> Vec<HostMsg> {
    let mut all = vec![
        HostMsg::Downloads(no_downloads()),
        HostMsg::Downloads(Downloads {
            held: true,
            rate: u32::MAX,
            limit_kbps: 5000,
            entries: vec![ENTRY; 32],
            ..no_downloads()
        }),
        HostMsg::Folders(vec![]),
        HostMsg::Folders(vec![folder(&"p".repeat(120)); 26]),
        HostMsg::App(app_info("")),
        HostMsg::App(AppInfo {
            flags: INSTALLED | UPDATE_NEEDED | INSTALL_KNOWN | PARTLY,
            can: CAN_INSTALL | CAN_UPDATE | CAN_VERIFY | CAN_UNINSTALL,
            needed: u64::MAX,
            ..app_info(&"p".repeat(255))
        }),
        HostMsg::RowState {
            id: u32::MAX,
            flags: PARTLY,
        },
    ];
    all.extend((0..3).map(|v| {
        HostMsg::Downloads(Downloads {
            reach: Reach::from_u8(v).unwrap(),
            ..no_downloads()
        })
    }));
    all.extend((0..4).map(|v| {
        HostMsg::Downloads(Downloads {
            run: Run::from_u8(v).unwrap(),
            ..no_downloads()
        })
    }));
    // The three shorter enums start again from the front.
    all.push(HostMsg::Downloads(Downloads {
        entries: (0..18)
            .map(|v| Entry {
                act: Act::from_u8(v % 9 + 1).unwrap(),
                step: Step::from_u8(v % 5).unwrap(),
                part: Part::from_u8(v % 4).unwrap(),
                why: Why::from_u8(v).unwrap(),
                code: 255 - v,
                total: u64::MAX,
                ..ENTRY
            })
            .collect(),
        ..no_downloads()
    }));
    all.extend((0..18).map(|v| HostMsg::Done {
        request: u32::MAX,
        app: 10,
        why: Why::from_u8(v).unwrap(),
        code: v,
    }));
    all
}

const ENTRY: Entry = Entry {
    id: 10,
    act: Act::Install,
    step: Step::Running,
    part: Part::Download,
    why: Why::None,
    code: 0,
    done: 256,
    total: 1024,
};

fn no_downloads() -> Downloads {
    Downloads {
        reach: Reach::Change,
        run: Run::Running,
        held: false,
        rate: 1000,
        limit_kbps: LIMIT_OF_STEAM,
        entries: vec![],
    }
}

fn folder(path: &str) -> Folder {
    Folder {
        index: 0,
        usable: true,
        free: 256,
        total: 1024,
        path: path.to_owned(),
    }
}

fn app_info(path: &str) -> AppInfo {
    AppInfo {
        id: 10,
        flags: INSTALLED | INSTALL_KNOWN,
        can: CAN_VERIFY | CAN_UNINSTALL,
        why: Why::None,
        needed: 0,
        on_disk: 1024,
        path: path.to_owned(),
    }
}

fn no_view() -> AuthView {
    AuthView {
        attempt: 0,
        stage: Stage::Unknown,
        note: Note::None,
        code: 0,
        ways: 0,
        seen: false,
        expires_days: -1,
        url: String::new(),
        hint: String::new(),
        account: String::new(),
    }
}

/// Every text at its limit.
fn longest_view() -> AuthView {
    AuthView {
        attempt: u32::MAX,
        code: i32::MIN,
        ways: WAY_EMAIL_CODE | WAY_APP_CODE | WAY_PHONE | WAY_EMAIL_LINK,
        seen: true,
        expires_days: i16::MAX,
        url: "u".repeat(200),
        hint: "\u{e9}".repeat(32),
        account: "a".repeat(64),
        ..no_view()
    }
}

fn password(account: &str, password: &str) -> UiMsg {
    UiMsg::StartPassword {
        account: account.to_owned(),
        password: Secret::from_vec(password.into()),
    }
}

fn code(kind: CodeKind, code: &str) -> UiMsg {
    UiMsg::GuardCode {
        attempt: 7,
        kind,
        code: Secret::from_vec(code.into()),
    }
}

fn change(act: Act, app: u32, arg: u32) -> UiMsg {
    UiMsg::Change {
        request: 7,
        act,
        app,
        arg,
    }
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
        UiMsg::StartQr,
        password("a", "p"),
        password(&"a".repeat(64), &"\u{20ac}".repeat(81)),
        password(&"\u{e9}".repeat(32), &"p".repeat(245)),
        code(CodeKind::Email, "0"),
        code(CodeKind::App, "0123456789ABCXYZ"),
        UiMsg::CancelSignIn { attempt: u32::MAX },
        UiMsg::SignOut,
        UiMsg::UseSaved,
        UiMsg::Watch(Watch::Nothing),
        UiMsg::Watch(Watch::Downloads),
        UiMsg::Watch(Watch::App(u32::MAX)),
        change(Act::Install, u32::MAX, 0),
        change(Act::Install, 10, 0xFFFF),
        change(Act::Update, 10, 0),
        change(Act::Verify, 10, 0),
        change(Act::Uninstall, 10, 0),
        change(Act::Remove, 10, 0),
        change(Act::First, 10, 0),
        change(Act::Pause, 0, 0),
        change(Act::Resume, 0, 0),
        change(Act::Limit, 0, 0),
        change(Act::Limit, 0, 100_000_000),
        change(Act::Limit, 0, LIMIT_OF_STEAM),
        UiMsg::Look(Look::Nothing),
        UiMsg::Look(Look::Friends),
        UiMsg::Look(Look::Chat(u32::MAX)),
        UiMsg::Own(Own::State(Presence::Offline)),
        UiMsg::Own(Own::Notices(Notify::Off)),
        UiMsg::Own(Own::KeepWeb(true)),
        say("\u{e9}"),
        say(&"x".repeat(2000)),
        UiMsg::Seen { friend: 10 },
        UiMsg::Older { friend: 10 },
        web_page(Page::Store, 0),
        web_page(Page::Profile, u32::MAX),
        UiMsg::WebFront,
        UiMsg::Update(UpdateAct::Look),
        UiMsg::Update(UpdateAct::Install([0, 6, u16::MAX])),
        UiMsg::Update(UpdateAct::Cancel),
        UiMsg::Update(UpdateAct::Skip([1, 0, 0])),
        UiMsg::Update(UpdateAct::OpenPage),
        UiMsg::SetUpdates(UpdateChoice::Off),
        UiMsg::SetUpdates(UpdateChoice::Daily),
        UiMsg::SetAutostart(true),
        UiMsg::Accept { text: WELCOME },
        UiMsg::FindSteam,
        UiMsg::Open(Link::GetSteam),
        UiMsg::Open(Link::Licences),
    ]
}

fn say(text: &str) -> UiMsg {
    UiMsg::Say {
        request: 7,
        friend: 10,
        text: Secret::from_vec(text.into()),
    }
}

fn web_page(page: Page, id: u32) -> UiMsg {
    UiMsg::Web { page, id }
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
        proto: 6,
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

/// Spaces are only for reading.
fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

#[test]
fn golden_vectors_of_the_sign_in_and_the_library() {
    let qr = AuthView {
        attempt: 7,
        stage: Stage::Qr,
        url: "https://s.team/q/1/2".to_owned(),
        ..no_view()
    };
    let guard = AuthView {
        attempt: 9,
        stage: Stage::Guard,
        note: Note::BadCode,
        code: 88,
        ways: WAY_APP_CODE | WAY_PHONE,
        seen: true,
        ..no_view()
    };
    let end = HostMsg::LibEnd {
        count: 1,
        unknown: 0,
        utc_offset_min: -300,
    };
    for (msg, want) in [
        (
            HostMsg::Auth(qr),
            "25 00 06 00 07 00 00 00 03 00 00 00 00 00 00 00 FF FF 14 68 74 74 70 73 3A 2F 2F 73 \
             2E 74 65 61 6D 2F 71 2F 31 2F 32 00 00",
        ),
        (
            HostMsg::Auth(guard),
            "11 00 06 00 09 00 00 00 04 02 58 00 00 00 06 01 FF FF 00 00 00",
        ),
        (end, "0A 00 09 00 01 00 00 00 00 00 00 00 D4 FE"),
        (HostMsg::LibNone(LibGap::Unavailable), "01 00 0A 00 02"),
        (HostMsg::LibStart, "00 00 07 00"),
    ] {
        let want = hex(want);
        assert_eq!(host_bytes(&msg), want);
        assert_eq!(read_host(&mut &want[..]).unwrap(), Some(msg));
    }
    for (msg, want) in [
        (password("ab", "c d"), "07 00 85 00 02 61 62 03 63 20 64"),
        (
            code(CodeKind::App, "AB12C"),
            "0B 00 86 00 07 00 00 00 03 05 41 42 31 32 43",
        ),
        (
            UiMsg::CancelSignIn { attempt: 7 },
            "04 00 87 00 07 00 00 00",
        ),
        (UiMsg::StartQr, "00 00 84 00"),
        (UiMsg::SignOut, "00 00 88 00"),
        (UiMsg::UseSaved, "00 00 89 00"),
    ] {
        let want = hex(want);
        assert_eq!(ui_bytes(&msg), want);
        assert_eq!(read_ui(&mut &want[..]).unwrap(), Some(msg));
    }
}

#[test]
fn golden_vectors_of_the_downloads() {
    let downloads = Downloads {
        entries: vec![ENTRY],
        ..no_downloads()
    };
    for (msg, want) in [
        (
            HostMsg::Downloads(downloads),
            "25 00 0B 00 02 01 00 E8 03 00 00 FF FF FF FF 01 0A 00 00 00 01 01 00 00 00 00 01 00 \
             00 00 00 00 00 00 04 00 00 00 00 00 00",
        ),
        (
            HostMsg::Folders(vec![folder(r"D:\S")]),
            "19 00 0C 00 01 00 00 01 00 01 00 00 00 00 00 00 00 04 00 00 00 00 00 00 04 44 3A 5C \
             53",
        ),
        (
            HostMsg::App(app_info(r"D:\G")),
            "1C 00 0D 00 0A 00 00 00 05 0C 00 00 00 00 00 00 00 00 00 00 04 00 00 00 00 00 00 04 \
             44 3A 5C 47",
        ),
        (
            HostMsg::RowState { id: 10, flags: 5 },
            "05 00 0E 00 0A 00 00 00 05",
        ),
        (
            HostMsg::Done {
                request: 7,
                app: 10,
                why: Why::Eula,
                code: 0,
            },
            "0A 00 0F 00 07 00 00 00 0A 00 00 00 01 00",
        ),
    ] {
        let want = hex(want);
        assert_eq!(host_bytes(&msg), want);
        assert_eq!(read_host(&mut &want[..]).unwrap(), Some(msg));
    }
    for (msg, want) in [
        (UiMsg::Watch(Watch::App(10)), "05 00 8A 00 02 0A 00 00 00"),
        (
            change(Act::Install, 10, 0),
            "0D 00 8B 00 07 00 00 00 01 0A 00 00 00 00 00 00 00",
        ),
    ] {
        let want = hex(want);
        assert_eq!(ui_bytes(&msg), want);
        assert_eq!(read_ui(&mut &want[..]).unwrap(), Some(msg));
    }
}

#[test]
fn limits_of_the_downloads_hold_for_the_writer() {
    let app = |flags, can| AppInfo {
        flags,
        can,
        ..app_info("")
    };
    let entries = |n| Downloads {
        entries: vec![ENTRY; n],
        ..no_downloads()
    };
    for msg in [
        HostMsg::Downloads(entries(33)),
        HostMsg::Downloads(entries(256)),
        HostMsg::Folders(vec![folder(""); 27]),
        HostMsg::Folders(vec![folder(""); 256]),
        HostMsg::App(app(MINUTES_KNOWN, 0)),
        HostMsg::App(app(PLAYED_KNOWN, 0)),
        HostMsg::App(app(0, 16)),
        HostMsg::RowState {
            id: 10,
            flags: MINUTES_KNOWN,
        },
        HostMsg::RowState {
            id: 10,
            flags: PLAYED_KNOWN,
        },
    ] {
        refused(|out| write_host(out, &msg));
    }
    for (act, app, arg) in BAD_CHANGES {
        refused(|out| write_ui(out, &change(act, app, arg)));
    }
}

const BAD_CHANGES: [(Act, u32, u32); 13] = [
    (Act::Install, 10, 0x1_0000),
    (Act::Update, 10, 1),
    (Act::Verify, 10, 1),
    (Act::Uninstall, 10, 1),
    (Act::Remove, 10, 1),
    (Act::First, 10, 1),
    (Act::Pause, 10, 0),
    (Act::Pause, 0, 1),
    (Act::Resume, 10, 0),
    (Act::Resume, 0, 1),
    (Act::Limit, 10, 0),
    (Act::Limit, 0, 100_000_001),
    (Act::Limit, 0, LIMIT_OF_STEAM - 1),
];

#[test]
fn limits_of_the_downloads_hold_for_the_reader() {
    let one = host_bytes(&HostMsg::Downloads(Downloads {
        entries: vec![ENTRY],
        ..no_downloads()
    }));
    let (fixed, entry) = one[4..].split_at(12);
    let downloads = |n: u8| {
        let entries = entry.repeat(n.into());
        frame(0x0B, &[&fixed[..11], &[n], &entries[..]].concat())
    };
    assert!(!host_rejects(&downloads(32)));
    assert!(host_rejects(&downloads(33)));

    let folders = |n: u8, path: &[u8]| {
        let one = [&[0; 19][..], &str8(path)].concat();
        frame(0x0C, &[&[n], &one.repeat(n.into())[..]].concat())
    };
    assert!(!host_rejects(&folders(26, &[b'p'; 120])));
    assert!(host_rejects(&folders(27, b"")));
    assert!(host_rejects(&folders(1, &[b'p'; 121])));
    assert!(host_rejects(&folders(1, &[0xff])));

    let app = |path: &[u8]| frame(0x0D, &[&[0; 23][..], &str8(path)].concat());
    assert!(!host_rejects(&app(&[b'p'; 255])));
    assert!(host_rejects(&app(&[0xff])));

    for what in 0..=u8::MAX {
        let watch = |app: u8| frame(0x8A, &[what, app, 0, 0, 0]);
        assert_eq!(ui_rejects(&watch(0)), what > 2, "what {what}");
        assert_eq!(ui_rejects(&watch(10)), what != 2, "what {what}");
    }

    for (act, app, arg) in BAD_CHANGES {
        let numbers = [app.to_le_bytes(), arg.to_le_bytes()].concat();
        let body = [&[7, 0, 0, 0, act as u8], &numbers[..]].concat();
        assert!(ui_rejects(&frame(0x8B, &body)), "{act:?} {app} {arg}");
    }
}

#[test]
fn long_paths_arrive_cut_in_front() {
    let long = format!(r"D:\{}\end", "\u{e9}".repeat(200));
    let msg = HostMsg::Folders(vec![folder(&long)]);
    let Some(HostMsg::Folders(got)) = read_host(&mut &host_bytes(&msg)[..]).unwrap() else {
        panic!("not Folders");
    };
    let Some(HostMsg::App(app)) =
        read_host(&mut &host_bytes(&HostMsg::App(app_info(&long)))[..]).unwrap()
    else {
        panic!("not App");
    };
    for (path, max) in [(&got[0].path, 120), (&app.path, 255)] {
        assert!((max - 1..=max).contains(&path.len()));
        assert!(long.ends_with(path.strip_prefix("...").unwrap()));
    }
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u16).to_le_bytes();
    [&[len[0], len[1], kind, 0], body].concat()
}

/// A length byte, then the text.
fn str8(text: &[u8]) -> Vec<u8> {
    [&[text.len() as u8], text].concat()
}

#[test]
fn text_limits_hold_for_the_writer() {
    let long = |n| "a".repeat(n);
    let view = longest_view;
    let bad_host = [
        AuthView {
            url: long(201),
            ..view()
        },
        AuthView {
            url: long(300),
            ..view()
        },
        AuthView {
            url: "\u{e9}".to_owned(),
            ..view()
        },
        AuthView {
            hint: long(65),
            ..view()
        },
        AuthView {
            account: long(65),
            ..view()
        },
        AuthView { ways: 16, ..view() },
    ];
    for msg in bad_host.into_iter().map(HostMsg::Auth) {
        refused(|out| write_host(out, &msg));
    }
    for body in [vec![], vec![0; 19], vec![0; MAX_BODY + 1]] {
        refused(|out| write_host(out, &HostMsg::Rows(body.clone())));
    }
    for msg in [
        password("", "p"),
        password("a", ""),
        password(&long(65), "p"),
        password("a", &long(246)),
        password("a", &long(5000)),
        code(CodeKind::App, ""),
        code(CodeKind::App, &long(17).to_uppercase()),
        code(CodeKind::App, "ab12c"),
        code(CodeKind::App, "A B"),
    ] {
        refused(|out| write_ui(out, &msg));
    }
    let not_text = UiMsg::StartPassword {
        account: "a".to_owned(),
        password: Secret::from_vec(vec![0xff]),
    };
    refused(|out| write_ui(out, &not_text));
}

/// An error, no output, and nothing about the content in the error.
fn refused(write: impl Fn(&mut Vec<u8>) -> io::Result<()>) {
    let mut out = Vec::new();
    let error = write(&mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(error.get_ref().is_none(), "carries a text");
    assert!(out.is_empty());
}

#[test]
fn text_limits_hold_for_the_reader() {
    let auth = |url: &[u8], hint: &[u8], account: &[u8]| {
        let fixed = [0; 14];
        frame(
            0x06,
            &[&fixed[..], &str8(url), &str8(hint), &str8(account)].concat(),
        )
    };
    assert!(!host_rejects(&auth(&[b'u'; 200], &[b'h'; 64], &[b'a'; 64])));
    assert!(host_rejects(&auth(&[b'u'; 201], b"", b"")));
    assert!(host_rejects(&auth("\u{e9}".as_bytes(), b"", b"")));
    assert!(host_rejects(&auth(b"", &[b'h'; 65], b"")));
    assert!(host_rejects(&auth(b"", &[0xff], b"")));
    assert!(host_rejects(&auth(b"", b"", &[b'a'; 65])));

    let password =
        |account: &[u8], password: &[u8]| frame(0x85, &[str8(account), str8(password)].concat());
    assert!(!ui_rejects(&password(&[b'a'; 64], &[b'p'; 245])));
    assert!(ui_rejects(&password(b"", b"pp")));
    assert!(ui_rejects(&password(b"aa", b"")));
    assert!(ui_rejects(&password(&[b'a'; 65], b"p")));
    assert!(ui_rejects(&password(b"a", &[b'p'; 246])));
    assert!(ui_rejects(&password(b"a", &[0xff])));
    assert!(ui_rejects(&password(&[0xff], b"p")));

    let code =
        |kind: u8, code: &[u8]| frame(0x86, &[&[7, 0, 0, 0, kind], &str8(code)[..]].concat());
    assert!(!ui_rejects(&code(3, &[b'Z'; 16])));
    assert!(ui_rejects(&code(3, b"")));
    assert!(ui_rejects(&code(3, &[b'Z'; 17])));
    for kind in [0, 1, 4, 255] {
        assert!(ui_rejects(&code(kind, b"AB12C")), "kind {kind}");
    }
    for byte in 0..=u8::MAX {
        let good = byte.is_ascii_digit() || byte.is_ascii_uppercase();
        assert_eq!(ui_rejects(&code(2, &[byte])), !good, "byte {byte}");
    }

    // A text that says it is longer than the rest of the body.
    assert!(ui_rejects(&frame(0x85, &[1, b'a', 3, b'p', b'p'])));
}

#[test]
fn debug_shows_no_content() {
    let marks = ["ACCNT", "PASSW", "C0DE", "https", "example", "GAME"];
    let view = AuthView {
        note: Note::BadCode,
        url: marks[3].to_owned(),
        hint: marks[4].to_owned(),
        account: marks[0].to_owned(),
        attempt: 98765,
        ..no_view()
    };
    assert_eq!(
        format!("{view:?}"),
        "AuthView { stage: Unknown, note: BadCode, .. }"
    );
    let mut row = ROWS_GOLDEN[4..].to_vec();
    row[18] = 4; // length of the name
    row.splice(20..22, *b"GAME");
    let friend = pack_friend(&FriendRow {
        id: 98765,
        relation: Relation::Friend,
        mood: Mood::Online,
        app: 0,
        avatar: [0; 20],
        name: marks[0],
        nick: marks[1],
        game: marks[5],
    });
    let line = Line {
        time: 0,
        ordinal: 0,
        from_me: true,
        kind: LineKind::Text,
        goes_on: false,
        text: Secret::from_vec(marks[1].into()),
    };
    let texts = [
        format!("{:?}", say(marks[1])),
        format!("{:?}", HostMsg::Friend(friend)),
        format!(
            "{:?}",
            HostMsg::Chat {
                friend: 98765,
                flags: 0,
                lines: vec![line],
            }
        ),
        format!("{:?}", HostMsg::Auth(view)),
        format!("{:?}", HostMsg::Rows(row)),
        format!("{:?}", password(marks[0], marks[1])),
        format!("{:?}", code(CodeKind::App, marks[2])),
    ];
    assert_eq!(
        texts,
        [
            "Say",
            "Friend",
            "Chat",
            "Auth",
            "Rows",
            "StartPassword",
            "GuardCode"
        ]
    );

    for msg in host_messages() {
        let text = format!("{msg:?}");
        assert!(text.bytes().all(|b| b.is_ascii_alphabetic()), "{text}");
    }
    for msg in ui_messages() {
        let text = format!("{msg:?}");
        assert!(text.bytes().all(|b| b.is_ascii_alphabetic()), "{text}");
    }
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
    let kinds = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
        0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x8B, 0x10, 0x11, 0x11, 0x12,
        0x13, 0x14, 0x14, 0x15, 0x16, 0x8C, 0x8D, 0x8E, 0x8F, 0x90, 0x91, 0x92, 0x21, 0x22, 0x99,
        0x9A, 0x9B, 0x9C, 0x9D, 0x9E,
    ];
    let lengths = [
        11, 8, 0, 1, 1, 17, 0, 20, 10, 1, 12, 1, 24, 5, 10, 10, 0, 0, 0, 4, 7, 4, 0, 0, 5, 13, 10,
        1, 34, 33, 7, 6, 19, 13, 5, 5, 2, 11, 4, 4, 5, 0, 32, 3, 7, 1, 1, 1, 0, 1,
    ];
    let mut decoded = 0;

    for i in 0..100_000 {
        let mut buf = vec![0; (next() % 40) as usize];
        buf.fill_with(|| next() as u8);
        // Pure noise almost never passes the header check, so give half of the
        // buffers a valid header.
        if i % 2 == 0 && buf.len() >= 4 {
            let pick = (next() % kinds.len() as u64) as usize;
            buf[..4].copy_from_slice(&[lengths[pick], 0, kinds[pick], 0]);
        }

        let mut r = &buf[..];
        while let Ok(Some(m)) = read_host(&mut r) {
            let again = read_host(&mut &host_bytes(&m)[..]).unwrap();
            assert_eq!(again, Some(m));
            decoded += 1;
        }
        let mut r = &buf[..];
        while let Ok(Some(m)) = read_ui(&mut r) {
            let again = read_ui(&mut &ui_bytes(&m)[..]).unwrap();
            assert_eq!(again, Some(m));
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
            // Fewer or more rows are valid, too. Tests of their own cut the two kinds of rows at
            // every byte.
            if good[2] == 0x08 && (20..=4096).contains(&len)
                || good[2] == 0x11 && (1..=4096).contains(&len)
            {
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
        for len in [0, 1, 4, 5, 7, 8, 10, 11, 12, 13, 17, 20, 24] {
            let mut frame = vec![len, 0, kind, 0];
            frame.resize(4 + usize::from(len), 0);
            if !(0x01..=0x22).contains(&kind) {
                assert!(host_rejects(&frame), "host kind {kind:#x}");
            }
            if !(0x81..=0x9E).contains(&kind) {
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
    let auth = host_bytes(&HostMsg::Auth(no_view()));
    let none = host_bytes(&HostMsg::LibNone(LibGap::Reading));
    let row = ROWS_GOLDEN.to_vec();
    let downloads = host_bytes(&HostMsg::Downloads(Downloads {
        entries: vec![ENTRY],
        ..no_downloads()
    }));
    let folders = host_bytes(&HostMsg::Folders(vec![folder("")]));
    let app = host_bytes(&HostMsg::App(app_info("")));
    let row_state = host_bytes(&HostMsg::RowState { id: 10, flags: 0 });
    let done = host_bytes(&content_messages().pop().unwrap());
    // Frame, offset of the value in it, number of valid values.
    let cases = [
        (&state, 4, 4),
        (&state, 5, 7),
        (&state, 8, 3),
        (&state, 9, 4),
        (&hello, 14, 2),
        (&denied, 4, 5),
        (&bye, 4, 3),
        (&auth, 8, 9),   // stage
        (&auth, 9, 22),  // note
        (&auth, 14, 16), // ways
        (&auth, 15, 2),  // seen
        (&none, 4, 3),
        (&row, 8, 5),  // kind
        (&row, 9, 64), // flags
        (&downloads, 4, 3),
        (&downloads, 5, 4),
        (&downloads, 6, 2),  // held
        (&downloads, 21, 5), // step
        (&downloads, 22, 4), // part
        (&downloads, 23, 19),
        (&folders, 7, 2), // usable
        (&app, 9, 16),    // can
        (&app, 10, 19),   // why
        (&done, 12, 19),  // why
    ];
    for (good, at, valid) in cases {
        for v in 0..=u8::MAX {
            let mut frame = good.clone();
            frame[at] = v;
            assert_eq!(host_rejects(&frame), v >= valid, "offset {at}, value {v}");
        }
    }
    for v in 0..=u8::MAX {
        let with = |good: &[u8], at: usize| {
            let mut frame = good.to_vec();
            frame[at] = v;
            frame
        };
        let act = !(1..=9).contains(&v);
        assert_eq!(host_rejects(&with(&downloads, 20)), act, "act {v}");
        // No flags about the playtime.
        let flags = v & !0b10_0111 != 0;
        assert_eq!(host_rejects(&with(&app, 8)), flags, "flags {v}");
        assert_eq!(host_rejects(&with(&row_state, 8)), flags, "flags {v}");
        let act = ui_bytes(&change(Act::Pause, 0, 0));
        assert_eq!(ui_rejects(&with(&act, 8)), !(1..=9).contains(&v), "act {v}");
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
            let read = read_host(&mut Split::new(&frame, at)).unwrap();
            assert_eq!(read.as_ref(), Some(&m));
        }
        assert_eq!(read_host(&mut OneByte(&frame)).unwrap(), Some(m));
    }
    for m in ui_messages() {
        let frame = ui_bytes(&m);
        for at in 0..=frame.len() {
            let read = read_ui(&mut Split::new(&frame, at)).unwrap();
            assert_eq!(read.as_ref(), Some(&m));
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

#[test]
fn updates_have_a_fixed_form() {
    let frame = host_bytes(&HostMsg::Update(UPDATE));
    let mut want = vec![32, 0, 0x21, 0, 3, 15, 0, 0, 6, 0, 0xff, 0xff];
    want.extend(b"2027-02-01");
    want.extend([0, 0, 0xd0, 0, 100, 2, 8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(frame, want);
    // State, why, percent, choice.
    for (at, valid) in [(4, 7), (5, 16), (26, 101), (27, 3)] {
        for v in 0..=u8::MAX {
            let mut frame = frame.clone();
            frame[at] = v;
            assert_eq!(host_rejects(&frame), v >= valid, "offset {at}, value {v}");
        }
    }
    for bad in ["2027-02-0\0", "2027/02/01", "2027-02-0x", "\x00000000000"] {
        let mut frame = frame.clone();
        frame[12..22].copy_from_slice(bad.as_bytes());
        assert!(host_rejects(&frame), "{bad:?}");
    }

    let act = ui_bytes(&UiMsg::Update(UpdateAct::Install([0, 6, 1])));
    assert_eq!(act, [7, 0, 0x99, 0, 1, 0, 0, 6, 0, 1, 0]);
    for v in 0..=u8::MAX {
        let mut frame = act.clone();
        frame[4] = v;
        // Only two of them name a version.
        assert_eq!(ui_rejects(&frame), v != 1 && v != 3, "act {v}");
        frame[5..].fill(0);
        assert_eq!(ui_rejects(&frame), v > 4, "act {v}");
    }
}

#[test]
fn choices_of_the_first_page() {
    let one = |kind| (0..=u8::MAX).filter(move |v| !ui_rejects(&[1, 0, kind, 0, *v]));
    assert!(one(0x9A).eq([1, 2]), "no choice is not a choice");
    assert!(one(0x9B).eq([0, 1]));
    assert!(one(0x9C).eq(1..=255));
    assert!(one(0x9E).eq([0, 1, 2]));
}
