//! Decides whether a text that offers a new version really comes from us. No network, no files.
//!
//! The answer is no whenever a check fails or cannot be made.

mod base64;
mod keys;
mod sshsig;
mod text;
mod verify;

pub use keys::{PublicKey, KEYS, UPDATES};
pub use text::{newer, Offer, Version};
pub use verify::{check, Hasher};

/// Longest `update.txt` in bytes.
pub const MAX_TEXT: usize = 1024;
/// Longest `update.txt.sig` in bytes.
pub const MAX_SIG: usize = 2048;
/// Largest setup in bytes.
pub const MAX_SETUP: u32 = 25 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Signed by us, but not a text that this version understands.
    Text,
    /// Not a signature in our form, or it does not fit the text.
    Signature,
    /// In our form, but by a key that is not built in. This copy may be too old.
    Key,
    /// Windows could not do its part. The status code of `bcrypt.dll`.
    Crypto(i32),
}
