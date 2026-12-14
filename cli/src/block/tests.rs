use std::path::{Path, PathBuf};

use super::{ADBLOCK_VERSION, Blocked, Flags, compiled, engine_at, for_browser, switch, verdict};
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

    let default = engine(&root, Vec::new(), &[]).unwrap();
    assert!(blocks(&default, "https://ads.example/banner.js", "script"));
    for kind in ["image", "font", "media", "stylesheet"] {
        assert!(!blocks(&default, "https://site.example/x", kind), "{kind}");
    }
    assert_eq!(engine(&root, vec![Blocked::None], &[]), None);
    let images_only = engine(&root, vec![Blocked::None, Blocked::Images], &[]).unwrap();
    assert!(blocks(&images_only, "https://site.example/x", "image"));
    assert!(!blocks(
        &images_only,
        "https://ads.example/banner.js",
        "script"
    ));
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
        compiled(&root, lists, Some(rules.to_owned()), rule_text).unwrap()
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
    let lock = include_str!("../../../Cargo.lock");
    let entry = format!("name = \"adblock\"\nversion = \"{ADBLOCK_VERSION}\"");
    assert!(lock.contains(&entry));
}

#[test]
fn a_browser_that_cannot_block_drops_the_defaults_but_refuses_named_blocking() {
    let root = root();
    let chrome = root.join("chrome");
    assert_eq!(for_browser(&Flags::default(), &chrome), Ok(None));
    let named = Flags {
        block: vec![Blocked::Images],
        ..Flags::default()
    };
    let refused = for_browser(&named, &chrome).unwrap_err();
    assert!(refused.contains("libstophium_block"), "{refused}");
    std::fs::remove_dir_all(root).unwrap();
}
