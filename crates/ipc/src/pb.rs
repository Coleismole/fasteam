//! The little of protobuf that the sign-in and the chat need. What is written is overwritten
//! afterwards, because it can hold a password or a private text.

use crate::Secret;

/// Limit of fields for answers that are lists.
pub const LIST_FIELDS: usize = 4096;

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

pub fn put_fixed64(out: &mut Secret, field: u32, v: u64) {
    varint(out, u64::from(field) << 3 | 1);
    out.push(&v.to_le_bytes());
}

pub fn put_bytes(out: &mut Secret, field: u32, v: &[u8]) {
    varint(out, u64::from(field) << 3 | 2);
    varint(out, v.len() as u64);
    out.push(v);
}

// ---- reading ----

/// No `Debug`: answers hold tokens and private texts.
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

    pub fn fixed32(self) -> Option<u32> {
        match self {
            Value::Fixed32(v) => Some(v),
            _ => None,
        }
    }

    pub fn float(self) -> Option<f32> {
        self.fixed32().map(f32::from_bits)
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

/// Hands every field to `on`. `None` if the message is malformed or has more than `max_fields`, or
/// if `on` returns `None`.
pub fn read<'a>(
    mut rest: &'a [u8],
    max_fields: usize,
    mut on: impl FnMut(u32, Value<'a>) -> Option<()>,
) -> Option<()> {
    let mut fields = 0;
    while !rest.is_empty() {
        fields += 1;
        if fields > max_fields {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let bytes = text.split_whitespace();
        bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    /// The golden messages of the chat. What they mean is the business of the core.
    #[test]
    fn golden_messages() {
        const OWN: u64 = 0x0110_0001_0000_0007;
        const FRIEND: u64 = 0x0110_0001_0000_0008;
        let write = |fill: &dyn Fn(&mut Secret)| {
            let mut out = Secret::with_capacity(64);
            fill(&mut out);
            out
        };
        let sessions = write(&|m| put_int(m, 2, 1));
        assert_eq!(sessions.as_bytes(), hex("10 01"));

        let history = write(&|m| {
            put_fixed64(m, 1, OWN);
            put_fixed64(m, 2, FRIEND);
            put_int(m, 3, 50);
        });
        let want = "09 07 00 00 00 01 00 10 01 11 08 00 00 00 01 00 10 01 18 32";
        assert_eq!(history.as_bytes(), hex(want));

        let say = write(&|m| {
            put_fixed64(m, 1, FRIEND);
            put_int(m, 2, 1);
            put_bytes(m, 3, b"Hi");
            put_int(m, 4, 0);
            put_bytes(m, 8, b"0123456789abcdef");
        });
        let want = "09 08 00 00 00 01 00 10 01 10 01 1A 02 48 69 20 00 42 10 30 31 32 33 34 35 \
                    36 37 38 39 61 62 63 64 65 66";
        assert_eq!(say.as_bytes(), hex(want));

        let read = write(&|m| {
            put_fixed64(m, 1, FRIEND);
            put_int(m, 2, 256);
        });
        assert_eq!(read.as_bytes(), hex("09 08 00 00 00 01 00 10 01 10 80 02"));
    }

    #[test]
    fn each_type_is_read_as_itself_only() {
        let body =
            hex("08 AC 02 11 08 00 00 00 01 00 10 01 1A 02 48 69 25 00 00 20 40 AD 02 04 03 02 01");
        let mut seen = Vec::new();
        read(&body, 5, |field, value| {
            let types = [
                value.int().is_some(),
                value.fixed64().is_some(),
                value.bytes().is_some(),
                value.fixed32().is_some(),
            ];
            assert_eq!(types.iter().filter(|&&is| is).count(), 1);
            assert_eq!(value.float().is_some(), value.fixed32().is_some());
            match field {
                1 => assert_eq!(value.int(), Some(300)),
                2 => assert_eq!(value.fixed64(), Some(0x0110_0001_0000_0008)),
                3 => assert_eq!(value.bytes(), Some(&b"Hi"[..])),
                4 => assert_eq!(value.float(), Some(2.5)),
                _ => assert_eq!(value.fixed32(), Some(0x0102_0304)),
            }
            seen.push(field);
            Some(())
        })
        .unwrap();
        assert_eq!(seen, [1, 2, 3, 4, 37]);
        for cut in 1..body.len() {
            let whole = [3, 12, 16, 21].contains(&cut);
            let ok = read(&body[..cut], 5, |_, _| Some(())).is_some();
            assert_eq!(ok, whole, "cut at {cut}");
        }
    }

    #[test]
    fn the_caller_sets_the_limit_of_fields() {
        for max in [0, 1, 64, LIST_FIELDS] {
            let ok = |n: usize| read(&[8, 1].repeat(n), max, |_, _| Some(())).is_some();
            assert!(ok(max) && !ok(max + 1), "{max}");
        }
    }
}
