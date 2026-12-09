//! The files in a session's folder that hold what commands recorded: one JSON line per entry,
//! appended as each is recorded. A file that passes [`ROTATE_BYTES`] is moved aside, replacing
//! the one moved aside before, so a session keeps at most two of each.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How many entries a listing shows at most: the newest.
pub(crate) const SHOWN: usize = 500;

/// The size past which a file is moved aside before the next entry.
const ROTATE_BYTES: u64 = 64 << 20;

/// The most of a body kept: longer ones are cut there and marked `truncated`.
pub(crate) const BODY_BYTES: usize = 5 << 20;

/// The requests that matched a `--capture` pattern.
pub(crate) const NETWORK: &str = "network.jsonl";

/// What the page reported, and every request that failed.
pub(crate) const CONSOLE: &str = "console.jsonl";

/// A request whose address matched a `--capture` pattern, with its response.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Captured {
    /// When it started, in seconds since 1970.
    pub(crate) time: f64,
    pub(crate) tab: String,
    pub(crate) method: String,
    pub(crate) url: String,
    /// What the page asked for it as: `Document`, `Fetch`, `XHR`, `Script` and so on.
    #[serde(rename = "type")]
    pub(crate) kind: String,
    /// `None` when it failed before a response came.
    pub(crate) status: Option<i64>,
    pub(crate) mime: Option<String>,
    /// Bytes received over the network, headers included.
    pub(crate) size: Option<f64>,
    /// From the start of the request to the end of its body.
    pub(crate) ms: Option<f64>,
    pub(crate) request_headers: Map<String, Value>,
    pub(crate) response_headers: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) post_data: Option<String>,
    /// Chromium's reason when it failed, such as `net::ERR_CONNECTION_REFUSED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    /// The body as text, or as base64 when `base64` is set. `None` when Chromium kept none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) body: Option<String>,
    #[serde(default)]
    pub(crate) base64: bool,
    #[serde(default)]
    pub(crate) truncated: bool,
}

/// One thing the page reported: an entry of Chromium's log, or a failed request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reported {
    /// When, in seconds since 1970.
    pub(crate) time: f64,
    pub(crate) tab: String,
    /// `verbose`, `info`, `warning` or `error`.
    pub(crate) level: String,
    /// Where it came from: the log's own source, such as `network`, `intervention` or
    /// `deprecation`, or [`REQUEST`] for a failed request.
    pub(crate) source: String,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
}

/// The source of a [`Reported`] failed request.
pub(crate) const REQUEST: &str = "request";

/// Appends `entry` as one line, first moving the file aside once it passed [`ROTATE_BYTES`].
pub(crate) fn append(path: &Path, entry: &impl Serialize) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|file| file.len() > ROTATE_BYTES) {
        fs::rename(path, aside(path))?;
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(&line)
}

/// Every entry in the file and the one moved aside, oldest first. A line that does not read,
/// such as one still being written, is skipped.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let mut entries = Vec::new();
    for file in [aside(path), path.to_owned()] {
        match fs::read_to_string(&file) {
            Ok(text) => entries.extend(
                text.lines()
                    .filter_map(|line| serde_json::from_str(line).ok()),
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(entries)
}

/// Removes the file and the one moved aside.
pub(crate) fn clear(path: &Path) -> io::Result<()> {
    for file in [aside(path), path.to_owned()] {
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Ok(()) | Err(_) => {}
        }
    }
    Ok(())
}

fn aside(path: &Path) -> PathBuf {
    path.with_extension("old.jsonl")
}

/// `body` cut to at most [`BODY_BYTES`], on a character boundary, and whether it was cut.
/// Base64 text is plain ASCII and the limit a multiple of four, so a cut one still decodes.
pub(crate) fn cut(mut body: String) -> (String, bool) {
    let long = body.len() > BODY_BYTES;
    body.truncate(body.floor_char_boundary(BODY_BYTES));
    (body, long)
}

#[cfg(test)]
mod tests {
    use super::{BODY_BYTES, Reported, append, clear, cut, read};

    #[test]
    fn entries_append_read_back_and_clear() {
        let dir = std::env::temp_dir().join(format!(
            "stophium-files-{:016x}",
            crate::identity::random_seed()
        ));
        let path = dir.join("console.jsonl");
        let entry = |text: &str| Reported {
            time: 1.5,
            tab: "ABCDEF12".to_owned(),
            level: "error".to_owned(),
            source: "network".to_owned(),
            text: text.to_owned(),
            url: None,
        };
        append(&path, &entry("one")).unwrap();
        append(&path, &entry("two")).unwrap();
        std::fs::write(dir.join("console.old.jsonl"), "{\"half\n").unwrap();
        assert_eq!(
            read::<Reported>(&path).unwrap(),
            [entry("one"), entry("two")]
        );
        clear(&path).unwrap();
        assert_eq!(read::<Reported>(&path).unwrap(), Vec::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_bodies_are_cut_on_a_character_boundary() {
        assert_eq!(cut("short".to_owned()), ("short".to_owned(), false));
        let long = format!("a{}", "é".repeat(BODY_BYTES / 2));
        let (kept, truncated) = cut(long);
        assert!(truncated);
        assert_eq!(kept.len(), BODY_BYTES - 1);
    }
}
