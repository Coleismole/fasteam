//! The closed list of files in the program folder. Also used by `build.rs`.

pub const HOST: &str = "hushwisp.exe";
pub const SETUP: &str = "hushwisp-setup.exe";

/// In the order in which they are replaced. `hushwisp.exe` is the last one, so it never meets parts
/// that are newer than itself without a journal beside it.
pub const FILES: [&str; 7] = [
    SETUP,
    "hushwisp-ui.exe",
    "hushwisp-web.exe",
    "README.txt",
    "THIRD-PARTY.txt",
    "LICENSE.txt",
    HOST,
];
