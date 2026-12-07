//! What a profile card says about its profile, as text: where it came from, how long ago it was
//! updated, how much of the plan is used and when it ends.

use rust_i18n::t;
use url::Url;

/// The host of a subscription link and nothing else: the path and query of a link carry the
/// account's token, so they never reach the screen.
pub fn host(link: &str) -> Option<String> {
    Url::parse(link)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

/// How long ago something happened, rounded down to the largest unit it fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

impl Age {
    /// The age of `then` (unix seconds) at `now`; a time in the future counts as now.
    pub fn between(then: u64, now: u64) -> Self {
        match now.saturating_sub(then) {
            0..60 => Self::Now,
            seconds @ 60..3_600 => Self::Minutes(seconds / 60),
            seconds @ 3_600..86_400 => Self::Hours(seconds / 3_600),
            seconds @ 86_400.. => Self::Days(seconds / 86_400),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Now => t!("profiles.age.now").to_string(),
            Self::Minutes(count) => t!("profiles.age.minutes", count = count).to_string(),
            Self::Hours(count) => t!("profiles.age.hours", count = count).to_string(),
            Self::Days(count) => t!("profiles.age.days", count = count).to_string(),
        }
    }
}

/// A unix time as `YYYY-MM-DD` in UTC; a plan's end is a day, and a day's offset from the
/// reader's own zone is no more than the day's own error.
pub fn date(unix: u64) -> String {
    // Days since 0000-03-01, split into 400-year eras (Howard Hinnant's `civil_from_days`).
    let days = i64::try_from(unix / 86_400).unwrap_or(i64::MAX / 2) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = match shifted_month {
        ..10 => shifted_month + 3,
        10.. => shifted_month - 9,
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_host_of_a_link_is_shown() {
        assert_eq!(
            [
                "https://user:pass@sub.example.com:8443/api/v1/client/subscribe?token=secret#frag",
                "http://203.0.113.7/sub?token=secret",
                "https://[2001:db8::1]/sub?token=secret",
                "not a link",
            ]
            .map(host),
            [
                Some("sub.example.com".to_owned()),
                Some("203.0.113.7".to_owned()),
                Some("[2001:db8::1]".to_owned()),
                None,
            ]
        );
    }

    #[test]
    fn ages_round_down_to_their_largest_unit() {
        let now = 1_000_000;
        assert_eq!(
            [
                now,
                now - 59,
                now - 60,
                now - 3_599,
                now - 3_600,
                now - 86_400 * 3 - 5,
                now + 90
            ]
            .map(|then| Age::between(then, now)),
            [
                Age::Now,
                Age::Now,
                Age::Minutes(1),
                Age::Minutes(59),
                Age::Hours(1),
                Age::Days(3),
                Age::Now,
            ]
        );
    }

    #[test]
    fn dates_are_utc_calendar_days() {
        assert_eq!(
            [0, 951_782_400, 1_700_000_000, 4_102_444_799, 4_102_444_800].map(date),
            [
                "1970-01-01",
                "2000-02-29",
                "2023-11-14",
                "2099-12-31",
                "2100-01-01"
            ]
            .map(String::from)
        );
    }
}
