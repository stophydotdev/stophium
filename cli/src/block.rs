//! `--block`: filter lists, resource types and raw rules compiled into one adblock-rust engine
//! file, which the browser loads through `--stophium-block`.

use std::fs;
use std::path::{Path, PathBuf};

use adblock::lists::{ParseOptions, parse_filter};

use crate::cache;
use crate::engines::{self, Sources};
use crate::failure::{Code, Failure, Result};
use crate::lists::{self, List, io_failure};

/// The `adblock` crate version the engine files are written with. A test checks it against
/// `Cargo.lock`, and it is part of every engine file's name.
pub(crate) const ADBLOCK_VERSION: &str = "0.13.6";

/// What `fast` stands for.
const FAST: [Blocked; 6] = [
    Blocked::Ads,
    Blocked::Trackers,
    Blocked::Annoyances,
    Blocked::Images,
    Blocked::Fonts,
    Blocked::Media,
];

/// What `--block` takes: presets backed by filter lists, and resource types.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Blocked {
    /// Ads, with `EasyList`.
    Ads,
    /// Trackers, with `EasyPrivacy`.
    Trackers,
    /// Cookie banners, popups and social widgets, with Fanboy's Annoyance List.
    Annoyances,
    /// ads, trackers, annoyances, images, fonts and media.
    Fast,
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

impl Blocked {
    fn list(self) -> Option<&'static List> {
        match self {
            Self::Ads => Some(&lists::EASYLIST),
            Self::Trackers => Some(&lists::EASYPRIVACY),
            Self::Annoyances => Some(&lists::ANNOYANCES),
            Self::Fast
            | Self::Images
            | Self::Fonts
            | Self::Media
            | Self::Stylesheets
            | Self::Scripts
            | Self::Xhr
            | Self::Websockets
            | Self::Iframes
            | Self::Pings => None,
        }
    }

    fn rule(self) -> Option<&'static str> {
        match self {
            Self::Images => Some("*$image"),
            Self::Fonts => Some("*$font"),
            Self::Media => Some("*$media"),
            Self::Stylesheets => Some("*$stylesheet"),
            Self::Scripts => Some("*$script"),
            Self::Xhr => Some("*$xmlhttprequest"),
            Self::Websockets => Some("*$websocket"),
            Self::Iframes => Some("*$subdocument"),
            Self::Pings => Some("*$ping"),
            Self::Ads | Self::Trackers | Self::Annoyances | Self::Fast => None,
        }
    }
}

/// What the browser blocks. `open`, `serve` and `args` share these flags.
#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct Flags {
    /// Block these, comma separated. `stylesheets` and `scripts` change what pages show and are
    /// easy for a site to detect.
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

/// The compiled engine file for `flags` in the cache, or `None` when they block nothing. This is
/// the file the browser loads, without rule text.
pub(crate) fn engine(flags: &Flags) -> Result<Option<PathBuf>> {
    engine_at(&cache::root()?, flags, false)
}

/// The same engine with each rule's text kept, so `stophium block check` can name the rule that
/// matched. It is a separate, larger file that the browser never loads.
pub(crate) fn engine_with_rule_text(flags: &Flags) -> Result<Option<PathBuf>> {
    engine_at(&cache::root()?, flags, true)
}

/// The engine file under `root`, whose lists are downloaded first when they are not cached yet.
pub(crate) fn engine_at(
    root: &Path,
    flags: &Flags,
    keep_rule_text: bool,
) -> Result<Option<PathBuf>> {
    let sources = sources(root, flags)?;
    if sources.is_empty() {
        return Ok(None);
    }
    engines::compiled(root, sources, keep_rule_text).map(Some)
}

