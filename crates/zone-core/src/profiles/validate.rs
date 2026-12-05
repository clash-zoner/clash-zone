use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD_NO_PAD_INDIFFERENT, URL_SAFE_NO_PAD_INDIFFERENT},
};
use serde_yaml_ng::Value;

use super::ProfileError;

/// Accept `text` as a profile only when it is a YAML mapping with a non-empty `proxies` list or a
/// non-empty `proxy-providers` mapping.
///
/// Base64 and plain share-link lists (`ss://…`, `vmess://…`) are recognised and reported as
/// [`ProfileError::UnsupportedFormat`] instead of a generic parse failure; importing them is a
/// later phase.
pub(super) fn validate(text: &str) -> Result<(), ProfileError> {
    // A list of proxy URIs: lines of `scheme://…`, or base64 that decodes to such lines. Only
    // evaluated for content that is not a mapping, so a large valid config is never copied.
    let is_share_links = || {
        let plain = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .and_then(|line| line.split_once("://"))
            .is_some_and(|(scheme, _)| {
                !scheme.is_empty()
                    && scheme.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')
                    })
            });
        let compact: String = text.split_whitespace().collect();
        let encoded = STANDARD_NO_PAD_INDIFFERENT
            .decode(&compact)
            .or_else(|_| URL_SAFE_NO_PAD_INDIFFERENT.decode(&compact))
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .is_some_and(|decoded| decoded.contains("://"));
        plain || encoded
    };
    // `<<` merge keys are resolved, as `runtime::build` does before it reads the profile: a node
    // list a profile inherits through one is as usable as one it spells out.
    let parsed = serde_yaml_ng::from_str::<Value>(text).and_then(|mut config| {
        config.apply_merge()?;
        Ok(config)
    });
    match parsed {
        Ok(Value::Mapping(config)) => {
            let proxies = config
                .get("proxies")
                .and_then(Value::as_sequence)
                .is_some_and(|proxies| !proxies.is_empty());
            let providers = config
                .get("proxy-providers")
                .and_then(Value::as_mapping)
                .is_some_and(|providers| !providers.is_empty());
            match proxies || providers {
                true => Ok(()),
                false => Err(ProfileError::NotAConfig(
                    "it has neither `proxies` nor `proxy-providers`",
                )),
            }
        }
        _ if is_share_links() => Err(ProfileError::UnsupportedFormat),
        Err(error) => Err(error.into()),
        Ok(
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Sequence(_)
            | Value::Tagged(_),
        ) => Err(ProfileError::NotAConfig(
            "the top level is not a YAML mapping",
        )),
    }
}

#[cfg(test)]
mod tests {
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

    use super::*;

    const LINKS: &str = "ss://YWVzLTEyOC1nY206cGFzcw@1.2.3.4:443#a\nvmess://eyJ2IjoiMiJ9\n";

    fn verdict(text: &str) -> &'static str {
        match validate(text) {
            Ok(()) => "ok",
            Err(ProfileError::UnsupportedFormat) => "unsupported",
            Err(ProfileError::NotAConfig(_)) => "not a config",
            Err(ProfileError::InvalidYaml(_)) => "invalid yaml",
            Err(_) => "other",
        }
    }

    #[test]
    fn accepts_proxies_or_proxy_providers() {
        assert_eq!(
            [
                "proxies:\n  - {name: a, type: ss, server: 1.2.3.4, port: 443}\n",
                "port: 7890\nproxy-providers:\n  p:\n    type: http\n    url: https://example.com/p\n",
            ]
            .map(verdict),
            ["ok", "ok"]
        );
    }

    /// `runtime::build` resolves `<<` merge keys before it reads the profile, so a profile whose
    /// nodes come in through one has to import; merging in nothing usable still does not.
    #[test]
    fn reads_proxies_a_merge_key_brings_in() {
        assert_eq!(
            [
                "base: &base\n  proxies:\n    - {name: a, type: ss, server: 1.2.3.4, port: 443}\n<<: *base\n",
                "base: &base\n  proxy-providers:\n    p: {type: http, url: 'https://example.com/p'}\n<<: *base\n",
                "base: &base\n  rules: []\n<<: *base\n",
                "base: &base\n  proxies: []\n<<: *base\n",
                "base: &base\n  proxies: []\nproxy-providers: {}\n<<: *base\n",
            ]
            .map(verdict),
            ["ok", "ok", "not a config", "not a config", "not a config"]
        );
    }

    #[test]
    fn rejects_configs_without_usable_proxies() {
        assert_eq!(
            [
                "",
                "proxies: []\n",
                "proxies:\nproxy-providers: {}\n",
                "proxies: not-a-list\n",
                "port: 7890\nrules: []\n",
                "- a\n- b\n",
                "just words, no config",
                "<html><body>Forbidden</body></html>",
                "proxies: [unclosed\n",
            ]
            .map(verdict),
            [
                "not a config",
                "not a config",
                "not a config",
                "not a config",
                "not a config",
                "not a config",
                "not a config",
                "not a config",
                "invalid yaml",
            ]
        );
    }

    #[test]
    fn recognises_share_link_lists() {
        let wrapped = format!(
            "{}\n{}",
            &STANDARD.encode(LINKS)[..20],
            &STANDARD.encode(LINKS)[20..]
        );
        assert_eq!(
            [
                STANDARD.encode(LINKS),
                URL_SAFE_NO_PAD.encode(LINKS),
                wrapped,
                LINKS.to_owned(),
            ]
            .map(|text| verdict(&text)),
            ["unsupported"; 4]
        );
    }
}
