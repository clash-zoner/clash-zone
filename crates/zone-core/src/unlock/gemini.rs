//! Gemini: the web app answers visitors from unsupported countries with a page saying Gemini
//! "isn't currently supported in your country"; elsewhere it serves the app, whose page config
//! names the visitor's country.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

const APP: &str = "https://gemini.google.com/app";

/// How the unsupported-country page words it, with the apostrophe styles pages use.
const UNSUPPORTED: [&str; 3] = [
    "isn't currently supported in your country",
    "isn\u{2019}t currently supported in your country",
    "isn&#39;t currently supported in your country",
];

pub(super) struct Gemini;

impl UnlockCheck for Gemini {
    async fn check(&self, probe: &Probe) -> Status {
        match probe.get(APP).await {
            Ok(facts) => classify(&facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

fn classify(facts: &Facts) -> Status {
    let unsupported = UNSUPPORTED.iter().any(|text| facts.body.contains(text));
    match (unsupported, facts.status) {
        (true, _) | (false, 403 | 451) => Status::Blocked,
        (false, 200..=299) => Status::Unlocked {
            region: facts.region_after(&["\"countryCode\":\""]),
        },
        (false, status) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_app_page() {
        let page = |status, body: &str| classify(&Facts::canned(status, APP, body));
        assert_eq!(
            [
                page(200, r#"{"countryCode":"US","x":1}"#),
                page(200, "<html>app shell</html>"),
                page(
                    200,
                    "<h1>Gemini isn't currently supported in your country</h1>"
                ),
                page(
                    200,
                    "<h1>Gemini isn&#39;t currently supported in your country</h1>"
                ),
                page(451, ""),
                page(500, ""),
            ],
            [
                Status::Unlocked {
                    region: Some("US".to_owned())
                },
                Status::Unlocked { region: None },
                Status::Blocked,
                Status::Blocked,
                Status::Blocked,
                Status::Unavailable("HTTP 500".to_owned()),
            ]
        );
    }
}
