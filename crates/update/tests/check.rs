//! Every key here is made in the test and thrown away. The secret key of `GOLDEN` was deleted
//! right after signing.

use hushwisp_update::{check, newer, Hasher, Offer, PublicKey, Refused, Version, KEYS, UPDATES};
use testing::{armor, field, Key, Parts, Random};

mod testing;

const TEXT: &str = "hushwisp-update 1
version 0.6.0
date 2027-02-01
commit 0123456789abcdef0123456789abcdef01234567
file hushwisp-0.6.0-setup.exe
size 13631488
sha256 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
end
";

/// Made for `TEXT` by the `ssh-keygen.exe` of Windows 11.
const GOLDEN: &str = "-----BEGIN SSH SIGNATURE-----
U1NIU0lHAAAAAQAAAGgAAAATZWNkc2Etc2hhMi1uaXN0cDI1NgAAAAhuaXN0cDI1NgAAAE
EEfMeD+qaK+2CjJG7SkOWl4JCwo+qhAoOuZ/DmtZr6isSSLh8iWsWxgWVKIedHmxtUDqpi
8Pfmjat7zMxxcRunSgAAAA5mYXN0ZWFtLXVwZGF0ZQAAAAAAAAAGc2hhNTEyAAAAYwAAAB
NlY2RzYS1zaGEyLW5pc3RwMjU2AAAASAAAACAsnzRmphM/ZOmx2SEX7Hhq+Tq9ycQZ1Ofa
RZcEwoRTeAAAACATIosk3dhvm/UQTD4nauCmffSmpSwlc9WbFf7tIK3zPQ==
-----END SSH SIGNATURE-----
";
const GOLDEN_KEY: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHzHg/qmivtgoyRu0pDlpeCQsKPqoQKDrmfw5rWa+orEki4fIlrFsYFlSiHnR5sbVA6qYvD35o2re8zMcXEbp0o=";
/// What `ssh-keygen -l` shows for it.
const GOLDEN_ID: &str = "2Cb3F7dZ2VB5pk+YG3U/brYjn1yMknupKsG2uMesRus";

fn golden_key() -> PublicKey {
    PublicKey::from_ssh(GOLDEN_KEY).unwrap()
}

fn golden(text: &[u8], sig: &[u8]) -> Result<Offer, Refused> {
    check(text, sig, &[golden_key()])
}

/// Signs the text as it is, however wrong it may be.
fn signed(key: &Key, text: &str) -> Result<Offer, Refused> {
    let sig = Parts::new(key, text.as_bytes()).file();
    check(text.as_bytes(), &sig, &[key.public()])
}

#[test]
fn a_file_of_ssh_keygen_is_accepted() {
    let offer = golden(TEXT.as_bytes(), GOLDEN.as_bytes()).unwrap();
    assert_eq!(offer.version, Version(0, 6, 0));
    assert_eq!(&offer.date, b"2027-02-01");
    assert_eq!(offer.size, 13_631_488);
    assert_eq!(
        offer.sha256[..8],
        [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]
    );
    assert_eq!(offer.key, golden_key().id().unwrap());
    assert_eq!(testing::base64(&offer.key).trim_end_matches('='), GOLDEN_ID);
}

