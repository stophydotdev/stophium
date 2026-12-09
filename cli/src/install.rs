//! `stophium install`: download this CLI's browser build from its GitHub release, check it
//! against the release's `SHA256SUMS`, and unpack it into the cache.

use std::error::Error;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;

use crate::browser::{self, EXECUTABLE, VERSION};
use crate::download::Release;
use crate::identity::random_seed;

const RELEASES: &str = "https://github.com/stophydotdev/stophium/releases/download";

/// Where `stophium install` downloads from.
#[derive(clap::Args)]
pub(crate) struct Install {
    /// A mirror of stophium's GitHub release downloads, holding `chromium-<version>/<asset>`.
    #[arg(long, env = "STOPHIUM_DOWNLOAD_URL", default_value = RELEASES)]
    from: String,
}

impl Install {
    /// Installs the browser unless it is already there, then prints its path.
    pub(crate) fn run(&self) -> Result<(), String> {
        let chrome = install(&self.from, browser::platform()?, &browser::install_dir()?)?;
        writeln!(io::stdout().lock(), "{}", chrome.display())
            .map_err(|error| format!("stdout: {error}"))
    }
}

/// The release asset that holds the browser build for `platform`.
fn asset(platform: &str) -> String {
    format!("stophium-chromium-{VERSION}-{platform}.tar.gz")
}

/// Installs the build for `platform` into `dir` and returns the browser executable. The
/// archive is checked before anything is unpacked, and `dir` only ever holds a whole build.
fn install(from: &str, platform: &str, dir: &Path) -> Result<PathBuf, String> {
    let chrome = dir.join(EXECUTABLE);
    if chrome.is_file() {
        return Ok(chrome);
    }
    let release = Release::new(format!("{}/chromium-{VERSION}", from.trim_end_matches('/')));
    let asset = asset(platform);
    let expected = release.checksum(&asset)?;
    let parent = dir
        .parent()
        .ok_or_else(|| format!("{}: no parent folder", dir.display()))?;
    fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let unique = format!("{:016x}", random_seed());
    let archive = parent.join(format!(".{asset}.{unique}"));
    let staging = parent.join(format!(".{VERSION}.{unique}"));
    let unpacked = release
        .download(&asset, &expected, &archive)
        .and_then(|()| unpack(&archive, &asset, &staging));
    fs::remove_file(&archive).ok();
    if let Err(error) = unpacked {
        fs::remove_dir_all(&staging).ok();
        return Err(error);
    }
    put_in_place(&staging, dir)?;
    Ok(chrome)
}

/// Unpacks the archive into `into`. `tar` refuses entries that would land outside it, and
/// keeps why a file failed, such as a full disk, in the error's source.
fn unpack(archive: &Path, asset: &str, into: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|error| format!("{}: {error}", archive.display()))?;
    tar::Archive::new(GzDecoder::new(BufReader::new(file)))
        .unpack(into)
        .map_err(|error| format!("unpacking {asset}: {}", with_causes(&error)))?;
    if into.join(EXECUTABLE).is_file() {
        Ok(())
    } else {
        Err(format!("{asset} has no {EXECUTABLE}"))
    }
}

fn with_causes(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        write!(message, ": {next}").ok();
        cause = next.source();
    }
    message
}

/// Moves a whole build into `dir`. A `dir` without a browser is a broken install and is
/// replaced. When another install finished first, its build is kept.
fn put_in_place(staging: &Path, dir: &Path) -> Result<(), String> {
    if dir.exists() && !dir.join(EXECUTABLE).is_file() {
        fs::remove_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    let moved = fs::rename(staging, dir);
    if moved.is_err() {
        fs::remove_dir_all(staging).ok();
    }
    match moved {
        Ok(()) => Ok(()),
        Err(_) if dir.join(EXECUTABLE).is_file() => Ok(()),
        Err(error) => Err(format!("{}: {error}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::thread;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};

    use super::{asset, install};
    use crate::browser::{EXECUTABLE, VERSION};
    use crate::download::hex;
    use crate::identity::random_seed;

    /// Serves `files` from `/chromium-<VERSION>/` over plain HTTP, like a release mirror.
    fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            listener
                .incoming()
                .flatten()
                .for_each(|stream| respond(stream, &files));
        });
        format!("http://{address}")
    }

    fn respond(mut stream: TcpStream, files: &[(String, Vec<u8>)]) {
        let mut request = [0; 4096];
        let read = stream.read(&mut request).unwrap_or(0);
        let request = String::from_utf8_lossy(&request[..read]).into_owned();
        let path = request.split(' ').nth(1).unwrap_or_default();
        let found = files
            .iter()
            .find(|(name, _)| path == format!("/chromium-{VERSION}/{name}"));
        let (status, body) = found.map_or(("404 Not Found", &[][..]), |(_, body)| {
            ("200 OK", body.as_slice())
        });
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).ok();
        stream.write_all(body).ok();
    }

    fn tar_gz(path: &str, contents: &[u8]) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(contents.len()).unwrap());
        header.set_mode(0o755);
        header.set_cksum();
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        archive.append_data(&mut header, path, contents).unwrap();
        archive.into_inner().unwrap().finish().unwrap()
    }

    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("stophium-install-{:016x}", random_seed())))
        }

        fn browser_dir(&self) -> PathBuf {
            self.0.join("browser").join(VERSION)
        }

        fn entries(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.0.join("browser"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn installs_a_build_that_matches_its_checksum() {
        let archive = tar_gz(EXECUTABLE, b"#!/bin/sh\n");
        let sums = format!(
            "{}  {}\n",
            hex(&Sha256::digest(&archive)),
            asset("linux-x64")
        );
        let from = serve(vec![
            ("SHA256SUMS".to_owned(), sums.into_bytes()),
            (asset("linux-x64"), archive),
        ]);
        let home = Home::new();
        let chrome = install(&from, "linux-x64", &home.browser_dir()).unwrap();
        assert_eq!(chrome, home.browser_dir().join(EXECUTABLE));
        assert_eq!(fs::read(&chrome).unwrap(), b"#!/bin/sh\n");
        assert_eq!(home.entries(), [VERSION]);
        assert_eq!(
            install("http://127.0.0.1:9", "linux-x64", &home.browser_dir()),
            Ok(chrome),
            "an installed build needs no download"
        );
    }

    #[test]
    fn refuses_a_build_that_does_not_match_its_checksum() {
        let sums = format!("{}  {}\n", "0".repeat(64), asset("linux-x64"));
        let from = serve(vec![
            ("SHA256SUMS".to_owned(), sums.into_bytes()),
            (asset("linux-x64"), tar_gz(EXECUTABLE, b"tampered")),
        ]);
        let home = Home::new();
        let error = install(&from, "linux-x64", &home.browser_dir()).unwrap_err();
        assert!(error.contains("checksum mismatch"), "{error}");
        assert_eq!(
            home.entries(),
            Vec::<String>::new(),
            "nothing is left behind"
        );
    }

    #[test]
    fn a_platform_missing_from_the_release_is_an_error() {
        let from = serve(vec![("SHA256SUMS".to_owned(), Vec::new())]);
        let home = Home::new();
        let error = install(&from, "linux-arm64", &home.browser_dir()).unwrap_err();
        assert!(
            error.ends_with(&format!("lists no {}", asset("linux-arm64"))),
            "{error}"
        );
    }
}
