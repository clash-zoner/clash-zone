//! Netflix: title pages exist only in the regions where the title is streamable.
//!
//! A Netflix original is licensed worldwide, so its page loads wherever Netflix operates; a
//! licensed title's page loads only where the rights are held. A page that is missing for both
//! means Netflix is not usable from this exit at all. Netflix redirects visitors to a
//! country-prefixed path (`/jp/title/..`, `/hk-en/title/..`); the US storefront has no prefix.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe, country_prefix},
};

/// Stranger Things, a Netflix original.
const ORIGINAL_TITLE: &str = "https://www.netflix.com/title/80057281";
/// Breaking Bad, licensed region by region.
const LICENSED_TITLE: &str = "https://www.netflix.com/title/70143836";

pub(super) struct Netflix;

impl UnlockCheck for Netflix {
    async fn check(&self, probe: &Probe) -> Status {
        match tokio::join!(probe.get(ORIGINAL_TITLE), probe.get(LICENSED_TITLE)) {
            (Ok(original), Ok(licensed)) => classify(&original, &licensed),
            (Err(error), _) | (_, Err(error)) => Status::Unavailable(error.to_string()),
        }
    }
}

/// What a title page says about the title.
#[derive(Debug, PartialEq, Eq)]
enum Page {
    Available,
    Missing,
    Unknown(u16),
}

fn page(facts: &Facts) -> Page {
    match facts.status {
        200..=299 => Page::Available,
        403 | 404 | 451 => Page::Missing,
        status => Page::Unknown(status),
    }
}

/// The country a title page's final URL names.
fn region(facts: &Facts) -> Option<String> {
    let mut segments = facts.url.path_segments()?;
    match (segments.next(), segments.next()) {
        (Some("title"), _) => Some("US".to_owned()),
        (Some(locale), Some("title")) => country_prefix(locale),
        _ => None,
    }
}

fn classify(original: &Facts, licensed: &Facts) -> Status {
    match (page(original), page(licensed)) {
        (Page::Available | Page::Missing, Page::Available) => Status::Unlocked {
            region: region(licensed),
        },
        (Page::Available, Page::Missing) => Status::Partial {
            region: region(original),
        },
        (Page::Missing, Page::Missing) => Status::Blocked,
        (Page::Unknown(status), _) | (_, Page::Unknown(status)) => {
            Status::Unavailable(format!("HTTP {status}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(status: u16, path: &str) -> Facts {
        Facts::canned(status, &format!("https://www.netflix.com{path}"), "")
    }

    #[test]
    fn classifies_title_pages() {
        let region = |code: &str| Some(code.to_owned());
        assert_eq!(
            [
                classify(&title(200, "/jp/title/1"), &title(200, "/jp/title/2")),
                classify(&title(200, "/title/1"), &title(200, "/title/2")),
                classify(&title(200, "/hk-en/title/1"), &title(404, "/hk-en/title/2")),
                classify(&title(404, "/jp/title/1"), &title(404, "/jp/title/2")),
                classify(&title(403, "/title/1"), &title(403, "/title/2")),
                classify(&title(404, "/jp/title/1"), &title(200, "/jp/title/2")),
                classify(&title(503, "/title/1"), &title(200, "/title/2")),
                classify(&title(200, "/title/1"), &title(429, "/title/2")),
                classify(&title(200, "/browse"), &title(200, "/browse")),
            ],
            [
                Status::Unlocked {
                    region: region("JP")
                },
                Status::Unlocked {
                    region: region("US")
                },
                Status::Partial {
                    region: region("HK")
                },
                Status::Blocked,
                Status::Blocked,
                Status::Unlocked {
                    region: region("JP")
                },
                Status::Unavailable("HTTP 503".to_owned()),
                Status::Unavailable("HTTP 429".to_owned()),
                Status::Unlocked { region: None },
            ]
        );
    }
}