/// The way of the owner, with the program itself.
#[test]
fn a_new_key_of_ssh_keygen_works() {
    let folder = testing::Folder::new("keygen");
    let run = |args: &[&str]| testing::ssh_keygen(&folder, args);
    std::fs::write(folder.0.join("update.txt"), TEXT).unwrap();
    run(&[
        "-q",
        "-t",
        "ecdsa",
        "-b",
        "256",
        "-N",
        "",
        "-C",
        "test",
        "-f",
        "throwaway",
    ]);
    let public = std::fs::read_to_string(folder.0.join("throwaway.pub")).unwrap();
    let key = PublicKey::from_ssh(public.split(' ').nth(1).unwrap()).unwrap();

    run(&[
        "-q",
        "-Y",
        "sign",
        "-n",
        "hushwisp-update",
        "-f",
        "throwaway",
        "update.txt",
    ]);
    let sig = std::fs::read(folder.0.join("update.txt.sig")).unwrap();
    assert!(check(TEXT.as_bytes(), &sig, &[key]).is_ok());
    assert_eq!(
        check(TEXT.as_bytes(), &sig, &[golden_key()]),
        Err(Refused::Key)
    );

    std::fs::remove_file(folder.0.join("update.txt.sig")).unwrap();
    run(&[
        "-q",
        "-Y",
        "sign",
        "-n",
        "file",
        "-f",
        "throwaway",
        "update.txt",
    ]);
    let other = std::fs::read(folder.0.join("update.txt.sig")).unwrap();
    assert_eq!(
        check(TEXT.as_bytes(), &other, &[key]),
        Err(Refused::Signature)
    );
}

