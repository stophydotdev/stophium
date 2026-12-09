//! The filter lists behind `--block`: downloaded into the cache on first use, or all at once
//! by `stophium lists update`. Their licences (GPL and CC BY-SA) keep them out of the repository.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use ureq::{Agent, Proxy};

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::{cache, http};

/// A list is a few megabytes; a slow link still gets a full minute.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Far above any list we fetch, so a runaway answer cannot fill the disk.
const MAX_LIST_BYTES: u64 = 64 * 1024 * 1024;

/// A filter list in Adblock Plus syntax, published at a fixed address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct List {
    pub(crate) name: &'static str,
    url: &'static str,
}

pub(crate) const EASYLIST: List = List {
    name: "easylist",
    url: "https://easylist.to/easylist/easylist.txt",
};

pub(crate) const EASYPRIVACY: List = List {
    name: "easyprivacy",
    url: "https://easylist.to/easylist/easyprivacy.txt",
};

/// Cookie banners, popups, newsletters and social widgets. It already includes the
/// `EasyList` Cookie List.
pub(crate) const ANNOYANCES: List = List {
    name: "fanboy-annoyance",
    url: "https://easylist.to/easylist/fanboy-annoyance.txt",
};

const ALL: [&List; 3] = [&EASYLIST, &EASYPRIVACY, &ANNOYANCES];

/// `stophium lists`: what is cached and how old it is, or `update` to download them again.
#[derive(clap::Subcommand, Clone, Copy)]
pub(crate) enum Action {
    /// List the cached filter lists and their age.
    List,
    /// Download every filter list again. An engine compiled from a list that changed is replaced
    /// the next time it is needed.
    Update,
}

pub(crate) fn run(action: Option<Action>) -> Result<Output> {
    let root = cache::root()?;
    match action {
        None | Some(Action::List) => Ok(ages(&root)),
        Some(Action::Update) => update(&root, &agent()),
    }
}

/// The list's text from the cache under `root`, downloaded first when it is not there yet.
pub(crate) fn text(root: &Path, list: &List) -> Result<String> {
    let path = path(root, list);
    match fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            download(&agent(), list.url, &path)?;
            fs::read_to_string(&path).map_err(|unreadable| io_failure(&path, &unreadable))
        }
        Err(error) => Err(io_failure(&path, &error)),
    }
}

fn update(root: &Path, agent: &Agent) -> Result<Output> {
    let mut lines = Vec::new();
    let mut entries = Vec::new();
    for list in ALL {
        let path = path(root, list);
        let before = age(&path);
        let bytes = download(agent, list.url, &path)?;
        let was = before.map_or_else(|| "new".to_owned(), |age| format!("was {}", words(age)));
        lines.push(format!("{:<18} {:>9} bytes  {was}", list.name, bytes));
        entries.push(json!({
            "list": list.name,
            "url": list.url,
            "bytes": bytes,
            "previous_age_seconds": before.map(|age| age.as_secs()),
        }));
    }
    Ok(Output {
        text: lines.join("\n"),
        json: Value::Array(entries),
    })
}

fn ages(root: &Path) -> Output {
    let (lines, entries): (Vec<String>, Vec<Value>) = ALL
        .iter()
        .map(|list| {
            let age = age(&path(root, list));
            let shown = age.map_or_else(|| "not downloaded".to_owned(), words);
            (
                format!("{:<18} {shown}", list.name),
                json!({"list": list.name, "url": list.url, "age_seconds": age.map(|age| age.as_secs())}),
            )
        })
        .unzip();
    Output {
        text: lines.join("\n"),
        json: Value::Array(entries),
    }
}

fn agent() -> Agent {
    http::agent(Proxy::try_from_env(), DOWNLOAD_TIMEOUT)
}

/// Downloads a list to `path` through a temporary file, so a reader never sees half of it, and
/// returns its size. An answer that is not a filter list, such as a captive portal's page, is
/// refused.
fn download(agent: &Agent, url: &str, path: &Path) -> Result<usize> {
    let failed =
        |error: &dyn std::fmt::Display| Failure::new(Code::Lists, format!("{url}: {error}"));
    let text = agent
        .get(url)
        .call()
        .map_err(|error| failed(&error))?
        .body_mut()
        .with_config()
        .limit(MAX_LIST_BYTES)
        .read_to_string()
        .map_err(|error| failed(&error))?;
    let is_list = text.trim_start().starts_with("[Adblock")
        || text
            .lines()
            .take(20)
            .any(|line| line.starts_with("! Title:"));
    if !is_list {
        return Err(failed(&"the answer is not a filter list"));
    }
    write_atomically(path, text.as_bytes())?;
    Ok(text.len())
}

/// Writes through a temporary file next to `path`, so a reader never sees half of it.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| io_failure(dir, &error))?;
    }
    let partial = path.with_extension("partial");
    fs::write(&partial, bytes).map_err(|error| io_failure(&partial, &error))?;
    fs::rename(&partial, path).map_err(|error| io_failure(path, &error))
}

fn path(root: &Path, list: &List) -> PathBuf {
    root.join("lists").join(format!("{}.txt", list.name))
}

fn age(path: &Path) -> Option<Duration> {
    let modified = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()?;
    Some(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default(),
    )
}

fn words(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match (minutes / (60 * 24), minutes / 60, minutes) {
        (0, 0, 0) => "less than a minute old".to_owned(),
        (0, 0, minutes) => format!("{minutes} min old"),
        (0, hours, _) => format!("{hours} h old"),
        (days, _, _) => format!("{days} days old"),
    }
}

pub(crate) fn io_failure(path: &Path, error: &io::Error) -> Failure {
    Failure::new(Code::Io, format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::{download, words};
    use crate::failure::Code;
    use crate::http;

    /// Reads a request's head, up to the blank line.
    fn head(stream: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
            request.push(byte[0]);
        }
        String::from_utf8(request).unwrap()
    }

    /// Serves one answer with `body` and returns its address and the request it received.
    fn serve_once(body: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = head(&mut stream);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request
        });
        (format!("http://{address}/list.txt"), handle)
    }

    #[test]
    fn a_list_is_saved_and_the_request_says_nothing_about_us() {
        let dir = std::env::temp_dir().join(format!(
            "stophium-lists-{:016x}",
            crate::identity::random_seed()
        ));
        let path = dir.join("lists/easylist.txt");
        let list = "[Adblock Plus 2.0]\n! Title: Fixture\n||ads.example^\n";
        let (url, server) = serve_once(list);
        let agent = http::agent(None, Duration::from_secs(5));
        assert_eq!(download(&agent, &url, &path).unwrap(), list.len());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), list);
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(
            request.starts_with("get /list.txt http/1.1\r\n"),
            "{request}"
        );
        for header in ["user-agent", "accept", "cookie"] {
            assert!(!request.contains(&format!("\n{header}")), "{request}");
        }

        let (portal, answered) = serve_once("<html>sign in to the wifi</html>");
        let refused = download(&agent, &portal, &path).unwrap_err();
        answered.join().unwrap();
        assert_eq!(refused.code, Code::Lists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), list);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ages_read_in_the_largest_unit() {
        assert_eq!(words(Duration::from_secs(5)), "less than a minute old");
        assert_eq!(words(Duration::from_secs(150)), "2 min old");
        assert_eq!(words(Duration::from_secs(3 * 3600 + 5)), "3 h old");
        assert_eq!(words(Duration::from_hours(9 * 24)), "9 days old");
    }
}
