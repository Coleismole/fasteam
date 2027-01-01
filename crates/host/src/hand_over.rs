//! Start in Steam (docs/phase5/SPEC.md, section 9): once our core has gone, stock Steam is started
//! and told which game the user wants.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Instant;

use hushwisp_core::Mode;
use hushwisp_log::{log, Count, Ms};

use crate::core_thread::SiteResult;
use crate::spawn::{self, Environment};

/// Open since R-3 of the live tests, 2027-01-01. The mock does not care: it starts nothing.
const PROVEN_HANDOVER: bool = true;

/// For R-3 of the live tests.
#[cfg(feature = "attended")]
pub const NO_GAME: u32 = 0;

/// What a mock writes in place of a start.
const MOCK_FILE: &str = "steam-start";

/// The Windows code for a core that has not ended in time, so that nothing was started.
pub const NOT_ENDED: u16 = 1460;

pub fn is_open(mode: &Mode) -> bool {
    PROVEN_HANDOVER || matches!(mode, Mode::Mock(_))
}

/// Only a number gets into the link.
fn arguments(app: u32) -> String {
    // The live test starts no game, only Steam.
    #[cfg(feature = "attended")]
    if app == NO_GAME {
        return "-- \"steam://open/games\"".to_owned();
    }
    format!("-- \"steam://rungameid/{app}\"")
}

/// Starts stock Steam, once. Our core must be gone. Returns the Windows code, 0 if it was started.
pub fn start(
    site: &SiteResult,
    data: Option<&Path>,
    environment: Option<&Environment>,
    app: u32,
) -> u16 {
    let since = Instant::now();
    let result = match site.as_ref().map_err(|e| *e).map(|site| site.starter()) {
        Ok(Ok(Some(steam))) => {
            spawn::start_other(&steam.exe(), &arguments(app), steam.dir(), environment).map(drop)
        }
        Ok(Ok(None)) => match data {
            Some(data) => fs::create_dir_all(data)
                .and_then(|()| fs::write(data.join(MOCK_FILE), arguments(app))),
            None => Err(io::ErrorKind::NotFound.into()),
        },
        // Steam is not there, or its program is not signed by Valve.
        Ok(Err(error)) | Err(error) => {
            log!(
                Error,
                "handover.refused",
                detail = Count(error.detail().into())
            );
            Err(io::Error::from_raw_os_error(2))
        }
    };
    let code = result.map_or_else(|e| e.raw_os_error().unwrap_or(1), |()| 0);
    let ms = Ms(since.elapsed().as_millis() as u32);
    log!(Info, "handover.started", ms = ms, code = Count(code as u32));
    code as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_core::{CoreError, MockSpec, Site};

    #[test]
    fn the_gate_is_open_since_its_live_test() {
        assert!(is_open(&Mode::Real));
    }

    #[test]
    fn only_the_number_of_the_game_gets_into_the_link() {
        assert_eq!(arguments(10), r#"-- "steam://rungameid/10""#);
        assert_eq!(arguments(u32::MAX), r#"-- "steam://rungameid/4294967295""#);
    }

    #[test]
    fn a_mock_starts_nothing() {
        let folder = std::env::temp_dir().join(format!("hushwisp-over-{}", std::process::id()));
        let spec = MockSpec::parse(&format!("id=over{}", std::process::id())).unwrap();
        let site = Site::new(&Mode::Mock(spec));
        assert_eq!(start(&site, Some(&folder), None, 7), 0);
        let text = fs::read_to_string(folder.join(MOCK_FILE)).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(text, arguments(7));
        assert_ne!(start(&site, None, None, 7), 0);
        assert_eq!(start(&Err(CoreError::NoInstall), None, None, 7), 2);
    }
}
