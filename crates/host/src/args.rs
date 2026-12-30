//! Command line of `fasteam.exe`.

use std::ffi::OsString;

use fasteam_core::{MockSpec, Mode};
use fasteam_ipc::ParkReason;

pub const NO_LIBRARY: &str = "--no-library";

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
    fn no_library_needs_the_attended_build() {
        let args = parse(&[NO_LIBRARY]).map(|args| args.no_library);
        let attended = cfg!(feature = "attended");
        assert_eq!(args, if attended { Ok(true) } else { Err(()) });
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
