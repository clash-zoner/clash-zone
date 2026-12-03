//! Spotify: the marketing site redirects to the visitor's market, a path such as `/us/` or
//! `/hk-en/`. Where Spotify is not sold it lands on the international page, `/int/`.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe, country_prefix},
};

const HOME: &str = "https://www.spotify.com/";

pub(super) struct Spotify;

impl UnlockCheck for Spotify {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(HOME).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

fn classify(facts: &Facts) -> Status {
    let market = facts
        .url
        .path_segments()
        .and_then(|mut segments| segments.next())
        .unwrap_or_default();
    match (facts.status, market) {
        (403 | 451, _) | (200..=299, "int") => Status::Blocked,
        (200..=299, market) => match country_prefix(market) {
            Some(region) => Status::Unlocked {
                region: Some(region),
            },
            None => Status::Unavailable("the redirect names no market".to_owned()),
        },
        (status, _) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_landing_market() {
        let page = |status, path: &str| {
            classify(&Facts::canned(
                status,
                &format!("https://www.spotify.com{path}"),
                "",
            ))
        };
        assert_eq!(
            [
                page(200, "/hk-en/"),
                page(200, "/us/"),
                page(200, "/int/"),
                page(200, "/"),
                page(403, "/"),
                page(500, "/us/"),
            ],
            [
                Status::Unlocked {
                    region: Some("HK".to_owned())
                },
                Status::Unlocked {
                    region: Some("US".to_owned())
                },
                Status::Blocked,
                Status::Unavailable("the redirect names no market".to_owned()),
                Status::Blocked,
                Status::Unavailable("HTTP 500".to_owned()),
            ]
        );
    }
}
