//! The few protobuf messages of the sign-in service, and the base64 that carries them.

use fasteam_ipc::Secret;

/// What we call ourselves. The account owner sees it in the list of devices.
const DEVICE_NAME: &[u8] = b"fasteam";
const PLATFORM_STEAM_CLIENT: u64 = 1;
const OS_WINDOWS_11: u64 = 20;
const PERSISTENT: u64 = 1;
const WEBSITE: &[u8] = b"Client";
const REVOKE_PERMANENTLY: u64 = 1;

/// More fields than any real answer has.
const MAX_FIELDS: usize = 64;

// ---- writing ----

pub fn varint(out: &mut Secret, mut v: u64) {
    while v >= 0x80 {
        out.push(&[v as u8 | 0x80]);
        v >>= 7;
    }
    out.push(&[v as u8]);
}

pub fn put_int(out: &mut Secret, field: u32, v: u64) {
    varint(out, u64::from(field) << 3);
    varint(out, v);
}

fn put_fixed64(out: &mut Secret, field: u32, v: u64) {
    varint(out, u64::from(field) << 3 | 1);
    out.push(&v.to_le_bytes());
}

pub fn put_bytes(out: &mut Secret, field: u32, v: &[u8]) {
    varint(out, u64::from(field) << 3 | 2);
    varint(out, v.len() as u64);
    out.push(v);
}

fn put_device(out: &mut Secret, field: u32) {
    let mut device = Secret::with_capacity(16);
    put_bytes(&mut device, 1, DEVICE_NAME);
    put_int(&mut device, 2, PLATFORM_STEAM_CLIENT);
    put_int(&mut device, 3, OS_WINDOWS_11);
    put_bytes(out, field, device.as_bytes());
}

pub fn qr_begin() -> Secret {
    let mut out = Secret::with_capacity(32);
    put_bytes(&mut out, 1, DEVICE_NAME);
    put_int(&mut out, 2, PLATFORM_STEAM_CLIENT);
    put_device(&mut out, 3);
    out
}

pub fn password_key(account: &[u8]) -> Secret {
    let mut out = Secret::with_capacity(80);
    put_bytes(&mut out, 1, account);
    out
}

/// `encrypted` is the base64 of the encrypted password, `timestamp` that of the key.
pub fn password_begin(account: &[u8], encrypted: &[u8], timestamp: u64) -> Secret {
    let mut out = Secret::with_capacity(1024);
    put_bytes(&mut out, 1, DEVICE_NAME);
    put_bytes(&mut out, 2, account);
    put_bytes(&mut out, 3, encrypted);
    put_int(&mut out, 4, timestamp);
    put_int(&mut out, 6, PLATFORM_STEAM_CLIENT);
    put_int(&mut out, 7, PERSISTENT);
    put_bytes(&mut out, 8, WEBSITE);
    put_device(&mut out, 9);
    out
}

pub fn code(client_id: u64, steam_id: u64, code: &[u8], code_type: u8) -> Secret {
    let mut out = Secret::with_capacity(64);
    put_int(&mut out, 1, client_id);
    put_fixed64(&mut out, 2, steam_id);
    put_bytes(&mut out, 3, code);
    put_int(&mut out, 4, u64::from(code_type));
    out
}

pub fn poll(client_id: u64, request_id: &[u8]) -> Secret {
    let mut out = Secret::with_capacity(64);
    put_int(&mut out, 1, client_id);
    put_bytes(&mut out, 2, request_id);
    out
}

pub fn revoke(token: &[u8]) -> Secret {
    let mut out = Secret::with_capacity(token.len() + 8);
    put_bytes(&mut out, 1, token);
    put_int(&mut out, 2, REVOKE_PERMANENTLY);
    out
}

// ---- reading ----

/// No `Debug`: answers hold tokens.
#[derive(Clone, Copy)]
pub enum Value<'a> {
    Int(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

impl<'a> Value<'a> {
    pub fn int(self) -> Option<u64> {
        match self {
            Value::Int(v) => Some(v),
            _ => None,
        }
    }

    pub fn fixed64(self) -> Option<u64> {
        match self {
            Value::Fixed64(v) => Some(v),
            _ => None,
        }
    }

    pub fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Value::Bytes(v) => Some(v),
            _ => None,
        }
    }

    fn float(self) -> Option<f32> {
        match self {
            Value::Fixed32(v) => Some(f32::from_bits(v)),
            _ => None,
        }
    }
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(n)?;
    *rest = tail;
    Some(head)
}

