//! Reads JSON that somebody else has written, without building a tree of it.
//!
//! The caller asks for what it expects, and everything that does not fit is a `None`. After a
//! `None` the reader is of no more use. A key that comes twice is handed over twice, so the last
//! one wins if the caller simply stores it, as in Valve's window.

const MAX_SIZE: usize = 4 << 20;
const MAX_DEPTH: usize = 16;

pub(crate) struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > MAX_SIZE {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        Some(Self {
            text,
            at: 0,
            depth: 0,
        })
    }

    /// Nothing may come behind the value.
    pub fn end(mut self) -> Option<()> {
        self.next().is_none().then_some(())
    }

    /// Calls `field` with each key. It has to read or `skip` the value.
    pub fn object(&mut self, mut field: impl FnMut(&str, &mut Self) -> Option<()>) -> Option<()> {
        self.list(b'{', b'}', |reader| {
            let key = reader.text()?;
            reader.take(b':')?;
            field(&key, reader)
        })
    }

    /// Calls `item` for each value. It has to read or `skip` it.
    pub fn array(&mut self, item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.list(b'[', b']', item)
    }

    fn list(
        &mut self,
        open: u8,
        close: u8,
        mut item: impl FnMut(&mut Self) -> Option<()>,
    ) -> Option<()> {
        self.take(open)?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        if self.next()? == close {
            self.at += 1;
        } else {
            loop {
                item(self)?;
                let next = self.next()?;
                self.at += 1;
                if next == close {
                    break;
                }
                if next != b',' {
                    return None;
                }
            }
        }
        self.depth -= 1;
        Some(())
    }

    pub fn text(&mut self) -> Option<String> {
        let mut out = String::new();
        self.string(&mut |part| out.push_str(part))?;
        Some(out)
    }

    /// Only a whole number from 0 to `u32::MAX`, written without a fraction or an exponent.
    pub fn number(&mut self) -> Option<u32> {
        let token = self.number_token()?;
        // `parse` alone would take a plus sign, but the token cannot begin with one.
        token.parse().ok()
    }

    /// True if there was a `null`, which is then read.
    pub fn null(&mut self) -> bool {
        self.next();
        self.word("null").is_some()
    }

    /// Reads a value of any kind and forgets it. It still has to be right.
    pub fn skip(&mut self) -> Option<()> {
        match self.next()? {
            // No deeper than `MAX_DEPTH`.
            b'{' => self.object(|_, reader| reader.skip()),
            b'[' => self.array(Self::skip),
            b'"' => self.string(&mut |_| ()),
            b't' => self.word("true"),
            b'f' => self.word("false"),
            b'n' => self.word("null"),
            _ => self.number_token().map(|_| ()),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// The first byte behind the spaces.
    fn next(&mut self) -> Option<u8> {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
        self.peek()
    }

    fn take(&mut self, byte: u8) -> Option<()> {
        (self.next()? == byte).then(|| self.at += 1)
    }

    fn word(&mut self, word: &str) -> Option<()> {
        let rest = &self.text.as_bytes()[self.at..];
        rest.starts_with(word.as_bytes())
            .then(|| self.at += word.len())
    }

    fn string(&mut self, out: &mut dyn FnMut(&str)) -> Option<()> {
        self.take(b'"')?;
        loop {
            let start = self.at;
            while !matches!(self.peek()?, b'"' | b'\\' | 0..0x20) {
                self.at += 1;
            }
            out(&self.text[start..self.at]);
            let stop = self.peek()?;
            self.at += 1;
            match stop {
                b'"' => return Some(()),
                b'\\' => out(self.escape()?.encode_utf8(&mut [0; 4])),
                _ => return None,
            }
        }
    }

    fn escape(&mut self) -> Option<char> {
        let kind = self.peek()?;
        self.at += 1;
        Some(match kind {
            b'"' | b'\\' | b'/' => char::from(kind),
            b'b' => '\u{8}',
            b'f' => '\u{C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex()?;
                let behind = self.at;
                if (0xD800..0xDC00).contains(&first) && self.word("\\u").is_some() {
                    let second = self.hex()?;
                    if (0xDC00..0xE000).contains(&second) {
                        let c = 0x1_0000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                        return char::from_u32(c);
                    }
                    self.at = behind;
                }
                // Half of a pair is allowed in JSON, but it is no character.
                char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER)
            }
            _ => return None,
        })
    }

    fn hex(&mut self) -> Option<u32> {
        let mut number = 0;
        for _ in 0..4 {
            number = number * 16 + char::from(self.peek()?).to_digit(16)?;
            self.at += 1;
        }
        Some(number)
    }

    fn digits(&mut self) -> Option<()> {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        (self.at > start).then_some(())
    }

    fn number_token(&mut self) -> Option<&'a str> {
        self.next()?;
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        if self.peek()? == b'0' {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            self.digits()?;
        }
        Some(&self.text[start..self.at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In the form of a collection, which is what this reader is for.
    #[derive(Debug, Default, PartialEq)]
    struct Group {
        name: String,
        added: Vec<u32>,
        filtered: bool,
    }

    fn group(bytes: &[u8]) -> Option<Group> {
        let mut group = Group::default();
        let mut reader = Reader::new(bytes)?;
        reader.object(|key, reader| {
            match key {
                "name" => group.name = reader.text()?,
                "added" => {
                    group.added.clear();
                    reader.array(|reader| {
                        group.added.push(reader.number()?);
                        Some(())
                    })?;
                }
                "filterSpec" => {
                    group.filtered = !reader.null();
                    if group.filtered {
                        reader.skip()?;
                    }
                }
                _ => reader.skip()?,
            }
            Some(())
        })?;
        reader.end()?;
        Some(group)
    }

    fn skipped(text: &str) -> bool {
        let Some(mut reader) = Reader::new(text.as_bytes()) else {
            return false;
        };
        reader.skip().is_some() && reader.end().is_some()
    }

    const SAMPLE: &str = r#" {"id":"uc-1", "name" : "\u00c4 \"b\" \ud83d\ude00\n", "added":[10, 0 ,4294967295],
        "other":{"a":[true,false,null,-1.5e+3,{"b":[]}],"c":{}}, "filterSpec":null } "#;

    #[test]
    fn a_collection() {
        let want = Group {
            name: "\u{C4} \"b\" \u{1F600}\n".into(),
            added: vec![10, 0, u32::MAX],
            filtered: false,
        };
        assert_eq!(group(SAMPLE.as_bytes()).unwrap(), want);
        let filtered = group(br#"{"filterSpec":{"nFormatVersion":2},"added":[]}"#);
        assert!(filtered.unwrap().filtered);
    }

    #[test]
    fn the_last_of_two_equal_keys_wins() {
        let group = group(br#"{"name":"a","added":[1,2],"name":"b","added":[3]}"#).unwrap();
        assert_eq!((group.name.as_str(), &group.added[..]), ("b", &[3][..]));
    }

    #[test]
    fn a_text_that_is_cut_off_is_refused_at_every_byte() {
        let text = SAMPLE.trim();
        assert!(group(text.as_bytes()).is_some());
        for cut in 0..text.len() {
            assert!(group(&text.as_bytes()[..cut]).is_none(), "{cut}");
        }
    }

    #[test]
    fn numbers() {
        let number = |text: &str| {
            let mut reader = Reader::new(text.as_bytes())?;
            let number = reader.number()?;
            reader.end()?;
            Some(number)
        };
        assert_eq!(number("0"), Some(0));
        assert_eq!(number(" 4294967295 "), Some(u32::MAX));
        let other_numbers = [
            "4294967296",
            "99999999999999999999999",
            "-1",
            "-0",
            "1.0",
            "1e2",
        ];
        for text in other_numbers {
            assert_eq!(number(text), None, "{text}");
            assert!(skipped(text), "{text}");
        }
        for text in [
            "", "+1", "01", "-", "1.", ".5", "1e", "1e+", "0x1", "1 2", "NaN",
        ] {
            assert_eq!(number(text), None, "{text}");
            assert!(!skipped(text), "{text}");
        }
    }

    #[test]
    fn no_more_than_16_levels() {
        let nested = |open: &str, middle: &str, close: &str, levels: usize| {
            skipped(&(open.repeat(levels) + middle + &close.repeat(levels)))
        };
        assert!(nested("[", "", "]", 16) && !nested("[", "", "]", 17));
        assert!(nested("{\"a\":", "1", "}", 16) && !nested("{\"a\":", "1", "}", 17));
        assert!(!nested("[", "", "]", 1_000_000));
        // Beside each other they do not count.
        assert!(skipped(&format!("[{}[]]", "[],".repeat(100))));
    }

    #[test]
    fn no_more_than_4_mib() {
        let text = |len: usize| format!("\"{}\"", "a".repeat(len - 2));
        assert!(skipped(&text(MAX_SIZE)) && !skipped(&text(MAX_SIZE + 1)));
    }

    #[test]
    fn texts() {
        let text = |text: &str| Reader::new(text.as_bytes())?.text();
        assert_eq!(text(r#""\b\f\n\r\t\/\\""#).unwrap(), "\u{8}\u{C}\n\r\t/\\");
        // Half a pair, alone, before another escape and before another half.
        assert_eq!(text(r#""\ud83dx""#).unwrap(), "\u{FFFD}x");
        assert_eq!(text(r#""\ud83d\u0041""#).unwrap(), "\u{FFFD}A");
        assert_eq!(
            text(r#""\ude00\ud83d\ude00""#).unwrap(),
            "\u{FFFD}\u{1F600}"
        );
        for bad in [
            "\"\n\"",
            r#""\x""#,
            r#""\u00g0""#,
            r#""\u+123""#,
            r#""\u12""#,
            "'a'",
            "a",
        ] {
            assert!(text(bad).is_none(), "{bad}");
        }
        assert!(Reader::new(b"\"\xFF\"").is_none());
    }

    #[test]
    fn nothing_may_be_left_out_or_added() {
        for bad in [
            "{} x",
            "[1,]",
            "[,1]",
            "[1 2]",
            "{\"a\"}",
            "{\"a\":1,}",
            "{a:1}",
            "{\"a\" 1}",
            "[1}",
            "{\"a\":1]",
            "tru",
            "nul",
            "// a\n1",
            "\u{FEFF}1",
        ] {
            assert!(!skipped(bad), "{bad}");
        }
        // A callback that reads nothing does not hang and does not pass.
        let mut reader = Reader::new(b"[1]").unwrap();
        assert!(reader.array(|_| Some(())).is_none());
    }

    #[test]
    fn random_texts_are_harmless() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        };
        const SIGNS: &[u8] = b"{}[]\",:\\u0d8-.eE+ntf \xC3\xA4\x01";
        for round in 0..100_000 {
            let bytes: Vec<u8> = if round % 2 == 0 {
                (0..random() % 64)
                    .map(|_| SIGNS[random() % SIGNS.len()])
                    .collect()
            } else {
                let mut bytes = SAMPLE.as_bytes().to_vec();
                for _ in 0..1 + random() % 3 {
                    let at = random() % bytes.len();
                    bytes[at] = SIGNS[random() % SIGNS.len()];
                }
                bytes
            };
            // What the typed reader takes is also right for the one that skips.
            if group(&bytes).is_some() {
                assert!(skipped(std::str::from_utf8(&bytes).unwrap()));
            }
        }
    }
}
