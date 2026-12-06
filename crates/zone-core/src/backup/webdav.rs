use std::time::{Duration, SystemTime};

use percent_encoding::percent_decode_str;
use reqwest::{Client, Method, RequestBuilder, StatusCode, header::CONTENT_TYPE};
use serde::{Deserialize, de::IgnoredAny};
use url::Url;

use super::BackupError;
use crate::settings::WebDavSettings;

const USER_AGENT: &str = concat!("clash-zone/", env!("CARGO_PKG_VERSION"));

/// Asks for just the properties a listing shows.
const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getlastmodified/></prop></propfind>"#;

/// One archive stored on the WebDAV server. Properties the server did not report are `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBackup {
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

/// A client for one WebDAV collection that holds backup archives.
///
/// Archive names are single path segments directly inside the collection. The collection is
/// created on the first upload if it does not exist.
pub struct WebDavClient {
    http: Client,
    collection: Url,
    username: String,
    password: String,
}

impl WebDavClient {
    pub fn new(settings: &WebDavSettings) -> Result<Self, BackupError> {
        let mut collection = Url::parse(&settings.url)?;
        collection
            .path_segments_mut()
            .map_err(|()| url::ParseError::RelativeUrlWithoutBase)?
            .pop_if_empty()
            .push("");
        Ok(Self {
            http: Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
                .build()?,
            collection,
            username: settings.username.clone(),
            password: settings.password.clone(),
        })
    }

    /// Store `bytes` as `name`, replacing an existing archive of that name.
    ///
    /// A server that answers 404 or 409 has no collection yet, so it is created with `MKCOL` and
    /// the upload is retried once.
    #[tracing::instrument(skip(self, bytes), fields(len = bytes.len()), err)]
    pub async fn upload(&self, name: &str, bytes: &[u8]) -> Result<(), BackupError> {
        const STORED: [u16; 3] = [200, 201, 204];
        let url = self.item_url(name)?;
        let put = || {
            self.authorized(Method::PUT, url.clone())
                .body(bytes.to_vec())
        };
        let first = put().send().await?.status();
        match first.as_u16() {
            404 | 409 => {
                let created = self
                    .authorized(dav_method("MKCOL")?, self.collection.clone())
                    .send()
                    .await?;
                // 405 means the collection already exists.
                accept("MKCOL", created.status(), &[201, 405])?;
                accept("PUT", put().send().await?.status(), &STORED)
            }
            _ => accept("PUT", first, &STORED),
        }
    }

    /// The archives in the collection, sorted by name. A collection that does not exist yet is empty.
    #[tracing::instrument(skip(self), err)]
    pub async fn list(&self) -> Result<Vec<RemoteBackup>, BackupError> {
        let response = self
            .authorized(dav_method("PROPFIND")?, self.collection.clone())
            .header("Depth", "1")
            .header(CONTENT_TYPE, "application/xml")
            .body(PROPFIND_BODY)
            .send()
            .await?;
        match response.status().as_u16() {
            207 => parse_listing(&response.text().await?),
            404 => Ok(Vec::new()),
            _ => Err(BackupError::Status {
                method: "PROPFIND",
                status: response.status(),
            }),
        }
    }

    #[tracing::instrument(skip(self), err)]
    pub async fn download(&self, name: &str) -> Result<Vec<u8>, BackupError> {
        let response = self
            .authorized(Method::GET, self.item_url(name)?)
            .send()
            .await?;
        accept("GET", response.status(), &[200])?;
        Ok(response.bytes().await?.to_vec())
    }

    #[tracing::instrument(skip(self), err)]
    pub async fn delete(&self, name: &str) -> Result<(), BackupError> {
        let response = self
            .authorized(Method::DELETE, self.item_url(name)?)
            .send()
            .await?;
        accept("DELETE", response.status(), &[200, 204])
    }

    fn authorized(&self, method: Method, url: Url) -> RequestBuilder {
        self.http
            .request(method, url)
            .basic_auth(&self.username, Some(&self.password))
    }

