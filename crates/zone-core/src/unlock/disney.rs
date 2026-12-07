//! Disney+: the home page redirects visitors from unsupported regions to
//! `preview.disneyplus.com/unavailable`; elsewhere it settles on a locale path such as `/en-gb/`,
//! whose second half is the country.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe, country_prefix},
};

const HOME: &str = "https://www.disneyplus.com/";

pub(super) struct DisneyPlus;

impl UnlockCheck for DisneyPlus {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(HOME).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

/// The country half of a `language-country` locale path segment.
fn region(facts: &Facts) -> Option<String> {
    let locale = facts.url.path_segments()?.next()?;
    locale
        .split_once('-')
        .and_then(|(_, country)| country_prefix(country))
}

fn classify(facts: &Facts) -> Status {
    let unavailable_page = facts.url.host_str() == Some("preview.disneyplus.com")
        || facts.url.path().starts_with("/unavailable");
    match (unavailable_page, facts.status) {
        (true, _) | (false, 403 | 451) => Status::Blocked,
        (false, 200..=299) => Status::Unlocked {
            region: region(facts),
        },
        (false, status) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_landing_page() {
        let facts = |status, url: &str| Facts::canned(status, url, "");
        assert_eq!(
            [
                classify(&facts(200, "https://www.disneyplus.com/en-gb/")),
                classify(&facts(200, "https://www.disneyplus.com/home")),
                classify(&facts(200, "https://preview.disneyplus.com/unavailable/")),
                classify(&facts(200, "https://www.disneyplus.com/unavailable")),
                classify(&facts(403, "https://www.disneyplus.com/")),
                classify(&facts(502, "https://www.disneyplus.com/")),
            ],
            [
                Status::Unlocked {
                    region: Some("GB".to_owned())
                },
                Status::Unlocked { region: None },
                Status::Blocked,
                Status::Blocked,
                Status::Blocked,
                Status::Unavailable("HTTP 502".to_owned()),
            ]
        );
    }
}
