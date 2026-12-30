//! Picks a font family by the script of a name. Slint's own fallback dropped some characters.

/// Empty for the default font.
pub fn family(name: &str) -> &'static str {
    let mut han = false;
    for c in name.chars() {
        match c as u32 {
            // Hiragana, Katakana and their extensions, half-width Katakana. Kana beats Han: a
            // Japanese name usually has both.
            0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => return "Yu Gothic UI",
            // Hangul syllables and letters.
            0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => {
                return "Malgun Gothic"
            }
            0x2E80..=0x2FDF | 0x3005..=0x3007 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF => han = true,
            0xF900..=0xFAFF | 0x2_0000..=0x3_FFFF => han = true,
            _ => {}
        }
    }
    if han {
        "Microsoft YaHei UI"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::family;

    #[test]
    fn scripts() {
        for (name, want) in [
            ("", ""),
            ("Plain \u{e9}\u{df} 2", ""),
            ("\u{41c}\u{438}\u{440}", ""),
            ("\u{98a8}\u{306e}\u{65c5}", "Yu Gothic UI"),
            ("\u{ff76}\u{ff9e}", "Yu Gothic UI"),
            ("\u{bc14}\u{b78c}", "Malgun Gothic"),
            ("\u{98ce}\u{4e4b}\u{65c5}", "Microsoft YaHei UI"),
            ("A \u{2070e}", "Microsoft YaHei UI"),
        ] {
            assert_eq!(family(name), want, "{name}");
        }
    }
}
