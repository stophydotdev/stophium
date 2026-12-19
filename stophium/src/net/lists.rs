//! The filter lists behind `--block`: downloaded into the cache on first use, or all at once
//! by `stophium lists update`. Their licences (GPL and CC BY-SA) keep them out of the repository.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use ureq::{Agent, Proxy};

#[cfg(feature = "cli")]
use crate::cli::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::net::block::Blocked;
use crate::{home, net::proxy};

/// A list is a few megabytes; a slow link still gets a full minute.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Far above any list we fetch, so a runaway answer cannot fill the disk.
const MAX_LIST_BYTES: u64 = 64 * 1024 * 1024;

/// A filter list in Adblock Plus syntax, published at a fixed address, and the `--block`
/// preset it backs.
pub(crate) struct List {
    pub(crate) name: &'static str,
    url: &'static str,
    pub(crate) blocks: Blocked,
}

/// Every list, in the order engines compile them. `fanboy-annoyance` covers cookie banners,
/// popups, newsletters and social widgets, and already includes the `EasyList` Cookie List.
pub(crate) const ALL: [List; 3] = [
    List {
        name: "easylist",
        url: "https://easylist.to/easylist/easylist.txt",
        blocks: Blocked::Ads,
    },
    List {
        name: "easyprivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        blocks: Blocked::Trackers,
    },
    List {
        name: "fanboy-annoyance",
        url: "https://easylist.to/easylist/fanboy-annoyance.txt",
        blocks: Blocked::Annoyances,
    },
];

/// `stophium lists`: what is cached and how old it is, or `update` to download them again.
#[cfg(feature = "cli")]
#[derive(Clone, Copy)]
#[cfg_attr(feature = "cli", derive(clap::Subcommand))]
pub(crate) enum Action {
    /// List the cached filter lists and their age.
    List,
    /// Download every filter list again. An engine compiled from a list that changed is replaced
    /// the next time it is needed.
    Update,
}

#[cfg(feature = "cli")]
pub(crate) fn run(action: Option<Action>) -> Result<Output> {
    let root = home::cache()?;
    let (mut lines, mut entries) = (Vec::new(), Vec::new());
    for list in &ALL {
        let path = path(&root, list);
        let age = age(&path);
        let seconds = age.map(|age| age.as_secs());
        if let Some(Action::Update) = action {
            let bytes = download(&agent(), list.url, &path)?;
            let was = age.map_or_else(|| "new".to_owned(), |age| format!("was {}", words(age)));
            lines.push(format!("{:<18} {bytes:>9} bytes  {was}", list.name));
            entries.push(json!({"list": list.name, "url": list.url, "bytes": bytes,
                "previous_age_seconds": seconds}));
        } else {
            let shown = age.map_or_else(|| "not downloaded".to_owned(), words);
            lines.push(format!("{:<18} {shown}", list.name));
            entries.push(json!({"list": list.name, "url": list.url, "age_seconds": seconds}));
        }
    }
    Ok(Output {
        text: lines.join("\n"),
        json: Value::Array(entries),
    })
}

/// The list's text from the cache under `root`, downloaded first when it is not there yet.
pub(crate) fn text(root: &Path, list: &List) -> Result<String> {
    let path = path(root, list);
    match fs::read_to_string(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            download(&agent(), list.url, &path)?;
            fs::read_to_string(&path).map_err(|unreadable| Failure::io(&path, unreadable))
        }
        read => read.map_err(|error| Failure::io(&path, error)),
    }
}

fn agent() -> Agent {
    proxy::agent(Proxy::try_from_env(), DOWNLOAD_TIMEOUT)
}

/// Downloads a list to `path` and returns its size. An answer that is not a filter list, such
/// as a captive portal's page, is refused.
fn download(agent: &Agent, url: &str, path: &Path) -> Result<usize> {
    let failed =
        |error: &dyn std::fmt::Display| Failure::new(Code::Lists, format!("{url}: {error}"));
    let mut answer = agent.get(url).call().map_err(|error| failed(&error))?;
    let body = answer.body_mut().with_config().limit(MAX_LIST_BYTES);
    let text = body.read_to_string().map_err(|error| failed(&error))?;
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
        fs::create_dir_all(dir).map_err(|error| Failure::io(dir, error))?;
    }
    let partial = path.with_extension("partial");
    fs::write(&partial, bytes).map_err(|error| Failure::io(&partial, error))?;
    fs::rename(&partial, path).map_err(|error| Failure::io(path, error))
}

fn path(root: &Path, list: &List) -> PathBuf {
    root.join("lists").join(format!("{}.txt", list.name))
}

#[cfg(feature = "cli")]
fn age(path: &Path) -> Option<Duration> {
    let modified = fs::metadata(path).and_then(|file| file.modified()).ok()?;
    Some(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default(),
    )
}

#[cfg(feature = "cli")]
fn words(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match (minutes / (60 * 24), minutes / 60, minutes) {
        (0, 0, 0) => "less than a minute old".to_owned(),
        (0, 0, minutes) => format!("{minutes} min old"),
        (0, hours, _) => format!("{hours} h old"),
        (days, _, _) => format!("{days} days old"),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{download, words};
    use crate::failure::Code;
    use crate::net::proxy;

    /// Answers each request with `body` and hands over the request's head.
    fn serve(body: &'static str) -> (String, mpsc::Receiver<String>) {
        let (sender, heads) = mpsc::channel();
        let address = crate::cli::testing::listen(move |stream| {
            let lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
            let length = body.len();
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}");
            (&stream).write_all(reply.as_bytes()).ok();
            sender.send(head.join("\n")).ok();
        });
        (format!("http://{address}/list.txt"), heads)
    }

    #[test]
    fn a_list_is_saved_and_the_request_says_nothing_about_us() {
        let dir = std::env::temp_dir().join(format!(
            "stophium-lists-{:016x}",
            crate::browser::identity::random_seed()
        ));
        let path = dir.join("lists/easylist.txt");
        let list = "[Adblock Plus 2.0]\n! Title: Fixture\n||ads.example^\n";
        let (url, heads) = serve(list);
        let agent = proxy::agent(None, Duration::from_secs(5));
        assert_eq!(download(&agent, &url, &path).unwrap(), list.len());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), list);
        let request = heads.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /list.txt http/1.1\n"), "{request}");
        for header in ["user-agent", "accept", "cookie"] {
            assert!(!request.contains(&format!("\n{header}")), "{request}");
        }

        let (portal, _) = serve("<html>sign in to the wifi</html>");
        let refused = download(&agent, &portal, &path).unwrap_err();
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
