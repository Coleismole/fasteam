//! No network: everything here reads the files of a mock.

use super::*;
use testing::{Key, Parts};

#[path = "../../update/tests/testing/mod.rs"]
#[allow(dead_code)]
mod testing;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("hushwisp-update-{}-{name}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir_all(folder.site()).unwrap();
        folder
    }
    /// What the other side has.
    fn site(&self) -> PathBuf {
        self.0.join("site")
    }
    fn target(&self) -> PathBuf {
        self.0.join("update")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new().unwrap();
    hasher.update(data).unwrap();
    hasher.finish().unwrap()
}

const SETUP: &[u8] = &[7; 200_000];

/// Puts a version there. `announced` is what the text says about the setup.
fn publish(folder: &Folder, key: &Key, version: &str, announced: &[u8], setup: &[u8]) {
    let (size, sha) = (announced.len(), hex(&sha256(announced)));
    let text = format!(
        "hushwisp-update 1\nversion {version}\ndate 2027-02-01\ncommit {}\n\
         file hushwisp-{version}-setup.exe\nsize {size}\nsha256 {sha}\nend\n",
        "0".repeat(40)
    );
    let site = folder.site();
    fs::write(site.join("update.txt"), &text).unwrap();
    let signature = Parts::new(key, text.as_bytes()).file();
    fs::write(site.join("update.txt.sig"), signature).unwrap();
    fs::write(site.join(format!("hushwisp-{version}-setup.exe")), setup).unwrap();
}

fn worker(folder: &Folder, key: &Key) -> Worker {
    Worker {
        source: Source::Folder {
            folder: folder.site(),
            pause: Duration::ZERO,
            pairs: Arc::default(),
        },
        keys: vec![key.public()],
        progress: Arc::default(),
        hwnd: 0,
    }
}

fn load(worker: &Worker, asked: &Offer, folder: &Folder) -> Result<Ready, Why> {
    match worker.load(asked, &folder.target()) {
        News::Loaded(result) => result,
        _ => panic!("another version"),
    }
}

fn is_clean(folder: &Folder) -> bool {
    fs::read_dir(folder.target()).map_or(true, |mut all| all.next().is_none())
}

#[test]
fn the_memory_survives_and_damage_starts_a_new_one() {
    let folder = Folder::new("memory");
    let memory = Memory {
        last_try: 0x0102_0304_0506_0708,
        highest: Version(1, 2, 3),
        key: [9; 32],
        skipped: Version(4, 5, 6),
        went_back: Version(7, 8, 9),
        told: Version(10, 11, u16::MAX),
    };
    assert_eq!(load_memory(&folder.0), Memory::NEW);
    store_memory(&folder.0, memory).unwrap();
    assert_eq!(load_memory(&folder.0), memory);
    let bytes = fs::read(folder.0.join(FILE)).unwrap();
    assert_eq!((bytes.len(), &bytes[..4]), (LENGTH, &b"FSU1"[..]));
    assert!(!folder.0.join(NEW_FILE).exists());
    for cut in 0..bytes.len() {
        assert_eq!(Memory::from_bytes(&bytes[..cut]), None);
    }
    assert_eq!(Memory::from_bytes(&[&bytes[..], &[0]].concat()), None);
    let other = [b"FSU2", &bytes[4..]].concat();
    assert_eq!(Memory::from_bytes(&other), None);
}

/// A stolen key could otherwise sign the highest version there is, and lock everybody out for good.
#[test]
fn the_highest_version_counts_only_while_its_key_is_built_in() {
    let (good, gone) = (Key::new().public(), Key::new().public());
    let own = Version(0, 5, 0);
    let memory = |key: &PublicKey, highest| Memory {
        highest,
        key: key.id().unwrap(),
        ..Memory::NEW
    };
    let top = Version(u16::MAX, u16::MAX, u16::MAX);
    assert_eq!(memory(&good, top).highest(own, &[good]), top);
    assert_eq!(memory(&gone, top).highest(own, &[good]), own);
    assert_eq!(memory(&good, NONE).highest(own, &[good]), own);
    assert_eq!(Memory::NEW.highest(own, &[good]), own);
}