fn take_varint(rest: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = take(rest, 1)?[0];
        // The tenth byte has room for one bit only.
        if shift == 63 && byte > 1 {
            return None;
        }
        v |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Hands every field to `on`. `None` if the message is malformed or `on` returns `None`.
pub fn read<'a>(
    mut rest: &'a [u8],
    mut on: impl FnMut(u32, Value<'a>) -> Option<()>,
) -> Option<()> {
    let mut fields = 0;
    while !rest.is_empty() {
        fields += 1;
        if fields > MAX_FIELDS {
            return None;
        }
        let key = take_varint(&mut rest)?;
        let field = u32::try_from(key >> 3).ok().filter(|&n| n != 0)?;
        let value = match key & 7 {
            0 => Value::Int(take_varint(&mut rest)?),
            1 => Value::Fixed64(u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?)),
            2 => {
                let len = usize::try_from(take_varint(&mut rest)?).ok()?;
                Value::Bytes(take(&mut rest, len)?)
            }
            5 => Value::Fixed32(u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?)),
            _ => return None,
        };
        on(field, value)?;
    }
    Some(())
}

// A missing field stays 0 or empty in all answers, as protobuf defines it.

#[derive(Default)]
pub struct QrBegun<'a> {
    pub client_id: u64,
    pub url: &'a [u8],
    pub request_id: &'a [u8],
    pub interval: f32,
}

impl<'a> QrBegun<'a> {
    pub fn read(body: &'a [u8]) -> Option<Self> {
        let mut out = Self::default();
        read(body, |field, value| {
            match field {
                1 => out.client_id = value.int()?,
                2 => out.url = value.bytes()?,
                3 => out.request_id = value.bytes()?,
                4 => out.interval = value.float()?,
                _ => {}
            }
            Some(())
        })?;
        Some(out)
    }
}

#[derive(Default)]
pub struct Key<'a> {
    pub modulus: &'a [u8],
    pub exponent: &'a [u8],
    pub timestamp: u64,
}

impl<'a> Key<'a> {
    pub fn read(body: &'a [u8]) -> Option<Self> {
        let mut out = Self::default();
        read(body, |field, value| {
            match field {
                1 => out.modulus = value.bytes()?,
                2 => out.exponent = value.bytes()?,
                3 => out.timestamp = value.int()?,
                _ => {}
            }
            Some(())
        })?;
        Some(out)
    }
}

/// One way to confirm the sign-in.
#[derive(Default)]
pub struct Guard<'a> {
    pub kind: u64,
    pub text: &'a [u8],
}

#[derive(Default)]
pub struct PasswordBegun<'a> {
    pub client_id: u64,
    pub request_id: &'a [u8],
    pub interval: f32,
    pub guards: Vec<Guard<'a>>,
    pub steam_id: u64,
}

impl<'a> PasswordBegun<'a> {
    pub fn read(body: &'a [u8]) -> Option<Self> {
        let mut out = Self::default();
        read(body, |field, value| {
            match field {
                1 => out.client_id = value.int()?,
                2 => out.request_id = value.bytes()?,
                3 => out.interval = value.float()?,
                4 => {
                    let mut guard = Guard::default();
                    read(value.bytes()?, |field, value| {
                        match field {
                            1 => guard.kind = value.int()?,
                            2 => guard.text = value.bytes()?,
                            _ => {}
                        }
                        Some(())
                    })?;
                    out.guards.push(guard);
                }
                5 => out.steam_id = value.int()?,
                _ => {}
            }
            Some(())
        })?;
        Some(out)
    }
}

#[derive(Default)]
pub struct Polled<'a> {
    pub client_id: u64,
    pub url: &'a [u8],
    pub token: &'a [u8],
    pub seen: bool,
    pub account: &'a [u8],
}

impl<'a> Polled<'a> {
    pub fn read(body: &'a [u8]) -> Option<Self> {
        let mut out = Self::default();
        read(body, |field, value| {
            match field {
                1 => out.client_id = value.int()?,
                2 => out.url = value.bytes()?,
                3 => out.token = value.bytes()?,
                5 => out.seen = value.int()? != 0,
                6 => out.account = value.bytes()?,
                _ => {}
            }
            Some(())
        })?;
        Some(out)
    }
}

