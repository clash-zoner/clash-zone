use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::future::join_all;

use super::{
    CheckResult, Service, Status, UnlockCache, UnlockCheck, UnlockError,
    bilibili::{Area, Bilibili},
    chatgpt::ChatGpt,
    disney::DisneyPlus,
    gemini::Gemini,
    netflix::Netflix,
    prime::PrimeVideo,
    probe::Probe,
    spotify::Spotify,
    tiktok::TikTok,
    youtube::YoutubePremium,
};

/// Runs the checks, all at once, each under its own timeout.
pub struct UnlockRunner {
    probe: Probe,
    check_timeout: Duration,
}

impl UnlockRunner {
    pub fn new(probe: Probe) -> Self {
        Self {
            probe,
            check_timeout: Duration::from_secs(25),
        }
    }

    /// Give each check `check_timeout` in total, however many requests it makes; a check that
    /// runs out of time reports [`Status::Unavailable`].
    pub fn with_check_timeout(self, check_timeout: Duration) -> Self {
        Self {
            check_timeout,
            ..self
        }
    }

    /// Check `services` concurrently. The results come back in the order of `services`.
    pub async fn run(&self, services: &[Service]) -> Vec<CheckResult> {
        join_all(services.iter().map(|service| self.run_one(*service))).await
    }

