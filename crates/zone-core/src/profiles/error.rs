use std::io;

use reqwest::StatusCode;

use crate::ProxyAddress;

use super::ProfileId;

/// Why a profile operation failed.
///
/// Download errors never carry the subscription URL, because it usually embeds an access token.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("profile files could not be read or written: {0}")]
    Io(#[from] io::Error),
    #[error("profiles.toml is not valid: {0}")]
    ParseIndex(#[from] toml::de::Error),
    #[error("profiles.toml could not be encoded: {0}")]
    EncodeIndex(#[from] toml::ser::Error),
    #[error("no random id could be generated: {0}")]
    Entropy(#[from] getrandom::Error),
    #[error("{0:?} is not a valid profile id")]
    InvalidId(String),
    #[error("there is no profile with id {0}")]
    UnknownProfile(ProfileId),
    #[error("profile {0} is local, so it has no subscription")]
    NotRemote(ProfileId),
    #[error("the new order must list every profile exactly once")]
    InvalidOrder,
    #[error("the subscription address is not a valid http or https URL")]
    InvalidUrl,
    #[error("the subscription could not be downloaded: {0}")]
    Request(reqwest::Error),
    #[error("the subscription server answered {0}")]
    Status(StatusCode),
    #[error(
        "the subscription could not be downloaded ({direct}), and neither through the core's \
         proxy at {proxy} ({proxied})"
    )]
    FallbackFailed {
        proxy: ProxyAddress,
        direct: String,
        proxied: String,
    },
    #[error("the subscription is larger than {limit} bytes")]
    TooLarge { limit: usize },
    #[error("the content is not UTF-8 text")]
    NotText,
    #[error(
        "the content is a list of share links, which is not supported yet; \
         use a Clash or mihomo YAML config"
    )]
    UnsupportedFormat,
    #[error("the content is not valid YAML: {0}")]
    InvalidYaml(#[from] serde_yaml_ng::Error),
    #[error("the content is not a Clash configuration: {0}")]
    NotAConfig(&'static str),
}
