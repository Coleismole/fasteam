//! The closed list of files in the program folder. Also used by `build.rs`.

pub const HOST: &str = "fasteam.exe";
pub const SETUP: &str = "fasteam-setup.exe";

/// In the order in which they are replaced. `fasteam.exe` is the last one, so it never meets parts
/// that are newer than itself without a journal beside it.
pub const FILES: [&str; 7] = [
    SETUP,
    "fasteam-ui.exe",
    "fasteam-web.exe",
    "README.txt",
    "THIRD-PARTY.txt",
    "LICENSE.txt",
    HOST,
];
