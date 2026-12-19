//! Keeping a detached browser's stderr, so a failed start can say why.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::browser::identity::random_seed;

const TAIL_LINES: usize = 20;
const TAIL_BYTES: u64 = 16 * 1024;

/// A file the browser writes its stderr to. Dropping it removes the file's name; a browser
/// still running keeps writing to the open file until it exits.
pub(super) struct Log {
    path: PathBuf,
}

impl Log {
    pub(super) fn create() -> Result<(Self, File), String> {
        let name = format!("stophium-stderr-{:016x}", random_seed());
        let path = std::env::temp_dir().join(name);
        let file = File::options()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("stderr log {}: {error}", path.display()))?;
        Ok((Self { path }, file))
    }

    pub(super) fn tail(&self) -> String {
        let mut text = Vec::new();
        if let Ok(mut file) = File::open(&self.path) {
            let length = file.metadata().map_or(0, |meta| meta.len());
            file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))
                .ok();
            file.read_to_end(&mut text).ok();
        }
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        let skipped = lines.len().saturating_sub(TAIL_LINES);
        lines.get(skipped..).unwrap_or_default().join("\n")
    }

    pub(super) fn explain(&self, error: String) -> String {
        match self.tail() {
            tail if tail.is_empty() => error,
            tail => format!("{error}\nchromium stderr:\n{tail}"),
        }
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        fs::remove_file(&self.path).ok();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::Log;

    #[test]
    fn tail_keeps_the_last_lines_and_drop_removes_the_file() {
        let (log, mut file) = Log::create().unwrap();
        assert_eq!(log.explain("failed".to_owned()), "failed");
        for line in 0..30 {
            writeln!(file, "line {line}").unwrap();
        }
        let tail = log.tail();
        assert!(tail.starts_with("line 10\n"), "{tail}");
        assert!(tail.ends_with("line 29"), "{tail}");
        let path = log.path.clone();
        drop(log);
        assert!(!path.exists());
    }
}
