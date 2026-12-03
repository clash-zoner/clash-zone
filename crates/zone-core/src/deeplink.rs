//! Links other apps and web pages open the app with.

use url::Url;

/// What a `clash://` or `clash-zone://` link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLink {
    /// `…://install-config?url=<subscription>&name=<optional display name>`
    InstallConfig { url: String, name: Option<String> },
}

impl DeepLink {
    /// Parse a link; anything that is not a known, well-formed link is `None`.
    pub fn parse(link: &str) -> Option<Self> {
        let link = Url::parse(link).ok()?;
        match (link.scheme(), link.host_str()) {
            ("clash" | "clash-zone", Some("install-config")) => {
                let query = |key: &str| {
                    link.query_pairs()
                        .find(|(name, _)| name == key)
                        .map(|(_, value)| value.into_owned())
                        .filter(|value| !value.is_empty())
                };
                let url = query("url").filter(|url| {
                    Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
                })?;
                Some(Self::InstallConfig {
                    url,
                    name: query("name"),
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DeepLink;

    #[test]
    fn install_config_links() {
        assert_eq!(
            [
                "clash://install-config?url=https%3A%2F%2Fsub.example%2Fa%3Ftoken%3D1&name=Home",
                "clash-zone://install-config?url=http://sub.example/b",
                "clash://install-config?url=file:///etc/passwd",
                "clash://install-config",
                "https://install-config?url=https://sub.example/c",
                "not a link",
            ]
            .map(DeepLink::parse),
            [
                Some(DeepLink::InstallConfig {
                    url: "https://sub.example/a?token=1".into(),
                    name: Some("Home".into()),
                }),
                Some(DeepLink::InstallConfig {
                    url: "http://sub.example/b".into(),
                    name: None,
                }),
                None,
                None,
                None,
                None,
            ]
        );
    }
}
