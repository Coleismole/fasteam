//! Writes the measurements of the live tests to the log. Only with the feature `attended`.
//!
//! Yes or no, whole percentages, and callback numbers with their length. Never a count of games.

use std::ffi::CStr;

use fasteam_core::Core;
use fasteam_ipc::Secret;
use fasteam_log::{log, Code, Count};

/// `at` names the moment. `account` ends with a NUL and is only passed on to the core.
pub fn write(core: &mut dyn Core, at: &'static str, account: Option<&Secret>) {
    let account = account.and_then(|a| CStr::from_bytes_with_nul(a.as_bytes()).ok());
    let probe = core.probe(account);
    let at = Code(at);
    log!(
        Info,
        "probe.core",
        at = at,
        cached_credentials = answer(probe.cached_credentials),
        installed_total_equal = answer(probe.installed_total_equal)
    );
    if let Some(shares) = probe.shares {
        let pct = |share: u8| Count(share.into());
        log!(
            Info,
            "probe.shares",
            at = at,
            name = pct(shares.name),
            kind = pct(shares.kind),
            minutes = pct(shares.minutes),
            last_played = pct(shares.last_played),
            art_hashed = pct(shares.art_hashed),
            art_plain = pct(shares.art_plain),
            art_refused = pct(shares.art_refused)
        );
    }
    for (id, len) in probe.callbacks {
        let (id, len) = (Count(id as u32), Count(len as u32));
        log!(Info, "probe.callback", at = at, id = id, len = len);
    }
}

fn answer(value: Option<bool>) -> Code {
    Code(match value {
        None => "unknown",
        Some(true) => "yes",
        Some(false) => "no",
    })
}
