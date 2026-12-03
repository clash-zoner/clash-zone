//! TikTok: the web app's embedded state names the visitor's region (`"region":"US"`); regions
//! where the service is off get an `Access Denied` response or a redirect to a `/notfound` page.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

const HOME: &str = "https://www.tiktok.com/";

pub(super) struct TikTok;

impl UnlockCheck for TikTok {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(HOME).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

fn classify(facts: &Facts) -> Status {
    let not_found_page = facts
        .url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        == Some("notfound");
    match (facts.status, not_found_page) {
        (403 | 451, _) | (_, true) => Status::Blocked,
        (200..=299, false) => match facts.region_after(&["\"region\":\""]) {
            Some(region) => Status::Unlocked {
                region: Some(region),
            },
            None => Status::Unavailable("the page names no region".to_owned()),
        },
        (status, false) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_home_page() {
        let page = |status, path: &str, body: &str| {
            classify(&Facts::canned(
                status,
                &format!("https://www.tiktok.com{path}"),
                body,
            ))
        };
        assert_eq!(
            [
                page(200, "/", r#"{"language":"en","region":"US","appId":1988}"#),
                page(200, "/", "<html>a shell</html>"),
                page(200, "/hk/notfound", ""),
                page(403, "/", "Access Denied"),
                page(500, "/", ""),
            ],
            [
                Status::Unlocked {
                    region: Some("US".to_owned())
                },
                Status::Unavailable("the page names no region".to_owned()),
                Status::Blocked,
                Status::Blocked,
                Status::Unavailable("HTTP 500".to_owned()),
            ]
        );
    }
}
