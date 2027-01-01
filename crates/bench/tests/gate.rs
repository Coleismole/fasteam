//! Runs the real bench program against a small stand-in for hushwisp, so the gate is tested without
//! the product. This program plays all roles: copied as `hushwisp.exe` it is the host, copied as
//! `hushwisp-ui.exe` it is the window, and otherwise it is the test.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use hushwisp_ipc::{control, CoreState, Logon, ParkReason, Snapshot};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, MSG, WM_DESTROY, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WNDCLASSW, WS_EX_NOACTIVATE, WS_OVERLAPPED, WS_VISIBLE,
};

fn main() {
    let exe = std::env::current_exe().unwrap();
    match exe.file_name().unwrap().to_str() {
        Some("hushwisp.exe") => host(&exe),
        Some("hushwisp-ui.exe") => ui(),
        _ => tests(&exe),
    }
}

// ---- the tests ----

struct Case {
    name: &'static str,
    /// Empty for the tray. `--signed-in` measures an open window with a library, `--friends` one
    /// with friends.
    mode: &'static str,
    extra: &'static str,
    expect_fail: &'static str,
    exit: i32,
    /// Part of what the bench prints.
    says: &'static str,
}

const CASES: [Case; 25] = [
    Case {
        name: "healthy",
        mode: "",
        extra: "games=0",
        expect_fail: "private",
        exit: 1,
        says: "expected failure of private: was NOT caught",
    },
    Case {
        name: "ballast",
        mode: "",
        extra: "ballast_mb=64",
        expect_fail: "private",
        exit: 0,
        says: "expected failure of private: was caught",
    },
    Case {
        name: "spin",
        mode: "",
        extra: "spin_pct=20",
        expect_fail: "cpu",
        exit: 0,
        says: "expected failure of cpu: was caught",
    },
    Case {
        name: "tick",
        mode: "",
        extra: "tick_ms=50",
        expect_fail: "wakes",
        exit: 0,
        says: "expected failure of wakes: was caught",
    },
    // A thread without one of our names, and outside the loop counter.
    Case {
        name: "stray",
        mode: "",
        extra: "stray_ms=50",
        expect_fail: "wakes",
        exit: 0,
        says: "expected failure of wakes: was caught",
    },
    Case {
        name: "dies",
        mode: "",
        extra: "die_ms=12000",
        expect_fail: "private",
        exit: 2,
        says: "hushwisp.exe ended during a window",
    },
    Case {
        name: "parked",
        mode: "",
        extra: "parked=1",
        expect_fail: "private",
        exit: 2,
        says: "the core is not ready: parked/refused (5)",
    },
    Case {
        name: "unnamed",
        mode: "",
        extra: "unnamed=1",
        expect_fail: "private",
        exit: 2,
        says: "the host has no thread named fs-core",
    },
    Case {
        name: "stuck",
        mode: "",
        extra: "ignore_quit=1",
        expect_fail: "private",
        exit: 2,
        says: "--quit ended with code 3",
    },
    Case {
        name: "surprise",
        mode: "",
        extra: "signed_in=1",
        expect_fail: "private",
        exit: 2,
        says: "the core signs in, but this run is about a signed-out core",
    },
    // A download must not hide in the numbers of an idle host, and none may linger in the answer.
    Case {
        name: "download",
        mode: "",
        extra: "job=1,size_mb=1000000",
        expect_fail: "private",
        exit: 2,
        says: "there is a download, but this run is about an idle host",
    },
    Case {
        name: "download-ended",
        mode: "",
        extra: "job=1,size_mb=100",
        expect_fail: "private",
        exit: 1,
        says: "expected failure of private: was NOT caught",
    },
    Case {
        name: "library-download",
        mode: "--signed-in",
        extra: "apps=300,job=1,size_mb=1000000",
        expect_fail: "cpu",
        exit: 2,
        says: "there is a download, but this run is about an idle host",
    },
    Case {
        name: "library",
        mode: "--signed-in",
        extra: "apps=300",
        expect_fail: "cpu",
        exit: 1,
        says: "expected failure of cpu: was NOT caught",
    },
    Case {
        name: "library-spin",
        mode: "--signed-in",
        extra: "apps=300,spin_pct=20",
        expect_fail: "cpu",
        exit: 0,
        says: "expected failure of cpu: was caught",
    },
    Case {
        name: "no-covers",
        mode: "--signed-in",
        extra: "apps=300,no_covers=1",
        expect_fail: "cpu",
        exit: 2,
        says: "the window did not grow by 1 MB",
    },
    Case {
        name: "no-library",
        mode: "--signed-in",
        extra: "apps=300,no_library=1",
        expect_fail: "cpu",
        exit: 2,
        says: "the library did not arrive in time",
    },
    Case {
        name: "no-sign-in",
        mode: "--signed-in",
        extra: "apps=300,signed_in=0",
        expect_fail: "cpu",
        exit: 2,
        says: "the core did not sign in in time",
    },
    // An idle host has no chat, no web view and no open request. The numbers are the `SOCIAL_` bits.
    Case {
        name: "chat-left",
        mode: "",
        extra: "social=2",
        expect_fail: "private",
        exit: 2,
        says: "a chat is open",
    },
    Case {
        name: "web-left",
        mode: "",
        extra: "social=4",
        expect_fail: "private",
        exit: 2,
        says: "there is a web view or its folder",
    },
    Case {
        name: "request-left",
        mode: "",
        extra: "social=16",
        expect_fail: "private",
        exit: 2,
        says: "a request to Steam is open",
    },
    Case {
        name: "friends",
        mode: "--friends",
        extra: "social=41",
        expect_fail: "cpu",
        exit: 1,
        says: "expected failure of cpu: was NOT caught",
    },
    Case {
        name: "friends-spin",
        mode: "--friends",
        extra: "social=41,spin_pct=20",
        expect_fail: "cpu",
        exit: 0,
        says: "expected failure of cpu: was caught",
    },
    Case {
        name: "no-list",
        mode: "--friends",
        extra: "social=40",
        expect_fail: "cpu",
        exit: 2,
        says: "the friends list did not arrive in time",
    },
    Case {
        name: "not-announced",
        mode: "--friends",
        extra: "social=9",
        expect_fail: "cpu",
        exit: 2,
        says: "the host announces no state",
    },
];

