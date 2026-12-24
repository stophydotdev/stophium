use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use std::env;
use std::fs;
use std::path::PathBuf;

fn network_rules(text: &str) -> String {
    let mut depth = 0u32;
    let mut rules = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("!#if ") {
            depth += 1;
        } else if line == "!#endif" {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && !line.starts_with('!')
            && !line.contains("redirect=")
            && !line.contains("redirect-rule=")
            && !line.contains("rewrite=")
        {
            rules.push_str(line);
            rules.push('\n');
        }
    }
    rules
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = ParseOptions {
        rule_types: RuleTypes::NetworkOnly,
        ..ParseOptions::default()
    };
    let mut set = FilterSet::new(false);
    for list in ["easylist", "easyprivacy", "ublock"] {
        let path = format!("../.tools/lists/{list}.txt");
        println!("cargo::rerun-if-changed={path}");
        let text = fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?;
        set.add_filter_list(network_rules(&text), options);
    }
    let allowlist = "allowlist.txt";
    println!("cargo::rerun-if-changed={allowlist}");
    let text = fs::read_to_string(allowlist).map_err(|error| format!("{allowlist}: {error}"))?;
    set.add_filter_list(network_rules(&text), options);
    let output = PathBuf::from(env::var("OUT_DIR")?).join("rules.bin");
    fs::write(output, Engine::new_with_filter_set(set).serialize())?;
    Ok(())
}
