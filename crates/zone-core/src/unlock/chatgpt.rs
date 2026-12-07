//! ChatGPT: OpenAI's API answers `403` with the error code `unsupported_country_region_territory`
//! to callers in unsupported countries, before it looks at credentials; from a supported country
//! the same unauthenticated request is a plain `401`. The country comes from Cloudflare's
//! `/cdn-cgi/trace`, which lists the caller's country as `loc=XX`.

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

const API: &str = "https://api.openai.com/v1/models";
const TRACE: &str = "https://chatgpt.com/cdn-cgi/trace";

pub(super) struct ChatGpt;

impl UnlockCheck for ChatGpt {
    async fn check(&self, probe: &Probe) -> Status {
        let (api, trace) = tokio::join!(probe.get(API), probe.get(TRACE));
        match api {
            Ok(api) => classify(&api, trace.ok().as_ref()),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

/// `trace` is the Cloudflare trace page, when it could be fetched.
fn classify(api: &Facts, trace: Option<&Facts>) -> Status {
    let region = trace.and_then(|trace| {
        trace
            .body
            .lines()
            .find_map(|line| line.strip_prefix("loc="))
            .map(str::to_owned)
    });
    match (api.status, api.body.contains("unsupported_country")) {
        (403, true) => Status::Blocked,
        (403, false) => Status::Unavailable(
            "HTTP 403 without a region error; the exit may be challenged".to_owned(),
        ),
        (200 | 401, _) => Status::Unlocked { region },
        (status, _) => Status::Unavailable(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_api_answer() {
        let api = |status, body: &str| Facts::canned(status, API, body);
        let trace = Facts::canned(200, TRACE, "fl=1\nip=203.0.113.9\nloc=SG\ntls=TLSv1.3\n");
        assert_eq!(
            [
                classify(
                    &api(401, r#"{"error":{"code":"missing_api_key"}}"#),
                    Some(&trace)
                ),
                classify(&api(401, ""), None),
                classify(
                    &api(
                        403,
                        r#"{"error":{"code":"unsupported_country_region_territory"}}"#
                    ),
                    Some(&trace)
                ),
                classify(&api(403, "<html>Just a moment...</html>"), Some(&trace)),
                classify(&api(502, ""), Some(&trace)),
            ],
            [
                Status::Unlocked {
                    region: Some("SG".to_owned())
                },
                Status::Unlocked { region: None },
                Status::Blocked,
                Status::Unavailable(
                    "HTTP 403 without a region error; the exit may be challenged".to_owned()
                ),
                Status::Unavailable("HTTP 502".to_owned()),
            ]
        );
    }
}
