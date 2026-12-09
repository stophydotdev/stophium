//! Release assets over HTTPS, each checked against the release's `SHA256SUMS`.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// A GitHub release, or a mirror of its downloads.
pub(crate) struct Release {
    agent: Agent,
    url: String,
}

impl Release {
    /// The release whose assets are under `url`. HTTPS goes through rustls and trusts the
    /// certificates the OS trusts. Proxies come from `HTTPS_PROXY` and `ALL_PROXY`.
    pub(crate) fn new(url: String) -> Self {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = Agent::config_builder().tls_config(tls).build().new_agent();
        Self { agent, url }
    }

    /// The sha256 the release's `SHA256SUMS` lists for `asset`.
    pub(crate) fn checksum(&self, asset: &str) -> Result<String, String> {
        let url = format!("{}/SHA256SUMS", self.url);
        let sums = self
            .agent
            .get(&url)
            .call()
            .and_then(|mut response| response.body_mut().read_to_string())
            .map_err(|error| format!("{url}: {error}"))?;
        checksum_for(&sums, asset)
            .map(str::to_owned)
            .ok_or_else(|| format!("{url} lists no {asset}"))
    }

    /// Downloads `asset` to `to`, hashing as it writes, and fails unless its sha256 is
    /// `expected`.
    pub(crate) fn download(&self, asset: &str, expected: &str, to: &Path) -> Result<(), String> {
        let url = format!("{}/{asset}", self.url);
        writeln!(io::stderr().lock(), "stophium: downloading {url}").ok();
        let mut response = self
            .agent
            .get(&url)
            .call()
            .map_err(|error| format!("{url}: {error}"))?;
        let file = File::create(to).map_err(|error| format!("{}: {error}", to.display()))?;
        let mut hashed = Hashed {
            file: BufWriter::new(file),
            hasher: Sha256::new(),
        };
        io::copy(&mut response.body_mut().as_reader(), &mut hashed)
            .and_then(|_| hashed.flush())
            .map_err(|error| format!("{url}: {error}"))?;
        let actual = hex(&hashed.hasher.finalize());
        if actual.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(format!(
                "checksum mismatch for {url}: SHA256SUMS lists {expected}, the download is {actual}"
            ))
        }
    }
}

/// The checksum `sums` lists for `asset`. Each line is what `sha256sum` prints: the hex
/// digest, a space, then a space or `*`, then the file name.
fn checksum_for<'a>(sums: &'a str, asset: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (digest, name) = line.split_once(' ')?;
        let name = name.strip_prefix([' ', '*'])?;
        let is_sha256 = digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit());
        (name == asset && is_sha256).then_some(digest)
    })
}

/// A file writer that hashes every byte it writes.
struct Hashed {
    file: BufWriter<File>,
    hasher: Sha256,
}

impl Write for Hashed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.file.write(bytes)?;
        self.hasher.update(bytes.get(..written).unwrap_or_default());
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Lowercase hex, as `sha256sum` prints a digest.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").ok();
        hex
    })
}

#[cfg(test)]
mod tests {
    use super::checksum_for;

    #[test]
    fn sha256sums_lines_in_text_or_binary_mode() {
        let digest = "ab".repeat(32);
        let sums = format!("{digest}  other.tar.gz\n{digest} *a.tar.gz\r\n");
        assert_eq!(checksum_for(&sums, "a.tar.gz"), Some(digest.as_str()));
        assert_eq!(checksum_for(&sums, "b.tar.gz"), None);
        assert_eq!(checksum_for("xyz  a.tar.gz", "a.tar.gz"), None);
    }
}
