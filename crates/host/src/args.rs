//! Command line of `hushwisp.exe`.

use std::ffi::OsString;

use hushwisp_core::{MockSpec, Mode};
use hushwisp_ipc::ParkReason;

pub const NO_LIBRARY: &str = "--no-library";
pub const NO_ANNOUNCE: &str = "--no-announce";
/// For a parked successor: tell the user that a save did not get into the cloud.
pub const NOT_SAVED: &str = "--not-saved";
const SOCIAL_TEST: &str = "--social-test";
const CONTENT_TEST: &str = "--content-test";
const REVOKE_ONLY: &str = "--revoke-only";
const PLAY_TEST: &str = "--play-test";

#[derive(Default)]
pub struct Args {
    /// Start without a window.
    pub tray: bool,
    /// Ask the running instance to quit.
    pub quit: bool,
    /// The same for our setup: never forced, and quick to say no.
    pub quit_for_setup: bool,
    /// Only tidy up after an earlier crash. Opens no core.
    pub repair: bool,
    pub version: bool,
    /// Start without opening the core, and say why.
    pub parked: Option<(ParkReason, u16)>,
    /// The process before this one could not say any more that a save is only on this PC.
    pub not_saved: bool,
    pub mock: Option<Mock>,
    /// Never read the library. Only for the live tests with the owner.
    pub no_library: bool,
    /// Ask Valve to forget the saved sign-in, but keep it here and do not use it. Only for the live
    /// tests, and never passed on to a successor.
    pub revoke_only: bool,
    /// Run one of the scripts for downloads. Only for the live tests, never passed on either.
    pub content_test: Option<ContentTest>,
    /// Neither use nor change the state that the user has chosen, and announce nothing. A successor
    /// gets it too.
    pub no_announce: bool,
    /// One of the live tests of friends and web views, never passed on.
    pub social_test: Option<SocialTest>,
    /// One of the live tests of games. They only read, or start stock Steam. Never passed on.
    pub play_test: Option<PlayTest>,
}

/// The live tests R-1 and R-3 of docs/phase5/SPEC.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayTest {
    Read,
    Handover,
}

impl PlayTest {
    fn from_name(name: &str) -> Result<Self, ()> {
        match name {
            "read" => Ok(Self::Read),
            "handover" => Ok(Self::Handover),
            _ => Err(()),
        }
    }
}

/// The live tests of friends, chat and web views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocialTest {
    Friends,
    Link,
    Web,
    Handover,
    /// This and `Chat` have no script. They open gates for the owner.
    State,
    Chat,
}

impl SocialTest {
    fn from_name(name: &str) -> Result<Self, ()> {
        Ok(match name {
            "friends" => Self::Friends,
            "link" => Self::Link,
            "web" => Self::Web,
            "handover" => Self::Handover,
            "state" => Self::State,
            "chat" => Self::Chat,
            _ => return Err(()),
        })
    }

    pub fn is_script(self) -> bool {
        !matches!(self, Self::State | Self::Chat)
    }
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
                None if arg == "--quit-for-setup" => out.quit_for_setup = true,
                None if arg == "--repair" => out.repair = true,
                None if arg == "--version" => out.version = true,
                None if cfg!(feature = "attended") && arg == NO_LIBRARY => out.no_library = true,
                None if cfg!(feature = "attended") && arg == REVOKE_ONLY => out.revoke_only = true,
                Some((CONTENT_TEST, name))
                    if cfg!(feature = "attended") && out.content_test.is_none() =>
                {
                    out.content_test = Some(ContentTest::from_name(name)?);
                }
                None if arg == NOT_SAVED => out.not_saved = true,
                None if arg == NO_ANNOUNCE => out.no_announce = true,
                Some((SOCIAL_TEST, name))
                    if cfg!(feature = "attended") && out.social_test.is_none() =>
                {
                    out.social_test = Some(SocialTest::from_name(name)?);
                }
                Some((PLAY_TEST, name))
                    if cfg!(feature = "attended") && out.play_test.is_none() =>
                {
                    out.play_test = Some(PlayTest::from_name(name)?);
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
        let tests = [
            out.content_test.is_some(),
            out.social_test.is_some(),
            out.play_test.is_some(),
        ];
        if tests.into_iter().filter(|test| *test).count() > 1 {
            return Err(());
        }
        // Nobody may click while a script runs, and nobody may see the owner because of one.
        out.tray |= out.has_script();
        out.no_announce |= out.has_script();
        if out.social_test == Some(SocialTest::Web) {
            // It needs no core.
            out.parked = Some((ParkReason::StockSteam, 0));
        }
        Ok(out)
    }

    /// Any live test. None of them may show the first page or go past it.
    pub fn is_live_test(&self) -> bool {
        self.no_announce || self.has_script() || self.social_test.is_some()
    }

    /// A live test that runs by itself, without a window.
    pub fn has_script(&self) -> bool {
        self.content_test.is_some()
            || self.play_test.is_some()
            || self.social_test.is_some_and(SocialTest::is_script)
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

        let all = ["--tray", "--quit", "--version", NO_ANNOUNCE];
        let all = parse(&all).unwrap_or_default();
        assert!(all.tray && all.quit && all.version);
        assert!(all.no_announce && !none.no_announce);
        assert!(all.is_live_test() && !none.is_live_test());
        assert!(!all.quit_for_setup && !all.repair);
        let setup = parse(&["--quit-for-setup", "--repair"]).unwrap_or_default();
        assert!(setup.quit_for_setup && setup.repair && !setup.quit);
        let next = parse(&["--parked=stock-steam:0", "--tray", NOT_SAVED]).unwrap_or_default();
        assert!(next.not_saved && next.parked.is_some() && !none.not_saved);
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
            let args =
                args.map(|args| args.content_test == Some(test) && args.tray && args.no_announce);
            assert_eq!(args, attended);
        }
        for (name, test) in [
            ("friends", SocialTest::Friends),
            ("link", SocialTest::Link),
            ("web", SocialTest::Web),
            ("handover", SocialTest::Handover),
            ("state", SocialTest::State),
            ("chat", SocialTest::Chat),
        ] {
            let args = parse(&[&format!("{SOCIAL_TEST}={name}")]);
            let args = args.map(|args| {
                let script = test.is_script();
                let parked = args.parked.is_some() == (test == SocialTest::Web);
                parked
                    && args.social_test == Some(test)
                    && [args.tray, args.no_announce] == [script; 2]
            });
            assert_eq!(args, attended);
        }
        for (name, test) in [("read", PlayTest::Read), ("handover", PlayTest::Handover)] {
            let args = parse(&[&format!("{PLAY_TEST}={name}")]);
            let args =
                args.map(|args| args.play_test == Some(test) && args.tray && args.no_announce);
            assert_eq!(args, attended);
            let both = [
                format!("{PLAY_TEST}={name}"),
                format!("{CONTENT_TEST}=read"),
            ];
            assert!(parse(&[&both[0], &both[1]]).is_err());
        }
        assert!(parse(&[&format!("{PLAY_TEST}=groups")]).is_err());
        assert!(parse(&[&format!("{SOCIAL_TEST}=all")]).is_err());
        let both = [
            format!("{SOCIAL_TEST}=link"),
            format!("{CONTENT_TEST}=read"),
        ];
        assert!(parse(&[&both[0], &both[1]]).is_err());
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
