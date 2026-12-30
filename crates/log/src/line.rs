use std::fmt::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Level, LogValue};

/// `2026-12-29T14:03:07.123Z INFO core.ready ms=312 trust=tested`, ending in `\n`.
pub fn format(
    now: SystemTime,
    level: Level,
    event: &str,
    fields: &[(&str, &dyn LogValue)],
) -> String {
    let mut line = String::with_capacity(128);
    push_time(&mut line, now);
    line.push_str(match level {
        Level::Info => " INFO ",
        Level::Warn => " WARN ",
        Level::Error => " ERROR ",
    });
    line.push_str(event);
    for (key, value) in fields {
        line.push(' ');
        line.push_str(key);
        line.push('=');
        value.write_to(&mut line);
    }
    line.push('\n');
    line
}

fn push_time(out: &mut String, now: SystemTime) {
    // A clock set before 1970 shows as 1970.
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (year, month, day) = date(secs / 86_400);
    let (hour, minute, second) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let ms = since.subsec_millis();
    // Writing to a String cannot fail.
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z"
    );
}

/// Gregorian date of a day counted from 1970-01-01.
fn date(days: u64) -> (u64, u64, u64) {
    // Count from 0000-03-01 instead, so the leap day is the last day of a year and the
    // calendar repeats every 400 years (146,097 days).
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Months from March follow a fixed pattern of 153 days per five months.
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{Code, Ms};

    #[test]
    fn line_format() {
        let now = UNIX_EPOCH + Duration::from_millis(1_798_552_987_123);
        assert_eq!(
            format(
                now,
                Level::Info,
                "core.ready",
                &[("ms", &Ms(312)), ("trust", &Code("tested"))]
            ),
            "2026-12-29T14:03:07.123Z INFO core.ready ms=312 trust=tested\n"
        );
        assert_eq!(
            format(UNIX_EPOCH, Level::Warn, "a", &[]),
            "1970-01-01T00:00:00.000Z WARN a\n"
        );
        assert_eq!(
            format(UNIX_EPOCH, Level::Error, "b", &[("ok", &false)]),
            "1970-01-01T00:00:00.000Z ERROR b ok=false\n"
        );
    }

    #[test]
    fn dates_match_a_day_by_day_calendar() {
        let (mut year, mut month, mut day) = (1970, 1, 1);
        for days in 0..200_000 {
            assert_eq!(date(days), (year, month, day));
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let length = match month {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            day += 1;
            if day > length {
                (day, month) = (1, month + 1);
            }
            if month > 12 {
                (month, year) = (1, year + 1);
            }
        }
    }
}
