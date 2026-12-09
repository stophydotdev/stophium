//! The local relay that lets Chromium use a proxy that needs a login.
//!
//! Chromium's `--proxy-server` takes no credentials, and no stophium process stays around to
//! answer the browser's login challenges. So a launch through a proxy with a login also
//! starts the hidden `stophium relay`. It listens on 127.0.0.1 as a SOCKS5 proxy without a
//! login, and opens each connection through the upstream with the login. It joins the
//! browser's process group, so stopping the browser stops it, and it exits once the browser
//! is gone. It drops connections from other users, where the platform can tell them apart:
//! see [`peer::opened_by`].

use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, geteuid, setpgid};

use crate::launch;
use crate::peer;
use crate::proxy::{Scheme, Upstream};
use crate::tunnel::{self, read_array};

/// How often the relay checks that its browser still runs.
const WATCH: Duration = Duration::from_millis(500);

/// A relay this process started, until [`Relay::follow`] hands it to the browser.
pub(crate) struct Relay {
    child: Option<Child>,
    output: BufReader<ChildStdout>,
    port: u16,
}

impl Relay {
    /// Starts `stophium relay` for `upstream` and waits until it listens. The upstream goes
    /// over a pipe, never the command line, so other users cannot read the login.
    pub(crate) fn start(upstream: &Upstream) -> Result<Self, String> {
        let program = std::env::current_exe().map_err(failed)?;
        let mut child = Command::new(program)
            .arg("relay")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(failed)?;
        let output = child.stdout.take().ok_or_else(|| failed("no pipe"))?;
        let mut relay = Self {
            child: Some(child),
            output: BufReader::new(output),
            port: 0,
        };
        relay.tell(&serde_json::to_string(upstream).map_err(failed)?)?;
        relay.port = relay.answer()?.parse().map_err(failed)?;
        Ok(relay)
    }

    /// Where Chromium finds the relay: SOCKS5 on 127.0.0.1, with no login.
    pub(crate) fn local(&self) -> Upstream {
        Upstream {
            scheme: Scheme::Socks5,
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: self.port,
            login: None,
        }
    }

    /// Hands the relay to the browser `pid`: it joins the browser's process group and exits
    /// once the browser is gone.
    pub(crate) fn follow(mut self, pid: u32) -> Result<(), String> {
        self.tell(&pid.to_string())?;
        let joined = self.answer()?;
        if joined != "joined" {
            return Err(failed(joined));
        }
        self.child = None;
        Ok(())
    }

    fn tell(&mut self, line: &str) -> Result<(), String> {
        let input = self
            .child
            .as_mut()
            .and_then(|child| child.stdin.as_mut())
            .ok_or_else(|| failed("no pipe"))?;
        writeln!(input, "{line}").map_err(failed)
    }

    fn answer(&mut self) -> Result<String, String> {
        let mut line = String::new();
        match self.output.read_line(&mut line) {
            Ok(read) if read > 0 => Ok(line.trim().to_owned()),
            Ok(_) => Err(failed("it stopped")),
            Err(error) => Err(failed(error)),
        }
    }
}

fn failed(error: impl std::fmt::Display) -> String {
    format!("proxy relay: {error}")
}

/// A relay not yet handed to a browser dies with the launch that failed.
impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

/// `stophium relay`: reads the upstream, prints its port, reads the browser's pid, joins
/// that process group, prints `joined`, then relays until the browser is gone.
pub(crate) fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut line = String::new();
    input.read_line(&mut line)?;
    let upstream: Upstream = serde_json::from_str(&line)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let mut output = io::stdout().lock();
    writeln!(output, "{}", listener.local_addr()?.port())?;
    output.flush()?;
    line.clear();
    input.read_line(&mut line)?;
    let browser = (line.trim().parse().ok())
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("expected the browser's pid"))?;
    setpgid(None, Some(browser))?;
    writeln!(output, "joined")?;
    output.flush()?;
    thread::spawn(move || serve(&listener, &upstream, geteuid().as_raw()));
    while launch::alive(browser) {
        thread::sleep(WATCH);
    }
    Ok(())
}

/// Accepts SOCKS5 clients without a login, each on its own thread. A client the user `user`
/// did not open is dropped without an answer.
pub(crate) fn serve(listener: &TcpListener, upstream: &Upstream, user: u32) {
    for client in listener.incoming().flatten() {
        let upstream = upstream.clone();
        thread::spawn(move || relay(client, &upstream, user));
    }
}

