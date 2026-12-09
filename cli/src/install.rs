//! `stophium install`: download this CLI's browser build from its GitHub release, check it
//! against the release's `SHA256SUMS`, and unpack it into the cache.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;

use crate::browser::{self, EXECUTABLE, VERSION};
use crate::download::Release;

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
/// archive is checked before anything is unpacked, and `dir` only ever holds a whole build:
/// a `dir` without a browser is a broken install and is replaced, and when another install
/// finished first, its build is kept.
fn install(from: &str, platform: &str, dir: &Path) -> Result<PathBuf, String> {
    let chrome = dir.join(EXECUTABLE);
    if chrome.is_file() {
        return Ok(chrome);
    }
    let failed = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    let release = Release::new(format!("{}/chromium-{VERSION}", from.trim_end_matches('/')));
    let asset = asset(platform);
    let expected = release.checksum(&asset)?;
    let parent = (dir.parent()).ok_or_else(|| format!("{}: no parent folder", dir.display()))?;
    fs::create_dir_all(parent).map_err(|error| failed(parent, error))?;
    let unique = format!("{:016x}", crate::identity::random_seed());
    let archive = parent.join(format!(".{asset}.{unique}"));
    let staging = parent.join(format!(".{VERSION}.{unique}"));
    let unpacked = release
        .download(&asset, &expected, &archive)
        .and_then(|()| {
            let file = File::open(&archive).map_err(|error| failed(&archive, error))?;
            unpack(file, &staging).map_err(|error| format!("unpacking {asset}: {error}"))
        });
    fs::remove_file(&archive).ok();
    let moved = unpacked.and_then(|()| {
        let whole = staging.join(EXECUTABLE).is_file();
        whole
            .then_some(())
            .ok_or_else(|| format!("{asset} has no {EXECUTABLE}"))?;
        if dir.exists() && !chrome.is_file() {
            fs::remove_dir_all(dir).map_err(|error| failed(dir, error))?;
        }
        let moved = fs::rename(&staging, dir).map_err(|error| failed(dir, error));
        moved.or_else(|error| chrome.is_file().then_some(()).ok_or(error))
    });
    fs::remove_dir_all(&staging).ok();
    moved?;
    Ok(chrome)
}

/// Unpacks the archive into `into`. `tar` refuses entries that would land outside it, and
/// keeps why a file failed, such as a full disk, in the error's source, which this adds.
fn unpack(archive: File, into: &Path) -> Result<(), String> {
    let unpacked = tar::Archive::new(GzDecoder::new(BufReader::new(archive))).unpack(into);
    unpacked.map_err(|error| {
        let causes = std::iter::successors(error.source(), |&cause| cause.source());
        causes.fold(error.to_string(), |message, cause| {
            format!("{message}: {cause}")
        })
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Write};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};

    use super::{asset, install};
    use crate::browser::{EXECUTABLE, VERSION};
    use crate::download::hex;

    /// A build holding only the browser executable, with `contents`.
    fn tar_gz(contents: &[u8]) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(contents.len()).unwrap());
        header.set_mode(0o755);
        header.set_cksum();
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        archive
            .append_data(&mut header, EXECUTABLE, contents)
            .unwrap();
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn installs_a_build_only_when_it_matches_its_checksum_and_its_platform_is_released() {
        let (good, x64) = (tar_gz(b"#!/bin/sh\n"), asset("linux-x64"));
        let sums = |hash: String| format!("{hash}  {x64}\n").into_bytes();
        let at = |mirror: &str, name: &str| format!("/{mirror}/chromium-{VERSION}/{name}");
        let files = [
            (at("good", "SHA256SUMS"), sums(hex(&Sha256::digest(&good)))),
            (at("good", &x64), good),
            (at("bad", "SHA256SUMS"), sums("0".repeat(64))),
            (at("bad", &x64), tar_gz(b"tampered")),
        ];
        let address = crate::testing::listen(move |mut stream| {
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let path = request.split(' ').nth(1).unwrap_or_default();
            let found = files.iter().find(|(name, _)| name == path);
            let (status, body) =
                found.map_or(("404 Not Found", &[][..]), |(_, body)| ("200 OK", body));
            let length = body.len();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(&[head.as_bytes(), body].concat()).ok();
        });
        let seed = crate::identity::random_seed();
        let home = std::env::temp_dir().join(format!("stophium-install-{seed:016x}"));
        let dir = home.join("browser").join(VERSION);
        let entries = || fs::read_dir(home.join("browser")).unwrap().count();

        let tampered = install(&format!("http://{address}/bad"), "linux-x64", &dir).unwrap_err();
        assert!(tampered.contains("checksum mismatch"), "{tampered}");
        assert_eq!(entries(), 0, "nothing is left behind");
        let missing = install(&format!("http://{address}/good"), "linux-arm64", &dir).unwrap_err();
        assert!(
            missing.ends_with(&format!("lists no {}", asset("linux-arm64"))),
            "{missing}"
        );

        let chrome = install(&format!("http://{address}/good"), "linux-x64", &dir).unwrap();
        assert_eq!(chrome, dir.join(EXECUTABLE));
        assert_eq!(fs::read(&chrome).unwrap(), b"#!/bin/sh\n");
        assert_eq!(entries(), 1);
        let again = install("http://127.0.0.1:9", "linux-x64", &dir);
        assert_eq!(again, Ok(chrome), "an installed build needs no download");
        fs::remove_dir_all(home).unwrap();
    }
}
