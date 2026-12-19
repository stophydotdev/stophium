//! The last lines a detached browser writes to stderr, so a failed start can say why.
//!
//! Chromium writes into a pipe that a thread of this process reads for as long as this
//! process runs, keeping only the last few lines. Nothing grows on disk, and a full pipe
//! never stops Chromium. Once this process exits, Chromium's stderr writes fail with `EPIPE`,
//! which Chromium ignores.

use std::collections::VecDeque;
use std::io::{PipeReader, PipeWriter, Read};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::poll;

const TAIL_LINES: usize = 20;
const LINE_BYTES: usize = 1024;
const CLOSE_WAIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(5);

#[derive(Default)]
struct Lines {
    kept: VecDeque<String>,
    partial: Vec<u8>,
    closed: bool,
}

impl Lines {
    fn add(&mut self, bytes: &[u8]) {
        let mut parts = bytes.split(|byte| *byte == b'\n');
        self.extend(parts.next().unwrap_or_default());
        for part in parts {
            self.end_line();
            self.extend(part);
        }
    }

    fn extend(&mut self, part: &[u8]) {
        let room = LINE_BYTES.saturating_sub(self.partial.len());
        self.partial
            .extend_from_slice(part.get(..room.min(part.len())).unwrap_or_default());
    }

    fn end_line(&mut self) {
        let line = String::from_utf8_lossy(&self.partial).trim_end().to_owned();
        self.partial.clear();
        if line.trim().is_empty() {
            return;
        }
        if self.kept.len() == TAIL_LINES {
            self.kept.pop_front();
        }
        self.kept.push_back(line);
    }
}

/// What the browser wrote to stderr: the last [`TAIL_LINES`] lines, each cut to
/// [`LINE_BYTES`].
pub(super) struct Tail {
    lines: Arc<Mutex<Lines>>,
}

impl Tail {
    /// A pipe for the browser's stderr, read on a thread of its own until every writer closes
    /// it.
    pub(super) fn pipe() -> Result<(Self, PipeWriter), String> {
        let (reader, writer) = std::io::pipe().map_err(|error| format!("stderr pipe: {error}"))?;
        let lines = Arc::new(Mutex::new(Lines::default()));
        let kept = Arc::clone(&lines);
        thread::Builder::new()
            .name("chromium-stderr".to_owned())
            .spawn(move || drain(reader, &kept))
            .map_err(|error| format!("stderr reader: {error}"))?;
        Ok((Self { lines }, writer))
    }

    /// `error` with the browser's last stderr lines, read once every writer closed the pipe or
    /// after [`CLOSE_WAIT`].
    pub(super) fn explain(&self, error: String) -> String {
        let lock = || self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        poll::until(CLOSE_WAIT, POLL, || lock().closed.then_some(()));
        let lines = lock();
        if lines.kept.is_empty() {
            return error;
        }
        let tail = Vec::from(lines.kept.clone()).join("\n");
        format!("{error}\nchromium stderr:\n{tail}")
    }
}

fn drain(mut reader: PipeReader, lines: &Mutex<Lines>) {
    let mut buffer = [0; 8192];
    let lock = || lines.lock().unwrap_or_else(PoisonError::into_inner);
    while let Ok(read @ 1..) = reader.read(&mut buffer) {
        lock().add(buffer.get(..read).unwrap_or_default());
    }
    let mut last = lock();
    last.end_line();
    last.closed = true;
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{LINE_BYTES, Tail};

    #[test]
    fn explain_keeps_the_last_lines_each_cut_short() {
        let (tail, mut writer) = Tail::pipe().unwrap();
        for line in 0..30 {
            writeln!(writer, "line {line}").unwrap();
        }
        writer.write_all(&[b'x'; 3 * LINE_BYTES]).unwrap();
        drop(writer);
        let error = tail.explain("failed".to_owned());
        let last = format!("\n{}", "x".repeat(LINE_BYTES));
        assert!(
            error.starts_with("failed\nchromium stderr:\nline 11\n"),
            "{error}"
        );
        assert!(error.ends_with(&last), "{error}");
    }

    #[test]
    fn explain_without_stderr_is_the_error_alone() {
        let (tail, writer) = Tail::pipe().unwrap();
        drop(writer);
        assert_eq!(tail.explain("failed".to_owned()), "failed");
    }
}