    /// The URL of the archive `name` in the collection.
    fn item_url(&self, name: &str) -> Result<Url, BackupError> {
        match name {
            "" | "." | ".." => return Err(BackupError::InvalidName(name.to_owned())),
            _ if name.contains(['/', '\\']) => {
                return Err(BackupError::InvalidName(name.to_owned()));
            }
            _ => {}
        }
        let mut url = self.collection.clone();
        url.path_segments_mut()
            .map_err(|()| url::ParseError::RelativeUrlWithoutBase)?
            .pop_if_empty()
            .push(name);
        Ok(url)
    }
}

fn dav_method(name: &str) -> Result<Method, BackupError> {
    Method::from_bytes(name.as_bytes()).map_err(|_| BackupError::Method(name.to_owned()))
}

fn accept(method: &'static str, status: StatusCode, accepted: &[u16]) -> Result<(), BackupError> {
    match accepted.contains(&status.as_u16()) {
        true => Ok(()),
        false => Err(BackupError::Status { method, status }),
    }
}

#[derive(Deserialize)]
struct Multistatus {
    #[serde(default, rename = "response")]
    responses: Vec<DavResponse>,
}

#[derive(Deserialize)]
struct DavResponse {
    href: String,
    #[serde(default, rename = "propstat")]
    propstats: Vec<PropStat>,
}

#[derive(Default, Deserialize)]
struct PropStat {
    #[serde(default)]
    prop: Prop,
}

#[derive(Default, Deserialize)]
struct Prop {
    getcontentlength: Option<String>,
    getlastmodified: Option<String>,
    resourcetype: Option<ResourceType>,
}

#[derive(Default, Deserialize)]
struct ResourceType {
    collection: Option<IgnoredAny>,
}