#[test]
fn a_look_is_due_once_a_day() {
    let day = 24 * 60 * 60;
    assert!(day_is_over(0, day) && !day_is_over(1, day));
    assert!(day_is_over(100, 99) && !day_is_over(100, 100));

    let clock = Clock::new();
    assert_eq!(clock.due(), None, "nobody wants it");
    clock.on.store(true, SeqCst);
    assert_eq!(clock.due(), None, "ten minutes after the start");
    clock.first_ms.store(0, SeqCst);
    assert_eq!((clock.due(), clock.due()), (Some(Due::Look), None));
    clock.on.store(true, SeqCst);
    clock.last_try.store(unix_now(), SeqCst);
    assert_eq!(clock.due(), None);
    clock.last_try.store(unix_now() + 1000, SeqCst);
    assert_eq!(clock.due(), Some(Due::Look), "the clock was set back");
    clock.set_tidy(true);
    assert_eq!(
        (clock.due(), clock.due()),
        (Some(Due::Tidy), Some(Due::Tidy))
    );
}

#[test]
fn the_result_of_the_setup() {
    let text = |code: &str| format!("hushwisp-result 1\ncode {code}\nfrom 0.5.0\nto 0.6.0\nend\n");
    let outcome = |good, not_started| Outcome {
        good,
        not_started,
        from: Version(0, 5, 0),
        to: Version(0, 6, 0),
    };
    assert_eq!(parse_outcome(&text("0")), Some(outcome(true, false)));
    assert_eq!(parse_outcome(&text("1")), Some(outcome(false, false)));
    assert_eq!(parse_outcome(&text("10")), Some(outcome(false, true)));
    let first = text("0").replace("0.5.0", "-");
    assert_eq!(parse_outcome(&first).map(|o| o.from), Some(NONE));
    for bad in [
        String::new(),
        text("x"),
        text("0").replace("result 1", "result 2"),
        text("0").replace("end\n", ""),
        text("0").replace("end\n", "more\nend\n"),
        text("0").replace("to 0.6.0", "to 0.6"),
    ] {
        assert_eq!(parse_outcome(&bad), None, "{bad}");
    }
}

#[test]
fn a_loaded_setup_cannot_be_changed() {
    let (folder, key) = (Folder::new("ready"), Key::new());
    publish(&folder, &key, "9.0.0", SETUP, SETUP);
    let worker = worker(&folder, &key);
    let offer = worker.look().unwrap();
    // What an earlier try has left is no hurdle.
    let own = folder.target().join("9.0.0");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("hushwisp-9.0.0-setup.exe"), "old").unwrap();

    let ready = load(&worker, &offer, &folder).unwrap();
    assert_eq!(worker.progress.percent.load(SeqCst), 100);
    assert_eq!(ready.path, own.join("hushwisp-9.0.0-setup.exe"));
    assert!(fs::read(&ready.path).unwrap() == SETUP);
    let other = folder.0.join("other.exe");
    fs::write(&other, "bad").unwrap();
    assert!(fs::write(&ready.path, "bad").is_err());
    assert!(fs::remove_file(&ready.path).is_err());
    assert!(fs::rename(&ready.path, folder.0.join("x")).is_err());
    assert!(fs::rename(&other, &ready.path).is_err());
    assert!(fs::rename(&own, folder.0.join("y")).is_err());
    ready.discard();
    assert!(is_clean(&folder));
}

#[test]
fn what_does_not_fit_the_text_is_deleted() {
    let (folder, key) = (Folder::new("wrong"), Key::new());
    let mut other = SETUP.to_vec();
    other[199_999] ^= 1;
    let longer = [SETUP, &[7]].concat();
    for (setup, why) in [
        (&other[..], Why::Signature),
        (&longer, Why::Size),
        (&SETUP[1..], Why::Size),
        (b"", Why::Size),
    ] {
        publish(&folder, &key, "9.0.0", SETUP, setup);
        let worker = worker(&folder, &key);
        let offer = worker.look().unwrap();
        assert_eq!(load(&worker, &offer, &folder).err(), Some(why));
        assert!(is_clean(&folder));
    }
}

