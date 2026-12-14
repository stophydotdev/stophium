//! `--block`: filter lists, resource types and raw rules compiled into one adblock-rust engine
//! file, which the browser loads through `--stophium-block`; and `stophium block check`, which
//! loads an engine compiled from the same lists and rules with each rule's text kept, and says
//! whether it blocks one request and by which rule.
//!
//! Engine files live in the cache. Each kind of request keeps one file, and a change to its
//! lists makes a new file that replaces it the first time it is needed.

#[cfg(test)]
mod tests;

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions, parse_filter};
use adblock::request::Request;
use serde_json::json;

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};
use crate::lists::write_atomically;
use crate::{home, lists};

/// The `adblock` crate version the engine files are written with. A test checks it against
/// `Cargo.lock`, and it is part of every engine file's name.
pub(crate) const ADBLOCK_VERSION: &str = "0.13.6";

/// What `--block` takes: presets backed by filter lists, and resource types. [`DEFAULTS`] are
/// blocked unless `none` is given; the rest add to them.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blocked {
    /// Ads, with `EasyList`.
    Ads,
    /// Trackers, with `EasyPrivacy`.
    Trackers,
    /// Cookie banners, popups and social widgets, with Fanboy's Annoyance List.
    Annoyances,
    /// Nothing by default: drops [`DEFAULTS`], keeping only what else is named.
    None,
    /// Every image.
    Images,
    /// Every web font.
    Fonts,
    /// Every audio and video file.
    Media,
    /// Every stylesheet. Pages look different, and a site can easily detect it.
    Stylesheets,
    /// Every script. Pages break, and a site can easily detect it.
    Scripts,
    /// Every `fetch` and `XMLHttpRequest`.
    Xhr,
    /// Every WebSocket.
    Websockets,
    /// Every frame inside the page.
    Iframes,
    /// Every ping and beacon.
    Pings,
}

/// What every browser blocks unless `--block none` is given. Pages still look and click the
/// same without them.
pub(crate) const DEFAULTS: [Blocked; 3] = [Blocked::Ads, Blocked::Trackers, Blocked::Annoyances];

/// The rule that blocks each resource type, in the order engines compile them.
const RULES: [(Blocked, &str); 9] = [
    (Blocked::Images, "*$image"),
    (Blocked::Fonts, "*$font"),
    (Blocked::Media, "*$media"),
    (Blocked::Stylesheets, "*$stylesheet"),
    (Blocked::Scripts, "*$script"),
    (Blocked::Xhr, "*$xmlhttprequest"),
    (Blocked::Websockets, "*$websocket"),
    (Blocked::Iframes, "*$subdocument"),
    (Blocked::Pings, "*$ping"),
];

/// What the browser blocks. `open`, `serve` and `args` share these flags.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct Flags {
    /// Block these too, comma separated: ads, trackers and annoyances are blocked unless `none`
    /// is given. `stylesheets` and `scripts` change what pages show and are easy for a site to
    /// detect.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "WHAT")]
    pub(crate) block: Vec<Blocked>,
    /// Also block with this filter line in Adblock Plus syntax, such as `||ads.example^`.
    /// Repeatable.
    #[arg(long = "rules", value_name = "LINE", allow_hyphen_values = true)]
    pub(crate) rules: Vec<String>,
    /// Also block with the filter lines in this file. Repeatable.
    #[arg(long, value_name = "PATH")]
    pub(crate) rules_file: Vec<PathBuf>,
}

/// The switch that hands the browser its compiled engine file.
///
/// The browser side depends on this file format: the bytes `adblock::Engine::serialize()`
/// returns in the `adblock` crate [`ADBLOCK_VERSION`] (adblock-rust, default features), for an
/// engine built by `Engine::new_with_filter_set` from a `FilterSet::new(false)`, so it holds no
/// rule text. Load it with `Engine::deserialize` from the same crate version: the format checks
/// its own version and checksum, and may change between minor versions. The file never changes
/// once written, and a later launch removes it once the lists it came from have changed, so the
/// browser reads it once at startup.
pub(crate) fn switch(engine: &Path) -> String {
    format!("--stophium-block={}", engine.display())
}

impl Flags {
    /// Whether the user named something to block, rather than relying on [`DEFAULTS`].
    fn asked(&self) -> bool {
        let named = self.block.iter().any(|kind| *kind != Blocked::None);
        named || !self.rules.is_empty() || !self.rules_file.is_empty()
    }
}

/// The compiled engine file the browser at `chrome` loads for `flags`, or `None` when it blocks
/// nothing. Without blocking asked for by name, a browser that cannot block or lists that cannot
/// be downloaded launch without [`DEFAULTS`]; asked-for blocking fails instead.
pub(crate) fn for_browser(
    flags: &Flags,
    chrome: &Path,
) -> std::result::Result<Option<PathBuf>, String> {
    let asked = flags.asked();
    match crate::launch::can_block(chrome) {
        Err(refused) if asked => return Err(refused),
        Err(_) => return Ok(None),
        Ok(()) => {}
    }
    let engine = home::cache().and_then(|root| engine_at(&root, flags, false));
    match engine {
        Err(_) if !asked => Ok(None),
        result => result.map_err(|failure| failure.to_string()),
    }
}

