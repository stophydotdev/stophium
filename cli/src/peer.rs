//! Which user opened a connection to a local listener.

use std::net::TcpStream;

/// Whether the user `user` opened `client`, a connection to a listener on 127.0.0.1.
///
/// Chromium's SOCKS5 client cannot send a login, and its `--proxy-server` has no way to carry
/// a secret or reach a Unix socket, so the check has to come from the kernel. Linux lists the
/// owner of every TCP socket in `/proc/net/tcp` and `/proc/net/tcp6`: this finds the client's
/// socket by its source port and compares its owner. A client that is not listed is refused.
/// The kernel prints each 32-bit word of an address as it sits in memory, and the v6 table
/// shows an IPv4 address as `::ffff:a.b.c.d`.
#[cfg(target_os = "linux")]
pub(crate) fn opened_by(client: &TcpStream, user: u32) -> bool {
    use std::io::{BufRead, BufReader};
    use std::net::SocketAddr::V4;

    let (Ok(V4(from)), Ok(V4(to))) = (client.peer_addr(), client.local_addr()) else {
        return false;
    };
    let word = |bytes: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(bytes));
    let mapped = [[0; 4], [0; 4], [0, 0, 0xff, 0xff]].map(word).concat();
    [("/proc/net/tcp", ""), ("/proc/net/tcp6", mapped.as_str())]
        .into_iter()
        .any(|(table, prefix)| {
            let [local, remote] = [from, to]
                .map(|end| format!("{prefix}{}:{:04X}", word(end.ip().octets()), end.port()));
            let Ok(file) = std::fs::File::open(table) else {
                return false;
            };
            let mut rows = BufReader::new(file).lines().map_while(Result::ok);
            let owner = rows.find_map(|row| {
                let mut fields = row.split_whitespace().skip(1);
                let found = fields.next() == Some(&local) && fields.next() == Some(&remote);
                found.then(|| fields.nth(4)?.parse().ok())?
            });
            owner == Some(user)
        })
}

/// Other platforms have no table of socket owners to read, so every local user can use the
/// relay while the browser runs, and through it the upstream proxy with its login.
#[cfg(not(target_os = "linux"))]
pub(crate) fn opened_by(_client: &TcpStream, _user: u32) -> bool {
    true
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};

    #[test]
    fn only_the_user_who_opened_the_connection_is_let_in_from_ipv4_and_ipv6_sockets() {
        let me = rustix::process::geteuid().as_raw();
        let v4 = Ipv4Addr::LOCALHOST;
        for client in [IpAddr::V4(v4), IpAddr::V6(v4.to_ipv6_mapped())] {
            let listener = TcpListener::bind((v4, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let _client = TcpStream::connect((client, port)).unwrap();
            let served = listener.accept().unwrap().0;
            assert!(super::opened_by(&served, me), "{client}");
            assert!(!super::opened_by(&served, me + 1), "{client}");
        }
    }
}
