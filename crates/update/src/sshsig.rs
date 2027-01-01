//! Takes the output of `ssh-keygen -Y sign` apart (OpenSSH, PROTOCOL.sshsig). Decides nothing
//! about keys and does no cryptography.

use crate::{base64, MAX_SIG};

const BEGIN: &[u8] = b"-----BEGIN SSH SIGNATURE-----\n";
const END: &[u8] = b"\n-----END SSH SIGNATURE-----\n";
const MAGIC: &[u8] = b"SSHSIG";
const VERSION: u32 = 1;
/// A signature that the same key made for something else is worth nothing here.
const NAMESPACE: &[u8] = b"hushwisp-update";
const HASH: &[u8] = b"sha512";
const KEY_TYPE: &[u8] = b"ecdsa-sha2-nistp256";

/// What stands before the point in a public key: its type, the name of the curve, and the start of
/// the last field with the mark of an uncompressed point.
const KEY_HEAD: &[u8] = b"\0\0\0\x13ecdsa-sha2-nistp256\0\0\0\x08nistp256\0\0\0\x41\x04";
pub const KEY_BLOB: usize = KEY_HEAD.len() + 64;

pub struct Signature {
    /// The key that claims to have signed.
    pub point: [u8; 64],
    /// r, then s, both big-endian.
    pub rs: [u8; 64],
}

pub fn parse(file: &[u8]) -> Option<Signature> {
    if file.len() > MAX_SIG {
        return None;
    }
    let body = file.strip_prefix(BEGIN)?.strip_suffix(END)?;
    let lines = body.split(|&c| c == b'\n');
    if lines.clone().any(<[u8]>::is_empty) {
        return None;
    }
    let letters: Vec<u8> = lines.flatten().copied().collect();
    let (blob, length) = base64::decode::<MAX_SIG>(&letters)?;

    let mut rest = blob[..length].strip_prefix(MAGIC)?;
    if number(&mut rest)? != VERSION {
        return None;
    }
    let point = point(string(&mut rest)?)?;
    let same = string(&mut rest)? == NAMESPACE
        && string(&mut rest)?.is_empty() // reserved
        && string(&mut rest)? == HASH;
    let mut signature = string(&mut rest)?;
    if !same || !rest.is_empty() || string(&mut signature)? != KEY_TYPE {
        return None;
    }
    let mut pair = string(&mut signature)?;
    let mut rs = [0; 64];
    integer(&mut pair, &mut rs[..32])?;
    integer(&mut pair, &mut rs[32..])?;
    (signature.is_empty() && pair.is_empty()).then_some(Signature { point, rs })
}

/// What the signature covers, for a text with this SHA-512.
pub fn signed_bytes(sha512: &[u8; 64]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for field in [NAMESPACE, b"", HASH, sha512] {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// The point in a public key of the one type that we use.
pub const fn point(blob: &[u8]) -> Option<[u8; 64]> {
    if blob.len() != KEY_BLOB {
        return None;
    }
    let (head, tail) = blob.split_at(KEY_HEAD.len());
    let mut i = 0;
    while i < head.len() {
        if head[i] != KEY_HEAD[i] {
            return None;
        }
        i += 1;
    }
    tail.first_chunk().copied()
}

pub fn key_blob(point: &[u8; 64]) -> Vec<u8> {
    [KEY_HEAD, point].concat()
}

fn number(rest: &mut &[u8]) -> Option<u32> {
    let (first, tail) = rest.split_first_chunk()?;
    *rest = tail;
    Some(u32::from_be_bytes(*first))
}

fn string<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = number(rest)? as usize;
    let (value, tail) = rest.split_at_checked(length)?;
    *rest = tail;
    Some(value)
}

/// A positive number in its shortest form, written to the end of `out`.
fn integer(rest: &mut &[u8], out: &mut [u8]) -> Option<()> {
    let value = string(rest)?;
    let digits = match value {
        // A zero in front only keeps the first bit from meaning "negative".
        [0, tail @ ..] if tail.first() >= Some(&0x80) => tail,
        [1..=0x7f, ..] => value,
        _ => return None,
    };
    let start = out.len().checked_sub(digits.len())?;
    out[start..].copy_from_slice(digits);
    Some(())
}