fn tests(exe: &Path) {
    let root = std::env::temp_dir().join(format!("hushwisp-bench-gate-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for role in ["hushwisp.exe", "hushwisp-ui.exe"] {
        std::fs::copy(exe, root.join(role)).unwrap();
    }
    // Every case mostly waits, so they run together.
    let failures: Vec<String> = std::thread::scope(|s| {
        let running: Vec<_> = CASES.iter().map(|c| s.spawn(|| check(c, &root))).collect();
        running
            .into_iter()
            .filter_map(|t| t.join().unwrap().err())
            .collect()
    });
    let _ = std::fs::remove_dir_all(&root);
    for failure in &failures {
        eprintln!("FAILED {failure}");
    }
    println!("gate: {} cases, {} failed", CASES.len(), failures.len());
    if !failures.is_empty() {
        std::process::exit(1);
    }
}

fn check(case: &Case, dir: &Path) -> Result<(), String> {
    let json = dir.join(format!("{}.json", case.name));
    let out = Command::new(env!("CARGO_BIN_EXE_hushwisp-bench"))
        .args(["run", "--core", "mock", "--mock-extra", case.extra])
        .args(["--expect-fail", case.expect_fail])
        .args(Some(case.mode).filter(|mode| !mode.is_empty()))
        .arg("--dir")
        .arg(dir)
        .arg("--json")
        .arg(&json)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    let fail = |why: &str| Err(format!("{}: {why}\n{text}", case.name));
    if out.status.code() != Some(case.exit) {
        return fail(&format!("exit {:?}", out.status.code()));
    }
    if !text.contains(case.says) {
        return fail("wrong text");
    }
    let json = std::fs::read_to_string(&json).ok();
    if case.exit == 2 {
        return match json {
            None => Ok(()),
            Some(_) => fail("an invalid run wrote a result"),
        };
    }
    let json = json.unwrap();
    let signed_in = !case.mode.is_empty();
    let private = number(&json, "private_mb");
    let expected = match case.name {
        "ballast" => 64.0..80.0,
        // The window is part of it, with its 2 MB of pretended covers.
        _ if signed_in => 2.0..12.0,
        _ => 0.1..5.0,
    };
    if !expected.contains(&private) {
        return fail(&format!("private_mb is {private}"));
    }
    let state = if signed_in { "in" } else { "out" };
    if !json.contains(&format!("\"logon\": \"{state}\"")) {
        return fail("wrong logon in the JSON");
    }
    if case.mode == "--signed-in" && !(1.0..20_000.0).contains(&number(&json, "ms_to_library")) {
        return fail("wrong time to the library");
    }
    if number(&json, "fs-core") <= 0.0 {
        return fail("no switches of fs-core");
    }
    // Only the count of all threads sees that one.
    if case.name == "stray" {
        let (named, looped) = (number(&json, "wakes_threads"), number(&json, "wakes_loop"));
        if named > 5.0 || looped > 1.0 {
            return fail(&format!("named {named}, loop {looped}"));
        }
    }
    // The stand-in ticks as the product does, so both ways to count wakes must see about 0.9/s. A
    // busy PC interrupts threads and so adds switches, but it cannot add loops.
    if case.name == "healthy" {
        for (key, most) in [("wakes_threads", 5.0), ("wakes_loop", 1.0)] {
            let wakes = number(&json, key);
            if !(0.7..=most).contains(&wakes) {
                return fail(&format!("{key} is {wakes}"));
            }
        }
    }
    if json.contains(":\\") || json.contains("pid") {
        return fail("the JSON holds a path or a process id");
    }
    Ok(())
}

/// The first value of `key` in our own JSON.
fn number(json: &str, key: &str) -> f64 {
    let rest = json.split_once(&format!("\"{key}\": ")).unwrap().1;
    rest.split([',', ' ', '\n'])
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

// ---- the stand-in host ----

static WAKES_MAIN: AtomicU32 = AtomicU32::new(0);
static WAKES_CORE: AtomicU32 = AtomicU32::new(0);
static SNAPSHOT: AtomicU64 = AtomicU64::new(0);
static MSG_IDS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// When the pretended download ends.
static DOWNLOAD_END: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// The answer to the question about friends, chat and web views.
static SOCIAL: AtomicU32 = AtomicU32::new(0);
static LIBRARY: AtomicU32 = AtomicU32::new(0);
static NO_LIBRARY: AtomicU32 = AtomicU32::new(0);
/// Tells the stand-in window to ignore the mouse wheel.
const NO_COVERS: &str = "HUSHWISP_BENCH_TEST_NO_COVERS";
static IGNORE_QUIT: AtomicU32 = AtomicU32::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn host(exe: &Path) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let spec = args.iter().find_map(|a| a.strip_prefix("--mock=")).unwrap();
    let value = |key: &str| {
        let find = |part: &str| Some(part.strip_prefix(key)?.strip_prefix('=')?.to_owned());
        spec.rsplit(',').find_map(find) // the last one counts, as in the product
    };
    let count = |key: &str| value(key).map_or(0, |v| v.parse::<u32>().unwrap());
    let class = control::window_class(Some(&format!("mock-{}", value("id").unwrap())));

    for (id, name) in MSG_IDS
        .iter()
        .zip([control::MSG_SHOW, control::MSG_QUIT, control::MSG_QUERY])
    {
        // SAFETY: a terminated string.
        id.store(
            unsafe { RegisterWindowMessageW(wide(name).as_ptr()) },
            Ordering::SeqCst,
        );
    }
    // SAFETY: a terminated string.
    let find = || unsafe { FindWindowW(wide(&class).as_ptr(), null()) };
    let other = find();
    if !other.is_null() {
        let quit = args.iter().any(|a| a == "--quit");
        // SAFETY: the message carries no pointer.
        unsafe { PostMessageW(other, MSG_IDS[quit as usize].load(Ordering::SeqCst), 0, 0) };
        let end = Instant::now() + Duration::from_secs(3);
        while quit && !find().is_null() {
            if Instant::now() > end {
                std::process::exit(3);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        return;
    }

    let mut state = Snapshot::START;
    state.state = CoreState::Ready;
    if count("signed_in") == 1 {
        state.logon = Logon::In;
    }
    if count("parked") == 1 {
        state.state = CoreState::Parked;
        state.park = ParkReason::Refused;
        state.detail = 5;
    }
    SNAPSHOT.store(u64::from_le_bytes(state.to_bytes()), Ordering::SeqCst);
    if count("job") == 1 {
        // At 800 Mbit/s, the default speed of the mock.
        let time = Duration::from_millis(count("size_mb") as u64 * 10);
        DOWNLOAD_END.set(Instant::now() + time).unwrap();
    }
    SOCIAL.store(count("social"), Ordering::SeqCst);
    NO_LIBRARY.store(count("no_library"), Ordering::SeqCst);
    if count("no_covers") == 1 {
        std::env::set_var(NO_COVERS, "1"); // inherited by the window
    }
    IGNORE_QUIT.store(count("ignore_quit"), Ordering::SeqCst);

    // Kept to the end of the process.
    let ballast = vec![1u8; count("ballast_mb") as usize * 1024 * 1024];
    let tick = Duration::from_millis(value("tick_ms").map_or(1100, |v| v.parse().unwrap()));
    let core_name = if count("unnamed") == 1 {
        "x"
    } else {
        "fs-core"
    };
    spawn(core_name, move || loop {
        std::thread::sleep(tick);
        WAKES_CORE.fetch_add(1, Ordering::SeqCst);
    });
    let spin = count("spin_pct") as u64;
    if spin > 0 {
        spawn("spin", move || loop {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(spin) {
                std::hint::spin_loop();
            }
            std::thread::sleep(Duration::from_millis(100 - spin));
        });
    }
    let stray = count("stray_ms") as u64;
    if stray > 0 {
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(stray));
        });
    }
    let die = count("die_ms") as u64;
    if die > 0 {
        spawn("die", move || {
            std::thread::sleep(Duration::from_millis(die));
            std::process::exit(9);
        });
    }
    let ui: PathBuf = exe.with_file_name("hushwisp-ui.exe");
    UI_EXE.set(ui).unwrap();
    let main = spawn("fs-main", move || window_loop(&class, 0));
    main.join().unwrap();
    std::hint::black_box(ballast);
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    let builder = std::thread::Builder::new().name(name.into());
    builder.spawn(f).unwrap()
}

