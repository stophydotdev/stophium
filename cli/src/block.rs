//! `--block`: filter lists, resource types and raw rules compiled into one adblock-rust engine
//! file, which the browser loads through `--stophium-block`.

use std::fs;
use std::path::{Path, PathBuf};

use adblock::lists::{ParseOptions, parse_filter};

use crate::engines::{self, Sources};
use crate::failure::{Code, Failure, Result};
use crate::{home, lists};

/// The `adblock` crate version the engine files are written with. A test checks it against
/// `Cargo.lock`, and it is part of every engine file's name.
pub(crate) const ADBLOCK_VERSION: &str = "0.13.6";

/// What `--block` takes: presets backed by filter lists, and resource types.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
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
    engine_at(&home::cache()?, flags, false)
}

/// The engine file under `root`, whose lists are downloaded first when they are not cached yet.
/// With `rule_text`, it is the larger file `stophium block check` loads to name the rule that
/// matched, which the browser never loads.
pub(crate) fn engine_at(root: &Path, flags: &Flags, rule_text: bool) -> Result<Option<PathBuf>> {
    let wanted = |kind: &Blocked| {
        use Blocked::{Ads, Annoyances, Fast, Fonts, Images, Media, Trackers};
        let fast = matches!(kind, Ads | Trackers | Annoyances | Images | Fonts | Media);
        flags.block.contains(kind) || fast && flags.block.contains(&Fast)
    };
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
    engines::compiled(root, Sources { lists, rules }, rule_text).map(Some)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{ADBLOCK_VERSION, Blocked, Flags, engine_at, switch};
    use crate::block_check::verdict;
    use crate::engines::{Sources, compiled};
    use crate::failure::Code;

    fn root() -> PathBuf {
        let seed = crate::identity::random_seed();
        let root = std::env::temp_dir().join(format!("stophium-block-{seed:016x}"));
        std::fs::create_dir_all(root.join("lists")).unwrap();
        root
    }

    /// Whether the engine blocks a request for `url` from a page of `site.example`, and the
    /// rule it names.
    fn check(engine: &Path, url: &str, kind: &str) -> (bool, Option<String>) {
        let bytes = std::fs::read(engine).unwrap();
        let verdict = verdict(&bytes, url, "https://site.example/", kind).unwrap();
        (verdict.blocked, verdict.filter)
    }

    fn engine(root: &Path, block: Vec<Blocked>, rules: &[&str]) -> Option<PathBuf> {
        let rules = rules.iter().map(|rule| (*rule).to_owned()).collect();
        let flags = Flags {
            block,
            rules,
            ..Flags::default()
        };
        engine_at(root, &flags, false).unwrap()
    }

    #[test]
    fn presets_types_and_rules_compile_into_one_cached_engine() {
        let root = root();
        let list = "[Adblock Plus 2.0]\n||ads.example^\n@@||ads.example/allowed.js\n";
        for (name, text) in [
            ("easylist", list),
            ("easyprivacy", ""),
            ("fanboy-annoyance", ""),
        ] {
            std::fs::write(root.join(format!("lists/{name}.txt")), text).unwrap();
        }
        let ads = engine(
            &root,
            vec![Blocked::Ads, Blocked::Images],
            &["||t.example^$script"],
        );
        let ads = ads.unwrap();
        let blocks = |file: &Path, url, kind| check(file, url, kind).0;
        assert!(blocks(&ads, "https://ads.example/banner.js", "script"));
        assert!(!blocks(&ads, "https://ads.example/allowed.js", "script"));
        assert!(blocks(&ads, "https://site.example/logo.png", "image"));
        assert!(!blocks(&ads, "https://site.example/app.js", "script"));
        assert!(blocks(&ads, "https://t.example/t.js", "script"));
        let again = engine(
            &root,
            vec![Blocked::Images, Blocked::Ads],
            &["||t.example^$script"],
        );
        assert_eq!(again, Some(ads.clone()));
        let more = engine(
            &root,
            vec![Blocked::Ads, Blocked::Images, Blocked::Fonts],
            &[],
        );
        assert!(more.is_some_and(|more| more != ads));

        let fast = engine(&root, vec![Blocked::Fast], &[]).unwrap();
        for kind in ["image", "font", "media"] {
            assert!(blocks(&fast, "https://site.example/x", kind), "{kind}");
        }
        assert!(!blocks(&fast, "https://site.example/x", "stylesheet"));
        assert!(blocks(&fast, "https://ads.example/banner.js", "script"));
        assert_eq!(engine(&root, Vec::new(), &[]), None);
        let unparsed = Flags {
            rules: vec!["##".to_owned()],
            ..Flags::default()
        };
        assert_eq!(
            engine_at(&root, &unparsed, false).unwrap_err().code,
            Code::Usage
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_changed_list_replaces_its_engine_and_only_checks_keep_rule_text() {
        let root = root();
        let compile = |list: &str, rules: &str, rule_text| {
            let lists = vec![("easylist", list.to_owned())];
            let sources = Sources {
                lists,
                rules: Some(rules.to_owned()),
            };
            compiled(&root, sources, rule_text).unwrap()
        };
        let old = compile("||ads.example^\n", "", false);
        let rules_only = compile("", "*$image", false);
        assert_eq!(compile("||ads.example^\n", "", false), old);
        let list = "||ads.example^\n||more.example^\n@@||ads.example/ok.js\n";
        let lean = compile(list, "", false);
        assert!(!old.exists(), "the engine it replaces is removed");
        assert!(rules_only.exists(), "an engine without that list stays");
        assert!(check(&lean, "https://more.example/a.js", "script").0);

        let kept = compile(list, "", true);
        let size = |engine: &PathBuf| std::fs::metadata(engine).unwrap().len();
        assert!(size(&lean) < size(&kept));
        for url in ["https://ads.example/ok.js", "https://site.example/app.js"] {
            assert!(!check(&lean, url, "script").0 && !check(&kept, url, "script").0);
        }
        let rule = Some("||ads.example^".to_owned());
        assert_eq!(
            check(&kept, "https://ads.example/a.js", "script"),
            (true, rule.clone())
        );
        let lean_rule = check(&lean, "https://ads.example/a.js", "script");
        assert!(lean_rule.0 && lean_rule.1 != rule);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_switch_names_the_engine_and_the_version_matches_the_lock() {
        let engine = PathBuf::from("/c/engines/ab.dat");
        assert_eq!(switch(&engine), "--stophium-block=/c/engines/ab.dat");
        let lock = include_str!("../../Cargo.lock");
        let entry = format!("name = \"adblock\"\nversion = \"{ADBLOCK_VERSION}\"");
        assert!(lock.contains(&entry));
    }
}
