//! The local relay that lets Chromium use a proxy that needs a login.
//!
//! Chromium's `--proxy-server` takes no credentials, and no stophium process stays around to
//! answer the browser's login challenges. So a launch through a proxy with a login also
//! starts the hidden `stophium relay`. It serves a listener on 127.0.0.1 as a SOCKS5 proxy
//! without a login, and opens each connection through the upstream with the login. It runs in
//! the browser's process group, so stopping the browser stops it, and it exits once the
//! browser is gone. It drops connections from other users, where the platform can tell them
//! apart: see [`opened_by`].

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustix::process::{geteuid, getpgrp};

use super::owner::opened_by;
use super::pipe::pipe;
use super::tunnel::{self, Resolved, read_array};
use super::{Scheme, Upstream};
use crate::{browser::launch, poll};

/// A relay's listener, bound before the browser starts so the browser's command line can
/// name it, and the upstream it will open connections through.
/// How long a client may take to ask for its tunnel.
const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a tunnel may carry nothing either way before it ends. Chromium opens a new one
/// for its next request.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_mins(2);

/// The most tunnels one context's relay holds open; Chromium keeps at most 32 sockets to one
/// proxy.
const MAX_TUNNELS: u64 = 64;

pub(crate) struct Relay {
    listener: TcpListener,
    port: u16,
    upstream: Upstream,
}

impl Relay {
    /// Listens on 127.0.0.1 for the browser that will use `upstream`.
    pub(crate) fn bind(upstream: &Upstream) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let upstream = upstream.clone();
        Ok(Self {
            listener,
            port,
            upstream,
        })
    }

    /// Where Chromium finds the relay: SOCKS5 on 127.0.0.1, with no login.
    pub(crate) fn local(&self) -> Upstream {
        let host = Ipv4Addr::LOCALHOST.to_string();
        let port = self.port;
        Upstream {
            scheme: Scheme::Socks5,
            host,
            port,
            login: None,
        }
    }

    /// Starts `stophium relay` in the process group of the browser `pid`, with the listener as
    /// its standard output. The upstream goes over a pipe, never the command line, so other
    /// users cannot read the login. Connections the browser opens before the relay runs wait
    /// in the listener's queue.
    pub(crate) fn start(self, pid: u32) -> Result<(), String> {
        let mut child = Command::new(std::env::current_exe().map_err(failed)?)
            .arg("relay")
            .process_group(i32::try_from(pid).map_err(failed)?)
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(self.listener))
            .stderr(Stdio::null())
            .spawn()
            .map_err(failed)?;
        let upstream = serde_json::to_vec(&self.upstream).map_err(failed)?;
        let mut input = child.stdin.take().ok_or_else(|| failed("no pipe"))?;
        input.write_all(&upstream).map_err(failed)
    }
}

fn failed(error: impl std::fmt::Display) -> String {
    format!("proxy relay: {error}")
}

/// `stophium relay`: serves the listener it gets as its standard output, through the upstream
/// it reads from its standard input, until the browser that leads its process group is gone.
pub(crate) fn run() -> io::Result<()> {
    let listener = TcpListener::from(io::stdout().as_fd().try_clone_to_owned()?);
    listener.local_addr()?;
    let upstream: Upstream = serde_json::from_reader(io::stdin().lock())?;
    thread::spawn(move || serve(&listener, &upstream, geteuid().as_raw()));
    let browser = getpgrp();
    poll::exit(browser, None, Duration::from_millis(500), || {
        !launch::alive(browser)
    });
    Ok(())
}

/// Accepts SOCKS5 clients without a login, each on its own thread. A client the user `user`
/// did not open is dropped without an answer.
pub(crate) fn serve(listener: &TcpListener, upstream: &Upstream, user: u32) {
    let upstream = Arc::new(Resolved::new(upstream.clone()));
    for client in listener.incoming().flatten() {
        hand_off(client, &upstream, user);
    }
}

/// One tunnel's place among the [`MAX_TUNNELS`], given back when it drops.
struct Place(Arc<Resolved>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.traffic.release();
    }
}

/// Relays `client` on a thread of its own, unless [`MAX_TUNNELS`] are open already or no
/// thread can start; the client is then dropped, which closes it.
pub(super) fn hand_off(client: TcpStream, upstream: &Arc<Resolved>, user: u32) {
    if !upstream.traffic.claim(MAX_TUNNELS) {
        return;
    }
    let place = Place(Arc::clone(upstream));
    let relaying = thread::Builder::new().spawn(move || relay(client, &place.0, user));
    drop(relaying);
}

