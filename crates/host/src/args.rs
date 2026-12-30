//! Command line of `fasteam.exe`.

use std::ffi::OsString;

use fasteam_core::{MockSpec, Mode};
use fasteam_ipc::ParkReason;

pub const NO_LIBRARY: &str = "--no-library";
const CONTENT_TEST: &str = "--content-test";
const REVOKE_ONLY: &str = "--revoke-only";

#[derive(Default)]
pub struct Args {
    /// Start without a window.
    pub tray: bool,
    /// Ask the running instance to quit.
    pub quit: bool,
    pub version: bool,
    /// Start without opening the core, and say why.
    pub parked: Option<(ParkReason, u16)>,
    pub mock: Option<Mock>,
    /// Never read the library. Only for the live tests with the owner.
    pub no_library: bool,
    /// Ask Valve to forget the saved sign-in, but keep it here and do not use it. Only for the live
    /// tests, and never passed on to a successor.
    pub revoke_only: bool,
    /// Run one of the scripts for downloads. Only for the live tests, never passed on either.
    pub content_test: Option<ContentTest>,
}

/// The live tests of downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentTest {
    Read,
    Hold,
    Cycle,
    Stop,
    /// `Stop`, but stock Steam is started instead of a Quit.
    Takeover,
    Clean,
}

impl ContentTest {
    fn from_name(name: &str) -> Result<Self, ()> {
        Ok(match name {
            "read" => Self::Read,
            "hold" => Self::Hold,
            "cycle" => Self::Cycle,
            "stop" => Self::Stop,
            "takeover" => Self::Takeover,
            "clean" => Self::Clean,
            _ => return Err(()),
        })
    }
}

pub struct Mock {
    /// As given, to pass on when relaunching.
    pub text: String,
    pub spec: MockSpec,
}

impl Args {
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Args, ()> {
        let mut out = Args::default();
        for arg in args {
            let arg = arg.into_string().map_err(drop)?;
            match arg.split_once('=') {
                None if arg == "--tray" => out.tray = true,
                None if arg == "--quit" => out.quit = true,
                None if arg == "--version" => out.version = true,
                None if cfg!(feature = "attended") && arg == NO_LIBRARY => out.no_library = true,
                None if cfg!(feature = "attended") && arg == REVOKE_ONLY => out.revoke_only = true,
                Some((CONTENT_TEST, name))
                    if cfg!(feature = "attended") && out.content_test.is_none() =>
                {
                    out.content_test = Some(ContentTest::from_name(name)?);
                }
                Some(("--parked", value)) if out.parked.is_none() => {
                    out.parked = Some(parse_parked(value)?);
                }
                Some(("--mock", value)) if out.mock.is_none() => {
                    let spec = MockSpec::parse(value)?;
                    let text = value.to_owned();
                    out.mock = Some(Mock { text, spec });
                }
                _ => return Err(()),
            }
        }
        // Nobody may click while a script runs.
        out.tray |= out.content_test.is_some();
        Ok(out)
    }

    pub fn mode(&self) -> Mode {
        match &self.mock {
            None => Mode::Real,
            Some(mock) => Mode::Mock(mock.spec.clone()),
        }
    }
}

fn parse_parked(value: &str) -> Result<(ParkReason, u16), ()> {
    let (code, detail) = match value.split_once(':') {
        Some((code, detail)) => (code, detail.parse().map_err(drop)?),
        None => (value, 0),
    };
    match ParkReason::from_code(code) {
        None | Some(ParkReason::None) => Err(()),
        Some(reason) => Ok((reason, detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, ()> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn flags() {
        let none = parse(&[]).unwrap_or_default();
        assert!(!none.tray && !none.quit && !none.version);
        assert!(none.parked.is_none() && none.mock.is_none());

        let all = parse(&["--tray", "--quit", "--version"]).unwrap_or_default();
        assert!(all.tray && all.quit && all.version);
    }

    #[test]
    fn parked() {
        let value = |arg| parse(&[arg]).ok().and_then(|a| a.parked);
        assert_eq!(value("--parked=busy"), Some((ParkReason::Busy, 0)));
        assert_eq!(value("--parked=refused:5"), Some((ParkReason::Refused, 5)));
        for bad in ["", "none", "busy:", "busy:x", "busy:65536", "Busy"] {
            assert!(parse(&[&format!("--parked={bad}")]).is_err(), "{bad}");
        }
    }

    #[test]
    fn mock() {
        let args = parse(&["--tray", "--mock=id=a1,games=2"]).unwrap_or_default();
        assert_eq!(args.mode().instance().as_deref(), Some("mock-a1"));
        assert_eq!(args.mock.map(|m| m.text).as_deref(), Some("id=a1,games=2"));
        // A mistyped mock must never fall back to the real core.
        for bad in ["--mock", "--mock=", "--mock=nonsense", "--mock=id=a,x=1"] {
            assert!(parse(&[bad]).is_err(), "{bad}");
        }
    }

    #[test]
    fn live_tests_need_the_attended_build() {
        let attended = if cfg!(feature = "attended") {
            Ok(true)
        } else {
            Err(())
        };
        let args = parse(&[NO_LIBRARY]).map(|args| args.no_library);
        assert_eq!(args, attended);
        let args = parse(&[REVOKE_ONLY]).map(|args| args.revoke_only);
        assert_eq!(args, attended);
        for (name, test) in [
            ("read", ContentTest::Read),
            ("hold", ContentTest::Hold),
            ("cycle", ContentTest::Cycle),
            ("stop", ContentTest::Stop),
            ("takeover", ContentTest::Takeover),
            ("clean", ContentTest::Clean),
        ] {
            let args = parse(&[&format!("{CONTENT_TEST}={name}")]);
            let args = args.map(|args| args.content_test == Some(test) && args.tray);
            assert_eq!(args, attended);
        }
        assert!(parse(&[CONTENT_TEST]).is_err());
        assert!(parse(&[&format!("{CONTENT_TEST}=all")]).is_err());
    }

    #[test]
    fn rejects_everything_else() {
        for bad in ["", "x", "--Tray", "--tray=1", "-tray", "/quit"] {
            assert!(parse(&[bad]).is_err(), "{bad}");
        }
        assert!(parse(&["--parked=busy", "--parked=busy"]).is_err());
        assert!(parse(&["--mock=id=a", "--mock=id=b"]).is_err());
    }
}
