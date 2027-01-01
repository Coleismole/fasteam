use std::io;

use hushwisp_ipc::*;

const GOLDEN: [u8; 31] = [
    0x1B, 0x00, 0x08, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x0D, 0x5A, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x04, 0x03, 0x02, 0x01, 0x02, 0x05, 0x41, 0x62, 0x61, 0x2E, 0x6A, 0x70, 0x67,
];

const ROW: Row = Row {
    id: 10,
    kind: Kind::Game,
    flags: INSTALLED | INSTALL_KNOWN | MINUTES_KNOWN,
    minutes: 90,
    last_played: 0,
    art_time: 0x0102_0304,
    name: "Ab",
    art: "a.jpg",
};

fn bytes(load: LibraryLoad) -> Vec<u8> {
    let mut out = Vec::new();
    load.write_to(&mut out).unwrap();
    out
}

/// The way the window reads a load. Returns the row bodies and the numbers of `LibEnd`.
fn read(mut stream: &[u8]) -> (Vec<Vec<u8>>, (u32, u32, i16)) {
    assert!(read_host(&mut stream).unwrap() == Some(HostMsg::LibStart));
    let mut bodies = Vec::new();
    loop {
        match read_host(&mut stream).unwrap().unwrap() {
            HostMsg::Rows(body) => bodies.push(body),
            HostMsg::LibEnd {
                count,
                unknown,
                utc_offset_min,
            } => {
                assert!(stream.is_empty());
                return (bodies, (count, unknown, utc_offset_min));
            }
            other => panic!("{other:?}"),
        }
    }
}

/// `Row` has no `Debug`, so `assert_eq!` does not work on it.
fn same(a: Row, b: Row) {
    assert!(a == b, "rows differ");
}

#[test]
fn golden_load() {
    let mut load = LoadBuilder::new();
    assert!(load.push(&ROW));
    let start = [0, 0, 7, 0];
    let end = [10, 0, 9, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0xD4, 0xFE];
    let got = bytes(load.finish(0, -300));
    assert_eq!(got, [&start[..], &GOLDEN, &end].concat());

    let mut all = rows(&GOLDEN[4..]).unwrap();
    same(all.next().unwrap(), ROW);
    assert!(all.next().is_none());
}

#[test]
fn an_empty_load_has_no_rows_frame() {
    let got = read(&bytes(LoadBuilder::new().finish(3, 60)));
    assert!(got == (vec![], (0, 3, 60)));
}

#[test]
fn rows_never_span_two_frames_and_keep_their_order() {
    let names: Vec<String> = (0..5000usize).map(|n| "n".repeat(n * 7 % 256)).collect();
    let arts = ["", "a.jpg", "header_long-name.1.jpg"];
    let kinds = [
        Kind::Game,
        Kind::Demo,
        Kind::Beta,
        Kind::Application,
        Kind::Tool,
    ];
    let all: Vec<Row> = (0..5000u32)
        .map(|n| Row {
            id: n.wrapping_mul(0x9E37_79B9),
            kind: kinds[n as usize % 5],
            flags: n as u8 & 63,
            minutes: n * 3,
            last_played: u32::MAX - n,
            art_time: n << 7,
            name: &names[n as usize],
            art: arts[n as usize % 3],
        })
        .collect();
    let mut load = LoadBuilder::new();
    assert!(all.iter().all(|row| load.push(row)));
    let (bodies, end) = read(&bytes(load.finish(1, 0)));
    assert_eq!(end, (5000, 1, 0));

    // Every frame but the last is so full that the next row would not have fitted.
    for pair in bodies.windows(2) {
        let next = rows(&pair[1]).unwrap().next().unwrap();
        let size = 20 + next.name.len() + next.art.len();
        assert!(pair[0].len() <= MAX_BODY && pair[0].len() + size > MAX_BODY);
    }
    let got: Vec<Row> = bodies.iter().flat_map(|body| rows(body).unwrap()).collect();
    assert_eq!(got.len(), all.len());
    for (got, want) in got.into_iter().zip(all) {
        same(got, want);
    }
}

#[test]
fn limits_of_a_load() {
    let small = Row {
        name: "",
        art: "",
        ..ROW
    };
    let mut load = LoadBuilder::new();
    let taken = (0..20_100).take_while(|_| load.push(&small)).count();
    assert_eq!(taken, 20_000);
    // A refused row leaves nothing behind.
    let (bodies, end) = read(&bytes(load.finish(0, 0)));
    assert_eq!(end.0, 20_000);
    let count: usize = bodies.iter().map(|b| rows(b).unwrap().count()).sum();
    assert_eq!(count, 20_000);

    let name = "n".repeat(255);
    let art = "a".repeat(255);
    let big = Row {
        name: &name,
        art: &art,
        ..ROW
    };
    let mut load = LoadBuilder::new();
    let taken = (0..20_000).take_while(|_| load.push(&big)).count();
    let got = bytes(load.finish(0, 0));
    assert!(taken < 20_000);
    assert!(got.len() <= 4 << 20 && got.len() > (4 << 20) - 600);
    assert_eq!(read(&got).1 .0 as usize, taken);
}