fn relay(mut client: TcpStream, upstream: &Resolved, user: u32) -> io::Result<()> {
    if !opened_by(&client, user) {
        let other = "another user's connection";
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, other));
    }
    client.set_nodelay(true)?;
    client.set_read_timeout(Some(NEGOTIATION_TIMEOUT))?;
    client.set_write_timeout(Some(NEGOTIATION_TIMEOUT))?;
    let [version, count] = read_array(&mut client)?;
    let mut methods = vec![0; usize::from(count)];
    client.read_exact(&mut methods)?;
    if version != 5 || !methods.contains(&0) {
        client.write_all(&[5, 0xff])?;
        return Err(io::Error::other("not a SOCKS5 client without a login"));
    }
    client.write_all(&[5, 0])?;
    let (host, port) = read_target(&mut client)?;
    let site = tunnel::open(upstream, &host, port);
    client.write_all(&[5, u8::from(site.is_err()), 0, 1, 0, 0, 0, 0, 0, 0])?;
    let (site, early) = site?;
    client.write_all(&early)?;
    let _held = upstream.tunnels.hold(&client, &site)?;
    for socket in [&client, &site] {
        socket.set_read_timeout(Some(IDLE_TIMEOUT))?;
        socket.set_write_timeout(Some(IDLE_TIMEOUT))?;
    }
    pipe(&client, &site, &upstream.traffic)
}

/// Reads an RFC 1928 CONNECT request and returns its host and port.
pub(crate) fn read_target(client: &mut TcpStream) -> io::Result<(String, u16)> {
    let [_, command, _, kind] = read_array(client)?;
    if command != 1 {
        client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0])?;
        return Err(io::Error::other("only CONNECT is relayed"));
    }
    let host = match kind {
        1 => Ipv4Addr::from(read_array::<4>(client)?).to_string(),
        4 => Ipv6Addr::from(read_array::<16>(client)?).to_string(),
        3 => {
            let mut name = vec![0; usize::from(u8::from_be_bytes(read_array(client)?))];
            client.read_exact(&mut name)?;
            String::from_utf8(name).map_err(io::Error::other)?
        }
        _ => return Err(io::Error::other("unknown SOCKS5 address type")),
    };
    Ok((host, u16::from_be_bytes(read_array(client)?)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::browser::launch::Options;
    use crate::cli::commands::{self, Context};
    use crate::cli::session::Store;
    use crate::fakes::{Origin, PASSWORD, Proxy, USER, fake_lookup, relay};
    use crate::net::proxy::Upstream;

    fn get(through: &str) -> Result<String, ureq::Error> {
        let proxy = Upstream::parse(through).unwrap().client().unwrap();
        let agent = crate::net::proxy::agent(Some(proxy), Duration::from_secs(10));
        agent
            .get("http://shop.test/")
            .call()?
            .body_mut()
            .read_to_string()
    }

    #[test]
    fn a_client_without_a_login_reaches_the_site_through_the_logged_in_upstream() {
        let origin = Origin::start();
        for upstream in [Proxy::http(origin.address), Proxy::socks5(origin.address)] {
            let page = get(&relay(&upstream.url(USER, PASSWORD))).unwrap();
            assert!(page.contains("<title>"), "{page}");
            assert_eq!(upstream.targets(), ["shop.test:80"]);
            assert!(get(&relay(&upstream.url(USER, "wrong"))).is_err());
        }
    }

    #[test]
    fn a_browser_loads_a_page_through_the_relay_with_the_exits_zone_and_language() {
        let origin = Origin::start();
        let upstream = Proxy::http(origin.address);
        let local = Upstream::parse(&relay(&upstream.url(USER, PASSWORD))).unwrap();
        let mut options = Options {
            proxy: Some(local.clone()),
            ..crate::cli::testing::options()
        };
        fake_lookup(None)
            .match_identity(&local, &mut options.identity)
            .unwrap();
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-relay-{seed:016x}"));
        let context = Context::new(Store::at(dir.join("sessions")), "proxy");
        let opened = commands::open(&context, "http://shop.test/", &options, Duration::ZERO);
        commands::close(&context).unwrap();
        std::fs::remove_dir_all(dir).ok();
        assert_eq!(opened.unwrap().json["title"], "Asia/Tokyo ja");
        assert!(
            upstream
                .targets()
                .iter()
                .any(|target| target == "shop.test:80")
        );
        let requests = origin.requests();
        let page = requests
            .iter()
            .find(|head| head.starts_with("GET / "))
            .unwrap();
        assert!(page.contains("\r\nAccept-Language: ja,"), "{page}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_relay_for_another_user_opens_nothing_through_the_upstream() {
        let me = rustix::process::geteuid().as_raw();
        let upstream = Proxy::http(Origin::start().address);
        let stranger = crate::fakes::relay_for(&upstream.url(USER, PASSWORD), me + 1);
        assert!(get(&stranger).is_err());
        assert_eq!(upstream.targets(), Vec::<String>::new());
    }
}
