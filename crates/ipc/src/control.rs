//! Names by which a second start and the bench find a running host.
//!
//! `instance` is `None` for the real product and `Some("mock-<id>")` for a mock.

pub fn window_class(instance: Option<&str>) -> String {
    match instance {
        None => "fasteam.host".to_owned(),
        Some(name) => format!("fasteam.host.{name}"),
    }
}

pub fn host_mutex(instance: Option<&str>) -> String {
    match instance {
        None => "Local\\fasteam-host".to_owned(),
        Some(name) => format!("Local\\fasteam-host-{name}"),
    }
}

// Window messages, registered with RegisterWindowMessageW.
pub const MSG_SHOW: &str = "fasteam.show";
pub const MSG_QUIT: &str = "fasteam.quit";
/// Read-only. The WPARAM is one of the `QUERY_` values.
pub const MSG_QUERY: &str = "fasteam.query";

/// Result: `(fs-main wait returns as u32) << 32 | fs-core wait returns`.
pub const QUERY_WAKES: usize = 0;
/// Result: `u64::from_le_bytes(snapshot.to_bytes())`.
pub const QUERY_SNAPSHOT: usize = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_the_spec() {
        assert_eq!(window_class(None), "fasteam.host");
        assert_eq!(window_class(Some("mock-a1")), "fasteam.host.mock-a1");
        assert_eq!(host_mutex(None), r"Local\fasteam-host");
        assert_eq!(host_mutex(Some("mock-a1")), r"Local\fasteam-host-mock-a1");
    }
}