fn relay(mut client: TcpStream, upstream: &Upstream, user: u32) -> io::Result<()> {
    if !peer::opened_by(&client, user) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another user's connection",
        ));
    }
    let [version, count] = read_array(&mut client)?;
    let mut methods = vec![0; usize::from(count)];
    io::Read::read_exact(&mut client, &mut methods)?;
    if version != 5 || !methods.contains(&0) {
        client.write_all(&[5, 0xff])?;
        return Err(io::Error::other("not a SOCKS5 client without a login"));
    }
    client.write_all(&[5, 0])?;
    let (host, port) = read_target(&mut client)?;
    match tunnel::open(upstream, &host, port) {
        Ok(site) => {
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
            pipe(client, site)
        }
        Err(error) => {
            client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0])?;
            Err(error)
        }
    }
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
            io::Read::read_exact(client, &mut name)?;
            String::from_utf8(name).map_err(io::Error::other)?
        }
        _ => return Err(io::Error::other("unknown SOCKS5 address type")),
    };
    Ok((host, u16::from_be_bytes(read_array(client)?)))
}

/// Copies both ways until each side finishes, passing each end-of-stream along.
pub(crate) fn pipe(client: TcpStream, site: TcpStream) -> io::Result<()> {
    let (mut from_client, mut to_site) = (client.try_clone()?, site.try_clone()?);
    let upload = thread::spawn(move || {
        io::copy(&mut from_client, &mut to_site).ok();
        to_site.shutdown(Shutdown::Write).ok();
    });
    let (mut from_site, mut to_client) = (site, client);
    io::copy(&mut from_site, &mut to_client).ok();
    to_client.shutdown(Shutdown::Write).ok();
    upload.join().ok();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[cfg(target_os = "linux")]
    use rustix::process::geteuid;

    use crate::commands::{self, Context};
    #[cfg(target_os = "linux")]
    use crate::fakes::relay_for;
    use crate::fakes::{self, fake_lookup, relay};
    use crate::http;
    use crate::identity::{Identity, random_seed};
    use crate::launch::Options;
    use crate::proxy::Upstream;
    use crate::session::Store;

    fn get(through: &str, url: &str) -> Result<String, ureq::Error> {
        let proxy = Upstream::parse(through).unwrap().client().unwrap();
        http::agent(Some(proxy), Duration::from_secs(10))
            .get(url)
            .call()?
            .body_mut()
            .read_to_string()
    }

    #[test]
    fn a_client_without_a_login_reaches_the_site_through_the_logged_in_upstream() {
        let origin = fakes::Origin::start();
        for upstream in [
            fakes::Proxy::http(origin.address),
            fakes::Proxy::socks5(origin.address),
        ] {
            let local = relay(&upstream.url(fakes::USER, fakes::PASSWORD));
            let page = get(&local, "http://shop.test/").unwrap();
            assert!(page.contains("<title>"), "{page}");
            assert_eq!(upstream.targets(), ["shop.test:80"]);
            let refused = relay(&upstream.url(fakes::USER, "wrong"));
            assert!(get(&refused, "http://shop.test/").is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_connection_another_user_opened_is_dropped_before_the_upstream_is_asked() {
        let origin = fakes::Origin::start();
        let upstream = fakes::Proxy::http(origin.address);
        let login = upstream.url(fakes::USER, fakes::PASSWORD);
        let stranger = relay_for(&login, geteuid().as_raw() + 1);
        assert!(get(&stranger, "http://shop.test/").is_err());
        assert_eq!(upstream.targets(), Vec::<String>::new());
        let owner = relay(&login);
        assert!(
            get(&owner, "http://shop.test/")
                .unwrap()
                .contains("<title>")
        );
    }

    #[test]
    fn a_browser_loads_a_page_through_the_relay_with_the_exits_zone_and_language() {
        let origin = fakes::Origin::start();
        let upstream = fakes::Proxy::http(origin.address);
        let local = Upstream::parse(&relay(&upstream.url(fakes::USER, fakes::PASSWORD))).unwrap();
        let dir = std::env::temp_dir().join(format!("stophium-relay-{:016x}", random_seed()));
        let chrome = std::env::var_os("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        let mut identity = Identity {
            chrome: Some(chrome.into()),
            ..Identity::default()
        };
        fake_lookup(None)
            .match_identity(&local, &mut identity)
            .unwrap();
        let options = Options {
            identity,
            proxy: Some(local),
            ..Options::default()
        };
        let context = Context {
            store: Store::at(dir.join("sessions")),
            session: "proxy".to_owned(),
            within: None,
            tab: None,
            held: None,
            capture: Vec::new(),
            budget: std::rc::Rc::default(),
        };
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
}
