//! Parsers for the response headers subscription providers use to describe a profile.
//!
//! Each takes the header's value as text and returns `None` when it carries nothing usable,
//! because providers are inconsistent and a bad header must never fail an import.

use std::{borrow::Cow, collections::HashMap};

use percent_encoding::percent_decode_str;
use url::Url;

use super::SubscriptionUsage;

/// TOML integers are signed 64-bit, so larger values from a header are clamped to stay storable.
const MAX_STORABLE: u64 = i64::MAX.cast_unsigned();

/// `subscription-userinfo: upload=1; download=2; total=3; expire=4`.
///
/// Spaces are tolerated, and a missing, empty or malformed field counts as zero. The result is
/// `None` only when no field at all was usable. An `expire` of zero means the plan never expires.
/// Values may be written as integers or in a float notation such as `1.5e9`.
pub(super) fn userinfo(value: &str) -> Option<SubscriptionUsage> {
    let number = |raw: &str| {
        let raw = raw.trim();
        raw.parse::<u64>()
            .ok()
            .or_else(|| {
                raw.parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .map(|value| value as u64)
            })
            .map(|value| value.min(MAX_STORABLE))
    };
    let fields: HashMap<String, u64> = value
        .split(';')
        .filter_map(|pair| {
            let (key, raw) = pair.split_once('=')?;
            Some((key.trim().to_ascii_lowercase(), number(raw)?))
        })
        .collect();
    let field = |name: &str| fields.get(name).copied();
    ["upload", "download", "total", "expire"]
        .iter()
        .any(|name| fields.contains_key(*name))
        .then(|| SubscriptionUsage {
            upload: field("upload").unwrap_or_default(),
            download: field("download").unwrap_or_default(),
            total: field("total").unwrap_or_default(),
            expire: field("expire").filter(|expire| *expire != 0),
        })
}

/// `profile-update-interval: <hours>` as whole minutes; decimals such as `0.5` are accepted.
/// Zero, negative and unparseable values mean the provider announced nothing usable.
pub(super) fn update_minutes(value: &str) -> Option<u32> {
    let hours = value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|hours| hours.is_finite() && *hours > 0.0)?;
    let minutes = (hours * 60.0).round();
    (minutes >= 1.0).then_some(minutes.min(f64::from(u32::MAX)) as u32)
}

