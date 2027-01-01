//! `update.state`: what the setup is about to do, so that a power cut leaves no mix of versions.
//! Nothing here touches the disk.

use std::fmt::{Display, Formatter, Write};

use crate::list::{FILES, HOST, SETUP};
use crate::sha::Hash;

/// Later versions must keep reading this number.
const FIRST_LINE: &str = "hushwisp-journal 1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u16, pub u16, pub u16);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.').map(|part| {
            let plain = part.bytes().all(|b| b.is_ascii_digit());
            let zero = part.len() > 1 && part.starts_with('0');
            (plain && !zero).then(|| part.parse().ok()).flatten()
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Files are being moved.
    Replacing,
    /// All files are new. Whether the new version starts is not known yet.
    Trying,
    /// It did not. The old files are being put back.
    Back,
}

impl Phase {
    const ALL: [(Phase, &'static str); 3] = [
        (Phase::Replacing, "replacing"),
        (Phase::Trying, "trying"),
        (Phase::Back, "back"),
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub name: &'static str,
    /// `None` if there was no such file.
    pub old: Option<Hash>,
    pub new: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    pub phase: Phase,
    /// `None` for a first install.
    pub from: Option<Version>,
    pub to: Version,
    /// In the order of replacing.
    pub files: Vec<File>,
}

impl Journal {
    pub fn to_text(&self) -> String {
        let phase = Phase::ALL.iter().find(|(phase, _)| *phase == self.phase);
        let phase = phase.map_or("", |(_, name)| name);
        let from = self.from.map_or("-".to_owned(), |v| v.to_string());
        let mut out = format!("{FIRST_LINE}\nphase {phase}\nfrom {from}\nto {}\n", self.to);
        for file in &self.files {
            let old = file.old.as_ref().map_or("-".to_owned(), hex);
            // Writing to a String cannot fail.
            let _ = writeln!(out, "file {} {old} {}", file.name, hex(&file.new));
        }
        out.push_str("end\n");
        out
    }

    /// `None` if anything is not exactly as `to_text` writes it.
    pub fn parse(text: &str) -> Option<Journal> {
        let mut lines = text.strip_suffix("\nend\n")?.split('\n');
        if lines.next()? != FIRST_LINE {
            return None;
        }
        let phase = lines.next()?.strip_prefix("phase ")?;
        let phase = Phase::ALL.iter().find(|(_, name)| *name == phase)?.0;
        let from = match lines.next()?.strip_prefix("from ")? {
            "-" => None,
            version => Some(Version::parse(version)?),
        };
        let to = Version::parse(lines.next()?.strip_prefix("to ")?)?;
        let mut files: Vec<File> = Vec::new();
        for line in lines {
            let mut parts = line.strip_prefix("file ")?.split(' ');
            let name = parts.next()?;
            // A name from a file must not lead anywhere else.
            let name = FILES.into_iter().find(|n| *n == name && *n != SETUP)?;
            let old = match parts.next()? {
                "-" => None,
                hash => Some(unhex(hash)?),
            };
            let new = unhex(parts.next()?)?;
            if parts.next().is_some() || files.iter().any(|file| file.name == name) {
                return None;
            }
            files.push(File { name, old, new });
        }
        if files.last()?.name != HOST {
            return None;
        }
        Some(Journal {
            phase,
            from,
            to,
            files,
        })
    }
}

fn hex(hash: &Hash) -> String {
    hash.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<Hash> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// The hashes of one file in the three folders. `None`: it is not there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    pub now: Option<Hash>,
    pub new: Option<Hash>,
    pub old: Option<Hash>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// Move these files from `new`, in this order.
    Forward(Vec<&'static str>),
    /// Move these files from `old`, or delete them if there was none.
    Back(Vec<&'static str>),
    /// Neither version is whole.
    Neither,
}

/// The way to one whole version. `seen` belongs to `journal.files`, in the same order.
pub fn plan(journal: &Journal, seen: &[Seen]) -> Plan {
    let pairs = || journal.files.iter().zip(seen);
    let forward = pairs().all(|(f, s)| s.now == Some(f.new) || s.new == Some(f.new));
    if journal.phase != Phase::Back && forward {
        let open = pairs().filter(|(f, s)| s.now != Some(f.new));
        return Plan::Forward(open.map(|(f, _)| f.name).collect());
    }
    // Without any old version there is nothing to go back to, but the new files can be removed.
    let back = pairs().all(|(f, s)| s.now == f.old || f.old.is_none() || s.old == f.old);
    if back {
        let open = pairs().filter(|(f, s)| s.now != f.old);
        return Plan::Back(open.map(|(f, _)| f.name).collect());
    }
    Plan::Neither
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: u8 = 1;
    const NEW: u8 = 2;

    fn journal(phase: Phase, first: bool) -> Journal {
        let files = FILES.into_iter().filter(|name| *name != SETUP);
        let files = files.enumerate().map(|(i, name)| File {
            name,
            // The second one is new in this version, the third one did not change.
            old: (!first && i != 1).then(|| hash(if i == 2 { NEW } else { OLD }, i)),
            new: hash(NEW, i),
        });
        Journal {
            phase,
            from: (!first).then_some(Version(0, 5, 0)),
            to: Version(0, 6, 0),
            files: files.collect(),
        }
    }

    fn hash(kind: u8, i: usize) -> Hash {
        let mut out = [kind; 32];
        out[0] = i as u8;
        out
    }

    /// Before the first move: all copies are complete.
    fn start(journal: &Journal) -> Vec<Seen> {
        let seen = journal.files.iter().map(|f| Seen {
            now: f.old,
            new: Some(f.new),
            old: f.old,
        });
        seen.collect()
    }

    /// Does what the setup does for one file.
    fn step(journal: &Journal, seen: &mut [Seen], plan: &Plan) -> bool {
        let (names, forward) = match plan {
            Plan::Forward(names) => (names, true),
            Plan::Back(names) => (names, false),
            Plan::Neither => panic!("no way out"),
        };
        let Some(name) = names.first() else {
            return false;
        };
        let i = journal.files.iter().position(|f| f.name == *name).unwrap();
        if forward {
            seen[i].now = seen[i].new.take();
        } else {
            seen[i].now = seen[i].old.take();
        }
        true
    }

    fn whole(journal: &Journal, seen: &[Seen], new: bool) -> bool {
        let mut pairs = journal.files.iter().zip(seen);
        pairs.all(|(f, s)| s.now == if new { Some(f.new) } else { f.old })
    }

    /// A stop after every single move, in both directions, and a stop during each repair.
    #[test]
    fn every_stop_ends_with_one_whole_version() {
        for first in [false, true] {
            for moved in 0..=6 {
                for undone in 0..=6 {
                    let mut journal = journal(Phase::Replacing, first);
                    let mut seen = start(&journal);
                    for _ in 0..moved {
                        let plan = plan(&journal, &seen);
                        assert!(matches!(plan, Plan::Forward(_)));
                        step(&journal, &mut seen, &plan);
                        assert!(first || seen.last().unwrap().now.is_some());
                    }
                    if undone > 0 {
                        journal.phase = Phase::Back;
                        for _ in 0..undone {
                            let plan = plan(&journal, &seen);
                            assert!(matches!(plan, Plan::Back(_)));
                            step(&journal, &mut seen, &plan);
                            assert!(first || seen.last().unwrap().now.is_some());
                        }
                    }
                    loop {
                        let plan = plan(&journal, &seen);
                        if !step(&journal, &mut seen, &plan) {
                            break;
                        }
                    }
                    assert!(whole(&journal, &seen, undone == 0));
                }
            }
        }
    }

    #[test]
    fn hushwisp_itself_is_the_last_file() {
        let journal = journal(Phase::Replacing, false);
        let Plan::Forward(names) = plan(&journal, &start(&journal)) else {
            panic!("not forward");
        };
        assert_eq!(names.last(), Some(&HOST));
        assert!(!names.contains(&"README.txt") && !names.contains(&SETUP));
    }

    #[test]
    fn a_damaged_copy_turns_the_direction() {
        let journal = journal(Phase::Replacing, false);
        let mut seen = start(&journal);
        seen[0].now = seen[0].new.take();
        // The new copy of another file is damaged: only back is left.
        seen[4].new = Some([9; 32]);
        assert_eq!(plan(&journal, &seen), Plan::Back(vec!["hushwisp-ui.exe"]));
        // The old copy of the first one, too.
        seen[0].old = None;
        assert_eq!(plan(&journal, &seen), Plan::Neither);
        // A damaged file in place, with a good new copy.
        let mut seen = start(&journal);
        seen[5].now = Some([9; 32]);
        assert!(matches!(plan(&journal, &seen), Plan::Forward(_)));
        // In `trying` everything is in place.
        let mut trying = journal.clone();
        trying.phase = Phase::Trying;
        for file in &mut seen {
            file.now = file.new.take();
        }
        assert_eq!(plan(&trying, &seen), Plan::Forward(Vec::new()));
    }

    #[test]
    fn text_comes_back() {
        for (phase, _) in Phase::ALL {
            for first in [false, true] {
                let journal = journal(phase, first);
                assert_eq!(Journal::parse(&journal.to_text()), Some(journal));
            }
        }
    }

    #[test]
    fn everything_else_is_unreadable() {
        let good = journal(Phase::Trying, false).to_text();
        for end in 0..good.len() {
            assert_eq!(Journal::parse(&good[..end]), None, "{end}");
        }
        let line = good.lines().nth(4).unwrap();
        for (from, to) in [
            ("hushwisp-journal 1", "hushwisp-journal 2"),
            ("trying", "Trying"),
            ("from 0.5.0", "from 0.05.0"),
            ("to 0.6.0", "to -"),
            ("hushwisp-ui.exe", "hushwisp-setup.exe"),
            ("hushwisp-ui.exe", r"..\x.exe"),
            ("README.txt", "readme.txt"),
            ("end\n", "end\nx\n"),
            ("0202", "02 02"),
            ("0202", "0G02"),
            (line, &format!("{line}\n{line}")),
            (line, &format!("{line} x")),
            ("\n", "\r\n"),
        ] {
            let bad = good.replacen(from, to, 1);
            assert_ne!(bad, good, "{from}");
            assert_eq!(Journal::parse(&bad), None, "{to}");
        }
        // Without hushwisp.exe as the last file.
        let cut = good.rfind("file ").unwrap();
        assert_eq!(Journal::parse(&format!("{}end\n", &good[..cut])), None);
    }

    #[test]
    fn versions() {
        for good in ["0.0.0", "1.20.300", "65535.65535.65535"] {
            assert_eq!(Version::parse(good).unwrap().to_string(), good);
        }
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.65536",
            "1.2.+3",
            "1..3",
            " 1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
    }
}
