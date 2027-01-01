//! Writes the measurements of the live tests to the log. Only with the feature `attended`.
//!
//! Yes or no, whole percentages, and callback numbers with their length. Never a count of games.

use std::ffi::CStr;
use std::time::Instant;

use hushwisp_core::Core;
use hushwisp_ipc::Secret;
use hushwisp_log::{log, Code, Count, Ms};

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
        installed_total_equal = answer(probe.installed_total_equal),
        installed_unsure = answer(probe.installed_unsure)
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
    if let Some(content) = probe.content {
        let pct = |share: u8| Count(share.into());
        log!(
            Info,
            "probe.content.shares",
            at = at,
            folder_equal = pct(content.folder_equal),
            size_equal = pct(content.size_equal),
            manifests_whole = content.manifests_whole,
            folder_named = pct(content.folder_named),
            all_removable = content.all_removable,
            refused_shared = content.refused_shared,
            refused_files = content.refused_files,
            refused_folder = content.refused_folder,
            licence_found = content.licence_found,
            dlc_found = content.dlc_found,
            dlc_licence_found = content.dlc_licence_found,
            idle = pct(content.idle),
            longest = Ms(content.longest_ms),
            longest_removable = Ms(content.longest_removable_ms)
        );
    }
    for (id, len) in probe.callbacks {
        let (id, len) = (Count(id as u32), Count(len as u32));
        log!(Info, "probe.callback", at = at, id = id, len = len);
    }
}

/// Whole days until the saved sign-in ends. Negative if unknown.
pub fn expiry(days: i16) {
    match u32::try_from(days) {
        Ok(days) => log!(Info, "probe.expiry", days = Count(days)),
        Err(_) => log!(Info, "probe.expiry", days = Code("unknown")),
    }
}

/// Checks all of Valve's files that are loaded so far. A failure is only noted here: `log_on`
/// checks again and refuses.
pub fn modules(core: &dyn Core) {
    let start = Instant::now();
    let ok = core.check_modules().is_ok();
    let ms = Ms(start.elapsed().as_millis() as u32);
    log!(Info, "probe.modules", ok = ok, ms = ms);
    if !ok {
        suspect();
    }
}

/// The file that failed a signature check: one of the names that everybody has, or `other`.
pub fn suspect() {
    log!(
        Error,
        "probe.signature",
        file = Code(hushwisp_core::suspect())
    );
}

fn answer(value: Option<bool>) -> Code {
    Code(match value {
        None => "unknown",
        Some(true) => "yes",
        Some(false) => "no",
    })
}
