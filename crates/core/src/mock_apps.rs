//! The made-up library of the mock. No name or id is a real one.
//!
//! Public because the bench must know which covers the window will ask for.

use crate::AppRead;
use hushwisp_ipc::{
    Kind, Row, INSTALLED, INSTALL_KNOWN, MINUTES_KNOWN, PLAYED_KNOWN, UPDATE_NEEDED,
};

/// Far above the ids that Steam gives out.
const FIRST_ID: u32 = 2_000_000_000;
const STEP: u32 = 10;
pub(crate) const MAX_APPS: u32 = 20_000;

/// Id of the app at `index`.
pub fn mock_app_id(index: u32) -> u32 {
    FIRST_ID + index * STEP
}

/// What the mock knows about one app. Every special case occurs within the first 50 apps.
pub fn mock_app(id: u32, with: &mut dyn FnMut(&Row)) -> AppRead {
    let offset = id.wrapping_sub(FIRST_ID);
    let n = offset / STEP;
    if !offset.is_multiple_of(STEP) || n >= MAX_APPS {
        return AppRead::NoInfo;
    }
    match n % 50 {
        48 => return AppRead::Skipped,
        49 => return AppRead::NoInfo,
        _ => {}
    }
    let kind = match n % 20 {
        15 => Kind::Demo,
        16 => Kind::Beta,
        17 => Kind::Application,
        18 => Kind::Tool,
        _ => Kind::Game,
    };
    let name = match n % 50 {
        20 => String::new(),
        21 => {
            let mut long = format!("Endless Name {n} {}", "and so on ".repeat(30));
            long.truncate(254);
            long + "!"
        }
        _ => match n % 10 {
            1 => format!("\u{dc}bungsst\u{fc}ck\u{2122} {n}"),
            2 => format!("\u{30c6}\u{30b9}\u{30c8}\u{306e}\u{4f8b} {n}"), // kana
            3 => format!("\u{c2dc}\u{d5d8} \u{c608}\u{c81c} {n}"),        // hangul
            4 => format!("\u{6d4b}\u{8bd5}\u{793a}\u{4f8b} {n}"),         // other Han
            5 => format!("\u{41f}\u{440}\u{438}\u{43c}\u{435}\u{440} {n}"),
            _ => format!("Sample Program {n}"),
        },
    };
    let art = match n % 7 {
        3 => String::new(),
        k if k % 2 == 0 => format!("{:040x}/library_capsule.jpg", u64::from(n) * 0x9E37_79B9),
        _ => "library_600x900.jpg".to_owned(),
    };

    let mut flags = 0;
    if n % 11 != 10 {
        flags |= INSTALL_KNOWN;
        if n % 3 == 0 {
            flags |= INSTALLED;
        }
        if n % 9 == 0 {
            flags |= UPDATE_NEEDED;
        }
    }
    // The games with something special about their saves, see mock_play.rs.
    if (21..30).contains(&n) {
        flags = INSTALL_KNOWN | INSTALLED;
    }
    let played = n % 4 != 0;
    let mut minutes = 0;
    if n % 13 != 12 {
        flags |= MINUTES_KNOWN;
        minutes = if played { 1 + n * 37 % 100_000 } else { 0 };
    }
    let mut last_played = 0;
    if n % 17 != 16 {
        flags |= PLAYED_KNOWN;
        if played {
            last_played = 1_600_000_000 + n * 86_413 % 170_000_000;
        }
    }
    with(&Row {
        id,
        kind,
        flags,
        minutes,
        last_played,
        art_time: if n % 5 == 0 { 0 } else { 1_700_000_000 + n },
        name: &name,
        art: &art,
    });
    AppRead::Listed
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_ipc::art_path_ok;

    #[test]
    fn the_first_fifty_apps_hold_every_special_case() {
        let mut reads = [0; 3];
        let mut names = Vec::new();
        let mut arts = Vec::new();
        let mut kinds = Vec::new();
        let mut unknown = 0;
        for n in 0..50 {
            let id = mock_app_id(n);
            let read = mock_app(id, &mut |row| {
                assert!(row.id == id && row.name.len() <= 255);
                assert!(row.art.is_empty() || art_path_ok(row.art));
                names.push(row.name.to_owned());
                arts.push(row.art.to_owned());
                kinds.push(row.kind as u8);
                unknown |= !row.flags;
            });
            reads[read as usize] += 1;
        }
        assert_eq!(reads, [48, 1, 1]);
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds, [0, 1, 2, 3, 4]);
        for flag in [INSTALL_KNOWN, MINUTES_KNOWN, PLAYED_KNOWN] {
            assert!(unknown & flag != 0);
        }
        assert!(names.iter().any(|s| s.is_empty()) && names.iter().any(|s| s.len() == 255));
        for script in ['\u{30c6}', '\u{c2dc}', '\u{6d4b}', '\u{dc}'] {
            assert!(names.iter().any(|s| s.starts_with(script)));
        }
        assert!(arts.iter().any(|s| s.is_empty()));
        assert!(arts.iter().any(|s| s.contains('/')));
        assert!(arts.iter().any(|s| !s.is_empty() && !s.contains('/')));
    }

    #[test]
    fn the_largest_library_works_and_other_ids_are_unknown() {
        for n in 0..MAX_APPS {
            mock_app(mock_app_id(n), &mut |_| {});
        }
        for id in [
            0,
            10,
            FIRST_ID - 1,
            FIRST_ID + 1,
            mock_app_id(MAX_APPS),
            u32::MAX,
        ] {
            assert_eq!(mock_app(id, &mut |_| panic!("a row")), AppRead::NoInfo);
        }
    }
}