/// Turn a `207 Multi-Status` body into the archives it lists, sorted by name.
///
/// Collections, including the listed one, are skipped, and so is every file that is not a `.zip`:
/// the scheduler takes the newest file listed for the last backup, and Settings offers each one
/// to restore. XML namespace prefixes do not matter, and
/// a property a server reports in a failed `propstat` counts as not reported.
fn parse_listing(xml: &str) -> Result<Vec<RemoteBackup>, BackupError> {
    let multistatus: Multistatus = quick_xml::de::from_str(xml)?;
    let mut backups: Vec<RemoteBackup> = multistatus
        .responses
        .into_iter()
        .filter_map(|response| {
            let is_collection = response.propstats.iter().any(|stat| {
                stat.prop
                    .resourcetype
                    .as_ref()
                    .is_some_and(|kind| kind.collection.is_some())
            });
            let path = Url::parse("http://dav.invalid/")
                .and_then(|base| base.join(response.href.trim()))
                .ok()?
                .path()
                .to_owned();
            let name = match (is_collection, path.ends_with('/')) {
                (false, false) => path.rsplit('/').next().map(percent_decode_str)?,
                (true, _) | (_, true) => return None,
            };
            // A zip archive is the one kind a restore reads; the collection may hold other files.
            let name = Some(name.decode_utf8().ok()?.into_owned()).filter(|name| {
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
            })?;
            Some(RemoteBackup {
                name,
                size: response.propstats.iter().find_map(|stat| {
                    stat.prop
                        .getcontentlength
                        .as_deref()
                        .and_then(|length| length.trim().parse().ok())
                }),
                modified: response.propstats.iter().find_map(|stat| {
                    stat.prop
                        .getlastmodified
                        .as_deref()
                        .and_then(|date| httpdate::parse_http_date(date.trim()).ok())
                }),
            })
        })
        .collect();
    backups.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(backups)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::Mutex,
        time::{Duration, UNIX_EPOCH},
    };

    use super::*;
    use crate::fake_http::{FakeRequest, FakeResponse, FakeServer};

    /// Mon, 12 Jan 2026 09:25:56 GMT
    const MODIFIED: &str = "Mon, 12 Jan 2026 09:25:56 GMT";
    fn modified() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_768_209_956)
    }

    #[test]
    fn parses_a_prefixed_listing_with_failed_propstats() {
        let xml = format!(
            r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns">
  <d:response>
    <d:href>/remote.php/dav/files/me/clash-zone/</d:href>
    <d:propstat><d:prop><d:getlastmodified>{MODIFIED}</d:getlastmodified><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
    <d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
  </d:response>
  <d:response>
    <d:href>https://cloud.example.com/remote.php/dav/files/me/clash-zone/b%20two.zip</d:href>
    <d:propstat><d:prop><d:getlastmodified>{MODIFIED}</d:getlastmodified><d:getcontentlength>2048</d:getcontentlength><d:resourcetype/><d:getetag>"abc"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/files/me/clash-zone/a.zip</d:href>
    <d:propstat><d:prop><d:getcontentlength>12</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
  <d:response>
    <d:href>/remote.php/dav/files/me/clash-zone/old/</d:href>
    <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
</d:multistatus>"#
        );
        assert_eq!(
            parse_listing(&xml).unwrap(),
            vec![
                RemoteBackup {
                    name: "a.zip".into(),
                    size: Some(12),
                    modified: None,
                },
                RemoteBackup {
                    name: "b two.zip".into(),
                    size: Some(2048),
                    modified: Some(modified()),
                },
            ]
        );
    }

    #[test]
    fn parses_an_unprefixed_default_namespace_listing() {
        let xml = r#"<multistatus xmlns="DAV:"><response><href>/dav/x.zip</href><propstat><prop><getcontentlength>7</getcontentlength></prop></propstat></response></multistatus>"#;
        assert_eq!(
            parse_listing(xml).unwrap(),
            vec![RemoteBackup {
                name: "x.zip".into(),
                size: Some(7),
                modified: None,
            }]
        );
    }

    /// A collection shared with other files: only zip archives, the one kind a restore reads, are
    /// backups, so a note edited every day neither postpones a scheduled backup nor shows as one.
    #[test]
    fn only_zip_archives_in_the_collection_are_backups() {
        let entry = |name: &str| {
            format!(
                "<response><href>/dav/{name}</href><propstat><prop>\
                 <getlastmodified>Sun, 06 Dec 2026 08:00:00 GMT</getlastmodified>\
                 </prop></propstat></response>"
            )
        };
        let xml = format!(
            r#"<multistatus xmlns="DAV:">{}</multistatus>"#,
            [
                "notes.txt",
                "clash-zone-1.zip",
                "photos.tar",
                "OLD.ZIP",
                "zip"
            ]
            .map(entry)
            .concat()
        );
        assert_eq!(
            parse_listing(&xml)
                .unwrap()
                .into_iter()
                .map(|backup| backup.name)
                .collect::<Vec<_>>(),
            ["OLD.ZIP", "clash-zone-1.zip"]
        );
    }

    /// A WebDAV server in memory: one collection at `/dav/clash-zone/`, created by `MKCOL`.
    #[derive(Default)]
    struct DavState {
        collection_exists: bool,
        files: BTreeMap<String, Vec<u8>>,
    }

    const COLLECTION: &str = "/dav/clash-zone/";

    fn dav_handler(state: Mutex<DavState>) -> impl Fn(&FakeRequest) -> FakeResponse + Send + Sync {
        move |request| {
            // base64("me:hunter2")
            if request.header("authorization") != Some("Basic bWU6aHVudGVyMg==") {
                return FakeResponse::new(401, "");
            }
            let mut state = state.lock().unwrap();
            let path = request.target.as_str();
            match (request.method.as_str(), path) {
                ("MKCOL", COLLECTION) => {
                    match std::mem::replace(&mut state.collection_exists, true) {
                        true => FakeResponse::new(405, ""),
                        false => FakeResponse::new(201, ""),
                    }
                }
                ("PROPFIND", COLLECTION) => match state.collection_exists {
                    false => FakeResponse::new(404, ""),
                    true => {
                        let items: String = state
                            .files
                            .iter()
                            .map(|(path, body)| {
                                format!(
                                    "<D:response><D:href>{path}</D:href><D:propstat><D:prop><D:getcontentlength>{}</D:getcontentlength><D:getlastmodified>{MODIFIED}</D:getlastmodified><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
                                    body.len()
                                )
                            })
                            .collect();
                        FakeResponse::new(
                            207,
                            format!(
                                "<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>{COLLECTION}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>{items}</D:multistatus>"
                            ),
                        )
                    }
                },
                ("PUT", file) if file.starts_with(COLLECTION) => match state.collection_exists {
                    false => FakeResponse::new(409, ""),
                    true => {
                        state.files.insert(file.to_owned(), request.body.clone());
                        FakeResponse::new(201, "")
                    }
                },
                ("GET", file) => match state.files.get(file) {
                    Some(body) => FakeResponse::new(200, body.clone()),
                    None => FakeResponse::new(404, ""),
                },
                ("DELETE", file) => match state.files.remove(file) {
                    Some(_) => FakeResponse::new(204, ""),
                    None => FakeResponse::new(404, ""),
                },
                _ => FakeResponse::new(405, ""),
            }
        }
    }

    fn settings(server: &FakeServer, password: &str) -> WebDavSettings {
        WebDavSettings {
            url: server.url("/dav/clash-zone"),
            username: "me".into(),
            password: password.into(),
        }
    }

    #[tokio::test]
    async fn round_trips_archives_against_a_fake_server() {
        let server = FakeServer::start(dav_handler(Mutex::default())).await;
        let client = WebDavClient::new(&settings(&server, "hunter2")).unwrap();

        let before = client.list().await.unwrap();
        client.upload("b two.zip", b"second").await.unwrap();
        client.upload("a.zip", b"first!").await.unwrap();
        let listed = client.list().await.unwrap();
        let downloaded = client.download("b two.zip").await.unwrap();
        client.delete("b two.zip").await.unwrap();
        let after_delete = client.list().await.unwrap();

        assert_eq!(
            (before, listed, downloaded, after_delete),
            (
                vec![],
                vec![
                    RemoteBackup {
                        name: "a.zip".into(),
                        size: Some(6),
                        modified: Some(modified()),
                    },
                    RemoteBackup {
                        name: "b two.zip".into(),
                        size: Some(6),
                        modified: Some(modified()),
                    },
                ],
                b"second".to_vec(),
                vec![RemoteBackup {
                    name: "a.zip".into(),
                    size: Some(6),
                    modified: Some(modified()),
                }],
            )
        );
        let traffic: Vec<(String, String, Option<String>)> = server
            .requests()
            .into_iter()
            .map(|request| {
                (
                    request.method,
                    request.target,
                    request
                        .headers
                        .into_iter()
                        .find(|(name, _)| name == "depth")
                        .map(|(_, depth)| depth),
                )
            })
            .collect();
        let item = |name: &str| format!("{COLLECTION}{name}");
        let dav = |method: &str, target: &str, depth: Option<&str>| {
            (
                method.to_owned(),
                target.to_owned(),
                depth.map(str::to_owned),
            )
        };
        assert_eq!(
            traffic,
            vec![
                dav("PROPFIND", COLLECTION, Some("1")),
                dav("PUT", &item("b%20two.zip"), None),
                dav("MKCOL", COLLECTION, None),
                dav("PUT", &item("b%20two.zip"), None),
                dav("PUT", &item("a.zip"), None),
                dav("PROPFIND", COLLECTION, Some("1")),
                dav("GET", &item("b%20two.zip"), None),
                dav("DELETE", &item("b%20two.zip"), None),
                dav("PROPFIND", COLLECTION, Some("1")),
            ]
        );
    }

    #[tokio::test]
    async fn reports_rejected_credentials_and_unusable_names() {
        let server = FakeServer::start(dav_handler(Mutex::default())).await;
        let client = WebDavClient::new(&settings(&server, "wrong")).unwrap();
        let errors = [
            client.list().await.unwrap_err().to_string(),
            client.upload("a.zip", b"x").await.unwrap_err().to_string(),
            client.download("../a.zip").await.unwrap_err().to_string(),
            client.delete("").await.unwrap_err().to_string(),
        ];
        assert_eq!(
            errors,
            [
                "WebDAV PROPFIND answered HTTP 401 Unauthorized",
                "WebDAV PUT answered HTTP 401 Unauthorized",
                "`../a.zip` is not a usable backup name",
                "`` is not a usable backup name",
            ]
        );
    }
}
