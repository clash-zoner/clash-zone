use std::{fmt, net::Ipv4Addr};

/// Where this machine reaches one of the core's proxy listeners: the address the system proxy,
/// the unlock and exit-IP checks and the profile-fetch fallback all connect to.
///
/// The host is the core's own, not always loopback: an attached core on another machine is
/// reached at that machine's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyAddress {
    /// A host name or an IP address, an IPv6 one without brackets.
    host: String,
    port: u16,
}

impl ProxyAddress {
    /// `host` is a host name or an IP address; brackets around an IPv6 one are dropped.
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            host: host.trim_matches(['[', ']']).to_owned(),
            port,
        }
    }

    /// A listener of a core on this machine, on `127.0.0.1`.
    pub fn loopback(port: u16) -> Self {
        Self::new(&Ipv4Addr::LOCALHOST.to_string(), port)
    }

    /// The host as it is: an IPv6 address without brackets, which is how GNOME's `host` keys and
    /// macOS's `networksetup` take it.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The host as the host part of a URL takes it: an IPv6 address in brackets.
    pub fn url_host(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://host:port`, the form an HTTP client takes a proxy in.
    pub fn http_url(&self) -> String {
        format!("http://{self}")
    }
}

/// `host:port`, with an IPv6 host in brackets.
impl fmt::Display for ProxyAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.url_host(), self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::ProxyAddress;

    #[test]
    fn an_address_is_written_the_way_a_url_and_a_desktop_take_it() {
        assert_eq!(
            [
                ProxyAddress::loopback(7890),
                ProxyAddress::new("nas.lan", 7890),
                ProxyAddress::new("[::1]", 7890),
            ]
            .map(|address| (address.http_url(), address.host().to_owned())),
            [
                ("http://127.0.0.1:7890".to_owned(), "127.0.0.1".to_owned()),
                ("http://nas.lan:7890".to_owned(), "nas.lan".to_owned()),
                ("http://[::1]:7890".to_owned(), "::1".to_owned()),
            ]
        );
    }
}
