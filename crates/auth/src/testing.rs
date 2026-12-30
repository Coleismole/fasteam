//! Helpers of the tests in this crate.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

pub use crate::mock::{base64url, token_with, STEAM_ID};
use crate::Session;

/// Bytes from text like "0A 07".
pub fn hex(text: &str) -> Vec<u8> {
    let bytes = text.split_whitespace();
    bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The same numbers in every run (xorshift). The seed must not be 0.
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 16) % n as u64) as usize
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.below(256) as u8).collect()
    }
}

/// A folder of its own beside the test program. Deleted at the end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut path = std::env::current_exe().unwrap();
        path.set_file_name(format!("auth-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compared without printing anything.
pub fn same_session(a: &Session, b: &Session) -> bool {
    a.steam_id == b.steam_id
        && a.account == b.account
        && a.token == b.token
        && a.expires == b.expires
}