/// What the engine compiles: each list once, then one text of rules for the resource types,
/// `--rules` and `--rules-file`.
fn sources(root: &Path, flags: &Flags) -> Result<Sources> {
    let mut blocked: Vec<Blocked> = flags
        .block
        .iter()
        .flat_map(|&blocked| {
            if blocked == Blocked::Fast {
                FAST.to_vec()
            } else {
                vec![blocked]
            }
        })
        .collect();
    blocked.sort_unstable();
    blocked.dedup();
    let lists = blocked
        .iter()
        .filter_map(|blocked| blocked.list())
        .map(|list| Ok((list.name, lists::text(root, list)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut rules: Vec<String> = blocked
        .iter()
        .filter_map(|blocked| blocked.rule())
        .map(str::to_owned)
        .collect();
    for rule in &flags.rules {
        parse_filter(rule, false, ParseOptions::default())
            .map_err(|error| Failure::new(Code::Usage, format!("rule `{rule}`: {error}")))?;
        rules.push(rule.clone());
    }
    for path in &flags.rules_file {
        rules.push(fs::read_to_string(path).map_err(|error| io_failure(path, &error))?);
    }
    Ok(Sources {
        lists,
        rules: (!rules.is_empty()).then(|| rules.join("\n")),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{ADBLOCK_VERSION, Blocked, Flags, engine_at, switch};
    use crate::block_check::verdict;
    use crate::failure::Code;

    fn root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "stophium-block-{:016x}",
            crate::identity::random_seed()
        ));
        let lists = root.join("lists");
        std::fs::create_dir_all(&lists).unwrap();
        std::fs::write(
            lists.join("easylist.txt"),
            "[Adblock Plus 2.0]\n! Title: Fixture\n||ads.example^\n@@||ads.example/allowed.js\n",
        )
        .unwrap();
        root
    }

    fn blocks(engine: &PathBuf, url: &str, kind: &str) -> bool {
        let bytes = std::fs::read(engine).unwrap();
        verdict(&bytes, url, "https://site.example/", kind)
            .unwrap()
            .blocked
    }

    #[test]
    fn presets_types_and_rules_compile_into_one_cached_engine() {
        let root = root();
        let flags = Flags {
            block: vec![Blocked::Ads, Blocked::Images],
            rules: vec!["||tracker.example^$script".to_owned()],
            ..Flags::default()
        };
        let engine = engine_at(&root, &flags, false).unwrap().unwrap();
        assert!(blocks(&engine, "https://ads.example/banner.js", "script"));
        assert!(!blocks(&engine, "https://ads.example/allowed.js", "script"));
        assert!(blocks(&engine, "https://site.example/logo.png", "image"));
        assert!(!blocks(&engine, "https://site.example/app.js", "script"));
        assert!(blocks(&engine, "https://tracker.example/t.js", "script"));
        assert_eq!(engine_at(&root, &flags, false).unwrap().unwrap(), engine);

        let more = Flags {
            block: vec![Blocked::Ads, Blocked::Images, Blocked::Fonts],
            ..flags
        };
        assert_ne!(engine_at(&root, &more, false).unwrap().unwrap(), engine);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fast_blocks_heavy_resources_and_nothing_blocks_nothing() {
        let root = root();
        for name in ["easyprivacy", "fanboy-annoyance"] {
            std::fs::write(
                root.join(format!("lists/{name}.txt")),
                "[Adblock Plus 2.0]\n",
            )
            .unwrap();
        }
        let fast = Flags {
            block: vec![Blocked::Fast],
            ..Flags::default()
        };
        let engine = engine_at(&root, &fast, false).unwrap().unwrap();
        for kind in ["image", "font", "media"] {
            assert!(blocks(&engine, "https://site.example/x", kind), "{kind}");
        }
        assert!(!blocks(&engine, "https://site.example/x", "stylesheet"));
        assert_eq!(engine_at(&root, &Flags::default(), false).unwrap(), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_rule_that_does_not_parse_is_a_usage_error() {
        let flags = Flags {
            rules: vec!["##".to_owned()],
            ..Flags::default()
        };
        let root = root();
        assert_eq!(
            engine_at(&root, &flags, false).unwrap_err().code,
            Code::Usage
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_switch_names_the_engine_and_the_version_matches_the_lock() {
        assert_eq!(
            switch(&PathBuf::from("/c/engines/ab.dat")),
            "--stophium-block=/c/engines/ab.dat"
        );
        let lock = include_str!("../../Cargo.lock");
        assert!(lock.contains(&format!(
            "name = \"adblock\"\nversion = \"{ADBLOCK_VERSION}\""
        )));
    }
}
