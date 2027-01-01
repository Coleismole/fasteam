//! Text for Windows.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};

/// Zero-terminated UTF-16.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn from_wide(text: &[u16]) -> OsString {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    OsString::from_wide(&text[..end])
}

/// # Safety
/// `text` must be a zero-terminated string.
pub unsafe fn from_wide_ptr(text: *const u16) -> OsString {
    let mut len = 0;
    while *text.add(len) != 0 {
        len += 1;
    }
    OsString::from_wide(std::slice::from_raw_parts(text, len))
}
