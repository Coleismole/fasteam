//! SHA-256 from Windows. Also used by `build.rs`.

use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

pub type Hash = [u8; 32];

pub fn sha256(data: &[u8]) -> std::io::Result<Hash> {
    let mut out = [0; 32];
    let len = u32::try_from(data.len()).map_err(std::io::Error::other)?;
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            len,
            out.as_mut_ptr(),
            32,
        )
    };
    if status != 0 {
        return Err(std::io::Error::other("BCryptHash"));
    }
    Ok(out)
}
