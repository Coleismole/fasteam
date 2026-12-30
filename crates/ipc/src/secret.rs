use std::fmt;
use std::hint::black_box;

/// Bytes that are overwritten when dropped, as well as safe code can do it.
///
/// There is no `Clone` and no `Display`, so a copy or a print is always a visible decision.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn with_capacity(n: usize) -> Self {
        Secret(Vec::with_capacity(n))
    }

    pub fn from_vec(v: Vec<u8>) -> Self {
        Secret(v)
    }

    pub fn push(&mut self, bytes: &[u8]) {
        let len = self.0.len() + bytes.len();
        if len > self.0.capacity() {
            // Growing in place would free the old buffer with its content still in it.
            let mut bigger = Secret::with_capacity(len.max(self.0.capacity() * 2));
            bigger.0.extend_from_slice(&self.0);
            std::mem::swap(self, &mut bigger);
        }
        self.0.extend_from_slice(bytes);
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Also covers the part behind the length, where a longer content may have been before.
fn wipe(v: &mut Vec<u8>) {
    v.clear();
    v.resize(v.capacity(), 0);
    // Keeps the compiler from dropping writes that nobody reads.
    black_box(v.as_mut_slice());
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_keeps_the_content_while_it_grows() {
        let mut secret = Secret::with_capacity(2);
        let mut want = Vec::new();
        for n in 0..100u8 {
            let part = vec![n; usize::from(n % 7)];
            secret.push(&part);
            want.extend_from_slice(&part);
        }
        assert_eq!(secret.as_bytes(), want);
        assert_eq!(secret, Secret::from_vec(want));
    }

    #[test]
    fn debug_shows_nothing() {
        let secret = Secret::from_vec(b"abc".to_vec());
        assert_eq!(format!("{secret:?} {secret:#?}"), "*** ***");
    }

    #[test]
    fn wipe_covers_the_whole_buffer() {
        let mut v = Vec::with_capacity(64);
        v.extend_from_slice(&[7; 40]);
        v.truncate(3);
        let at = v.as_ptr();
        wipe(&mut v);
        assert_eq!(v, vec![0; v.capacity()]);
        assert_eq!(v.as_ptr(), at, "wiped a copy");
    }
}