    /// Check one service.
    #[tracing::instrument(skip(self))]
    pub async fn run_one(&self, service: Service) -> CheckResult {
        let probe = &self.probe;
        let check = async {
            match service {
                Service::Netflix => Netflix.check(probe).await,
                Service::DisneyPlus => DisneyPlus.check(probe).await,
                Service::YoutubePremium => YoutubePremium.check(probe).await,
                Service::Spotify => Spotify.check(probe).await,
                Service::ChatGpt => ChatGpt.check(probe).await,
                Service::Gemini => Gemini.check(probe).await,
                Service::PrimeVideo => PrimeVideo.check(probe).await,
                Service::TikTok => TikTok.check(probe).await,
                Service::BilibiliHk => Bilibili(Area::HongKong).check(probe).await,
                Service::BilibiliTw => Bilibili(Area::Taiwan).check(probe).await,
            }
        };
        let status = tokio::time::timeout(self.check_timeout, check)
            .await
            .unwrap_or_else(|_| Status::Unavailable("timed out".to_owned()));
        CheckResult {
            service,
            status,
            checked_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs()),
        }
    }

    /// Check `services`, merge the results into the cache file at `cache_path`, and return the
    /// merged cache. Results of other services stay as they were. An unreadable cache file is
    /// replaced rather than failing the run.
    #[tracing::instrument(skip(self), err)]
    pub async fn refresh(
        &self,
        cache_path: &Path,
        services: &[Service],
    ) -> Result<UnlockCache, UnlockError> {
        let mut cache = match UnlockCache::load(cache_path) {
            Ok(cache) => cache,
            Err(UnlockError::Cache(error)) => {
                tracing::warn!(%error, "discarding the unreadable unlock cache");
                UnlockCache::default()
            }
            Err(error) => return Err(error),
        };
        self.run(services)
            .await
            .into_iter()
            .for_each(|result| cache.record(result));
        cache.save(cache_path)?;
        Ok(cache)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::unlock::probe::PROBE_HOST;
    use crate::{
        ProxyAddress,
        fake_http::{FakeRequest, FakeResponse, FakeServer},
    };

    /// Plays every service's pages as seen from Hong Kong; the Gemini host never answers in time.
    fn hong_kong(request: &FakeRequest) -> FakeResponse {
        let host = request.header(PROBE_HOST).unwrap_or_default();
        let path = request.target.split('?').next().unwrap_or_default();
        match (host, path) {
            ("www.netflix.com", "/hk/title/80057281" | "/hk/title/70143836") => {
                FakeResponse::new(200, "")
            }
            ("www.netflix.com", "/title/80057281") => {
                FakeResponse::new(302, "").header("Location", "/hk/title/80057281")
            }
            ("www.netflix.com", "/title/70143836") => FakeResponse::new(404, ""),
            ("www.disneyplus.com", "/") => {
                FakeResponse::new(302, "").header("Location", "/unavailable/")
            }
            ("www.disneyplus.com", "/unavailable/") => FakeResponse::new(200, "sorry"),
            ("www.youtube.com", "/premium") => {
                FakeResponse::new(200, r#"{"INNERTUBE_CONTEXT_GL":"HK","hl":"en"}"#)
            }
            ("www.spotify.com", "/") => FakeResponse::new(302, "").header("Location", "/hk-en/"),
            ("www.spotify.com", "/hk-en/") => FakeResponse::new(200, "<html></html>"),
            ("api.openai.com", "/v1/models") => FakeResponse::new(
                403,
                r#"{"error":{"code":"unsupported_country_region_territory"}}"#,
            ),
            ("chatgpt.com", "/cdn-cgi/trace") => {
                FakeResponse::new(200, "fl=1\nloc=HK\ntls=TLSv1.3\n")
            }
            ("gemini.google.com", "/app") => {
                FakeResponse::new(200, "").delayed(Duration::from_secs(30))
            }
            ("www.primevideo.com", "/") => FakeResponse::new(200, r#"{"currentTerritory":"HK"}"#),
            ("www.tiktok.com", "/") => FakeResponse::new(200, r#"{"region":"HK","appId":1988}"#),
            ("api.bilibili.com", _) if request.target.contains("avid=18281381") => {
                FakeResponse::new(200, r#"{"code":0,"message":"success"}"#)
            }
            ("api.bilibili.com", _) => FakeResponse::new(200, r#"{"code":-10403,"message":"x"}"#),
            _ => FakeResponse::new(500, "unexpected request"),
        }
    }

    fn unlocked(region: &str) -> Status {
        Status::Unlocked {
            region: Some(region.to_owned()),
        }
    }

    #[tokio::test]
    async fn runs_every_check_against_a_fake_server() {
        let server = FakeServer::start(hong_kong).await;
        let runner = UnlockRunner::new(Probe::against(&server.url("/")))
            .with_check_timeout(Duration::from_millis(1500));
        let results = runner.run(&Service::ALL).await;
        assert_eq!(
            results
                .iter()
                .map(|result| (result.service, result.status.clone()))
                .collect::<Vec<_>>(),
            vec![
                (
                    Service::Netflix,
                    Status::Partial {
                        region: Some("HK".to_owned())
                    }
                ),
                (Service::DisneyPlus, Status::Blocked),
                (Service::YoutubePremium, unlocked("HK")),
                (Service::Spotify, unlocked("HK")),
                (Service::ChatGpt, Status::Blocked),
                (Service::Gemini, Status::Unavailable("timed out".to_owned())),
                (Service::PrimeVideo, unlocked("HK")),
                (Service::TikTok, unlocked("HK")),
                (Service::BilibiliHk, unlocked("HK")),
                (Service::BilibiliTw, Status::Blocked),
            ]
        );
        assert!(results.iter().all(|result| result.checked_at > 0));
    }

    #[tokio::test]
    async fn refresh_merges_into_the_cache_file() {
        let server = FakeServer::start(hong_kong).await;
        let runner = UnlockRunner::new(Probe::against(&server.url("/")))
            .with_check_timeout(Duration::from_millis(1500));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unlock.json");
        std::fs::write(&path, "{ corrupt").unwrap();
        runner
            .refresh(&path, &[Service::TikTok, Service::BilibiliTw])
            .await
            .unwrap();
        let cache = runner.refresh(&path, &[Service::Spotify]).await.unwrap();
        assert_eq!(
            (
                cache
                    .results
                    .iter()
                    .map(|result| (result.service, result.status.clone()))
                    .collect::<Vec<_>>(),
                UnlockCache::load(&path).unwrap()
            ),
            (
                vec![
                    (Service::Spotify, unlocked("HK")),
                    (Service::TikTok, unlocked("HK")),
                    (Service::BilibiliTw, Status::Blocked),
                ],
                cache.clone()
            )
        );
    }

    #[tokio::test]
    async fn an_unreachable_proxy_is_unavailable_not_an_error() {
        let free_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let runner = UnlockRunner::new(Probe::through(&ProxyAddress::loopback(free_port)).unwrap());
        let result = runner.run_one(Service::Netflix).await;
        assert!(
            matches!(&result.status, Status::Unavailable(reason) if !reason.is_empty()),
            "{result:?}"
        );
    }
}
