//! The public keys that this version trusts. `docs/phase6/SPEC.md` 4.4 says how they change.

use crate::sshsig::{self, KEY_BLOB};
use crate::{base64, Refused};

/// The main key, then the reserve key, each as the long word in the owner's `.pub` file:
///
/// ```text
/// const MAIN: PublicKey = PublicKey::from_ssh("AAAA...").expect("the main key");
/// const RESERVE: PublicKey = PublicKey::from_ssh("AAAA...").expect("the reserve key");
/// pub const KEYS: &[PublicKey] = &[MAIN, RESERVE];
/// ```
///
/// `tools/release-sign.ps1` finds the main key in this file by `const MAIN` and `from_ssh("...")`, and
/// accepts no other one.
/// Empty until the owner has made his keys.
pub const KEYS: &[PublicKey] = &[];

/// Becomes true once a whole update between two test releases has worked (test W-3).
const TRIED: bool = false;

/// Without it there is no request, and the window shows nothing about updates.
pub const UPDATES: bool = TRIED && !KEYS.is_empty();

/// A point on the curve P-256: x, then y, both big-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(pub [u8; 64]);

impl PublicKey {
    /// From the second word in a `.pub` file of `ssh-keygen`.
    pub const fn from_ssh(word: &str) -> Option<Self> {
        match base64::decode::<KEY_BLOB>(word.as_bytes()) {
            Some((blob, KEY_BLOB)) => match sshsig::point(&blob) {
                Some(point) => Some(PublicKey(point)),
                None => None,
            },
            _ => None,
        }
    }

    /// The SHA-256 that `Offer::key` holds. In base64 it is what `ssh-keygen -l` shows.
    pub fn id(&self) -> Result<[u8; 32], Refused> {
        crate::verify::sha256(&sshsig::key_blob(&self.0))
    }
}
