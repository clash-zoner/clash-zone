//! One pure parse function per provider. Each turns the provider's documented JSON into an
//! [`IpInfo`], and turns the provider's own error replies into [`IpInfoError::Rejected`].

use serde::Deserialize;

use super::{IpInfo, IpInfoError};

/// A provider reports a field it does not know as `null`, absent, or an empty string.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

/// `15169` or `AS15169`.
fn asn_number(text: &str) -> Option<u32> {
    let text = text.trim();
    text.strip_prefix("AS")
        .or_else(|| text.strip_prefix("as"))
        .unwrap_or(text)
        .parse()
        .ok()
}

fn require_ip(ip: Option<String>) -> Result<String, IpInfoError> {
    non_empty(ip).ok_or(IpInfoError::MissingIp)
}

#[derive(Deserialize)]
struct IpSb {
    ip: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    region: Option<String>,
    city: Option<String>,
    asn: Option<u32>,
    asn_organization: Option<String>,
    organization: Option<String>,
    isp: Option<String>,
}

/// `https://api.ip.sb/geoip`
pub(super) fn ip_sb(body: &str) -> Result<IpInfo, IpInfoError> {
    let reply: IpSb = serde_json::from_str(body)?;
    Ok(IpInfo {
        ip: require_ip(reply.ip)?,
        country: non_empty(reply.country),
        country_code: non_empty(reply.country_code),
        region: non_empty(reply.region),
        city: non_empty(reply.city),
        asn: reply.asn,
        org: non_empty(reply.asn_organization)
            .or(non_empty(reply.organization))
            .or(non_empty(reply.isp)),
    })
}

#[derive(Deserialize)]
struct IpapiCo {
    error: Option<bool>,
    reason: Option<String>,
    ip: Option<String>,
    country_name: Option<String>,
    country_code: Option<String>,
    region: Option<String>,
    city: Option<String>,
    /// `AS15169`
    asn: Option<String>,
    org: Option<String>,
}

/// `https://ipapi.co/json`
pub(super) fn ipapi_co(body: &str) -> Result<IpInfo, IpInfoError> {
    let reply: IpapiCo = serde_json::from_str(body)?;
    match reply.error {
        Some(true) => Err(IpInfoError::Rejected(
            reply
                .reason
                .unwrap_or_else(|| "unspecified error".to_owned()),
        )),
        Some(false) | None => Ok(IpInfo {
            ip: require_ip(reply.ip)?,
            country: non_empty(reply.country_name),
            country_code: non_empty(reply.country_code),
            region: non_empty(reply.region),
            city: non_empty(reply.city),
            asn: reply.asn.as_deref().and_then(asn_number),
            org: non_empty(reply.org),
        }),
    }
}

#[derive(Deserialize)]
struct IpWhoIs {
    success: Option<bool>,
    message: Option<String>,
    ip: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    region: Option<String>,
    city: Option<String>,
    connection: Option<IpWhoIsConnection>,
}

#[derive(Deserialize)]
struct IpWhoIsConnection {
    asn: Option<u32>,
    org: Option<String>,
    isp: Option<String>,
}

/// `https://ipwho.is/`
pub(super) fn ipwho_is(body: &str) -> Result<IpInfo, IpInfoError> {
    let reply: IpWhoIs = serde_json::from_str(body)?;
    match reply.success {
        Some(false) => Err(IpInfoError::Rejected(
            reply
                .message
                .unwrap_or_else(|| "unspecified error".to_owned()),
        )),
        Some(true) | None => {
            let (asn, org) = reply.connection.map_or((None, None), |connection| {
                (
                    connection.asn,
                    non_empty(connection.org).or(non_empty(connection.isp)),
                )
            });
            Ok(IpInfo {
                ip: require_ip(reply.ip)?,
                country: non_empty(reply.country),
                country_code: non_empty(reply.country_code),
                region: non_empty(reply.region),
                city: non_empty(reply.city),
                asn,
                org,
            })
        }
    }
}

#[derive(Deserialize)]
struct IpInfoIo {
    ip: Option<String>,
    city: Option<String>,
    region: Option<String>,
    /// The two-letter code; this provider sends no country name.
    country: Option<String>,
    /// `AS15169 Google LLC`
    org: Option<String>,
}

