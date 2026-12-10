//! Moving a tunnel's bytes between its two sockets.

use std::io;
use std::net::{Shutdown, TcpStream};
use std::thread;

/// Copies both ways until each side finishes, passing each end-of-stream along. On Linux one
/// thread moves both ways through the kernel; elsewhere, or where the kernel cannot splice
/// these sockets, each way copies on a thread of its own.
pub(crate) fn pipe(client: &TcpStream, site: &TcpStream) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if splice::both(client, site)? {
        return Ok(());
    }
    let (from_client, to_site) = (client.try_clone()?, site.try_clone()?);
    let upload = thread::spawn(move || pass(&from_client, &to_site));
    pass(site, client);
    upload.join().ok();
    Ok(())
}

/// Copies what `from` sends to `to` until `from` ends, then ends `to`'s side.
fn pass(mut from: &TcpStream, mut to: &TcpStream) {
    io::copy(&mut from, &mut to).ok();
    to.shutdown(Shutdown::Write).ok();
}

#[cfg(target_os = "linux")]
mod splice;

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::thread;

    #[test]
    fn a_tunnel_carries_every_byte_both_ways_and_passes_each_end_along() {
        let pair = || {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            (near, listener.accept().unwrap().0)
        };
        let ((mut browser, client), (site, mut origin)) = (pair(), pair());
        thread::spawn(move || super::pipe(&client, &site));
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
    }
}
