//! Licences that the user has to accept before he installs a game (docs/phase5/SPEC.md, 10.1).
//!
//! The core does not check them, so whatever cannot be read counts as not accepted.

use crate::config::Config;
use crate::play::{Known, PlayWhy};
use crate::CoreError;
use std::ffi::CString;

/// Opens after R-1 and G-9 of the live tests. Until then a licence is accepted in Steam.
pub(crate) const PROVEN_ACCEPT: bool = false;

/// Numbers in the list of an app. The same ones that the check before an install tries.
const MAX_LICENCES: u32 = 10;

/// It becomes a part of a key in a store that we share with stock Steam.
#[derive(Clone, PartialEq, Eq)]
pub struct LicenceId(String);

impl LicenceId {
    pub fn new(id: &str) -> Option<Self> {
        let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        // Beside the licences of a game Steam keeps its play time, its launch options and more. No
        // such name has an underscore, so an id without one could overwrite a setting.
        let ours = id.contains('_') && id.len() <= 64 && id.bytes().all(allowed);
        ours.then(|| Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the web window would show the page at `url`. `pages` is as for `Extras::new`.
    fn has_page(&self, url: &str, pages: &str) -> bool {
        // Nobody has said yet where the pages are.
        if pages.is_empty() {
            return false;
        }
        let rest = url.strip_prefix("https:").or(url.strip_prefix("http:"));
        let rest = match rest {
            Some(rest) => rest.strip_prefix("//"),
            None => Some(url.strip_prefix("//").unwrap_or(url)),
        };
        let id = rest.and_then(|rest| rest.strip_prefix(pages));
        id == Some(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenceState {
    Open,
    Accepted,
    /// Not accepted, or unknown, and it cannot be accepted here.
    InSteam,
}

/// No `Debug`: the id tells which game it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Licence {
    /// `None` if it has a form that we do not know.
    pub id: Option<LicenceId>,
    pub version: i32,
    pub state: LicenceState,
}

/// All licences of an app, also those that Steam shows only in some countries. While nobody is
/// signed in, none counts as accepted.
pub(crate) fn licences(
    config: &Config,
    pages: &str,
    known: &dyn Known,
    app: u32,
) -> Result<Vec<Licence>, CoreError> {
    let signed_in = known.signed_in();
    let mut all = Vec::new();
    // One more than fits, so that a longer list is noticed.
    for n in 0..=MAX_LICENCES {
        let entry = |part: &str| {
            let key = CString::new(format!("common/eulas/{n}/{part}")).unwrap_or_default();
            known.text(app, &key)
        };
        let (id, url) = (entry("id")?, entry("url")?);
        if id.is_empty() && url.is_empty() {
            continue;
        }
        if n == MAX_LICENCES {
            all.truncate(MAX_LICENCES as usize - 1);
            all.push(Licence::strange());
            break;
        }
        let version = version(&entry("version")?);
        let (Some(id), Some(version)) = (LicenceId::new(&id), version) else {
            all.push(Licence::strange());
            continue;
        };
        let shown_before =
            || all.is_empty() && version == 0 && config.accepted(app, None) > Some(0);
        let accepted = signed_in.then(|| config.accepted(app, Some(&id))).flatten();
        let state = match accepted {
            Some(accepted) if accepted >= version || shown_before() => LicenceState::Accepted,
            Some(_) if id.has_page(&url, pages) && config.can_accept() => LicenceState::Open,
            _ => LicenceState::InSteam,
        };
        all.push(Licence {
            id: Some(id),
            version,
            state,
        });
    }
    Ok(all)
}

/// Whether an app that has a licence may be installed. An empty list says no: then the licence is
/// somewhere that we have not looked.
pub(crate) fn all_accepted(licences: &[Licence]) -> bool {
    let accepted = |licence: &Licence| licence.state == LicenceState::Accepted;
    !licences.is_empty() && licences.iter().all(accepted)
}

/// Accepts one licence for the account, after the click of the user on exactly this one. That its
/// page was open is checked by the caller.
pub(crate) fn accept(
    config: &Config,
    pages: &str,
    known: &dyn Known,
    app: u32,
    id: &str,
    version: i32,
) -> Result<Result<(), PlayWhy>, CoreError> {
    if !config.can_accept() {
        return Ok(Err(PlayWhy::Unsupported));
    }
    if !known.signed_in() {
        return Ok(Err(PlayWhy::SignedOut));
    }
    // Read again: it may have changed since the window got it.
    let all = licences(config, pages, known, app)?;
    let same = |licence: &&Licence| {
        licence.version == version && licence.id.as_ref().is_some_and(|i| i.as_str() == id)
    };
    Ok(match all.iter().find(same) {
        Some(licence) if licence.state == LicenceState::Accepted => Ok(()),
        Some(Licence {
            id: Some(id),
            state: LicenceState::Open,
            ..
        }) => match config.accept(app, id, version) {
            true => Ok(()),
            false => Err(PlayWhy::Failed),
        },
        Some(_) => Err(PlayWhy::Licence),
        None => Err(PlayWhy::Failed),
    })
}

impl Licence {
    fn strange() -> Self {
        Self {
            id: None,
            version: 0,
            state: LicenceState::InSteam,
        }
    }
}

/// No version is version 0.
fn version(text: &str) -> Option<i32> {
    if text.is_empty() {
        return Some(0);
    }
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGES: &str = "store.example/eula/";

    #[test]
    fn ids() {
        for good in ["10_eula_0", "eula_10", "_", &format!("_{}", "a".repeat(63))] {
            assert!(LicenceId::new(good).is_some(), "{good}");
        }
        for bad in [
            "",
            "a b_",
            "a_\\b",
            "a_/b",
            "a_.",
            "\u{E4}_",
            &format!("_{}", "a".repeat(64)),
            // What the DLL of the tested build keeps in the same place.
            "LaunchOptions",
            "ViewedLaunchEULA",
            "LastPlayed",
            "Playtime",
            "Playtime2wks",
            "PlaytimeDisconnected",
            "DisableUpdatesUntil",
            "BadgeData",
            "cloud",
            // What `config.rs` asks for to see whether the core answers.
            "hushwisp-never-set",
            "autocloud",
        ] {
            assert!(LicenceId::new(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_the_page_of_this_licence_in_the_store() {
        let id = LicenceId::new("10_eula_0").unwrap();
        for start in ["https://", "http://", "//", ""] {
            assert!(id.has_page(&format!("{start}store.example/eula/10_eula_0"), PAGES));
        }
        assert!(!id.has_page("https://10_eula_0", ""));
        for bad in [
            "",
            "https://store.example/eula/10_eula_1",
            "https://store.example/eula/10_eula_0?a",
            "https://store.example/eula/10_eula_0/",
            "https://store.example.org/eula/10_eula_0",
            "https://example.com/eula/10_eula_0",
            "https:store.example/eula/10_eula_0",
            "https:https://store.example/eula/10_eula_0",
            "ftp://store.example/eula/10_eula_0",
        ] {
            assert!(!id.has_page(bad, PAGES), "{bad}");
        }
    }

    #[test]
    fn versions() {
        for (text, want) in [
            ("", Some(0)),
            ("0", Some(0)),
            ("12", Some(12)),
            ("2147483647", Some(i32::MAX)),
            ("2147483648", None),
            ("-1", None),
            ("+1", None),
            ("1.0", None),
            (" 1", None),
        ] {
            assert_eq!(version(text), want, "{text}");
        }
    }
}
