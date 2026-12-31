//! Command line of `fasteam-setup.exe`.

use std::ffi::OsString;

/// How fasteam is started at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Window,
    Tray,
    Parked,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub quiet: bool,
    pub autostart: bool,
    pub update: bool,
    pub then: Option<Then>,
    pub uninstall: bool,
    pub delete_data: bool,
    pub recover: bool,
    pub version: bool,
    /// The id of a mock place.
    pub mock: Option<String>,
}

impl Args {
    /// `payload`: this build can install. The other one can only uninstall and recover.
    pub fn parse(args: impl Iterator<Item = OsString>, payload: bool) -> Option<Args> {
        let mut out = Args::default();
        for arg in args {
            let arg = arg.into_string().ok()?;
            match arg.split_once('=') {
                None if arg == "--quiet" => out.quiet = true,
                None if arg == "--autostart" => out.autostart = true,
                None if arg == "--update" => out.update = true,
                None if arg == "--uninstall" => out.uninstall = true,
                None if arg == "--delete-data" => out.delete_data = true,
                None if arg == "--recover" => out.recover = true,
                None if arg == "--version" => out.version = true,
                Some(("--then", value)) if out.then.is_none() => {
                    out.then = Some(match value {
                        "window" => Then::Window,
                        "tray" => Then::Tray,
                        "parked" => Then::Parked,
                        _ => return None,
                    });
                }
                Some(("--mock", id)) if out.mock.is_none() && plain(id) => {
                    out.mock = Some(id.to_owned());
                }
                _ => return None,
            }
        }
        out.fits(payload).then_some(out)
    }

    fn fits(&self, payload: bool) -> bool {
        if self.version {
            return true;
        }
        let install = !self.uninstall && !self.recover;
        install == payload
            && !(self.uninstall && self.recover)
            && !(self.update && !install)
            && (self.update == self.then.is_some() || (self.recover && !self.update))
            && (!self.autostart || (self.quiet && install && !self.update))
            && (!self.delete_data || (self.uninstall && self.quiet))
    }
}

/// The id becomes the name of a folder and of a registry key.
fn plain(id: &str) -> bool {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=32).contains(&id.len()) && id.bytes().all(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(args: &str, payload: bool) -> bool {
        Args::parse(args.split_whitespace().map(OsString::from), payload).is_some()
    }

    #[test]
    fn each_build_takes_only_its_own_orders() {
        let with = [
            "",
            "--quiet",
            "--quiet --autostart",
            "--update --then=window",
            "--update --then=tray --quiet",
            "--update --then=parked --mock=a-1",
        ];
        let without = [
            "--uninstall",
            "--uninstall --quiet",
            "--uninstall --quiet --delete-data",
            "--recover",
            "--recover --then=tray",
        ];
        for args in with {
            assert!(ok(args, true) && !ok(args, false), "{args}");
        }
        for args in without {
            assert!(ok(args, false) && !ok(args, true), "{args}");
        }
        assert!(ok("--version", true) && ok("--version", false));
    }

    #[test]
    fn nonsense_is_refused() {
        for args in [
            "x",
            "--Quiet",
            "--quiet=1",
            "--autostart",
            "--update",
            "--then=tray",
            "--update --then=other",
            "--update --then=tray --then=tray",
            "--update --then=tray --autostart --quiet",
            "--uninstall --recover",
            "--uninstall --then=tray",
            "--uninstall --update --then=tray",
            "--uninstall --delete-data",
            "--quiet --delete-data",
            "--recover --autostart --quiet",
            "--mock",
            "--mock=",
            "--mock=A",
            "--mock=..",
            r"--mock=a\b",
            "--mock=a --mock=b",
        ] {
            assert!(!ok(args, true) && !ok(args, false), "{args}");
        }
    }
}
