//! Which user opened a connection to a local listener.

use std::net::TcpStream;

/// Whether the user `user` opened `client`, a connection to a listener on 127.0.0.1.
///
/// Chromium's SOCKS5 client cannot send a login, and its `--proxy-server` has no way to carry
/// a secret or reach a Unix socket, so the check has to come from the kernel. Linux lists the
/// owner of every TCP socket in `/proc/net/tcp` and `/proc/net/tcp6`: this finds the client's
/// socket by its source port and compares its owner. A client that is not listed is refused.
#[cfg(target_os = "linux")]
pub(crate) fn opened_by(client: &TcpStream, user: u32) -> bool {
    use std::net::SocketAddr;

    let (Ok(SocketAddr::V4(from)), Ok(SocketAddr::V4(to))) =
        (client.peer_addr(), client.local_addr())
    else {
        return false;
    };
    [("/proc/net/tcp", false), ("/proc/net/tcp6", true)]
        .into_iter()
        .any(|(table, mapped)| linux::owner(table, mapped, from, to) == Some(user))
}

/// Other platforms have no table of socket owners to read, so every local user can use the
/// relay while the browser runs, and through it the upstream proxy with its login.
#[cfg(not(target_os = "linux"))]
pub(crate) fn opened_by(_client: &TcpStream, _user: u32) -> bool {
    true
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::File;
    use std::io::{BufRead, BufReader};
    use std::net::SocketAddrV4;

    /// The owner of the socket whose local end is `from` and remote end is `to`, read from a
    /// `/proc/net/tcp` style `table`. The v6 table shows an IPv4 address as `::ffff:a.b.c.d`.
    pub(super) fn owner(
        table: &str,
        mapped: bool,
        from: SocketAddrV4,
        to: SocketAddrV4,
    ) -> Option<u32> {
        let (local, remote) = (address(from, mapped), address(to, mapped));
        let rows = BufReader::new(File::open(table).ok()?).lines();
        rows.map_while(Result::ok).find_map(|row| {
            let mut fields = row.split_whitespace().skip(1);
            let found = fields.next() == Some(&local) && fields.next() == Some(&remote);
            found.then(|| fields.nth(4)?.parse().ok())?
        })
    }

    /// The kernel prints each 32-bit word of an address as it sits in memory.
    fn address(socket: SocketAddrV4, mapped: bool) -> String {
        let word = |bytes: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(bytes));
        let prefix = if mapped {
            [[0; 4], [0; 4], [0, 0, 0xff, 0xff]].map(word).concat()
        } else {
            String::new()
        };
        format!(
            "{prefix}{}:{:04X}",
            word(socket.ip().octets()),
            socket.port()
        )
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

    use rustix::process::geteuid;

    use super::opened_by;

    fn accepted_from(connect: impl FnOnce(u16) -> TcpStream) -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = connect(listener.local_addr().unwrap().port());
        (listener.accept().unwrap().0, client)
    }

    #[test]
    fn only_the_user_who_opened_the_connection_is_let_in() {
        let me = geteuid().as_raw();
        let (served, _client) =
            accepted_from(|port| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap());
        assert!(opened_by(&served, me));
        assert!(!opened_by(&served, me + 1));
    }

    #[test]
    fn a_client_on_an_ipv6_socket_is_found_too() {
        let me = geteuid().as_raw();
        let (served, _client) = accepted_from(|port| {
            let address = SocketAddr::new(Ipv4Addr::LOCALHOST.to_ipv6_mapped().into(), port);
            TcpStream::connect(address).unwrap()
        });
        assert!(opened_by(&served, me));
        assert!(!opened_by(&served, me + 1));
    }
}
