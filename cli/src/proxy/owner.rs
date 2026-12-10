//! Who opened a connection to the relay. Chromium's SOCKS5 client cannot send a login, and its
//! `--proxy-server` has no way to carry a secret or reach a Unix socket, so the answer has to
//! come from the kernel: the owner of the client's end of the connection.

use std::io;
use std::net::SocketAddr::V4;
use std::net::{SocketAddrV4, TcpStream};

/// Whether the user `user` opened `client`, a connection to a listener on 127.0.0.1.
///
/// Linux looks the client's socket up by its two addresses through `sock_diag` netlink, as
/// `ss` does: one lookup, however many sockets the machine has. Where netlink cannot be used,
/// it reads `/proc/net/tcp` and `/proc/net/tcp6`, one row per socket on the machine. A client
/// that is not found is refused.
#[cfg(target_os = "linux")]
pub(crate) fn opened_by(client: &TcpStream, user: u32) -> bool {
    let (Ok(V4(from)), Ok(V4(to))) = (client.peer_addr(), client.local_addr()) else {
        return false;
    };
    match looked_up(from, to) {
        Ok(owner) => owner == Some(user),
        Err(_) => listed(from, to) == Some(user),
    }
}

/// Other platforms have no table of socket owners to read, so every local user can use the
/// relay while the browser runs, and through it the upstream proxy with its login.
#[cfg(not(target_os = "linux"))]
pub(crate) fn opened_by(_client: &TcpStream, _user: u32) -> bool {
    true
}

const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 1;
const IPPROTO_TCP: u8 = 6;
/// `AF_INET` and `AF_INET6`: a client on an IPv6 socket reaches 127.0.0.1 as `::ffff:127.0.0.1`.
const FAMILIES: [u8; 2] = [2, 10];

/// The owner of the TCP socket whose own address is `from` and whose peer is `to`, from
/// `sock_diag`, or `None` when the kernel has no such socket.
#[cfg(target_os = "linux")]
fn looked_up(from: SocketAddrV4, to: SocketAddrV4) -> io::Result<Option<u32>> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, netlink, socket_with};
    let diag = SocketType::DGRAM;
    let flags = SocketFlags::CLOEXEC;
    let socket = socket_with(
        AddressFamily::NETLINK,
        diag,
        flags,
        Some(netlink::SOCK_DIAG),
    )?;
    for family in FAMILIES {
        if let Some((local, peer, owner)) = ask(&socket, family, from, to)? {
            return Ok((local == from.port() && peer == to.port()).then_some(owner));
        }
    }
    Ok(None)
}

/// One `SOCK_DIAG_BY_FAMILY` request for the socket at `from` connected to `to`. Returns the
/// found socket's own port, its peer's port and its owner.
#[cfg(target_os = "linux")]
fn ask(
    socket: &std::os::fd::OwnedFd,
    family: u8,
    from: SocketAddrV4,
    to: SocketAddrV4,
) -> io::Result<Option<(u16, u16, u32)>> {
    use rustix::net::{RecvFlags, SendFlags, recv, send};
    let address = |end: SocketAddrV4| match family {
        2 => [end.ip().octets(), [0; 4], [0; 4], [0; 4]].concat(),
        _ => [[0; 4], [0; 4], [0, 0, 0xff, 0xff], end.ip().octets()].concat(),
    };
    let request = [
        &72_u32.to_ne_bytes()[..],
        &SOCK_DIAG_BY_FAMILY.to_ne_bytes(),
        &NLM_F_REQUEST.to_ne_bytes(),
        &[0; 8],
        &[family, IPPROTO_TCP, 0, 0],
        &u32::MAX.to_ne_bytes(),
        &from.port().to_be_bytes(),
        &to.port().to_be_bytes(),
        &address(from),
        &address(to),
        &[0; 4],
        &[0xff; 8],
    ]
    .concat();
    send(socket, &request, SendFlags::empty())?;
    let mut reply = [0; 512];
    let (_, length) = recv(socket, &mut reply, RecvFlags::empty())?;
    let reply = reply.get(..length).unwrap_or_default();
    let at = |start: usize| -> Option<[u8; 4]> { reply.get(start..start + 4)?.try_into().ok() };
    let short = || io::Error::other("a short sock_diag reply");
    let [kind_low, kind_high, ..] = at(4).ok_or_else(short)?;
    match u16::from_ne_bytes([kind_low, kind_high]) {
        SOCK_DIAG_BY_FAMILY => {
            let [local_high, local_low, peer_high, peer_low] = at(20).ok_or_else(short)?;
            let owner = u32::from_ne_bytes(at(80).ok_or_else(short)?);
            let ports = [[local_high, local_low], [peer_high, peer_low]].map(u16::from_be_bytes);
            Ok(Some((ports[0], ports[1], owner)))
        }
        NLMSG_ERROR => match i32::from_ne_bytes(at(16).ok_or_else(short)?) {
            error if error == -rustix::io::Errno::NOENT.raw_os_error() => Ok(None),
            error => Err(io::Error::from_raw_os_error(-error)),
        },
        _ => Err(io::Error::other("an unexpected sock_diag reply")),
    }
}

