//! `--proxy`: reading the scheme, the server and an optional login; matching the browser to
//! the proxy's exit; and the relay that lets Chromium use a proxy that needs a login.

mod exit;
mod local;
mod owner;
mod pipe;
mod reach;
mod relay;
mod traffic;
mod tunnel;

use std::borrow::Cow;
use std::fmt;
use std::net::Ipv6Addr;
use std::time::Duration;

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use ureq::config::AutoHeaderValue;
use ureq::{Agent, Proxy};

pub(crate) use exit::{Lookup, locale, timezone};
pub(crate) use local::Local;
#[cfg(test)]
pub(crate) use pipe::pipe;
pub(crate) use relay::{Relay, run as relay};
#[cfg(test)]
pub(crate) use relay::{read_target, serve};
pub use traffic::Bytes;
#[cfg(test)]
pub(crate) use traffic::Traffic;
#[cfg(test)]
pub(crate) use tunnel::read_array;

/// How stophium talks to the upstream proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Scheme {
    /// HTTP CONNECT, with `Proxy-Authorization: Basic` for a login.
    Http,
    /// SOCKS5, with RFC 1929 user name and password for a login. The proxy resolves names.
    Socks5,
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

impl Upstream {
    /// Reads `http://user:pass@host:port` or `socks5://user:pass@host:port`. The login is
    /// optional and percent-decoded; an address without a scheme is HTTP. Errors never
    /// repeat the address, so a password cannot leak into a log.
    pub(crate) fn parse(address: &str) -> Result<Self, String> {
        let invalid = |why: &str| {
            format!(
                "--proxy: {why}; use http://[user:password@]host:port or \
                 socks5://[user:password@]host:port"
            )
        };
        let (scheme, rest) = address.split_once("://").unwrap_or(("http", address));
        let (scheme, default_port) = match scheme.to_ascii_lowercase().as_str() {
            "http" => (Scheme::Http, 80),
            "socks5" | "socks5h" => (Scheme::Socks5, 1080),
            other => return Err(invalid(&format!("`{other}` proxies are not supported"))),
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (login, server) = rest
            .rsplit_once('@')
            .map_or((None, rest), |(l, s)| (Some(l), s));
        let login = login.map(parse_login).transpose().map_err(invalid)?;
        let (host, port) = host_and_port(server, default_port)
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
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Socks5 => "socks5",
        };
        format!("{scheme}://{}", authority(&self.host, self.port))
    }

    /// The same proxy for stophium's own requests, letting the proxy resolve names.
    pub(crate) fn client(&self) -> Result<Proxy, String> {
        let protocol = match self.scheme {
            Scheme::Http => ureq::ProxyProtocol::Http,
            Scheme::Socks5 => ureq::ProxyProtocol::Socks5h,
        };
        let bracketed = authority(&self.host, self.port);
        let host = bracketed
            .rsplit_once(':')
            .map_or(bracketed.as_str(), |(host, _)| host);
        let mut builder = Proxy::builder(protocol).host(host).port(self.port);
        if let Some(login) = &self.login {
            builder = builder.username(&login.user).password(&login.password);
        }
        let builder = builder.resolve_target(false).build();
        builder.map_err(|error| format!("--proxy: {error}"))
    }
}

/// An agent that sends only what each request needs: no `User-Agent`, `Accept` or
/// `Accept-Encoding`, and no cookies. With `proxy`, every request goes through it.
pub(crate) fn agent(proxy: Option<Proxy>, timeout: Duration) -> Agent {
    Agent::config_builder()
        .proxy(proxy)
        .user_agent(AutoHeaderValue::None)
        .accept(AutoHeaderValue::None)
        .accept_encoding(AutoHeaderValue::None)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn parse_login(text: &str) -> Result<Login, &'static str> {
    let (user, password) = text.split_once(':').unwrap_or((text, ""));
    let decode = |part| {
        let decoded = percent_decode_str(part).decode_utf8().map(Cow::into_owned);
        decoded.map_err(|_| "the login is not valid percent-encoded UTF-8")
    };
    let (user, password) = (decode(user)?, decode(password)?);
    if user.is_empty() || user.len() > 255 || password.len() > 255 {
        return Err("the user name needs 1 to 255 bytes and the password up to 255");
    }
    Ok(Login { user, password })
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
        None => server
            .split_once(':')
            .map_or((server, None), |(h, p)| (h, Some(p))),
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

    #[test]
    fn a_proxy_reads_its_scheme_server_and_percent_encoded_login() {
        let http = Upstream::parse("http://cust-1_us:p%40ss%3Aword@gate.example:7000/").unwrap();
        let (user, password) = ("cust-1_us".to_owned(), "p@ss:word".to_owned());
        let login = Some(Login { user, password });
        let (host, port) = ("gate.example".to_owned(), 7000);
        assert_eq!(
            http,
            Upstream {
                scheme: Scheme::Http,
                host,
                port,
                login
            }
        );
        assert_eq!(format!("{:?}", http.login), "Some(Login(cust-1_us))");
        let socks = Upstream::parse("SOCKS5://u:p@[2001:db8::1]:1081").unwrap();
        assert_eq!(
            (socks.scheme, socks.host.as_str()),
            (Scheme::Socks5, "2001:db8::1")
        );
        for (address, server) in [
            ("http://u:p@gate.example:7000/", "http://gate.example:7000"),
            (
                "SOCKS5://u:p@[2001:db8::1]:1081",
                "socks5://[2001:db8::1]:1081",
            ),
            ("10.0.0.2", "http://10.0.0.2:80"),
            ("socks5h://h", "socks5://h:1080"),
        ] {
            assert_eq!(Upstream::parse(address).unwrap().server(), server);
        }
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
        assert!(Upstream::parse(&format!("socks5://{}:p@h:1", "u".repeat(256))).is_err());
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
        assert_eq!((proxy.host(), proxy.port()), ("[::1]", 9));
        assert!(!proxy.resolve_target());
    }
}