#[test]
fn a_foreign_file_or_a_link_stops_the_loading() {
    let (folder, key) = (Folder::new("foreign"), Key::new());
    publish(&folder, &key, "9.0.0", SETUP, SETUP);
    let worker = worker(&folder, &key);
    let offer = worker.look().unwrap();
    let own = folder.target().join("9.0.0");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("version.dll"), "").unwrap();
    assert_eq!(load(&worker, &offer, &folder).err(), Some(Why::Disk));
    assert!(own.join("version.dll").exists());
    fs::remove_dir_all(folder.target()).unwrap();

    // A junction needs no special right.
    let elsewhere = folder.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([folder.target(), elsewhere.clone()])
        .stdout(std::process::Stdio::null())
        .status();
    assert!(made.unwrap().success());
    assert_eq!(load(&worker, &offer, &folder).err(), Some(Why::Disk));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn a_cancel_leaves_nothing() {
    let (folder, key) = (Folder::new("cancel"), Key::new());
    publish(&folder, &key, "9.0.0", SETUP, SETUP);
    let worker = worker(&folder, &key);
    let offer = worker.look().unwrap();
    worker.progress.cancel.store(true, SeqCst);
    assert_eq!(load(&worker, &offer, &folder).err(), Some(Why::None));
    assert!(is_clean(&folder));

    // And no further request, wherever the cancel comes.
    assert_eq!(worker.look().err(), Some(Why::None));
    let Source::Folder { pairs, .. } = &worker.source else {
        unreachable!()
    };
    assert_eq!(pairs.load(SeqCst), 1);
    fs::remove_file(folder.site().join("update.txt.sig")).unwrap();
    let pair = worker.source.pair(|| Err(Why::None));
    assert_eq!(pair.err(), Some(Why::None), "not a missing signature");
    fs::remove_dir_all(folder.site()).unwrap();
    let path = folder.target().join("setup.exe");
    let loaded = worker.load_to(&offer, &folder.target(), &path);
    assert_eq!(loaded.err(), Some(Why::None), "not a missing setup");
}

#[test]
fn a_pair_that_does_not_fit_is_loaded_once_more() {
    let (folder, key) = (Folder::new("pair"), Key::new());
    publish(&folder, &key, "9.0.0", SETUP, SETUP);
    let site = folder.site();
    fs::copy(site.join("update.txt.sig"), site.join("update.txt.sig.1")).unwrap();
    publish(&folder, &key, "9.1.0", SETUP, SETUP);
    let fits = worker(&folder, &key);
    let version = fits.look().unwrap().version;
    assert_eq!(version, Version(9, 1, 0));

    // Twice is no accident.
    fs::copy(site.join("update.txt.sig.1"), site.join("update.txt.sig.2")).unwrap();
    let refused = |worker: Worker| worker.look().unwrap_err();
    assert_eq!(refused(worker(&folder, &key)), Why::Signature);
    for n in [1, 2] {
        fs::remove_file(site.join(format!("update.txt.sig.{n}"))).unwrap();
    }
    assert_eq!(refused(worker(&folder, &Key::new())), Why::Key);
    fs::remove_file(site.join("update.txt")).unwrap();
    assert_eq!(refused(worker(&folder, &key)), Why::NoText);
}

#[test]
fn another_version_is_a_new_question() {
    let (folder, key) = (Folder::new("changed"), Key::new());
    publish(&folder, &key, "9.0.0", SETUP, SETUP);
    let worker = worker(&folder, &key);
    let asked = worker.look().unwrap();
    // The same number with another file counts as another one, too.
    for (version, setup) in [("9.1.0", SETUP), ("9.0.0", &SETUP[1..])] {
        publish(&folder, &key, version, setup, setup);
        let news = worker.load(&asked, &folder.target());
        assert!(matches!(news, News::Changed(offer) if offer != asked));
        assert!(is_clean(&folder));
    }
}