/// The profile name in a `content-disposition` header.
///
/// `filename*=UTF-8''<percent-encoded>` wins over `filename="…"`, which may itself be
/// percent-encoded. A trailing `.yaml` or `.yml` is dropped.
pub(super) fn filename(value: &str) -> Option<String> {
    // Split on `;` outside quotes, so `filename="a; b.yaml"` stays one parameter, and drop the
    // quotes themselves.
    let mut parts = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for ch in value.chars() {
        match (escaped, quoted, ch) {
            (true, _, _) => {
                escaped = false;
                current.push(ch);
            }
            (false, true, '\\') => escaped = true,
            (false, _, '"') => quoted = !quoted,
            (false, false, ';') => parts.push(std::mem::take(&mut current)),
            (false, _, _) => current.push(ch),
        }
    }
    parts.push(current);
    let params: Vec<(String, String)> = parts
        .iter()
        .filter_map(|part| part.split_once('='))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let param = |name: &str| {
        params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let extended = param("filename*").and_then(|raw| {
        let mut parts = raw.splitn(3, '\'');
        let (charset, _language, encoded) = (parts.next()?, parts.next()?, parts.next()?);
        charset
            .eq_ignore_ascii_case("utf-8")
            .then(|| percent_decode_str(encoded).decode_utf8().ok())?
            .map(Cow::into_owned)
    });
    let plain = param("filename").map(|raw| {
        percent_decode_str(raw)
            .decode_utf8()
            .map_or_else(|_| raw.to_owned(), Cow::into_owned)
    });
    [extended, plain]
        .into_iter()
        .flatten()
        .map(|name| {
            let name = name.trim();
            let lower = name.to_ascii_lowercase();
            let stem_len = [".yaml", ".yml"]
                .iter()
                .find_map(|extension| lower.strip_suffix(extension))
                .map_or(name.len(), str::len);
            name[..stem_len].trim().to_owned()
        })
        .find(|name| !name.is_empty())
}

/// `profile-web-page-url`, kept only when it is an http(s) link, since the app opens it.
pub(super) fn web_page(value: &str) -> Option<String> {
    let value = value.trim();
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|_| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userinfo_reads_every_field() {
        assert_eq!(
            userinfo(
                "upload=455727941; download=6174315083; total=1073741824000; expire=1671815872"
            ),
            Some(SubscriptionUsage {
                upload: 455_727_941,
                download: 6_174_315_083,
                total: 1_073_741_824_000,
                expire: Some(1_671_815_872),
            })
        );
    }

    #[test]
    fn userinfo_tolerates_spaces_case_and_missing_or_empty_fields() {
        let parsed = [
            "  Upload = 1 ;DOWNLOAD=2;  ",
            "upload=; download=2; total=; expire=",
            "upload=1;download=2;total=oops",
            "upload=1;download=2;expire=0",
        ]
        .map(userinfo);
        assert_eq!(
            parsed,
            [
                Some(SubscriptionUsage {
                    upload: 1,
                    download: 2,
                    ..SubscriptionUsage::default()
                }),
                Some(SubscriptionUsage {
                    download: 2,
                    ..SubscriptionUsage::default()
                }),
                Some(SubscriptionUsage {
                    upload: 1,
                    download: 2,
                    ..SubscriptionUsage::default()
                }),
                Some(SubscriptionUsage {
                    upload: 1,
                    download: 2,
                    ..SubscriptionUsage::default()
                }),
            ]
        );
    }

    #[test]
    fn userinfo_accepts_floats_and_clamps_to_what_toml_can_store() {
        assert_eq!(
            userinfo("upload=1.5e3; download=2048.0; total=18446744073709551615"),
            Some(SubscriptionUsage {
                upload: 1500,
                download: 2048,
                total: i64::MAX.cast_unsigned(),
                expire: None,
            })
        );
    }

    #[test]
    fn userinfo_without_a_usable_field_is_none() {
        assert_eq!(
            ["", "   ", "nonsense", "foo=1", "upload=;"].map(userinfo),
            [None; 5]
        );
    }

    #[test]
    fn update_interval_is_converted_from_hours() {
        assert_eq!(
            ["24", " 12 ", "0.5", "1.25", "0", "-3", "abc", "", "inf"].map(update_minutes),
            [
                Some(1440),
                Some(720),
                Some(30),
                Some(75),
                None,
                None,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn extended_filename_wins_over_plain() {
        assert_eq!(
            filename(
                "attachment; filename=\"fallback.yaml\"; filename*=UTF-8''%E6%B5%8B%E8%AF%95%20Sub.yaml"
            ),
            Some("测试 Sub".to_owned())
        );
    }

    #[test]
    fn plain_filenames_are_unquoted_decoded_and_stripped_of_yaml_extensions() {
        assert_eq!(
            [
                "attachment; filename=\"My Sub.YML\"",
                "attachment; filename=Plain",
                "attachment; filename=\"%E6%B5%8B%E8%AF%95.yaml\"",
                "attachment; filename=\"a; b\\\"c\"",
                "attachment; filename=\"100%.yaml\"",
                "attachment; filename=\"é.yaml\"",
            ]
            .map(filename),
            [
                Some("My Sub".to_owned()),
                Some("Plain".to_owned()),
                Some("测试".to_owned()),
                Some("a; b\"c".to_owned()),
                Some("100%".to_owned()),
                Some("é".to_owned()),
            ]
        );
    }

    #[test]
    fn unusable_content_disposition_has_no_name() {
        assert_eq!(
            [
                "attachment",
                "attachment; filename=\"\"",
                "attachment; filename=\".yaml\"",
                "attachment; filename*=ISO-8859-1''%E9.yaml",
                "attachment; filename*=UTF-8''%FF",
            ]
            .map(filename),
            [None, None, None, None, None]
        );
    }

    #[test]
    fn web_page_must_be_http() {
        assert_eq!(
            [
                " https://example.com/panel ",
                "http://example.com",
                "file:///etc/passwd",
                "javascript:alert(1)",
                "not a url",
            ]
            .map(web_page),
            [
                Some("https://example.com/panel".to_owned()),
                Some("http://example.com".to_owned()),
                None,
                None,
                None
            ]
        );
    }
}
