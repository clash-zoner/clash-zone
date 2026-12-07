//! An isolated mihomo for end-to-end tests: temp home, private socket, free ports, and a local
//! HTTP target so delay tests and connections never leave the machine.

use std::{
    net::{SocketAddr, TcpListener as StdListener},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use mihomo_client::{Client, Endpoint, Secret};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
};

pub const SECRET: &str = "e2e-secret";

pub struct Core {
    pub home: TempDir,
    pub socket: PathBuf,
    pub mixed: u16,
    pub controller: SocketAddr,
    pub target: SocketAddr,
    binary: PathBuf,
    child: Child,
}

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .unwrap()
}

/// A tiny HTTP server: `/generate_204` answers 204 for any method (mihomo's delay test does not
/// use GET), anything else holds the connection open.
async fn serve_target() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0; 1024];
                while let Ok(read) = stream.read(&mut buffer).await {
                    match read {
                        0 => break,
                        _ => {
                            let request = String::from_utf8_lossy(&buffer[..read]);
                            match request.split_whitespace().nth(1) == Some("/generate_204") {
                                true => {
                                    let _ = stream
                                        .write_all(
                                            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n",
                                        )
                                        .await;
                                }
                                false => tokio::time::sleep(Duration::from_secs(30)).await,
                            }
                        }
                    }
                }
            });
        }
    });
    address
}

impl Core {
    /// Start a core, or `None` when `MIHOMO_BIN` is unset (outside the devshell).
    pub async fn start() -> Option<Self> {
        let Some(binary) = std::env::var_os("MIHOMO_BIN").map(PathBuf::from) else {
            eprintln!("MIHOMO_BIN is unset; skipping end-to-end test");
            return None;
        };
        let home = tempfile::tempdir().unwrap();
        let target = serve_target().await;
        let mixed = free_port();
        let controller: SocketAddr = format!("127.0.0.1:{}", free_port()).parse().unwrap();
        let socket = home.path().join("c.sock");
        std::fs::create_dir_all(home.path().join("providers")).unwrap();
        std::fs::write(
            home.path().join("providers/extra.yaml"),
            "proxies:\n  - { name: provided-a, type: direct }\n",
        )
        .unwrap();
        std::fs::write(
            home.path().join("providers/block.yaml"),
            "payload:\n  - DOMAIN-SUFFIX,ads.example\n  - DOMAIN,tracker.example\n",
        )
        .unwrap();
        std::fs::write(
            home.path().join("config.yaml"),
            config(mixed, controller, target),
        )
        .unwrap();
        let child = spawn(&binary, home.path(), &socket);
        let core = Self {
            home,
            socket,
            mixed,
            controller,
            target,
            binary,
            child,
        };
        core.wait_ready().await;
        Some(core)
    }

    pub fn client(&self) -> Client {
        Client::new(Endpoint::Unix(self.socket.clone())).unwrap()
    }

    pub fn http_client(&self, secret: &str) -> Client {
        Client::new(Endpoint::Http {
            base: format!("http://{}", self.controller).parse().unwrap(),
            secret: Some(Secret::new(secret)),
        })
        .unwrap()
    }

    pub fn delay_url(&self) -> String {
        format!("http://{}/generate_204", self.target)
    }

    /// Wait until traffic flows, not just until the controller answers: mihomo serves its API
    /// before the tunnel is running and drops connections that arrive in between.
    pub async fn wait_ready(&self) {
        let request = format!(
            "GET http://{target}/generate_204 HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n",
            target = self.target
        );
        for _ in 0..300 {
            let mut reply = Vec::new();
            let flowed = match TcpStream::connect(("127.0.0.1", self.mixed)).await {
                Ok(mut stream) => {
                    let _ = stream.write_all(request.as_bytes()).await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(500),
                        stream.read_to_end(&mut reply),
                    )
                    .await;
                    reply.starts_with(b"HTTP/1.1 204")
                }
                Err(_) => false,
            };
            match flowed {
                true => return,
                false => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        panic!("mihomo did not start passing traffic");
    }

    pub async fn stop(&mut self) {
        self.child.kill().await.unwrap();
    }

    /// Start the core again in the same home, on the same socket and ports.
    pub async fn relaunch(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        self.child = spawn(&self.binary, self.home.path(), &self.socket);
        self.wait_ready().await;
    }
}

fn spawn(binary: &PathBuf, home: &std::path::Path, socket: &std::path::Path) -> Child {
    Command::new(binary)
        .arg("-d")
        .arg(home)
        .arg("-f")
        .arg(home.join("config.yaml"))
        .arg("-ext-ctl-unix")
        .arg(socket)
        .stdout(
            std::fs::File::create(home.join("core.log"))
                .map_or_else(|_| Stdio::null(), Stdio::from),
        )
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

fn config(mixed: u16, controller: SocketAddr, target: SocketAddr) -> String {
    format!(
        "\
mixed-port: {mixed}
external-controller: {controller}
secret: {SECRET}
allow-lan: false
mode: rule
log-level: info
ipv6: false
geo-auto-update: false
# GEO updates download from the local target, never the internet.
geox-url:
  geoip: 'http://{target}/geoip.dat'
  geosite: 'http://{target}/geosite.dat'
  mmdb: 'http://{target}/country.mmdb'
  asn: 'http://{target}/asn.mmdb'
profile: {{ store-selected: false }}
proxies:
  - {{ name: direct-a, type: direct }}
  - {{ name: direct-b, type: direct }}
proxy-providers:
  extra:
    type: file
    path: ./providers/extra.yaml
    health-check: {{ enable: false, url: 'http://{target}/generate_204', interval: 3600 }}
proxy-groups:
  - {{ name: PROXY, type: select, proxies: [direct-a, direct-b, AUTO], use: [extra] }}
  - {{ name: AUTO, type: url-test, proxies: [direct-a, direct-b], url: 'http://{target}/generate_204', interval: 3600 }}
rule-providers:
  block:
    type: file
    behavior: classical
    path: ./providers/block.yaml
rules:
  - RULE-SET,block,REJECT
  - MATCH,PROXY
"
    )
}