/// Whether `field`, the address of an agreement, is there. `None` if the message is malformed.
pub fn has_agreement(body: &[u8], field: u32) -> Option<bool> {
    let mut found = false;
    read(body, |number, value| {
        if number == field {
            found |= !value.bytes()?.is_empty();
        }
        Some(())
    })?;
    Some(found)
}

// ---- base64 ----

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard alphabet, padded.
pub fn base64(data: &[u8]) -> Secret {
    let mut out = Secret::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let at = (bits >> (18 - 6 * i)) as usize & 63;
            out.push(&[if i <= chunk.len() { ALPHABET[at] } else { b'=' }]);
        }
    }
    out
}

/// Reads the URL alphabet without padding, as in tokens.
pub fn from_base64url(text: &[u8]) -> Option<Secret> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Secret::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut have) = (0u32, 0);
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push(&[(bits >> have) as u8]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{hex, Random};

    #[test]
    fn golden_messages() {
        let steam_id = 0x0110_0001_0000_0007;
        for (name, message, want) in [
            (
                "qr",
                qr_begin(),
                "0A 07 66 61 73 74 65 61 6D 10 01 1A 0D 0A 07 66 61 73 74 65 61 6D 10 01 18 14",
            ),
            ("key", password_key(b"ab"), "0A 02 61 62"),
            (
                "password",
                password_begin(b"ab", b"QUI=", 300),
                "0A 07 66 61 73 74 65 61 6D 12 02 61 62 1A 04 51 55 49 3D 20 AC 02 30 01 38 01 \
                 42 06 43 6C 69 65 6E 74 4A 0D 0A 07 66 61 73 74 65 61 6D 10 01 18 14",
            ),
            (
                "code",
                code(1, steam_id, b"AB12C", 3),
                "08 01 11 07 00 00 00 01 00 10 01 1A 05 41 42 31 32 43 20 03",
            ),
            ("poll", poll(1, &[1, 2, 3]), "08 01 12 03 01 02 03"),
            ("revoke", revoke(b"a.b.c"), "0A 05 61 2E 62 2E 63 10 01"),
        ] {
            assert_eq!(message.as_bytes(), hex(want), "{name}");
        }
    }

    /// Every wire type once, with a large number and unknown fields.
    fn sample() -> Secret {
        let mut m = Secret::with_capacity(64);
        put_int(&mut m, 1, u64::MAX);
        put_bytes(&mut m, 2, b"https://s.team/q/1/2");
        put_bytes(&mut m, 3, &[1, 2, 3]);
        varint(&mut m, 4 << 3 | 5);
        m.push(&2.5f32.to_le_bytes());
        put_fixed64(&mut m, 77, 5);
        put_int(&mut m, 78, 5);
        m
    }

    #[test]
    fn answers_are_read_and_unknown_fields_skipped() {
        let m = sample();
        let got = QrBegun::read(m.as_bytes()).unwrap();
        assert_eq!(got.client_id, u64::MAX);
        assert_eq!(got.url, b"https://s.team/q/1/2");
        assert_eq!((got.request_id, got.interval), (&[1u8, 2, 3][..], 2.5));

        let mut m = Secret::with_capacity(64);
        put_int(&mut m, 1, 300);
        put_bytes(&mut m, 4, &hex("08 02 12 03 61 2E 62"));
        put_bytes(&mut m, 4, &hex("08 03"));
        put_bytes(&mut m, 4, b"");
        put_int(&mut m, 5, 9);
        let got = PasswordBegun::read(m.as_bytes()).unwrap();
        assert_eq!((got.client_id, got.steam_id, got.interval), (300, 9, 0.0));
        let guards: Vec<_> = got.guards.iter().map(|g| (g.kind, g.text)).collect();
        assert_eq!(guards, [(2, &b"a.b"[..]), (3, b""), (0, b"")]);
    }

    #[test]
    fn a_known_field_of_the_wrong_type_is_refused() {
        let field = |n: u32, text: bool| {
            let mut m = Secret::with_capacity(8);
            if text {
                put_bytes(&mut m, n, b"\x08\x01");
            } else {
                put_int(&mut m, n, 1);
            }
            m
        };
        // For each answer: its known fields, and whether they are text.
        type Check = fn(&[u8]) -> bool;
        let cases: [(Check, &[(u32, bool)]); 6] = [
            (
                |b| QrBegun::read(b).is_some(),
                &[(1, false), (2, true), (3, true)],
            ),
            (
                |b| Key::read(b).is_some(),
                &[(1, true), (2, true), (3, false)],
            ),
            (
                |b| PasswordBegun::read(b).is_some(),
                &[(1, false), (2, true), (4, true), (5, false)],
            ),
            (
                |b| Polled::read(b).is_some(),
                &[(1, false), (2, true), (3, true), (5, false), (6, true)],
            ),
            (|b| has_agreement(b, 7).is_some(), &[(7, true)]),
            (|b| has_agreement(b, 8).is_some(), &[(8, true)]),
        ];
        for (check, known) in cases {
            for &(n, text) in known {
                assert!(check(field(n, text).as_bytes()), "field {n}");
                assert!(!check(field(n, !text).as_bytes()), "field {n}");
            }
        }
        // The two intervals are floats, so an integer and text are both wrong.
        for text in [false, true] {
            assert!(QrBegun::read(field(4, text).as_bytes()).is_none());
            assert!(PasswordBegun::read(field(3, text).as_bytes()).is_none());
        }
    }

    #[test]
    fn truncated_answers_are_refused_or_end_at_a_field() {
        let m = sample();
        let whole = m.as_bytes();
        let mut borders = vec![0];
        let mut at = whole;
        while !at.is_empty() {
            // The end of the first field is the shortest prefix that reads well.
            let n = (1..=at.len()).find(|&n| read(&at[..n], |_, _| Some(())).is_some());
            at = &at[n.unwrap()..];
            borders.push(whole.len() - at.len());
        }
        assert_eq!(borders.len(), 7);
        for cut in 0..=whole.len() {
            let ok = QrBegun::read(&whole[..cut]).is_some();
            assert_eq!(ok, borders.contains(&cut), "cut at {cut}");
        }
    }

    #[test]
    fn broken_varints_fields_and_types_are_refused() {
        let ok = |text: &str| read(&hex(text), |_, _| Some(())).is_some();
        assert!(ok("08 FF FF FF FF FF FF FF FF FF 01"));
        assert!(!ok("08 FF FF FF FF FF FF FF FF FF 02"), "above 64 bits");
        assert!(!ok("08 FF FF FF FF FF FF FF FF FF FF 01"), "eleven bytes");
        assert!(!ok("00 01"), "field 0");
        assert!(!ok("80 80 80 80 80 80 01 01"), "field above 32 bits");
        for wire in [3, 4, 6, 7] {
            assert!(!ok(&format!("{:02X} 01", 1 << 3 | wire)), "type {wire}");
        }
        assert!(!ok("0A FF FF FF FF FF FF FF FF FF 01"), "huge length");
        assert!(ok(&"08 01 ".repeat(MAX_FIELDS)));
        assert!(!ok(&"08 01 ".repeat(MAX_FIELDS + 1)));
    }

    #[test]
    fn random_answers_never_panic() {
        let mut random = Random(1);
        let m = sample();
        for round in 0..100_000 {
            let bytes = if round % 2 == 0 {
                let len = random.below(80);
                random.bytes(len)
            } else {
                let mut bytes = m.as_bytes().to_vec();
                let at = random.below(bytes.len());
                bytes[at] = random.below(256) as u8;
                bytes
            };
            let _ = QrBegun::read(&bytes).is_some();
            let _ = Key::read(&bytes).is_some();
            let _ = PasswordBegun::read(&bytes).is_some();
            let _ = Polled::read(&bytes).is_some();
            let _ = has_agreement(&bytes, 7);
        }
    }

    #[test]
    fn base64_known_values_and_round_trip() {
        for (data, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(data.as_bytes()).as_bytes(), text.as_bytes());
        }
        assert_eq!(base64(&[0xFB, 0xFF]).as_bytes(), b"+/8=");
        for len in 0..70 {
            let data = Random(len as u64 + 1).bytes(len);
            let url = crate::testing::base64url(&data);
            assert_eq!(from_base64url(&url).unwrap().as_bytes(), data);
        }
        for bad in ["A", "AAAAA", "AA==", "A+AA", "A/AA", "A AA", "AA\0A"] {
            assert!(from_base64url(bad.as_bytes()).is_none(), "{bad:?}");
        }
    }
}