/// The engine file under `root`, whose lists are downloaded first when they are not cached yet.
/// With `rule_text`, it is the larger file `stophium block check` loads to name the rule that
/// matched, which the browser never loads.
pub(crate) fn engine_at(root: &Path, flags: &Flags, rule_text: bool) -> Result<Option<PathBuf>> {
    let defaults = !flags.block.contains(&Blocked::None);
    let wanted = |kind: &Blocked| flags.block.contains(kind) || defaults && DEFAULTS.contains(kind);
    let chosen = lists::ALL.iter().filter(|list| wanted(&list.blocks));
    let lists = chosen.map(|list| Ok((list.name, lists::text(root, list)?)));
    let lists = lists.collect::<Result<Vec<_>>>()?;
    let types = RULES.iter().filter(|(kind, _)| wanted(kind));
    let mut rules: Vec<String> = types.map(|(_, rule)| (*rule).to_owned()).collect();
    for rule in &flags.rules {
        let parsed = parse_filter(rule, false, ParseOptions::default());
        parsed.map_err(|error| Failure::new(Code::Usage, format!("rule `{rule}`: {error}")))?;
        rules.push(rule.clone());
    }
    for path in &flags.rules_file {
        rules.push(fs::read_to_string(path).map_err(|error| Failure::io(path, error))?);
    }
    let rules = (!rules.is_empty()).then(|| rules.join("\n"));
    if lists.is_empty() && rules.is_none() {
        return Ok(None);
    }
    compiled(root, lists, rules, rule_text).map(Some)
}

/// The engine file for `lists`, each by name with its text, and `rules`, one per line, in the
/// cache under `root`, compiled first when it is not there.
///
/// The file is named by a hash of the crate version, the rules and the names of the lists, then
/// a hash of the lists' text. Unchanged lists reuse the file, and `stophium lists update` leaves
/// it alone. Changed lists make a new file, which removes the older files of the same first part;
/// one that cannot be removed only costs disk space. With `rule_text` the engine can say which
/// rule matched, at the cost of a larger file.
fn compiled(
    root: &Path,
    lists: Vec<(&'static str, String)>,
    rules: Option<String>,
    rule_text: bool,
) -> Result<PathBuf> {
    let (mut kind, mut content) = (DefaultHasher::new(), DefaultHasher::new());
    let names: Vec<_> = lists.iter().map(|(name, _)| name).collect();
    (ADBLOCK_VERSION, rule_text, names, &rules).hash(&mut kind);
    let texts: Vec<String> = lists.into_iter().map(|(_, text)| text).collect();
    Hash::hash_slice(&texts, &mut content);
    let dir = root.join("engines");
    let prefix = format!("{:016x}-", kind.finish());
    let path = dir.join(format!("{prefix}{:016x}.dat", content.finish()));
    if path.exists() {
        return Ok(path);
    }
    let mut set = FilterSet::new(rule_text);
    for text in texts.into_iter().chain(rules) {
        set.add_filter_list(text, ParseOptions::default());
    }
    write_atomically(&path, &Engine::new_with_filter_set(set).serialize())?;
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let replaced = entry.file_name().to_string_lossy().starts_with(&prefix);
        if replaced && entry.path() != path {
            fs::remove_file(entry.path()).ok();
        }
    }
    Ok(path)
}

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Print whether the engine that the block flags compile to blocks a request, and by which rule.
    Check {
        url: String,
        /// The request's resource type.
        #[arg(long = "type", default_value = "other", value_parser = [
            "document", "subdocument", "stylesheet", "script", "image", "font", "media", "object",
            "xhr", "websocket", "ping", "other",
        ])]
        kind: String,
        /// The page that makes the request. Left out, the request counts as third-party.
        #[arg(long)]
        source_url: Option<String>,
        #[command(flatten)]
        flags: Flags,
    },
}

/// What the engine decided for one request.
#[derive(Debug)]
pub(crate) struct Verdict {
    pub(crate) blocked: bool,
    pub(crate) filter: Option<String>,
    exception: Option<String>,
}

/// `stophium block check`.
pub(crate) fn run(command: Command) -> Result<Output> {
    let Command::Check {
        url,
        kind,
        source_url,
        flags,
    } = command;
    let nothing = "nothing to check against: pass --block, --rules or --rules-file";
    let engine = engine_at(&home::cache()?, &flags, true)?;
    let engine = engine.ok_or_else(|| Failure::new(Code::Usage, nothing))?;
    let bytes = fs::read(&engine).map_err(|error| Failure::io(&engine, error))?;
    let verdict = verdict(&bytes, &url, source_url.as_deref().unwrap_or(""), &kind)?;
    let decision = if verdict.blocked {
        "blocked"
    } else {
        "allowed"
    };
    let exception = verdict.exception.as_ref().filter(|_| !verdict.blocked);
    Ok(Output {
        text: match exception.or(verdict.filter.as_ref()) {
            Some(rule) => format!("{decision}  {rule}"),
            None => decision.to_owned(),
        },
        json: json!({
            "url": url,
            "type": kind,
            "blocked": verdict.blocked,
            "filter": verdict.filter,
            "exception": verdict.exception,
            "engine": engine,
        }),
    })
}

/// Loads a serialized engine and checks one request against it.
pub(crate) fn verdict(engine: &[u8], url: &str, source_url: &str, kind: &str) -> Result<Verdict> {
    let mut loaded = Engine::default();
    loaded
        .deserialize(engine)
        .map_err(|error| Failure::new(Code::Lists, format!("engine file: {error:?}")))?;
    let request = Request::new(url, source_url, kind, "GET")
        .map_err(|error| Failure::new(Code::Usage, format!("{url}: {error}")))?;
    let result = loaded.check_network_request(&request);
    let text = |rule: Option<adblock::sourcemap::FilterRuleDebugInfo>| {
        rule.map(|rule| rule.raw_line.clone().unwrap_or_else(|| rule.to_string()))
    };
    Ok(Verdict {
        blocked: result.should_block(),
        filter: text(result.filter),
        exception: text(result.exception),
    })
}
