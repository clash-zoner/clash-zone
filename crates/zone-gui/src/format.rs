//! Numbers and times as people read them.

use jiff::{Timestamp, tz::TimeZone};

/// `1536` → `1.5 KB`: binary multiples, one decimal above bytes.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let (value, unit) = UNITS
        .iter()
        .scan(count as f64, |value, unit| {
            *value /= 1024.0;
            Some((*value, *unit))
        })
        .take_while(|(value, _)| *value >= 1.0)
        .last()
        .unwrap_or((count as f64, "B"));
    match unit {
        "B" => format!("{count} B"),
        unit => format!("{value:.1} {unit}"),
    }
}

/// A transfer rate: [`bytes`] per second.
pub fn rate(per_second: u64) -> String {
    format!("{}/s", bytes(per_second))
}

/// A unix time as the date and minute it fell on in `zone`: `2026-12-03 14:05`.
pub fn date_time(unix_secs: u64, zone: &TimeZone) -> String {
    wall_clock(unix_secs, zone, "%Y-%m-%d %H:%M")
}

/// A unix time as the date it fell on in `zone`: `2026-12-03`.
pub fn date(unix_secs: u64, zone: &TimeZone) -> String {
    wall_clock(unix_secs, zone, "%Y-%m-%d")
}

/// `unix_secs` written by `pattern` in `zone`; a dash when it is beyond the calendar.
fn wall_clock(unix_secs: u64, zone: &TimeZone, pattern: &str) -> String {
    i64::try_from(unix_secs)
        .ok()
        .and_then(|secs| Timestamp::from_second(secs).ok())
        .map_or_else(
            || "—".to_owned(),
            |at| {
                at.to_zoned_datetime(zone.clone())
                    .strftime(pattern)
                    .to_string()
            },
        )
}

#[cfg(test)]
mod tests {
    use jiff::tz::{Offset, TimeZone};

    #[test]
    fn dates_follow_the_zone() {
        let shanghai = TimeZone::fixed(Offset::from_seconds(8 * 3600).expect("a valid offset"));
        // 2026-12-03 23:30 UTC is already the next morning in UTC+8.
        let late = 1_796_340_600;
        assert_eq!(
            (
                super::date_time(late, &TimeZone::UTC),
                super::date_time(late, &shanghai),
                super::date(late, &shanghai),
                super::date(u64::MAX, &TimeZone::UTC),
            ),
            (
                "2026-12-03 23:30".to_owned(),
                "2026-12-04 07:30".to_owned(),
                "2026-12-04".to_owned(),
                "—".to_owned(),
            )
        );
    }

    #[test]
    fn sizes_and_rates() {
        assert_eq!(
            [0, 1023, 1536, 5 * 1024 * 1024, 3 * 1024 * 1024 * 1024].map(super::bytes),
            ["0 B", "1023 B", "1.5 KB", "5.0 MB", "3.0 GB"].map(String::from)
        );
        assert_eq!(super::rate(2048), "2.0 KB/s");
    }
}
