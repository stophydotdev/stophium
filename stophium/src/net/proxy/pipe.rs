//! Moving a tunnel's bytes between its two sockets.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::thread;

use super::traffic::Traffic;

/// Copies both ways until each side finishes, passing each end-of-stream along. On Linux one
/// thread moves both ways through the kernel; elsewhere, or where the kernel cannot splice
/// these sockets, each way copies on a thread of its own.
/// Counts what goes to `site` as sent and what comes back as received.
pub(crate) fn pipe(client: &TcpStream, site: &TcpStream, traffic: &Traffic) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if splice::both(client, site, traffic)? {
        return Ok(());
    }
    let (from_client, to_site) = (client.try_clone()?, site.try_clone()?);
    let upload = thread::spawn(move || pass(&from_client, &to_site));
    traffic.received(pass(site, client));
    traffic.sent(upload.join().unwrap_or(0));
    Ok(())
}

/// Copies what `from` sends to `to` until `from` ends, either side fails or the tunnel idles
/// past its timeout, then ends `to`'s side. Returns how many bytes it copied, up to the end.
fn pass(mut from: &TcpStream, mut to: &TcpStream) -> usize {
    let mut buffer = vec![0; 64 * 1024];
    let mut copied = 0_usize;
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let chunk = buffer.get(..read).unwrap_or_default();
        if to.write_all(chunk).is_err() {
            break;
        }
        copied = copied.saturating_add(read);
    }
    to.shutdown(Shutdown::Write).ok();
    copied
}

#[cfg(target_os = "linux")]
mod splice;

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::thread;

    use super::Traffic;

    #[test]
    fn a_tunnel_carries_every_byte_both_ways_and_passes_each_end_along() {
        let pair = || {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            (near, listener.accept().unwrap().0)
        };
        let ((mut browser, client), (site, mut origin)) = (pair(), pair());
        let traffic = Arc::new(Traffic::default());
        let counted = Arc::clone(&traffic);
        let piped = thread::spawn(move || super::pipe(&client, &site, &counted));
        let download: Vec<u8> = (0..3_000_000_u32).map(|n| n.to_le_bytes()[1]).collect();
        let upload = b"GET / HTTP/1.1\r\n\r\n".repeat(5_000);
        let sent = download.clone();
        let origin_side = thread::spawn(move || {
            let mut got = Vec::new();
            origin.read_to_end(&mut got).unwrap();
            origin.write_all(&sent).unwrap();
            origin.shutdown(Shutdown::Write).unwrap();
            got
        });
        browser.write_all(&upload).unwrap();
        browser.shutdown(Shutdown::Write).unwrap();
        let mut got = Vec::new();
        browser.read_to_end(&mut got).unwrap();
        assert_eq!(origin_side.join().unwrap(), upload);
        assert!(got == download, "{} of {} bytes", got.len(), download.len());
        piped.join().unwrap().unwrap();
        let bytes = traffic.bytes();
        let lengths = [upload.len(), download.len()].map(|length| u64::try_from(length).unwrap());
        assert_eq!([bytes.sent, bytes.received], lengths);
    }
}
