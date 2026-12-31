//! The checks themselves, with Windows' own cryptography.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::STATUS_INVALID_SIGNATURE;
use windows_sys::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey, BCryptFinishHash, BCryptHash,
    BCryptHashData, BCryptImportKeyPair, BCryptVerifySignature, BCRYPT_ALG_HANDLE,
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    BCRYPT_HASH_HANDLE, BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_SHA512_ALG_HANDLE,
};

use crate::{sshsig, text, Offer, PublicKey, Refused};

/// `text` is `update.txt`, `sig` is `update.txt.sig`. The text is read only after its signature was
/// found good.
pub fn check(text: &[u8], sig: &[u8], keys: &[PublicKey]) -> Result<Offer, Refused> {
    let signature = sshsig::parse(sig).ok_or(Refused::Signature)?;
    // The key in the file only picks one of ours.
    let key = keys
        .iter()
        .find(|key| key.0 == signature.point)
        .ok_or(Refused::Key)?;
    let signed = sshsig::signed_bytes(&hash(BCRYPT_SHA512_ALG_HANDLE, text)?);
    ImportedKey::new(key)?.verify(&sha256(&signed)?, &signature.rs)?;
    text::parse(text, key.id()?).ok_or(Refused::Text)
}

pub fn sha256(data: &[u8]) -> Result<[u8; 32], Refused> {
    hash(BCRYPT_SHA256_ALG_HANDLE, data)
}

fn hash<const N: usize>(algorithm: BCRYPT_ALG_HANDLE, data: &[u8]) -> Result<[u8; N], Refused> {
    let length = u32::try_from(data.len()).map_err(|_| Refused::Text)?;
    let mut out = [0; N];
    // SAFETY: both buffers live and have the given sizes. No secret is used.
    done(unsafe {
        BCryptHash(
            algorithm,
            null(),
            0,
            data.as_ptr(),
            length,
            out.as_mut_ptr(),
            N as u32,
        )
    })?;
    Ok(out)
}

fn done(status: i32) -> Result<(), Refused> {
    // Also a status that is only a warning is not a success.
    if status == 0 {
        Ok(())
    } else {
        Err(Refused::Crypto(status))
    }
}

struct ImportedKey(BCRYPT_KEY_HANDLE);

impl ImportedKey {
    fn new(key: &PublicKey) -> Result<Self, Refused> {
        // A BCRYPT_ECCKEY_BLOB with x and y behind it.
        let mut blob = [0; 72];
        blob[..4].copy_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
        blob[4..8].copy_from_slice(&32u32.to_le_bytes());
        blob[8..].copy_from_slice(&key.0);
        let mut handle = null_mut();
        // SAFETY: the blob lives and has the given size, and `handle` receives the key.
        done(unsafe {
            BCryptImportKeyPair(
                BCRYPT_ECDSA_P256_ALG_HANDLE,
                null_mut(),
                BCRYPT_ECCPUBLIC_BLOB,
                &mut handle,
                blob.as_ptr(),
                blob.len() as u32,
                0,
            )
        })?;
        Ok(ImportedKey(handle))
    }

    fn verify(&self, hash: &[u8; 32], rs: &[u8; 64]) -> Result<(), Refused> {
        // SAFETY: the key is open, and both buffers live and have the given sizes. ECDSA has no
        // padding.
        let status =
            unsafe { BCryptVerifySignature(self.0, null(), hash.as_ptr(), 32, rs.as_ptr(), 64, 0) };
        if status == STATUS_INVALID_SIGNATURE {
            return Err(Refused::Signature);
        }
        done(status)
    }
}

impl Drop for ImportedKey {
    fn drop(&mut self) {
        // SAFETY: open, and closed only here.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

/// SHA-256 in pieces, for the setup while it is loaded.
pub struct Hasher(BCRYPT_HASH_HANDLE);

// SAFETY: a hash object belongs to no thread. It is not `Sync`, so only one uses it at a time.
unsafe impl Send for Hasher {}

impl Hasher {
    pub fn new() -> Result<Self, Refused> {
        let mut handle = null_mut();
        // SAFETY: `handle` receives the hash object. Windows allocates its memory itself.
        done(unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut handle,
                null_mut(),
                0,
                null(),
                0,
                0,
            )
        })?;
        Ok(Hasher(handle))
    }

    pub fn update(&mut self, data: &[u8]) -> Result<(), Refused> {
        // In parts, because Windows counts with 32 bits.
        for part in data.chunks(1 << 30) {
            // SAFETY: the hash object is open, and the buffer lives and has the given size.
            done(unsafe { BCryptHashData(self.0, part.as_ptr(), part.len() as u32, 0) })?;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<[u8; 32], Refused> {
        let mut out = [0; 32];
        // SAFETY: the hash object is open and gives 32 bytes.
        done(unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), 32, 0) })?;
        Ok(out)
    }
}

impl Drop for Hasher {
    fn drop(&mut self) {
        // SAFETY: open, and closed only here.
        unsafe { BCryptDestroyHash(self.0) };
    }
}
