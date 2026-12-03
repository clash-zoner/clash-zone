//! YouTube Premium: `/premium` says "Premium is not available in your country" where the service
//! is not sold, and every YouTube page embeds the viewer's country in its page config
//! (`"GL":"HK"`, `"countryCode":"HK"`). Visitors in the EU may be sent to a consent page first,
//! which tells nothing about the region.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

const PREMIUM: &str = "https://www.youtube.com/premium";

pub(super) struct YoutubePremium;

impl UnlockCheck for YoutubePremium {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(PREMIUM).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

fn classify(facts: &Facts) -> Status {
    let consent_page = facts.url.host_str() == Some("consent.youtube.com");
    let not_sold = facts
        .body
        .contains("Premium is not available in your country");
    match (consent_page, not_sold, facts.status) {
        (true, _, _) => Status::Unavailable("redirected to the cookie consent page".to_owned()),
        (false, true, _) => Status::Blocked,
        (false, false, 200..=299) => Status::Unlocked {
            region: facts.region_after(&["\"countryCode\":\"", "GL\":\""]),
        },
        (false, false, status) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_premium_page() {
        let page = |status, url: &str, body: &str| classify(&Facts::canned(status, url, body));
        let premium = "https://www.youtube.com/premium";
        assert_eq!(
            [
                page(200, premium, r#"{"INNERTUBE_CONTEXT_GL":"JP","hl":"en"}"#),
                page(200, premium, r#"{"countryCode":"US"}"#),
                page(200, premium, "<html>nothing to see</html>"),
                page(
                    200,
                    premium,
                    "<p>YouTube Premium is not available in your country</p>"
                ),
                page(200, "https://consent.youtube.com/m?continue=x", ""),
                page(429, premium, ""),
            ],
            [
                Status::Unlocked {
                    region: Some("JP".to_owned())
                },
                Status::Unlocked {
                    region: Some("US".to_owned())
                },
                Status::Unlocked { region: None },
                Status::Blocked,
                Status::Unavailable("redirected to the cookie consent page".to_owned()),
                Status::Unavailable("HTTP 429".to_owned()),
            ]
        );
    }
}
