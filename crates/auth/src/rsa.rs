//! Encrypts the password with the key that the service hands out.

use std::ptr::{null, null_mut};

use hushwisp_ipc::Secret;
use windows_sys::Win32::Security::Cryptography::{
    BCryptDestroyKey, BCryptEncrypt, BCryptImportKeyPair, BCRYPT_KEY_HANDLE, BCRYPT_PAD_PKCS1,
    BCRYPT_RSAPUBLIC_BLOB, BCRYPT_RSAPUBLIC_MAGIC, BCRYPT_RSA_ALG_HANDLE,
};

const MIN_BITS: usize = 1024;
const MAX_BITS: usize = 4096;
/// What the padding needs at least.
const PADDING: usize = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RsaError {
    BadKey,
    /// The password does not fit into one block of this key.
    TooLong,
}

pub struct PublicKey {
    /// Big-endian without leading zeros, as is `exponent`.
    modulus: Vec<u8>,
    exponent: Vec<u8>,
}

impl PublicKey {
    /// Both numbers in hex.
    pub fn new(modulus: &[u8], exponent: &[u8]) -> Result<Self, RsaError> {
        let modulus = number(modulus).ok_or(RsaError::BadKey)?;
        let exponent = number(exponent).ok_or(RsaError::BadKey)?;
        let odd = |n: &[u8]| n.last().is_some_and(|b| b & 1 == 1);
        let key = PublicKey { modulus, exponent };
        let good = (MIN_BITS..=MAX_BITS).contains(&key.bits())
            && odd(&key.modulus)
            && odd(&key.exponent)
            && key.exponent != [1]
            && key.exponent.len() <= key.modulus.len();
        good.then_some(key).ok_or(RsaError::BadKey)
    }

    pub fn bits(&self) -> usize {
        let unused = self.modulus.first().map_or(0, |b| b.leading_zeros());
        self.modulus.len() * 8 - unused as usize
    }

    /// PKCS#1 v1.5.
    pub fn encrypt(&self, plain: &Secret) -> Result<Vec<u8>, RsaError> {
        let plain = plain.as_bytes();
        if plain.len() + PADDING > self.modulus.len() {
            return Err(RsaError::TooLong);
        }
        let key = ImportedKey::new(self)?;
        let mut out = vec![0; self.modulus.len()];
        let mut written = 0;
        // SAFETY: the key is open, and both buffers live and have the given sizes. This padding
        // needs no further information.
        let status = unsafe {
            BCryptEncrypt(
                key.0,
                plain.as_ptr(),
                plain.len() as u32,
                null(),
                null_mut(),
                0,
                out.as_mut_ptr(),
                out.len() as u32,
                &mut written,
                BCRYPT_PAD_PKCS1,
            )
        };
        if status < 0 || written as usize != out.len() {
            return Err(RsaError::BadKey);
        }
        Ok(out)
    }
}

/// Hex to bytes without leading zeros. `None` if it is empty, too long or not hex.
fn number(hex: &[u8]) -> Option<Vec<u8>> {
    let start = hex.iter().position(|&c| c != b'0')?;
    let digits = &hex[start..];
    if digits.len() > MAX_BITS / 4 {
        return None;
    }
    let digit = |c: &u8| char::from(*c).to_digit(16).map(|v| v as u8);
    // From the right, because the number of digits can be odd.
    let mut bytes = digits
        .rchunks(2)
        .map(|pair| pair.iter().try_fold(0u8, |v, c| Some(v << 4 | digit(c)?)))
        .collect::<Option<Vec<u8>>>()?;
    bytes.reverse();
    Some(bytes)
}

struct ImportedKey(BCRYPT_KEY_HANDLE);

impl ImportedKey {
    fn new(key: &PublicKey) -> Result<Self, RsaError> {
        // A BCRYPT_RSAKEY_BLOB with its two numbers behind it.
        let header = [
            BCRYPT_RSAPUBLIC_MAGIC,
            key.bits() as u32,
            key.exponent.len() as u32,
            key.modulus.len() as u32,
            0,
            0,
        ];
        let mut blob: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
        blob.extend_from_slice(&key.exponent);
        blob.extend_from_slice(&key.modulus);

        let mut handle = null_mut();
        // SAFETY: the blob lives and has the given size, and `handle` receives the key.
        let status = unsafe {
            BCryptImportKeyPair(
                BCRYPT_RSA_ALG_HANDLE,
                null_mut(),
                BCRYPT_RSAPUBLIC_BLOB,
                &mut handle,
                blob.as_ptr(),
                blob.len() as u32,
                0,
            )
        };
        if status < 0 {
            return Err(RsaError::BadKey);
        }
        Ok(ImportedKey(handle))
    }
}

