//! Connection start times: mihomo writes them as RFC 3339 text, and the table shows how long ago.

/// Seconds since the Unix epoch of an RFC 3339 timestamp such as `2026-12-03T10:15:30.123+08:00`;
/// `None` for anything else.
pub fn epoch_seconds(stamp: &str) -> Option<i64> {
    let field = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
    stamp
        .get(10..11)
        .filter(|separator| separator.eq_ignore_ascii_case("t"))?;
    let (hour, minute, second) = (field(11..13)?, field(14..16)?, field(17..19)?);
    // After the seconds: an optional fraction, then `Z` or `+HH:MM` / `-HH:MM`.
    let zone = stamp
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.chars().next()? {
        'Z' | 'z' => 0,
        sign @ ('+' | '-') => {
            let hours = zone.get(1..3)?.parse::<i64>().ok()?;
            let minutes = zone.get(4..6)?.parse::<i64>().ok()?;
            let seconds = hours * 3600 + minutes * 60;
            match sign {
                '+' => seconds,
                _ => -seconds,
            }
        }
        _ => return None,
    };
    // Days since 1970-01-01 from the proleptic Gregorian calendar, counting years from March so
    // the leap day is the last day of a year.
    let shifted_year = match month <= 2 {
        true => year - 1,
        false => year,
    };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// `83` → `1m 23s`, `3700` → `1h 1m`: the two biggest units that are not zero.
pub fn age(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, minutes) => format!("{minutes}m {}s", seconds % 60),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_with_any_zone_and_fraction() {
        assert_eq!(
            [
                "1970-01-01T00:00:00Z",
                "2026-12-03T10:15:30.123456789+08:00",
                "2026-12-03T02:15:30-00:00",
                "2024-02-29T12:00:00Z",
                "2024-03-01T00:00:00-05:30",
                "not a time",
                "2026-12-03 10:15:30Z",
            ]
            .map(epoch_seconds),
            [
                Some(0),
                Some(1_796_264_130),
                Some(1_796_264_130),
                Some(1_709_208_000),
                Some(1_709_271_000),
                None,
                None,
            ]
        );
    }

    #[test]
    fn ages_name_their_two_biggest_units() {
        assert_eq!(
            [-5, 9, 83, 3600, 3700, 90_000, 172_800].map(age),
            ["0s", "9s", "1m 23s", "1h 0m", "1h 1m", "1d 1h", "2d 0h"].map(String::from)
        );
    }
}
