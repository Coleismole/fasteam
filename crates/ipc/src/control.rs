//! Names by which a second start and the bench find a running host.
//!
//! `instance` is `None` for the real product and `Some("mock-<id>")` for a mock.

pub fn window_class(instance: Option<&str>) -> String {
    match instance {
        None => "vapour.host".to_owned(),
        Some(name) => format!("vapour.host.{name}"),
    }
}

pub fn host_mutex(instance: Option<&str>) -> String {
    match instance {
        None => "Local\\vapour-host".to_owned(),
        Some(name) => format!("Local\\vapour-host-{name}"),
    }
}

/// Event that exists while an ended host has a parked successor, from before the old one gives up
/// `host_mutex`. It tells `--quit` that a free mutex does not mean that nothing runs.
pub fn successor_event(instance: Option<&str>) -> String {
    match instance {
        None => "Local\\vapour-successor".to_owned(),
        Some(name) => format!("Local\\vapour-successor-{name}"),
    }
}

// Window messages, registered with RegisterWindowMessageW.
pub const MSG_SHOW: &str = "vapour.show";
pub const MSG_QUIT: &str = "vapour.quit";
/// From `--quit-for-setup`. As `MSG_QUIT`, but it never forces an end and says nothing to the user.
pub const MSG_QUIT_FOR_SETUP: &str = "vapour.quit-for-setup";
/// Read-only. The WPARAM is one of the `QUERY_` values.
pub const MSG_QUERY: &str = "vapour.query";

/// Result: `(fs-main wait returns as u32) << 32 | fs-core wait returns`.
pub const QUERY_WAKES: usize = 0;
/// Result: `u64::from_le_bytes(snapshot.to_bytes())`.
pub const QUERY_SNAPSHOT: usize = 1;
/// Result: 1 if a complete library was handed to the current window, else 0.
pub const QUERY_LIBRARY: usize = 2;
/// Result: 0 no download job, 1 paused or waiting, 2 running.
pub const QUERY_DOWNLOADS: usize = 3;
/// Result: the `SOCIAL_` bits.
pub const QUERY_SOCIAL: usize = 4;
// 5 is `QUERY_PLAY` of Phase 5.
/// Result: `number of MSG_QUIT_FOR_SETUP so far << 1 | 1 if the last one was denied`.
pub const QUERY_SETUP_QUIT: usize = 6;

/// The friends list was sent to the current window.
pub const SOCIAL_LIST: usize = 1;
/// A chat is open.
pub const SOCIAL_CHAT: usize = 2;
/// The web program runs, or its folder still exists. A folder that the user keeps does not count.
pub const SOCIAL_WEB: usize = 4;
pub const SOCIAL_LINK_READY: usize = 8;
/// A request to Steam has no answer yet.
pub const SOCIAL_REQUEST: usize = 16;
/// A state is announced.
pub const SOCIAL_ANNOUNCED: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_the_spec() {
        assert_eq!(window_class(None), "vapour.host");
        assert_eq!(window_class(Some("mock-a1")), "vapour.host.mock-a1");
        assert_eq!(host_mutex(None), r"Local\vapour-host");
        assert_eq!(host_mutex(Some("mock-a1")), r"Local\vapour-host-mock-a1");
        assert_eq!(successor_event(None), r"Local\vapour-successor");
        assert_eq!(
            successor_event(Some("mock-a1")),
            r"Local\vapour-successor-mock-a1"
        );
    }
}
