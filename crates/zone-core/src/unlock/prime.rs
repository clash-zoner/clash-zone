//! Prime Video: the home page embeds the territory Amazon assigned the visitor
//! (`"currentTerritory":"JP"`) and flags territories without service with
//! `"isServiceRestricted":true`. Amazon often answers automated traffic with an error page, which
//! says nothing about the region.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

const HOME: &str = "https://www.primevideo.com/";

pub(super) struct PrimeVideo;

impl UnlockCheck for PrimeVideo {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(HOME).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

fn classify(facts: &Facts) -> Status {
    let restricted = facts.body.contains("\"isServiceRestricted\":true");
    match (facts.status, restricted) {
        (451, _) | (200..=299, true) => Status::Blocked,
        (200..=299, false) => match facts.region_after(&["\"currentTerritory\":\""]) {
            Some(region) => Status::Unlocked {
                region: Some(region),
            },
            None => Status::Unavailable("the page names no territory".to_owned()),
        },
        (status, _) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_home_page() {
        let page = |status, body: &str| classify(&Facts::canned(status, HOME, body));
        assert_eq!(
            [
                page(
                    200,
                    r#"{"currentTerritory":"JP","isServiceRestricted":false}"#
                ),
                page(
                    200,
                    r#"{"currentTerritory":"CN","isServiceRestricted":true}"#
                ),
                page(200, "<html>a captcha</html>"),
                page(503, "<html>Sorry</html>"),
                page(451, ""),
            ],
            [
                Status::Unlocked {
                    region: Some("JP".to_owned())
                },
                Status::Blocked,
                Status::Unavailable("the page names no territory".to_owned()),
                Status::Unavailable("HTTP 503".to_owned()),
                Status::Blocked,
            ]
        );
    }
}
