//! What the tests of this crate can reach. In a release build every function here does nothing.

use std::time::Duration;

/// Ends the process on the spot, like a power cut, if the test asked for this step.
pub fn reach(step: &str) {
    #[cfg(debug_assertions)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        if var("STOP").is_some_and(|wanted| wanted == step) {
            unsafe { TerminateProcess(GetCurrentProcess(), 99) };
        }
        if var("PAUSE").is_some_and(|wanted| wanted == step) {
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = step;
}

pub fn var(name: &str) -> Option<String> {
    if cfg!(debug_assertions) {
        return std::env::var(format!("HUSHWISP_SETUP_TEST_{name}")).ok();
    }
    None
}

/// A time limit of the spec. A test that waits for its end may shorten it: `LOCK_MS` is for files that
/// are in use, `LIMIT_MS` for programs. They are apart because a slow PC needs seconds to start one.
pub fn limit(name: &str, normal: Duration) -> Duration {
    match var(name).and_then(|ms| ms.parse().ok()) {
        Some(ms) => normal.min(Duration::from_millis(ms)),
        None => normal,
    }
}