/// The script that CI uses for a release and this crate must mean the same form.
#[test]
fn the_text_of_the_release_script_is_accepted() {
    let folder = testing::Folder::new("script");
    let version = env!("CARGO_PKG_VERSION");
    let setup = format!("hushwisp-{version}-setup.exe");
    std::fs::write(folder.0.join(&setup), "abc").unwrap();
    std::fs::write(folder.0.join(format!("hushwisp-{version}-x64.zip")), "zip").unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/release-text.ps1");
    let done = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
        .arg("-Folder")
        .arg(&folder.0)
        .args(["-Commit", "0123456789abcdef0123456789abcdef01234567"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{said}");

    let text = std::fs::read_to_string(folder.0.join("update.txt")).unwrap();
    let offer = signed(&Key::new(), &text).unwrap();
    assert_eq!(offer.version.to_string(), version);
    assert_eq!(offer.size, 3);
    let known = "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
    assert_eq!(testing::base64(&offer.sha256), known);
}

/// A draft release as `tools/release-sign.ps1` gets it, with throw-away keys and stand-ins for git
/// and GitHub.
struct Draft {
    folder: testing::Folder,
    main: String,
    reserve: String,
}

impl Draft {
    const COMMIT: &'static str = "0123456789abcdef0123456789abcdef01234567";

    fn new(name: &str, date: &str) -> Self {
        let folder = testing::Folder::new(name);
        let new_key = |name: &str| {
            let kind = [
                "-q", "-t", "ecdsa", "-b", "256", "-N", "", "-C", "test", "-f",
            ];
            testing::ssh_keygen(&folder, &[&kind[..], &[name]].concat());
            let public = std::fs::read_to_string(folder.0.join(format!("{name}.pub"))).unwrap();
            public.split(' ').nth(1).unwrap().to_owned()
        };
        let (main, reserve) = (new_key("main"), new_key("reserve"));

        let hash = |data: &str| {
            let mut hasher = Hasher::new().unwrap();
            hasher.update(data.as_bytes()).unwrap();
            let hash = hasher.finish().unwrap();
            hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let (setup, zip) = ("hushwisp-0.6.0-setup.exe", "hushwisp-0.6.0-x64.zip");
        let text = format!(
            "hushwisp-update 1\nversion 0.6.0\ndate {date}\ncommit {}\nfile {setup}\nsize 3\nsha256 {}\nend\n",
            Self::COMMIT,
            hash("abc")
        );
        let files = [(setup, "abc"), (zip, "zip"), ("update.txt", &text)];
        let sums: String = files
            .iter()
            .map(|(name, data)| format!("{}  {name}\n", hash(data)))
            .collect();
        std::fs::create_dir(folder.0.join("files")).unwrap();
        for (name, data) in files.into_iter().chain([("SHA256SUMS", &*sums)]) {
            std::fs::write(folder.0.join("files").join(name), data).unwrap();
        }
        Draft {
            folder,
            main,
            reserve,
        }
    }

    fn text(&self) -> Vec<u8> {
        std::fs::read(self.folder.0.join("files/update.txt")).unwrap()
    }

    /// What the script printed, and the signature if it left one.
    fn sign(&self, key: &str, more: &[&str]) -> (String, Option<Vec<u8>>) {
        let here = env!("CARGO_MANIFEST_DIR");
        let done = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(format!("{here}/tests/testing/sign.ps1"))
            .arg("-Script")
            .arg(format!("{here}/../../tools/release-sign.ps1"))
            .arg("-Folder")
            .arg(self.folder.0.join("files"))
            .arg("-Key")
            .arg(self.folder.0.join(key))
            .args(["-Commit", Self::COMMIT])
            .args(["-Main", &self.main, "-Reserve", &self.reserve])
            .args(more)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        let signature = std::fs::read(self.folder.0.join("files/update.txt.sig")).ok();
        assert_eq!(done.status.success(), signature.is_some(), "{said}");
        (said, signature)
    }
}

#[test]
fn the_sign_script_signs_with_the_main_key_only() {
    let draft = Draft::new("sign-main", "2027-02-01");
    // Older copies do not know a new reserve key and would refuse the version for good.
    let (said, signature) = draft.sign("reserve", &[]);
    assert!(signature.is_none(), "{said}");
    assert!(said.contains("MAIN"), "{said}");

    let (said, signature) = draft.sign("main", &[]);
    let signature = signature.expect(&said);
    let main = PublicKey::from_ssh(&draft.main).unwrap();
    assert!(check(&draft.text(), &signature, &[main]).is_ok());
}

#[test]
fn the_sign_script_signs_only_what_it_checked() {
    let draft = Draft::new("sign-swap", "2027-02-01");
    let checked = draft.text();
    let (said, signature) = draft.sign("main", &["-Swap"]);
    assert!(said.contains("LOCKED"), "{said}");
    assert!(!said.contains("CHANGED"), "{said}");
    assert_eq!(draft.text(), checked);
    let main = PublicKey::from_ssh(&draft.main).unwrap();
    assert!(check(&checked, &signature.expect(&said), &[main]).is_ok());
}

#[test]
fn the_sign_script_wants_a_proof_for_every_file() {
    let draft = Draft::new("sign-proof", "2027-02-01");
    for name in [
        "hushwisp-0.6.0-setup.exe",
        "hushwisp-0.6.0-x64.zip",
        "update.txt",
    ] {
        let (said, signature) = draft.sign("main", &["-Unproven", name]);
        assert!(signature.is_none(), "{said}");
        assert!(said.contains(&format!("no proof that {name}")), "{said}");
    }
}

/// `check` refuses such a date, so a signature would only spoil the release.
#[test]
fn the_sign_script_refuses_an_impossible_date() {
    for (name, date) in [
        ("sign-month", "2027-13-01"),
        ("sign-day", "2027-12-32"),
        ("sign-zero", "2027-00-10"),
    ] {
        let (said, signature) = Draft::new(name, date).sign("main", &[]);
        assert!(signature.is_none(), "{said}");
        assert!(said.contains("right form"), "{said}");
    }
}

#[test]
fn every_changed_bit_is_refused() {
    for i in 0..TEXT.len() * 8 {
        let mut text = TEXT.as_bytes().to_vec();
        text[i / 8] ^= 1 << (i % 8);
        assert_eq!(
            golden(&text, GOLDEN.as_bytes()),
            Err(Refused::Signature),
            "text, bit {i}"
        );
    }
    for i in 0..GOLDEN.len() * 8 {
        let mut sig = GOLDEN.as_bytes().to_vec();
        sig[i / 8] ^= 1 << (i % 8);
        assert!(golden(TEXT.as_bytes(), &sig).is_err(), "signature, bit {i}");
    }
}

#[test]
fn cut_or_longer_files_are_refused() {
    let (text, sig) = (TEXT.as_bytes(), GOLDEN.as_bytes());
    for end in 0..text.len() {
        assert_eq!(
            golden(&text[..end], sig),
            Err(Refused::Signature),
            "text, {end}"
        );
    }
    for end in 0..sig.len() {
        assert_eq!(
            golden(text, &sig[..end]),
            Err(Refused::Signature),
            "signature, {end}"
        );
        assert_eq!(
            golden(text, &sig[end + 1..]),
            Err(Refused::Signature),
            "from {end}"
        );
    }
    for more in ["\n", " ", "\0", "x", GOLDEN] {
        assert_eq!(
            golden(&[text, more.as_bytes()].concat(), sig),
            Err(Refused::Signature)
        );
        for sig in [
            [sig, more.as_bytes()].concat(),
            [more.as_bytes(), sig].concat(),
        ] {
            assert_eq!(golden(text, &sig), Err(Refused::Signature), "{more:?}");
        }
    }
    let windows_lines = GOLDEN.replace('\n', "\r\n");
    assert_eq!(
        golden(text, windows_lines.as_bytes()),
        Err(Refused::Signature)
    );
    let empty_line = GOLDEN.replacen("AAAE\n", "AAAE\n\n", 1);
    assert_ne!(empty_line, GOLDEN);
    assert_eq!(golden(text, empty_line.as_bytes()), Err(Refused::Signature));
}

#[test]
fn every_wrong_field_is_refused() {
    let key = Key::new();
    let text = TEXT.as_bytes();
    let verdict = |parts: &Parts| check(text, &parts.file(), &[key.public()]);
    let good = Parts::new(&key, text);
    assert!(verdict(&good).is_ok());

    // Signed again after each change, so only the changed field can be the reason.
    type Change = fn(&mut Parts);
    let changes: &[(&str, Change)] = &[
        ("magic", |p| p.magic = b"SSHSIH".to_vec()),
        ("version 0", |p| p.version = 0),
        ("version 2", |p| p.version = 2),
        ("no namespace", |p| p.namespace = vec![]),
        ("namespace of files", |p| p.namespace = b"file".to_vec()),
        ("longer namespace", |p| p.namespace.push(b'2')),
        ("namespace in capitals", |p| {
            p.namespace.make_ascii_uppercase()
        }),
        ("reserved", |p| p.reserved = vec![0]),
        ("name of the hash", |p| p.hash = b"sha256".to_vec()),
        ("type of the key", |p| {
            p.key_type = b"ecdsa-sha2-nistp384".to_vec()
        }),
        ("security key", |p| {
            p.key_type = b"sk-ecdsa-sha2-nistp256@openssh.com".to_vec()
        }),
        ("curve", |p| p.curve = b"nistp384".to_vec()),
        ("compressed point", |p| p.point[0] = 2),
        ("longer point", |p| p.point.push(0)),
        ("shorter point", |p| p.point.truncate(64)),
        ("after the key", |p| p.key_tail = vec![0]),
        ("type of the signature", |p| {
            p.signature_type = b"ssh-ed25519".to_vec()
        }),
        ("after r and s", |p| p.pair_tail = vec![0]),
        ("after the signature", |p| p.signature_tail = vec![0]),
        ("after everything", |p| p.tail = vec![0]),
    ];
    for (name, change) in changes {
        let mut parts = Parts::new(&key, text);
        change(&mut parts);
        parts.sign(&key, text);
        assert_eq!(verdict(&parts), Err(Refused::Signature), "{name}");
    }
}

#[test]
fn wrong_numbers_are_refused() {
    let key = Key::new();
    let text = TEXT.as_bytes();
    let good = Parts::new(&key, text);
    let n = testing::ORDER;
    let numbers: &[(&str, Vec<u8>)] = &[
        ("nothing", vec![]),
        ("zero", vec![0]),
        ("one", vec![1]),
        ("negative", vec![0x80]),
        ("negative, 32 bytes", vec![0xff; 32]),
        ("33 bytes", vec![1; 33]),
        ("33 bytes after a zero", [&[0][..], &[0x80; 33]].concat()),
        ("the order of the curve", [&[0][..], &n].concat()),
        ("the highest", [&[0][..], &[0xff; 32]].concat()),
    ];
    for (name, number) in numbers {
        for first in [true, false] {
            let mut parts = Parts::new(&key, text);
            *(if first { &mut parts.r } else { &mut parts.s }) = number.clone();
            let verdict = check(text, &parts.file(), &[key.public()]);
            // Windows may call a number outside of the curve something else than a bad signature.
            assert!(
                matches!(verdict, Err(Refused::Signature | Refused::Crypto(_))),
                "{name}: {verdict:?}"
            );
        }
    }
    // The right number, but with a zero that is not needed.
    let mut parts = Parts::new(&key, text);
    parts.r = [&[0, 0][..], &good.r].concat();
    assert_eq!(
        check(text, &parts.file(), &[key.public()]),
        Err(Refused::Signature)
    );
    let mut parts = Parts::new(&key, text);
    std::mem::swap(&mut parts.r, &mut parts.s);
    assert_eq!(
        check(text, &parts.file(), &[key.public()]),
        Err(Refused::Signature)
    );
}

/// About one in 256 signatures has a number that is shorter than 32 bytes.
#[test]
fn short_numbers_are_accepted() {
    let key = Key::new();
    let seen = (0..10_000).any(|_| {
        let parts = Parts::new(&key, TEXT.as_bytes());
        assert!(check(TEXT.as_bytes(), &parts.file(), &[key.public()]).is_ok());
        parts.r.len() < 32 || parts.s.len() < 32
    });
    assert!(seen);
}

#[test]
fn random_bytes_are_refused() {
    let key = Key::new();
    let good = Parts::new(&key, TEXT.as_bytes()).blob();
    let mut random = Random(0x5eed);
    for i in 0..100_000 {
        let sig = match i % 4 {
            // Anything, anything in the right frame, and a good one with some changed bytes.
            0 => random.bytes(300),
            1 => armor(&random.bytes(300)),
            2 => armor(&[b"SSHSIG\0\0\0\x01", &random.bytes(300)[..]].concat()),
            _ => {
                let mut blob = good.clone();
                for _ in 0..=random.below(4) {
                    let at = random.below(blob.len());
                    blob[at] ^= 1 + random.below(255) as u8;
                }
                if blob == good {
                    continue;
                }
                armor(&blob)
            }
        };
        assert!(check(TEXT.as_bytes(), &sig, &[key.public()]).is_err());
    }
}

#[test]
fn a_wrong_text_is_refused_even_if_signed() {
    let key = Key::new();
    assert!(signed(&key, TEXT).is_ok());
    let refused = |text: &str| assert_eq!(signed(&key, text), Err(Refused::Text), "{text}");

    let lines: Vec<&str> = TEXT.lines().collect();
    let join = |lines: &[&str]| lines.join("\n") + "\n";
    for i in 0..lines.len() {
        let mut missing = lines.clone();
        missing.remove(i);
        refused(&join(&missing));
        let mut doubled = lines.clone();
        doubled.insert(i, lines[i]);
        refused(&join(&doubled));
        for to in (0..lines.len()).filter(|&to| to != i) {
            let mut moved = missing.clone();
            moved.insert(to, lines[i]);
            refused(&join(&moved));
        }
        for unknown in ["", "note hello", "end"] {
            let mut more = lines.clone();
            more.insert(i, unknown);
            refused(&join(&more));
        }
        let line = lines[i];
        for changed in [
            format!("{line} "),
            format!(" {line}"),
            format!("{line}\r"),
            format!("{line}\t"),
            format!("{line}\u{e9}"),
            line.replacen(' ', "  ", 1),
            line.replacen(' ', "\t", 1),
            line.to_uppercase(),
            line.split(' ').next().unwrap().to_string() + " ",
        ] {
            if changed != line {
                let mut other = lines.clone();
                other[i] = &changed;
                refused(&join(&other));
            }
        }
    }
    for end in 0..TEXT.len() {
        refused(&TEXT[..end]);
    }
    for more in ["\n", "end\n", "x", "\0"] {
        refused(&format!("{TEXT}{more}"));
    }
    refused(&TEXT.replace('\n', "\r\n"));
    refused(&TEXT.replace("sha256 ", &format!("sha256 {}", "0".repeat(1024))));
}

#[test]
fn only_the_right_values_are_read() {
    let key = Key::new();
    let with = |old: &str, new: &str| {
        let text = TEXT.replace(old, new);
        assert_ne!(text, TEXT);
        signed(&key, &text)
    };
    for wrong in [
        "0.6",
        "0.6.0.0",
        "0.6.",
        ".6.0",
        "0.06.0",
        "00.6.0",
        "0.6.65536",
        "0.6.-1",
        "0.6.+1",
        "v0.6.0",
        "0.6.0-rc1",
        "0,6,0",
        "a.b.c",
        "0.6.99999999999999999999",
    ] {
        assert_eq!(with("0.6.0", wrong), Err(Refused::Text), "{wrong}");
    }
    let highest = with("0.6.0", "65535.65535.65535").unwrap();
    assert_eq!(highest.version, Version(65535, 65535, 65535));

    for wrong in [
        "hushwisp-0.6.1-setup.exe",
        "hushwisp-0.6.0-Setup.exe",
        "hushwisp-setup.exe",
        "..\\hushwisp-0.6.0-setup.exe",
        "hushwisp-0.6.0-setup.exe.exe",
    ] {
        assert_eq!(
            with("hushwisp-0.6.0-setup.exe", wrong),
            Err(Refused::Text),
            "{wrong}"
        );
    }
    for wrong in [
        "0",
        "-1",
        "+5",
        "0x10",
        "013631488",
        "26214401",
        "4294967297",
        "1.5",
        "1 ",
    ] {
        assert_eq!(with("13631488", wrong), Err(Refused::Text), "{wrong}");
    }
    assert_eq!(with("13631488", "1").unwrap().size, 1);
    assert_eq!(with("13631488", "26214400").unwrap().size, 25 * 1024 * 1024);
    for wrong in [
        "2027-2-1",
        "27-02-01",
        "2027/02/01",
        "2027-00-01",
        "2027-13-01",
        "2027-02-00",
        "2027-02-32",
        "01-02-2027",
        "2027-02-0a",
    ] {
        assert_eq!(with("2027-02-01", wrong), Err(Refused::Text), "{wrong}");
    }
    // One digit less, one more, a capital, no digit. Both hashes begin the same.
    for line in ["commit", "sha256"] {
        for wrong in ["", "00", "A", "g", "+"] {
            let verdict = with(&format!("{line} 0"), &format!("{line} {wrong}"));
            assert_eq!(verdict, Err(Refused::Text), "{line} {wrong}");
        }
    }
    assert_eq!(
        with("hushwisp-update 1", "hushwisp-update 2"),
        Err(Refused::Text)
    );
}

#[test]
fn versions_as_text() {
    assert_eq!(Version::parse("1.20.300"), Some(Version(1, 20, 300)));
    assert_eq!(Version(1, 20, 300).to_string(), "1.20.300");
    assert_eq!(
        Version(1, 20, 300).setup_name(),
        "hushwisp-1.20.300-setup.exe"
    );
    assert_eq!(Version::parse("1.2"), None);
    assert_eq!(Version::parse("1.2.3.4"), None);
}

#[test]
fn only_newer_versions_count() {
    let v = Version;
    for (offer, own, highest, wanted) in [
        (v(0, 6, 0), v(0, 5, 0), v(0, 5, 0), true),
        (v(0, 6, 0), v(0, 6, 0), v(0, 6, 0), false),
        (v(0, 5, 9), v(0, 6, 0), v(0, 6, 0), false),
        (v(0, 10, 0), v(0, 9, 0), v(0, 9, 0), true),
        (v(1, 0, 0), v(0, 65535, 65535), v(0, 0, 0), true),
        // Seen before, not installed: it may be offered again, but nothing below it.
        (v(0, 7, 0), v(0, 5, 0), v(0, 7, 0), true),
        (v(0, 6, 0), v(0, 5, 0), v(0, 7, 0), false),
        // Installed by hand above the highest one seen.
        (v(0, 8, 0), v(0, 8, 0), v(0, 7, 0), false),
        // A thief of a key has signed the last version there is ...
        (v(0, 7, 0), v(0, 6, 0), v(65535, 65535, 65535), false),
        // ... and his key is gone, so the caller gives its own version.
        (v(0, 7, 0), v(0, 6, 0), v(0, 6, 0), true),
    ] {
        assert_eq!(
            newer(offer, own, highest),
            wanted,
            "{offer} {own} {highest}"
        );
    }
}

/// The main key is lost after the first version. Section 4.4.
#[test]
fn a_change_of_keys_with_a_skipped_version() {
    let (main, reserve, second, thief) = (Key::new(), Key::new(), Key::new(), Key::new());
    let first = [main.public(), reserve.public()];
    let later = [reserve.public(), second.public()];
    let by = |key: &Key, keys: &[PublicKey]| {
        check(
            TEXT.as_bytes(),
            &Parts::new(key, TEXT.as_bytes()).file(),
            keys,
        )
    };
    let id = |key: &Key| key.public().id().unwrap();

    assert_eq!(by(&main, &first).unwrap().key, id(&main));
    // The second and the third version are signed with the reserve key. A copy that skipped the
    // second one still accepts the third.
    assert_eq!(by(&reserve, &first).unwrap().key, id(&reserve));
    assert_eq!(by(&reserve, &later).unwrap().key, id(&reserve));
    // Signing with the new key at once would lock that copy out.
    assert_eq!(by(&second, &first), Err(Refused::Key));
    assert!(by(&second, &later).is_ok());
    // The lost key is worth nothing any more.
    assert_eq!(by(&main, &later), Err(Refused::Key));
    assert_eq!(by(&thief, &later), Err(Refused::Key));
    assert_eq!(by(&main, &[]), Err(Refused::Key));
    // Naming a good key does not help.
    let mut parts = Parts::new(&thief, TEXT.as_bytes());
    parts.point = [&[4][..], &reserve.public().0].concat();
    assert_eq!(
        check(TEXT.as_bytes(), &parts.file(), &later),
        Err(Refused::Signature)
    );
}

#[test]
fn a_key_off_the_curve_is_no_key() {
    let key = Key::new();
    let mut parts = Parts::new(&key, TEXT.as_bytes());
    parts.point = [&[4][..], &[1; 64]].concat();
    let verdict = check(TEXT.as_bytes(), &parts.file(), &[PublicKey([1; 64])]);
    assert!(matches!(verdict, Err(Refused::Crypto(_))), "{verdict:?}");
}

#[test]
fn keys_from_a_pub_file() {
    let key = Key::new();
    let parts = Parts::new(&key, b"");
    let blob = parts.key_blob();
    assert_eq!(
        PublicKey::from_ssh(&testing::base64(&blob)),
        Some(key.public())
    );
    for wrong in [
        blob[..blob.len() - 1].to_vec(),
        [&blob[..], &[0]].concat(),
        [field(b"ssh-ed25519"), field(&[7; 32])].concat(),
        vec![],
    ] {
        assert_eq!(PublicKey::from_ssh(&testing::base64(&wrong)), None);
    }
    assert_eq!(
        PublicKey::from_ssh(&format!("ecdsa-sha2-nistp256 {GOLDEN_KEY}")),
        None
    );
}

/// To be changed together with `keys.rs`, once the owner has made his keys.
#[test]
fn no_keys_yet() {
    assert!(KEYS.is_empty());
    let updates = UPDATES;
    assert!(!updates);
}

#[test]
fn hashing_in_pieces() {
    let mut hasher = Hasher::new().unwrap();
    for piece in ["", "a", "", "bc"] {
        hasher.update(piece.as_bytes()).unwrap();
    }
    let known = "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
    assert_eq!(testing::base64(&hasher.finish().unwrap()), known);
    let empty = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
    assert_eq!(
        testing::base64(&Hasher::new().unwrap().finish().unwrap()),
        empty
    );
}
