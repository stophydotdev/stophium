//! The trace recorder: the browser's trace events, read from the stream Chromium keeps for them
//! and saved as the JSON that Chrome's Performance panel and Perfetto open.
//!
//! Tracing belongs to the DevTools connection that started it, which is why a recorder holds one.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use super::{MAX_RUN, ready};
use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::tab::field;

/// What Chrome's Performance panel records: the main thread, frames, network and user timings.
const CATEGORIES: &str = "devtools.timeline,disabled-by-default-devtools.timeline,\
    disabled-by-default-devtools.timeline.frame,v8.execute,toplevel,blink.user_timing,loading,\
    latencyInfo";

/// How often a recorder looks at whether it was told to stop.
const TICK: Duration = Duration::from_millis(250);

/// How long Chromium may take to hand over the trace once it was asked to end.
const END_WAIT: Duration = Duration::from_secs(60);

/// The most a read takes from the trace's stream.
const CHUNK: u32 = 1 << 20;

/// One read from the trace's stream.
#[derive(Deserialize)]
struct Chunk {
    data: String,
    eof: bool,
}

/// Traces the browser until `stop` is set or [`MAX_RUN`] passes, then saves the trace to `path`.
/// A browser that goes away takes its trace with it.
pub(super) fn run(
    ws_url: &str,
    path: &Path,
    categories: Option<&str>,
    stop: &AtomicBool,
) -> Result<()> {
    let mut connection = Connection::open(ws_url)?;
    let categories: Vec<&str> = categories.unwrap_or(CATEGORIES).split(',').collect();
    let config = json!({"recordMode": "recordContinuously", "includedCategories": categories});
    let params = json!({"transferMode": "ReturnAsStream", "traceConfig": config});
    connection.call("Tracing.start", params, None)?;
    ready();
    let started = Instant::now();
    while !stop.load(Ordering::SeqCst) && started.elapsed() < MAX_RUN {
        match connection.wait_for(|_| false, TICK, "the end of the trace") {
            Err(failure) if failure.code != Code::Timeout => return Err(failure),
            Ok(_) | Err(_) => {}
        }
    }
    connection.call("Tracing.end", json!({}), None)?;
    let done = connection.wait_for(
        |event| event.method == "Tracing.tracingComplete",
        END_WAIT,
        "the trace to complete",
    )?;
    let handle = field(&done.params, "/stream", "Tracing.tracingComplete")?;
    let mut file = BufWriter::new(File::create(path).map_err(|error| Failure::io(path, error))?);
    loop {
        let read = json!({"handle": handle, "size": CHUNK});
        let chunk: Chunk = connection.call_as("IO.read", read, None)?;
        file.write_all(chunk.data.as_bytes())
            .map_err(|error| Failure::io(path, error))?;
        if chunk.eof {
            break;
        }
    }
    file.flush().map_err(|error| Failure::io(path, error))?;
    connection
        .call("IO.close", json!({"handle": handle}), None)
        .ok();
    Ok(())
}
