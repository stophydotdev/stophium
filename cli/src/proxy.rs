//! Reading `--proxy`: the scheme, the server and an optional login.

use std::fmt;
use std::net::Ipv6Addr;

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

/// How stophium talks to the upstream proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Scheme {
    /// HTTP CONNECT, with `Proxy-Authorization: Basic` for a login.
    Http,
    /// SOCKS5, with RFC 1929 user name and password for a login. The proxy resolves names.
    Socks5,
}

impl Scheme {
    fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Socks5 => "socks5",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Socks5 => 1080,
        }
    }
}

/// A user name and password for the upstream. SOCKS5 limits each to 255 bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Login {
    pub(crate) user: String,
    pub(crate) password: String,
}

/// Keeps the password out of logs and panics.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Login({})", self.user)
    }
}

/// A checked `--proxy` address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Upstream {
    pub(crate) scheme: Scheme,
    /// A name or an IP address. An IPv6 address has no brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) login: Option<Login>,
}

const FORMS: &str = "use http://[user:password@]host:port or socks5://[user:password@]host:port";

impl Upstream {
    /// Reads `http://user:pass@host:port` or `socks5://user:pass@host:port`. The login is
    /// optional and percent-decoded; an address without a scheme is HTTP. Errors never
    /// repeat the address, so a password cannot leak into a log.
    pub(crate) fn parse(address: &str) -> Result<Self, String> {
        let invalid = |why: &str| format!("--proxy: {why}; {FORMS}");
        let (scheme, rest) = address.split_once("://").unwrap_or(("http", address));
        let scheme = match scheme.to_ascii_lowercase().as_str() {
            "http" => Scheme::Http,
            "socks5" | "socks5h" => Scheme::Socks5,
            other => return Err(invalid(&format!("`{other}` proxies are not supported"))),
        };
        let server_part = rest.strip_suffix('/').unwrap_or(rest);
        let (login, server) = match server_part.rsplit_once('@') {
            Some((login, server)) => (
                Some(Login::parse(login).map_err(|why| invalid(&why))?),
                server,
            ),
            None => (None, server_part),
        };
        let (host, port) = host_and_port(server, scheme.default_port())
            .ok_or_else(|| invalid("expected host:port after the login"))?;
        Ok(Self {
            scheme,
            host,
            port,
            login,
        })
    }

    /// The address for Chromium's `--proxy-server`, which takes no login.
    pub(crate) fn server(&self) -> String {
        format!(
            "{}://{}",
            self.scheme.name(),
            authority(&self.host, self.port)
        )
    }

    /// The same proxy for stophium's own requests, letting the proxy resolve names.
    pub(crate) fn client(&self) -> Result<ureq::Proxy, String> {
        let protocol = match self.scheme {
            Scheme::Http => ureq::ProxyProtocol::Http,
            Scheme::Socks5 => ureq::ProxyProtocol::Socks5h,
        };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut builder = ureq::Proxy::builder(protocol)
            .host(&host)
            .port(self.port)
            .resolve_target(false);
        if let Some(login) = &self.login {
            builder = builder.username(&login.user).password(&login.password);
        }
        builder.build().map_err(|error| format!("--proxy: {error}"))
    }
}

impl Login {
    fn parse(text: &str) -> Result<Self, String> {
        let (user, password) = text.split_once(':').unwrap_or((text, ""));
        let decode = |part: &str| {
            percent_decode_str(part)
                .decode_utf8()
                .map(std::borrow::Cow::into_owned)
                .map_err(|_| "the login is not valid percent-encoded UTF-8".to_owned())
        };
        let login = Self {
            user: decode(user)?,
            password: decode(password)?,
        };
        if login.user.is_empty() || login.user.len() > 255 || login.password.len() > 255 {
            return Err("the user name needs 1 to 255 bytes and the password up to 255".to_owned());
        }
        Ok(login)
    }
}

/// `host:port`, with brackets around an IPv6 address.
pub(crate) fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn host_and_port(server: &str, default_port: u16) -> Option<(String, u16)> {
    let (host, port) = match server.strip_prefix('[') {
        Some(bracketed) => {
            let (host, after) = bracketed.split_once(']')?;
            host.parse::<Ipv6Addr>().ok()?;
            (host, after.strip_prefix(':'))
        }
        None => match server.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (server, None),
        },
    };
    let port = match port {
        Some(port) => port.parse().ok().filter(|port| *port != 0)?,
        None => default_port,
    };
    let named = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    (!host.is_empty() && named).then(|| (host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::{Login, Scheme, Upstream};

    fn login(user: &str, password: &str) -> Login {
        Login {
            user: user.to_owned(),
            password: password.to_owned(),
        }
    }

    #[test]
    fn a_proxy_reads_its_scheme_server_and_percent_encoded_login() {
        let http = Upstream::parse("http://cust-1_us:p%40ss%3Aword@gate.example:7000/").unwrap();
        assert_eq!(
            http,
            Upstream {
                scheme: Scheme::Http,
                host: "gate.example".to_owned(),
                port: 7000,
                login: Some(login("cust-1_us", "p@ss:word")),
            }
        );
        assert_eq!(http.server(), "http://gate.example:7000");
        let socks = Upstream::parse("SOCKS5://u:p@[2001:db8::1]:1081").unwrap();
        assert_eq!(socks.scheme, Scheme::Socks5);
        assert_eq!(socks.host, "2001:db8::1");
        assert_eq!(socks.server(), "socks5://[2001:db8::1]:1081");
        assert_eq!(
            Upstream::parse("10.0.0.2").unwrap().server(),
            "http://10.0.0.2:80"
        );
        assert_eq!(
            Upstream::parse("socks5h://h").unwrap().server(),
            "socks5://h:1080"
        );
        assert_eq!(format!("{:?}", http.login), "Some(Login(cust-1_us))");
    }

    #[test]
    fn a_bad_proxy_is_refused_without_echoing_the_password() {
        for address in [
            "ftp://h:21",
            "https://u:secret@h:443",
            "http://u:secret@h:0",
            "http://u:secret@h:x",
            "http://:secret@h:1",
            "http://u:secret@",
            "http://u:secret@h/path",
            "socks5://u:secret@[::1",
        ] {
            let error = Upstream::parse(address).unwrap_err();
            assert!(!error.contains("secret"), "{address}: {error}");
        }
        let long = format!("socks5://{}:p@h:1", "u".repeat(256));
        assert!(Upstream::parse(&long).is_err());
    }

    #[test]
    fn the_client_proxy_keeps_the_login_and_lets_the_proxy_resolve_names() {
        let proxy = Upstream::parse("socks5://u:p%20w@[::1]:9")
            .unwrap()
            .client()
            .unwrap();
        assert_eq!(proxy.protocol(), ureq::ProxyProtocol::Socks5h);
        assert_eq!(
            (proxy.username(), proxy.password()),
            (Some("u"), Some("p w"))
        );
        assert_eq!(proxy.port(), 9);
        assert!(!proxy.resolve_target());
    }
}