impl Drop for ImportedKey {
    fn drop(&mut self) {
        // SAFETY: open, and closed only here.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{to_hex, Random};
    use windows_sys::Win32::Security::Cryptography::{
        BCryptDecrypt, BCryptExportKey, BCryptFinalizeKeyPair, BCryptGenerateKeyPair,
    };

    fn secret(bytes: &[u8]) -> Secret {
        Secret::from_vec(bytes.to_vec())
    }

    /// A new key pair, and its public half in the form the service uses.
    fn make_pair(bits: u32) -> (ImportedKey, PublicKey) {
        let mut handle = null_mut();
        let mut blob = vec![0u8; 24 + 8 + 512];
        let mut size = 0;
        // SAFETY: live buffers of the given sizes, and a key that `ImportedKey` closes.
        let pair = unsafe {
            let made = BCryptGenerateKeyPair(BCRYPT_RSA_ALG_HANDLE, &mut handle, bits, 0);
            assert_eq!(made, 0);
            let pair = ImportedKey(handle);
            assert_eq!(BCryptFinalizeKeyPair(handle, 0), 0);
            let exported = BCryptExportKey(
                handle,
                null_mut(),
                BCRYPT_RSAPUBLIC_BLOB,
                blob.as_mut_ptr(),
                blob.len() as u32,
                &mut size,
                0,
            );
            assert_eq!(exported, 0);
            pair
        };
        let at = |n: usize| u32::from_le_bytes(blob[n..n + 4].try_into().unwrap()) as usize;
        let (exponent, modulus) = blob[24..size as usize].split_at(at(8));
        assert_eq!(modulus.len(), at(12));
        // One more leading zero, as in the "010001" that is usual for the exponent.
        let exponent = format!("00{}", to_hex(exponent));
        let key = PublicKey::new(to_hex(modulus).as_bytes(), exponent.as_bytes()).unwrap();
        (pair, key)
    }

    fn decrypt(pair: &ImportedKey, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 512];
        let mut size = 0;
        // SAFETY: open key, live buffers of the given sizes.
        let status = unsafe {
            BCryptDecrypt(
                pair.0,
                data.as_ptr(),
                data.len() as u32,
                null(),
                null_mut(),
                0,
                out.as_mut_ptr(),
                out.len() as u32,
                &mut size,
                BCRYPT_PAD_PKCS1,
            )
        };
        assert_eq!(status, 0);
        out.truncate(size as usize);
        out
    }

    #[test]
    fn the_owner_of_the_key_can_decrypt() {
        for bits in [2048, 4096] {
            let (pair, key) = make_pair(bits);
            assert_eq!(key.bits(), bits as usize);
            let longest = bits as usize / 8 - PADDING;
            for plain in [
                "p".to_string(),
                "p\u{e4}ss \u{1f511}".to_string(),
                "x".repeat(longest),
            ] {
                let sealed = key.encrypt(&secret(plain.as_bytes())).unwrap();
                assert_eq!(sealed.len(), bits as usize / 8);
                assert!(decrypt(&pair, &sealed) == plain.as_bytes());
                let again = key.encrypt(&secret(plain.as_bytes())).unwrap();
                assert!(sealed != again, "the padding is not random");
            }
            let too_long = secret(&vec![b'x'; longest + 1]);
            assert_eq!(key.encrypt(&too_long).err(), Some(RsaError::TooLong));
        }
    }

    /// An odd number with exactly this many bits.
    fn odd_number(bits: usize) -> String {
        let mut bytes = Random(bits as u64).bytes(bits.div_ceil(8));
        let top = (bits - 1) % 8;
        bytes[0] = bytes[0] & ((1 << top) - 1) | 1 << top;
        *bytes.last_mut().unwrap() |= 1;
        to_hex(&bytes)
    }

    #[test]
    fn key_limits() {
        let ok = |n: &str, e: &str| PublicKey::new(n.as_bytes(), e.as_bytes()).is_ok();
        for (bits, good) in [
            (512, false),
            (1023, false),
            (1024, true),
            (1025, true),
            (4095, true),
            (4096, true),
            (4097, false),
            (8192, false),
        ] {
            assert_eq!(ok(&odd_number(bits), "010001"), good, "{bits} bits");
        }
        let n = odd_number(2048);
        assert!(ok(&n, "3") && ok(&n, "10001") && ok(&n.to_uppercase(), "010001"));
        assert!(ok(&format!("0000{n}"), "0000010001"));
        for bad in ["", "0", "1", "01", "2", "010000", "-3", "0x3", "3 ", "+3"] {
            assert!(!ok(&n, bad), "exponent {bad:?}");
        }
        let mut even = n.clone();
        even.replace_range(even.len() - 1.., "e");
        assert!(!ok(&even, "010001"));
        for bad in ["", "00", "zz", &format!("{n}\n"), &n.replace('1', "g")] {
            assert!(!ok(bad, "010001"));
        }
        // Longer than the modulus.
        assert!(!ok(&odd_number(1024), &odd_number(2048)));
    }

    #[test]
    fn what_windows_refuses_is_a_bad_key_and_no_panic() {
        // Odd sizes and huge exponents pass our own checks. Windows may take or refuse them.
        for (n, e) in [(1025, 1025), (1031, 17), (2048, 2047), (4095, 65)] {
            let key = PublicKey::new(odd_number(n).as_bytes(), odd_number(e).as_bytes()).unwrap();
            let got = key.encrypt(&secret(b"abc"));
            assert!(matches!(got, Ok(_) | Err(RsaError::BadKey)));
        }
    }
}
