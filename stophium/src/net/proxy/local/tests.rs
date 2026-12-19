use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use super::Local;
use crate::fakes::{Origin, PASSWORD, Proxy, USER};
use crate::net::proxy::Upstream;
use crate::net::proxy::traffic::Traffic;

/// A client of the relay that asked for a tunnel to `target` and got it.
fn tunnel(local: &Local, target: std::net::SocketAddr) -> TcpStream {
    let mut client = TcpStream::connect(("127.0.0.1", local.upstream().port)).unwrap();
    client.write_all(&[5, 1, 0]).unwrap();
    let mut chosen = [0; 2];
    client.read_exact(&mut chosen).unwrap();
    let mut ask = vec![5, 1, 0, 1];
    let std::net::IpAddr::V4(ip) = target.ip() else {
        panic!("not IPv4")
    };
    ask.extend(ip.octets());
    ask.extend(target.port().to_be_bytes());
    client.write_all(&ask).unwrap();
    let mut reply = [0; 10];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(reply[1], 0, "the relay refused the tunnel");
    client
}

/// Reads until the relay ends the connection; how long that took.
fn ended(mut client: TcpStream) -> Duration {
    let started = Instant::now();
    client
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut sink = [0; 1024];
    while matches!(client.read(&mut sink), Ok(1..)) {}
    started.elapsed()
}

#[test]
fn dropping_the_relay_ends_its_tunnels_and_a_silent_client_is_let_go() {
    let origin = Origin::start();
    let upstream = Proxy::http(origin.address);
    let local = Local::start(&Upstream::parse(&upstream.url(USER, PASSWORD)).unwrap()).unwrap();
    let silent = TcpStream::connect(("127.0.0.1", local.upstream().port)).unwrap();
    let waited = ended(silent);
    assert!(
        waited > Duration::from_secs(4) && waited < Duration::from_secs(8),
        "{waited:?}"
    );
    let open = tunnel(&local, origin.address);
    drop(local);
    assert!(ended(open) < Duration::from_secs(2));
}

#[test]
fn a_relay_holds_at_most_its_cap_of_tunnels() {
    let traffic = Traffic::default();
    assert!(traffic.claim(2) && traffic.claim(2));
    assert!(!traffic.claim(2));
    traffic.release();
    assert!(traffic.claim(2));
    assert_eq!(traffic.open(), 2);
}
