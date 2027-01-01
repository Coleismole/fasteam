//! Reads the few claims of the token that we need. Valve's core checks its signature.

use hushwisp_ipc::Secret;

use crate::proto::from_base64url;

pub const MAX_TOKEN: usize = 4096;
pub const MAX_ACCOUNT: usize = 64;

/// Upper half of the SteamID of every individual account in the public universe.
const INDIVIDUAL: u64 = 0x0110_0001;
/// Real tokens nest one level deep.
const MAX_DEPTH: u32 = 8;

#[derive(Debug, PartialEq, Eq)]
pub struct Claims {
    pub steam_id: u64,
    /// Unix seconds, 0 if the token does not say.
    pub expires: u64,
    /// Whether the token is meant for a Steam client.
    pub client: bool,
}

/// `None` unless the token is one of an individual account and not expired at `now`.
/// `expected` is the SteamID that the service gave us before, if it did.
pub fn check(token: &[u8], expected: Option<u64>, now: u64) -> Option<Claims> {
    let claims = read(token)?;
    let expired = claims.expires.is_some_and(|expires| expires <= now);
    if expired || expected.is_some_and(|id| id != claims.steam_id) {
        return None;
    }
    Some(Claims {
        steam_id: claims.steam_id,
        expires: claims.expires.unwrap_or(0),
        client: claims.client,
    })
}

/// Whether the parts and the SteamID fit. Says nothing about the expiry.
pub fn belongs_to(token: &[u8], steam_id: u64) -> bool {
    read(token).is_some_and(|claims| claims.steam_id == steam_id)
}

/// 1 to 64 bytes without control characters.
pub fn account_ok(account: &[u8]) -> bool {
    (1..=MAX_ACCOUNT).contains(&account.len())
        && std::str::from_utf8(account).is_ok_and(|text| !text.contains(char::is_control))
}

struct Raw {
    steam_id: u64,
    expires: Option<u64>,
    client: bool,
}

fn read(token: &[u8]) -> Option<Raw> {
    if token.len() > MAX_TOKEN {
        return None;
    }
    let mut parts = token.split(|&c| c == b'.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || [header, payload, signature].iter().any(|p| p.is_empty()) {
        return None;
    }
    from_base64url(header)?;
    from_base64url(signature)?;
    read_claims(&from_base64url(payload)?)
}

fn read_claims(json: &Secret) -> Option<Raw> {
    let (mut steam_id, mut expires, mut client) = (None, None, false);
    let mut json = Json(json.as_bytes());
    json.members(|json, name| {
        match name {
            // Two different answers to the same question are not worth guessing.
            b"sub" if steam_id.is_none() => steam_id = Some(individual(json.string()?)?),
            b"exp" if expires.is_none() => expires = Some(json.whole_number()?),
            b"sub" | b"exp" => return None,
            b"aud" => client |= json.holds_text(b"client")?,
            _ => json.skip(0)?,
        }
        Some(())
    })?;
    json.end()?;
    Some(Raw {
        steam_id: steam_id?,
        expires,
        client,
    })
}

fn individual(text: &[u8]) -> Option<u64> {
    let id = decimal(text)?;
    (id >> 32 == INDIVIDUAL && id as u32 != 0).then_some(id)
}

fn decimal(text: &[u8]) -> Option<u64> {
    // `parse` alone would also take a leading '+'.
    if !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(text).ok()?.parse().ok()
}

/// What is left of a JSON text. Strings are returned as written, without resolving escapes:
/// none of the values that we use has any.
struct Json<'a>(&'a [u8]);

impl<'a> Json<'a> {
    /// The next character that is not a space, without taking it.
    fn peek(&mut self) -> Option<u8> {
        let spaces = self.0.iter().take_while(|c| b" \t\r\n".contains(c)).count();
        self.0 = &self.0[spaces..];
        self.0.first().copied()
    }