#[test]
fn what_does_not_fit_is_cut_or_dropped() {
    let first = |row: &Row, check: &dyn Fn(Row)| {
        let mut load = LoadBuilder::new();
        assert!(load.push(row));
        let (bodies, _) = read(&bytes(load.finish(0, 0)));
        check(rows(&bodies[0]).unwrap().next().unwrap());
    };
    // Two bytes per character: byte 255 is in the middle of one.
    let name = "\u{e9}".repeat(200);
    first(&Row { name: &name, ..ROW }, &|row| {
        assert_eq!(row.name.len(), 254);
        assert!(name.starts_with(row.name));
    });
    let name = "n".repeat(255);
    first(&Row { name: &name, ..ROW }, &|row| {
        assert!(row.name == name)
    });

    let art = "a".repeat(256);
    first(&Row { art: &art, ..ROW }, &|row| {
        assert!(row.art.is_empty())
    });
    first(&Row { flags: 0xFF, ..ROW }, &|row| {
        assert_eq!(row.flags, 63)
    });
}

#[test]
fn rows_cut_at_every_byte_are_malformed() {
    let one = &GOLDEN[4..];
    let body = [one, one, one].concat();
    for cut in 0..body.len() {
        let whole = cut > 0 && cut % one.len() == 0;
        assert_eq!(rows(&body[..cut]).is_some(), whole, "cut at {cut}");
        if let Some(rows) = rows(&body[..cut]) {
            assert_eq!(rows.count(), cut / one.len());
        }
    }
    // The last row is bad, so not even the first one is returned.
    for (at, value) in [(4, 5), (5, 64), (18, 200), (19, 6), (20, 0xFF)] {
        let mut body = body.clone();
        body[2 * one.len() + at] = value;
        assert!(rows(&body).is_none(), "byte {at}");
    }
}

#[test]
fn write_errors_are_passed_on() {
    struct Full;
    impl io::Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let error = LoadBuilder::new().finish(0, 0).write_to(&mut Full);
    assert_eq!(error.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn art_paths() {
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let longest = format!("{}.jpg", "a".repeat(76));
    for good in [
        "a.jpg",
        "library_600x900.jpg",
        "library_capsule-2.x.jpg",
        "-.jpg",
        &longest,
        &format!("{hash}/a.jpg"),
        &format!("{hash}/{longest}"),
    ] {
        assert!(art_path_ok(good), "{good}");
    }

    let too_long = format!("a{longest}");
    for bad in [
        "",
        ".jpg",
        "a",
        "a.png",
        "a.JPG",
        "a.jpg ",
        " a.jpg",
        "a.jpg\0",
        "a.jpg\n",
        "a\0.jpg",
        ".a.jpg",
        "..jpg",
        "a..jpg",
        "../a.jpg",
        "..\\a.jpg",
        "a\\b.jpg",
        "/a.jpg",
        "//example.com/a.jpg",
        "/",
        "x/a.jpg",
        "c:a.jpg",
        "a.jpg?x=.jpg",
        "a#b.jpg",
        "a%2e.jpg",
        "a@b.jpg",
        "a b.jpg",
        "\u{e9}.jpg",
        "a\u{202e}.jpg",
        &too_long,
        hash,
        &format!("{hash}/"),
        &format!("{hash}//a.jpg"),
        &format!("{hash}/{hash}/a.jpg"),
        &format!("{hash}/../a.jpg"),
        &format!("{hash}/.a.jpg"),
        &format!("{hash}\\a.jpg"),
        &format!("{}/a.jpg", &hash[1..]),
        &format!("0{hash}/a.jpg"),
        &format!("{}/a.jpg", hash.to_uppercase()),
        &format!("g{}/a.jpg", &hash[1..]),
    ] {
        assert!(!art_path_ok(bad), "{bad:?}");
    }
}

#[test]
fn cover_keys() {
    let key = cover_key(10, "a.jpg", 0x0102_0304);
    assert_eq!(key, "6d92db5decd2ee07");
    for (id, art, time) in [
        (11, "a.jpg", 0x0102_0304),
        (10, "b.jpg", 0x0102_0304),
        (10, "a.jpg", 0),
    ] {
        let other = cover_key(id, art, time);
        assert_ne!(other, key);
        assert_eq!(other.len(), 16);
    }
}
