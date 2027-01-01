//! The text itself, `update.txt`. Its form is fixed: installed copies must be able to read it.

use std::fmt;

use crate::{MAX_SETUP, MAX_TEXT};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u16, pub u16, pub u16);

impl Version {
    /// Three numbers without leading zeros.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(number);
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// The name of the setup of this version.
    pub fn setup_name(self) -> String {
        format!("hushwisp-{self}-setup.exe")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A version that we have signed. Only `check` makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Offer {
    pub version: Version,
    /// Like `2027-02-01`. Only to be shown.
    pub date: [u8; 10],
    pub size: u32,
    pub sha256: [u8; 32],
    /// SHA-256 of the public key that signed, see `PublicKey::id`.
    pub key: [u8; 32],
}

/// `highest` is the highest version ever seen with a good signature. It counts only while the key
/// of that signature is built in; otherwise the caller gives `own` instead.
pub fn newer(offer: Version, own: Version, highest: Version) -> bool {
    offer > own && offer >= highest
}

pub fn parse(text: &[u8], key: [u8; 32]) -> Option<Offer> {
    if text.len() > MAX_TEXT || !text.is_ascii() {
        return None;
    }
    let mut lines = std::str::from_utf8(text)
        .ok()?
        .strip_suffix('\n')?
        .split('\n');
    let mut value = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');

    if value("hushwisp-update")? != "1" {
        return None;
    }
    let version = Version::parse(value("version")?)?;
    let date = date(value("date")?)?;
    hex::<20>(value("commit")?)?;
    if value("file")? != version.setup_name() {
        return None;
    }
    let size = number(value("size")?).filter(|size| (1..=MAX_SETUP).contains(size))?;
    let sha256 = hex(value("sha256")?)?;
    (lines.next()? == "end" && lines.next().is_none()).then_some(Offer {
        version,
        date,
        size,
        sha256,
        key,
    })
}

/// Digits without a leading zero. `parse` alone would also take a plus sign.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let plain = text.bytes().all(|c| c.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok())?
}

fn date(text: &str) -> Option<[u8; 10]> {
    let date: [u8; 10] = text.as_bytes().try_into().ok()?;
    let form = date.iter().enumerate().all(|(i, c)| match i {
        4 | 7 => *c == b'-',
        _ => c.is_ascii_digit(),
    });
    let good = form && ("01"..="12").contains(&&text[5..7]) && ("01"..="31").contains(&&text[8..]);
    good.then_some(date)
}

/// Lower case only.
fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if text.len() != 2 * N {
        return None;
    }
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}