    fn accept(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.0 = &self.0[1..];
        }
        found
    }

    fn expect(&mut self, c: u8) -> Option<()> {
        self.accept(c).then_some(())
    }

    fn end(&mut self) -> Option<()> {
        self.peek().is_none().then_some(())
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        self.expect(b'"')?;
        let text = self.0;
        let mut at = 0;
        loop {
            match *text.get(at)? {
                b'"' => break,
                b'\\' => at += 2,
                0..=0x1F => return None,
                _ => at += 1,
            }
        }
        self.0 = &text[at + 1..];
        Some(&text[..at])
    }

    /// Numbers, `true`, `false` and `null`, all just as text.
    fn word(&mut self) -> Option<&'a [u8]> {
        self.peek()?;
        let part = |c: &&u8| c.is_ascii_alphanumeric() || b"+-.".contains(c);
        let (word, rest) = self.0.split_at(self.0.iter().take_while(part).count());
        self.0 = rest;
        (!word.is_empty()).then_some(word)
    }

    fn whole_number(&mut self) -> Option<u64> {
        decimal(self.word()?)
    }

    /// Calls `on` in front of each value of an object. `on` must take the value.
    fn members(&mut self, mut on: impl FnMut(&mut Self, &'a [u8]) -> Option<()>) -> Option<()> {
        self.expect(b'{')?;
        if self.accept(b'}') {
            return Some(());
        }
        loop {
            let name = self.string()?;
            self.expect(b':')?;
            on(self, name)?;
            if !self.accept(b',') {
                return self.expect(b'}');
            }
        }
    }

    /// As `members`, for an array.
    fn elements(&mut self, mut on: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.expect(b'[')?;
        if self.accept(b']') {
            return Some(());
        }
        loop {
            on(self)?;
            if !self.accept(b',') {
                return self.expect(b']');
            }
        }
    }

    fn skip(&mut self, depth: u32) -> Option<()> {
        if depth == MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            b'"' => self.string().map(drop),
            b'{' => self.members(|json, _| json.skip(depth + 1)),
            b'[' => self.elements(|json| json.skip(depth + 1)),
            _ => self.word().map(drop),
        }
    }

    /// Takes one value. True if it is this text, or a list that holds it.
    fn holds_text(&mut self, wanted: &[u8]) -> Option<bool> {
        let mut found = false;
        match self.peek()? {
            b'"' => found = self.string()? == wanted,
            b'[' => self.elements(|json| {
                if json.peek()? == b'"' {
                    found |= json.string()? == wanted;
                    Some(())
                } else {
                    json.skip(0)
                }
            })?,
            _ => self.skip(0)?,
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{base64url, token_with, Random, STEAM_ID};

    const NOW: u64 = 1_000;

    fn checked(payload: &str) -> Option<Claims> {
        check(&token_with(payload), None, NOW)
    }

    fn claims(expires: u64, client: bool) -> Option<Claims> {
        let steam_id = STEAM_ID;
        Some(Claims {
            steam_id,
            expires,
            client,
        })
    }

    #[test]
    fn good_tokens() {
        let id = STEAM_ID;
        for (payload, want) in [
            (format!(r#"{{"sub":"{id}"}}"#), claims(0, false)),
            (
                format!(
                    r#"{{"iss":"steam","sub":"{id}","aud":["web","client"],"exp":1001,"a":-1.5e3}}"#
                ),
                claims(1001, true),
            ),
            (
                format!(" {{ \"aud\" : \"client\" ,\r\n\t\"sub\" : \"{id}\" }} "),
                claims(0, true),
            ),
            (
                format!(r#"{{"aud":["clients","\"client"],"sub":"{id}"}}"#),
                claims(0, false),
            ),
            (
                format!(
                    r#"{{"aud":[],"x":{{"sub":"5","y":[1,{{}},null]}},"z":true,"sub":"{id}"}}"#
                ),
                claims(0, false),
            ),
            (
                format!(r#"{{"aud":7,"t":"\"sub\":\"1\"","sub":"{id}"}}"#),
                claims(0, false),
            ),
        ] {
            assert!(checked(&payload) == want, "{}", payload.len());
        }
    }

    #[test]
    fn wrong_subjects_are_refused() {
        for id in [
            0,
            7,
            INDIVIDUAL << 32,
            // Another universe, account type and instance.
            0x0210_0001_0000_0007,
            0x0170_0001_0000_0007,
            0x0110_0002_0000_0007,
            u64::MAX,
        ] {
            assert!(checked(&format!(r#"{{"sub":"{id}"}}"#)).is_none());
        }
        let id = STEAM_ID;
        for payload in [
            "{}".to_string(),
            format!(r#"{{"sub":{id}}}"#),
            format!(r#"{{"sub":"+{id}"}}"#),
            format!(r#"{{"sub":" {id}"}}"#),
            format!(r#"{{"sub":"{id}0000"}}"#),
            r#"{"sub":""}"#.to_string(),
            r#"{"sub":null}"#.to_string(),
            format!(r#"{{"sub":"{id}","sub":"{id}"}}"#),
        ] {
            assert!(checked(&payload).is_none());
        }
    }

    #[test]
    fn the_steam_id_must_be_the_expected_one() {
        let token = token_with(&format!(r#"{{"sub":"{STEAM_ID}"}}"#));
        assert!(check(&token, Some(STEAM_ID), NOW).is_some());
        assert!(check(&token, Some(STEAM_ID + 1), NOW).is_none());
        assert!(belongs_to(&token, STEAM_ID));
        assert!(!belongs_to(&token, STEAM_ID + 1));
    }

    #[test]
    fn the_expiry_must_be_a_number_in_the_future() {
        let with = |exp: &str| checked(&format!(r#"{{"exp":{exp},"sub":"{STEAM_ID}"}}"#));
        assert!(with("1001") == claims(1001, false));
        for bad in [
            "1000", "999", "0", "-5", "1e9", "2000.5", "\"2000\"", "null", "[2000]", "",
        ] {
            assert!(with(bad).is_none(), "{bad}");
        }
        assert!(with("2000,\"exp\":3000").is_none());
    }

    #[test]
    fn malformed_tokens_are_refused() {
        let good = format!(r#"{{"sub":"{STEAM_ID}"}}"#);
        let part = String::from_utf8(base64url(good.as_bytes())).unwrap();
        assert!(check(format!("a1.{part}.b2").as_bytes(), None, NOW).is_some());
        for bad in [
            String::new(),
            part.clone(),
            format!("a1.{part}"),
            format!("a1.{part}."),
            format!(".{part}.b2"),
            format!("a1.{part}.b2.c3"),
            format!("a1.{part}=.b2"),
            format!("a!.{part}.b2"),
            format!("a1.{part}.b\0"),
            format!("a1.{part}.b2\n"),
            format!("a1.{part}.{}", "b".repeat(MAX_TOKEN)),
        ] {
            assert!(check(bad.as_bytes(), None, NOW).is_none());
        }
        // The payload cut at every byte, and with something behind it.
        for cut in 0..good.len() {
            assert!(checked(&good[..cut]).is_none(), "cut at {cut}");
        }
        assert!(checked(&format!("{good}x")).is_none());
        assert!(checked(&format!("[{good}]")).is_none());
        let deep = |n: usize| {
            let (open, close) = ("[".repeat(n), "]".repeat(n));
            checked(&format!(r#"{{"x":{open}{close},"sub":"{STEAM_ID}"}}"#))
        };
        assert!(deep(8).is_some());
        assert!(deep(9).is_none());
        assert!(deep(1000).is_none());
    }

    #[test]
    fn random_payloads_never_panic() {
        let good = format!(r#"{{"a":[1,"\n"],"sub":"{STEAM_ID}","exp":2000,"aud":["client"]}}"#);
        let mut random = Random(2);
        for _ in 0..50_000 {
            let mut bytes = good.clone().into_bytes();
            for _ in 0..=random.below(3) {
                let at = random.below(bytes.len());
                bytes[at] = b"{}[]\",:\\ 0a\xFF"[random.below(12)];
            }
            bytes.truncate(random.below(bytes.len() + 1));
            let _ = read_claims(&Secret::from_vec(bytes)).is_some();
        }
    }

    #[test]
    fn account_names() {
        for good in ["a", "some one", "\u{fc}ser", &"x".repeat(64)] {
            assert!(account_ok(good.as_bytes()), "{good:?}");
        }
        for bad in ["", "a\0", "a\nb", "\u{85}", "\x7f", &"x".repeat(65)] {
            assert!(!account_ok(bad.as_bytes()), "{bad:?}");
        }
        assert!(!account_ok(&[b'a', 0xFF]));
    }
}