/// `https://ipinfo.io/json`
pub(super) fn ipinfo_io(body: &str) -> Result<IpInfo, IpInfoError> {
    let reply: IpInfoIo = serde_json::from_str(body)?;
    let (asn, org) = match non_empty(reply.org) {
        None => (None, None),
        Some(text) => match text.split_once(' ') {
            Some((number, name)) => match asn_number(number) {
                Some(asn) => (Some(asn), non_empty(Some(name.to_owned()))),
                None => (None, Some(text)),
            },
            None => match asn_number(&text) {
                Some(asn) => (Some(asn), None),
                None => (None, Some(text)),
            },
        },
    };
    Ok(IpInfo {
        ip: require_ip(reply.ip)?,
        country: None,
        country_code: non_empty(reply.country),
        region: non_empty(reply.region),
        city: non_empty(reply.city),
        asn,
        org,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn parses_ip_sb() {
        let body = r#"{"organization":"Cloudflare, Inc.","longitude":139.69,"city":"Tokyo","timezone":"Asia/Tokyo","isp":"Cloudflare","offset":32400,"region":"Tokyo","asn":13335,"asn_organization":"Cloudflare, Inc.","country":"Japan","ip":"203.0.113.7","latitude":35.69,"continent_code":"AS","country_code":"JP","region_code":"13"}"#;
        let sparse = r#"{"ip":"2001:db8::1","country_code":"JP","country":"Japan","city":"","isp":"Example ISP"}"#;
        assert_eq!(
            [ip_sb(body).unwrap(), ip_sb(sparse).unwrap()],
            [
                IpInfo {
                    ip: "203.0.113.7".into(),
                    country: some("Japan"),
                    country_code: some("JP"),
                    region: some("Tokyo"),
                    city: some("Tokyo"),
                    asn: Some(13335),
                    org: some("Cloudflare, Inc."),
                },
                IpInfo {
                    ip: "2001:db8::1".into(),
                    country: some("Japan"),
                    country_code: some("JP"),
                    region: None,
                    city: None,
                    asn: None,
                    org: some("Example ISP"),
                },
            ]
        );
    }

    #[test]
    fn parses_ipapi_co() {
        let body = r#"{"ip":"203.0.113.7","network":"203.0.113.0/24","version":"IPv4","city":"Mountain View","region":"California","region_code":"CA","country":"US","country_name":"United States","country_code":"US","country_code_iso3":"USA","postal":"94035","latitude":37.386,"longitude":-122.0838,"timezone":"America/Los_Angeles","asn":"AS15169","org":"GOOGLE"}"#;
        let limited = r#"{"error":true,"reason":"RateLimited","message":"Too many requests"}"#;
        assert_eq!(
            (
                ipapi_co(body).unwrap(),
                ipapi_co(limited).unwrap_err().to_string()
            ),
            (
                IpInfo {
                    ip: "203.0.113.7".into(),
                    country: some("United States"),
                    country_code: some("US"),
                    region: some("California"),
                    city: some("Mountain View"),
                    asn: Some(15169),
                    org: some("GOOGLE"),
                },
                "the provider reported an error: RateLimited".to_owned()
            )
        );
    }

    #[test]
    fn parses_ipwho_is() {
        let body = r#"{"ip":"203.0.113.7","success":true,"type":"IPv4","continent":"Oceania","country":"Australia","country_code":"AU","region":"Queensland","region_code":"QLD","city":"South Brisbane","latitude":-27.47,"is_eu":false,"connection":{"asn":13335,"org":"Cloudflare, Inc.","isp":"Cloudflare, Inc.","domain":"cloudflare.com"},"timezone":{"id":"Australia/Brisbane"}}"#;
        let no_connection =
            r#"{"ip":"203.0.113.8","success":true,"country":"Australia","country_code":"AU"}"#;
        let failed = r#"{"ip":"203.0.113.9","success":false,"message":"Invalid IP address"}"#;
        assert_eq!(
            (
                ipwho_is(body).unwrap(),
                ipwho_is(no_connection).unwrap(),
                ipwho_is(failed).unwrap_err().to_string()
            ),
            (
                IpInfo {
                    ip: "203.0.113.7".into(),
                    country: some("Australia"),
                    country_code: some("AU"),
                    region: some("Queensland"),
                    city: some("South Brisbane"),
                    asn: Some(13335),
                    org: some("Cloudflare, Inc."),
                },
                IpInfo {
                    ip: "203.0.113.8".into(),
                    country: some("Australia"),
                    country_code: some("AU"),
                    region: None,
                    city: None,
                    asn: None,
                    org: None,
                },
                "the provider reported an error: Invalid IP address".to_owned()
            )
        );
    }

    #[test]
    fn parses_ipinfo_io() {
        let body = r#"{"ip":"203.0.113.7","hostname":"dns.example","city":"Mountain View","region":"California","country":"US","loc":"37.4056,-122.0775","org":"AS15169 Google LLC","postal":"94043","timezone":"America/Los_Angeles","readme":"https://ipinfo.io/missingauth"}"#;
        let bare_asn = r#"{"ip":"203.0.113.8","country":"DE","org":"AS64500"}"#;
        let named_only = r#"{"ip":"203.0.113.9","org":"Example Hosting"}"#;
        let bogon = r#"{"ip":"10.0.0.1","bogon":true}"#;
        assert_eq!(
            [body, bare_asn, named_only, bogon].map(|body| ipinfo_io(body).unwrap()),
            [
                IpInfo {
                    ip: "203.0.113.7".into(),
                    country: None,
                    country_code: some("US"),
                    region: some("California"),
                    city: some("Mountain View"),
                    asn: Some(15169),
                    org: some("Google LLC"),
                },
                IpInfo {
                    ip: "203.0.113.8".into(),
                    country: None,
                    country_code: some("DE"),
                    region: None,
                    city: None,
                    asn: Some(64500),
                    org: None,
                },
                IpInfo {
                    ip: "203.0.113.9".into(),
                    country: None,
                    country_code: None,
                    region: None,
                    city: None,
                    asn: None,
                    org: some("Example Hosting"),
                },
                IpInfo {
                    ip: "10.0.0.1".into(),
                    country: None,
                    country_code: None,
                    region: None,
                    city: None,
                    asn: None,
                    org: None,
                },
            ]
        );
    }

    #[test]
    fn rejects_replies_without_an_ip_or_json() {
        assert_eq!(
            [
                ip_sb("{}").unwrap_err().to_string(),
                ipapi_co(r#"{"ip":""}"#).unwrap_err().to_string(),
                ipwho_is("<html>").unwrap_err().to_string(),
                ipinfo_io(r#"{"country":"US"}"#).unwrap_err().to_string(),
            ],
            [
                "the reply has no IP address",
                "the reply has no IP address",
                "the reply is not the expected JSON: expected value at line 1 column 1",
                "the reply has no IP address",
            ]
        );
    }
}
