use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use super::ProfileError;

const ID_BYTES: usize = 16;
const MAX_ID_LEN: usize = 64;

/// A random, filesystem-safe profile id: ASCII letters and digits only.
///
/// The id names the profile's file, so parsing rejects anything else, including an id hand-edited
/// into `profiles.toml` that tries to leave the `profiles/` directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProfileId(String);

impl ProfileId {
    /// 128 random bits as 32 lowercase hex digits.
    pub fn generate() -> Result<Self, ProfileError> {
        let mut bytes = [0_u8; ID_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProfileId {
    type Error = ProfileError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        match !raw.is_empty()
            && raw.len() <= MAX_ID_LEN
            && raw.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            true => Ok(Self(raw)),
            false => Err(ProfileError::InvalidId(raw)),
        }
    }
}

impl FromStr for ProfileId {
    type Err = ProfileError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::try_from(raw.to_owned())
    }
}

impl From<ProfileId> for String {
    fn from(id: ProfileId) -> Self {
        id.0
    }
}

impl fmt::Display for ProfileId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One entry of `profiles.toml`; its YAML is `profiles/<id>.yaml`.
///
/// Tables come last so the TOML encoder never has to emit a plain value after one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    /// When the content was added or last downloaded, in unix seconds.
    pub updated_at: u64,
    /// The provider's page for this subscription, if it announced one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_page: Option<String>,
    pub source: ProfileSource,
    /// Traffic and expiry from the last download, if the provider reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<SubscriptionUsage>,
}

/// Where a profile's content comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ProfileSource {
    /// Downloaded from a subscription URL.
    Remote { url: String, update: UpdatePolicy },
    /// Created or imported by the user; only they change it.
    Local,
}

/// What a subscription is called when it is imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileName {
    /// The name the response's `content-disposition` announces, else the URL's host.
    Announced,
    /// This name, whatever the response announces, such as the one a link to install the
    /// subscription gives.
    Given(String),
}

/// When a remote profile is refreshed on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum UpdatePolicy {
    /// Every `minutes` after the last update; zero means never, like [`UpdatePolicy::Manual`].
    Every { minutes: u32 },
    /// Only when the user asks.
    Manual,
}

/// Traffic and expiry reported by a subscription's `subscription-userinfo` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SubscriptionUsage {
    /// Bytes uploaded so far.
    pub upload: u64,
    /// Bytes downloaded so far.
    pub download: u64,
    /// Bytes the plan allows; zero when the provider did not say.
    pub total: u64,
    /// Unix seconds; `None` when the subscription does not expire.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire: Option<u64>,
}

/// The whole of `profiles.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ProfileIndex {
    /// The profile the runtime config is built from. Declared before `profiles` so the TOML
    /// encoder writes it ahead of the array of tables.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<ProfileId>,
    /// In the order the user arranged them.
    pub profiles: Vec<Profile>,
}

impl ProfileIndex {
    pub fn get(&self, id: &ProfileId) -> Option<&Profile> {
        self.profiles.iter().find(|profile| &profile.id == id)
    }

    pub(super) fn get_mut(&mut self, id: &ProfileId) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|profile| &profile.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_are_valid_and_distinct() {
        let first = ProfileId::generate().unwrap();
        let second = ProfileId::generate().unwrap();
        assert_eq!(
            (
                first == second,
                first.as_str().parse::<ProfileId>().unwrap()
            ),
            (false, first.clone())
        );
    }

    #[test]
    fn ids_that_could_leave_the_profiles_dir_are_rejected() {
        let rejected: Vec<bool> = ["", "../x", "a/b", "a.b", "a b", "é", &"a".repeat(65)]
            .iter()
            .map(|raw| raw.parse::<ProfileId>().is_err())
            .collect();
        assert_eq!(rejected, vec![true; 7]);
    }

    #[test]
    fn index_round_trips_through_toml() {
        let index = ProfileIndex {
            active: Some("aaa".parse().unwrap()),
            profiles: vec![
                Profile {
                    id: "aaa".parse().unwrap(),
                    name: "Work".into(),
                    updated_at: 1_700_000_000,
                    web_page: Some("https://example.com/panel".into()),
                    source: ProfileSource::Remote {
                        url: "https://example.com/sub?token=1".into(),
                        update: UpdatePolicy::Every { minutes: 720 },
                    },
                    usage: Some(SubscriptionUsage {
                        upload: 1,
                        download: 2,
                        total: 30,
                        expire: Some(1_893_456_000),
                    }),
                },
                Profile {
                    id: "bbb".parse().unwrap(),
                    name: "Home".into(),
                    updated_at: 1_700_000_100,
                    web_page: None,
                    source: ProfileSource::Local,
                    usage: None,
                },
                Profile {
                    id: "ccc".parse().unwrap(),
                    name: "Manual".into(),
                    updated_at: 0,
                    web_page: None,
                    source: ProfileSource::Remote {
                        url: "https://example.com/other".into(),
                        update: UpdatePolicy::Manual,
                    },
                    usage: Some(SubscriptionUsage::default()),
                },
            ],
        };
        let text = toml::to_string_pretty(&index).unwrap();
        assert_eq!(toml::from_str::<ProfileIndex>(&text).unwrap(), index);
    }

    #[test]
    fn index_with_an_unsafe_id_does_not_load() {
        let text = "[[profiles]]\nid = \"../../x\"\nname = \"x\"\nupdated-at = 0\n[profiles.source]\nkind = \"local\"\n";
        assert!(toml::from_str::<ProfileIndex>(text).is_err());
    }
}
