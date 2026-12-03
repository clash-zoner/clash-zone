//! Bilibili's Hong Kong and Taiwan catalogues: some bangumi episodes are licensed only for one of
//! those regions. Asking the public play-URL API for such an episode answers `code: 0` where the
//! episode may be watched and `code: -10403` ("not available in your region") elsewhere.

use serde::Deserialize;

use super::{
    Status, UnlockCheck,
    probe::{Facts, Probe},
};

/// An episode licensed for Hong Kong only.
const HONG_KONG_EPISODE: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=18281381&cid=29892777&qn=0&type=&otype=json&ep_id=183799&fourk=1&fnver=0&fnval=16&module=bangumi";
/// An episode licensed for Taiwan only.
const TAIWAN_EPISODE: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=50762638&cid=100279344&qn=0&type=&otype=json&ep_id=268176&fourk=1&fnver=0&fnval=16&module=bangumi";

/// The region whose catalogue is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Area {
    HongKong,
    Taiwan,
}

pub(super) struct Bilibili(pub(super) Area);

impl UnlockCheck for Bilibili {
    async fn check(&self, probe: &Probe) -> Status {
        let episode = match self.0 {
            Area::HongKong => HONG_KONG_EPISODE,
            Area::Taiwan => TAIWAN_EPISODE,
        };
        match probe.get(episode).await {
            Ok(facts) => classify(self.0, &facts),
            Err(error) => Status::Unavailable(error.to_string()),
        }
    }
}

#[derive(Deserialize)]
struct Reply {
    code: i64,
}

fn classify(area: Area, facts: &Facts) -> Status {
    match serde_json::from_str(&facts.body) {
        Ok(Reply { code: 0 }) => Status::Unlocked {
            region: Some(
                match area {
                    Area::HongKong => "HK",
                    Area::Taiwan => "TW",
                }
                .to_owned(),
            ),
        },
        Ok(Reply { code: -10403 }) => Status::Blocked,
        Ok(Reply { code }) => Status::Unavailable(format!("API code {code}")),
        Err(_) => Status::Unavailable(format!("HTTP {}: not an API reply", facts.status)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_play_url_reply() {
        let reply = |area, status, body: &str| {
            classify(area, &Facts::canned(status, HONG_KONG_EPISODE, body))
        };
        assert_eq!(
            [
                reply(
                    Area::HongKong,
                    200,
                    r#"{"code":0,"message":"success","result":{}}"#
                ),
                reply(Area::Taiwan, 200, r#"{"code":0,"message":"success"}"#),
                reply(Area::Taiwan, 200, r#"{"code":-10403,"message":"region"}"#),
                reply(Area::HongKong, 200, r#"{"code":-404,"message":"gone"}"#),
                reply(Area::HongKong, 412, "<html>Precondition Failed</html>"),
            ],
            [
                Status::Unlocked {
                    region: Some("HK".to_owned())
                },
                Status::Unlocked {
                    region: Some("TW".to_owned())
                },
                Status::Blocked,
                Status::Unavailable("API code -404".to_owned()),
                Status::Unavailable("HTTP 412: not an API reply".to_owned()),
            ]
        );
    }
}
