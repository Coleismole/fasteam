//! Base64 with the usual letters, only in the one form that an encoder writes.

/// The bytes at the start of the array, and how many there are. `None` if it is something else or
/// does not fit. `const`, so that a built-in key with a typing mistake stops the build.
pub const fn decode<const N: usize>(text: &[u8]) -> Option<([u8; N], usize)> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut out = [0; N];
    let mut length = 0;
    let mut at = 0;
    while at < text.len() {
        let last = at + 4 == text.len();
        let padding = match (text[at + 2], text[at + 3]) {
            (b'=', b'=') if last => 2,
            (_, b'=') if last => 1,
            _ => 0,
        };
        let mut group = 0u32;
        let mut i = 0;
        while i < 4 {
            group <<= 6;
            if i < 4 - padding {
                match digit(text[at + i]) {
                    Some(value) => group |= value as u32,
                    None => return None,
                }
            }
            i += 1;
        }
        // Bits that belong to no byte must be zero, or several texts would mean the same.
        if group & ((1 << (8 * padding)) - 1) != 0 {
            return None;
        }
        let bytes = group.to_be_bytes();
        let mut i = 1;
        while i < 4 - padding {
            if length == N {
                return None;
            }
            out[length] = bytes[i];
            length += 1;
            i += 1;
        }
        at += 4;
    }
    Some((out, length))
}

const fn digit(c: u8) -> Option<u8> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::decode;

    fn bytes(text: &str) -> Option<Vec<u8>> {
        decode::<6>(text.as_bytes()).map(|(out, length)| out[..length].to_vec())
    }

    #[test]
    fn only_the_form_of_an_encoder() {
        for (text, wanted) in [
            ("", Some(&b""[..])),
            ("Zg==", Some(b"f")),
            ("Zm8=", Some(b"fo")),
            ("Zm9v", Some(b"foo")),
            ("Zm9vYmFy", Some(b"foobar")),
            ("+/+/", Some(b"\xfb\xff\xbf")),
            // Does not fit.
            ("Zm9vYmFyZg==", None),
            // Wrong length, letters, or padding.
            ("Zg", None),
            ("Zg=", None),
            ("Zm9v\n", None),
            ("Zm-_", None),
            ("Zg==Zm9v", None),
            ("Z===", None),
            ("====", None),
            ("Zg=v", None),
            // Leftover bits.
            ("Zh==", None),
            ("Zm9=", None),
        ] {
            assert_eq!(bytes(text).as_deref(), wanted, "{text}");
        }
    }
}