static POINTED_AT: AtomicU32 = AtomicU32::new(0);
static COVERS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
static UI_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn ui() {
    window_loop("hushwisp-bench-test-ui", WS_VISIBLE);
}

fn window_loop(class: &str, style: u32) {
    let class = wide(class);
    // SAFETY: strings and structures outlive the calls that use them.
    unsafe {
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(on_message);
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPED | style,
            0,
            0,
            200,
            100,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!window.is_null());
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            WAKES_MAIN.fetch_add(1, Ordering::SeqCst);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn on_message(w: HWND, msg: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    let [show, quit, query] = [0, 1, 2].map(|i| MSG_IDS[i].load(Ordering::SeqCst));
    if msg == WM_DESTROY || (msg != 0 && msg == quit && IGNORE_QUIT.load(Ordering::SeqCst) == 0) {
        // SAFETY: plain call.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if msg != 0 && msg == show {
        let mut ui = Command::new(UI_EXE.get().unwrap()).spawn().unwrap();
        std::thread::spawn(move || ui.wait());
        LIBRARY.store(1 - NO_LIBRARY.load(Ordering::SeqCst), Ordering::SeqCst);
        return 0;
    }
    // The window loads its covers when somebody points at the list and turns the wheel down.
    if msg == WM_MOUSEMOVE {
        POINTED_AT.store(b as u32, Ordering::SeqCst);
        return 0;
    }
    if msg == WM_MOUSEWHEEL {
        let down = ((a >> 16) as i16) < 0;
        let pointed = POINTED_AT.load(Ordering::SeqCst) != 0;
        if down && pointed && std::env::var_os(NO_COVERS).is_none() {
            COVERS.get_or_init(|| vec![1; 2 * 1024 * 1024]);
        }
        return 0;
    }
    if msg != 0 && msg == query {
        // Sent messages do not end GetMessageW, so the query counts itself here, as the host's
        // wait would.
        let main = WAKES_MAIN.fetch_add(1, Ordering::SeqCst) + 1;
        return match a {
            control::QUERY_WAKES => {
                ((main as u64) << 32 | WAKES_CORE.load(Ordering::SeqCst) as u64) as LRESULT
            }
            control::QUERY_SOCIAL => SOCIAL.load(Ordering::SeqCst) as LRESULT,
            control::QUERY_LIBRARY => LIBRARY.load(Ordering::SeqCst) as LRESULT,
            control::QUERY_DOWNLOADS => match DOWNLOAD_END.get() {
                Some(end) if Instant::now() < *end => 2,
                _ => 0,
            },
            _ => SNAPSHOT.load(Ordering::SeqCst) as LRESULT,
        };
    }
    // SAFETY: the arguments are passed on unchanged.
    unsafe { DefWindowProcW(w, msg, a, b) }
}