/// The owner listed for the socket at `from` connected to `to` in `/proc/net/tcp` or
/// `/proc/net/tcp6`. The kernel prints each 32-bit word of an address as it sits in memory,
/// and the v6 table shows an IPv4 address as `::ffff:a.b.c.d`.
#[cfg(target_os = "linux")]
fn listed(from: SocketAddrV4, to: SocketAddrV4) -> Option<u32> {
    use std::io::{BufRead, BufReader};

    let word = |bytes: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(bytes));
    let mapped = [[0; 4], [0; 4], [0, 0, 0xff, 0xff]].map(word).concat();
    [("/proc/net/tcp", ""), ("/proc/net/tcp6", mapped.as_str())]
        .into_iter()
        .find_map(|(table, prefix)| {
            let [local, remote] = [from, to]
                .map(|end| format!("{prefix}{}:{:04X}", word(end.ip().octets()), end.port()));
            let file = std::fs::File::open(table).ok()?;
            let mut rows = BufReader::new(file).lines().map_while(Result::ok);
            rows.find_map(|row| {
                let mut fields = row.split_whitespace().skip(1);
                let found = fields.next() == Some(&local) && fields.next() == Some(&remote);
                found.then(|| fields.nth(4)?.parse().ok())?
            })
        })
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::net::SocketAddr::V4;
    use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};

    /// A connection from `client` to a listener on 127.0.0.1: both ends, and the served end's
    /// peer and own address.
    fn connected(client: IpAddr) -> (TcpStream, TcpStream, SocketAddrV4, SocketAddrV4) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let opened = TcpStream::connect((client, port)).unwrap();
        let served = listener.accept().unwrap().0;
        let ends = (served.peer_addr().unwrap(), served.local_addr().unwrap());
        let (V4(from), V4(to)) = ends else {
            panic!("not IPv4")
        };
        (opened, served, from, to)
    }

    #[test]
    fn the_kernel_names_the_clients_end_and_its_owner_from_ipv4_and_ipv6_sockets() {
        let me = rustix::process::geteuid().as_raw();
        let v4 = Ipv4Addr::LOCALHOST;
        for client in [IpAddr::V4(v4), IpAddr::V6(v4.to_ipv6_mapped())] {
            let (_opened, served, from, to) = connected(client);
            assert_eq!(super::looked_up(from, to).unwrap(), Some(me), "{client}");
            assert_eq!(super::listed(from, to), Some(me), "{client}");
            let gone = SocketAddrV4::new(v4, 1);
            assert_eq!(super::looked_up(gone, to).unwrap(), None, "{client}");
            assert!(super::opened_by(&served, me), "{client}");
            assert!(!super::opened_by(&served, me + 1), "{client}");
        }
    }
}
