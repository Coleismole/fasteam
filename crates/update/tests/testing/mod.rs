//! Makes keys and signatures at run time, also wrong ones.

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use hushwisp_update::PublicKey;
use windows_sys::Win32::Security::Cryptography::*;

/// The number of points of P-256. r and s must be below it.
pub const ORDER: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
];

/// A key pair that never leaves this process.
pub struct Key(BCRYPT_KEY_HANDLE);

impl Key {
    pub fn new() -> Self {
        let mut handle = null_mut();
        // SAFETY: `handle` receives the key, which is finished before anything uses it.
        unsafe {
            assert_eq!(
                BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut handle, 256, 0),
                0
            );
            assert_eq!(BCryptFinalizeKeyPair(handle, 0), 0);
        }
        Key(handle)
    }

    pub fn public(&self) -> PublicKey {
        let (mut blob, mut length) = ([0; 72], 0);
        // SAFETY: the key is open, and the buffer has the given size.
        let status = unsafe {
            BCryptExportKey(
                self.0,
                null_mut(),
                BCRYPT_ECCPUBLIC_BLOB,
                blob.as_mut_ptr(),
                72,
                &mut length,
                0,
            )
        };
        assert_eq!((status, length), (0, 72));
        PublicKey(blob[8..].try_into().unwrap())
    }

    fn sign(&self, data: &[u8]) -> [u8; 64] {
        let hash: [u8; 32] = hash(BCRYPT_SHA256_ALG_HANDLE, data);
        let (mut rs, mut length) = ([0; 64], 0);
        // SAFETY: the key is open, and both buffers have the given sizes.
        let status = unsafe {
            BCryptSignHash(
                self.0,
                null(),
                hash.as_ptr(),
                32,
                rs.as_mut_ptr(),
                64,
                &mut length,
                0,
            )
        };
        assert_eq!((status, length), (0, 64));
        rs
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: open, and closed only here.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

fn hash<const N: usize>(algorithm: BCRYPT_ALG_HANDLE, data: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    let length = data.len() as u32;
    // SAFETY: both buffers have the given sizes.
    let status = unsafe {
        BCryptHash(
            algorithm,
            null(),
            0,
            data.as_ptr(),
            length,
            out.as_mut_ptr(),
            N as u32,
        )
    };
    assert_eq!(status, 0);
    out
}

/// Every field of a signature file, so that a test can change one of them.
pub struct Parts {
    pub magic: Vec<u8>,
    pub version: u32,
    pub key_type: Vec<u8>,
    pub curve: Vec<u8>,
    pub point: Vec<u8>,
    pub key_tail: Vec<u8>,
    pub namespace: Vec<u8>,
    pub reserved: Vec<u8>,
    pub hash: Vec<u8>,
    pub signature_type: Vec<u8>,
    pub r: Vec<u8>,
    pub s: Vec<u8>,
    pub pair_tail: Vec<u8>,
    pub signature_tail: Vec<u8>,
    pub tail: Vec<u8>,
}

impl Parts {
    /// A good signature.
    pub fn new(key: &Key, text: &[u8]) -> Self {
        let mut parts = Parts {
            magic: b"SSHSIG".to_vec(),
            version: 1,
            key_type: b"ecdsa-sha2-nistp256".to_vec(),
            curve: b"nistp256".to_vec(),
            point: [&[4][..], &key.public().0].concat(),
            key_tail: vec![],
            namespace: b"hushwisp-update".to_vec(),
            reserved: vec![],
            hash: b"sha512".to_vec(),
            signature_type: b"ecdsa-sha2-nistp256".to_vec(),
            r: vec![],
            s: vec![],
            pair_tail: vec![],
            signature_tail: vec![],
            tail: vec![],
        };
        parts.sign(key, text);
        parts
    }

    /// Fits the signature to the changed fields.
    pub fn sign(&mut self, key: &Key, text: &[u8]) {
        let digest = if self.hash == b"sha256" {
            hash::<32>(BCRYPT_SHA256_ALG_HANDLE, text).to_vec()
        } else {
            hash::<64>(BCRYPT_SHA512_ALG_HANDLE, text).to_vec()
        };
        let fields = [&self.namespace, &self.reserved, &self.hash, &digest];
        let data = fields
            .iter()
            .fold(self.magic.clone(), |data, f| [data, field(f)].concat());
        let rs = key.sign(&data);
        self.r = shortest(&rs[..32]);
        self.s = shortest(&rs[32..]);
    }

    pub fn key_blob(&self) -> Vec<u8> {
        let fields = [
            field(&self.key_type),
            field(&self.curve),
            field(&self.point),
        ];
        [fields.concat(), self.key_tail.clone()].concat()
    }

    pub fn blob(&self) -> Vec<u8> {
        let pair = [field(&self.r), field(&self.s), self.pair_tail.clone()].concat();
        let signature = [
            field(&self.signature_type),
            field(&pair),
            self.signature_tail.clone(),
        ]
        .concat();
        [
            self.magic.clone(),
            self.version.to_be_bytes().to_vec(),
            field(&self.key_blob()),
            field(&self.namespace),
            field(&self.reserved),
            field(&self.hash),
            field(&signature),
            self.tail.clone(),
        ]
        .concat()
    }

    pub fn file(&self) -> Vec<u8> {
        armor(&self.blob())
    }
}

pub fn field(value: &[u8]) -> Vec<u8> {
    [&(value.len() as u32).to_be_bytes(), value].concat()
}

/// A positive number as SSH writes it.
fn shortest(number: &[u8]) -> Vec<u8> {
    let start = number.iter().position(|&b| b != 0).unwrap();
    let zero: &[u8] = if number[start] >= 0x80 { &[0] } else { &[] };
    [zero, &number[start..]].concat()
}

pub fn armor(blob: &[u8]) -> Vec<u8> {
    let text = base64(blob);
    let lines: Vec<&[u8]> = text.as_bytes().chunks(70).collect();
    let body = lines.join(&b'\n');
    [
        b"-----BEGIN SSH SIGNATURE-----\n",
        &body[..],
        b"\n-----END SSH SIGNATURE-----\n",
    ]
    .concat()
}

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let value = (0..3).fold(0, |v, i| v << 8 | usize::from(*group.get(i).unwrap_or(&0)));
        for i in 0..4 {
            let letter = LETTERS[value >> (18 - 6 * i) & 63];
            out.push(if i <= group.len() {
                char::from(letter)
            } else {
                '='
            });
        }
    }
    out
}

/// Always the same numbers, so that a failure can be repeated.
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() >> 16) as usize % limit
    }

    /// Up to `limit` bytes.
    pub fn bytes(&mut self, limit: usize) -> Vec<u8> {
        (0..self.below(limit + 1))
            .map(|_| self.below(256) as u8)
            .collect()
    }
}

/// A new folder in the temporary one, deleted at the end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let name = format!("hushwisp-update-test-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The program of Windows, run in `folder`.
pub fn ssh_keygen(folder: &Folder, args: &[&str]) {
    let system = std::env::var("SystemRoot").unwrap();
    let done = std::process::Command::new(format!("{system}\\System32\\OpenSSH\\ssh-keygen.exe"))
        .args(args)
        .current_dir(&folder.0)
        .output()
        .expect("ssh-keygen of Windows");
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{said}");
}
