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
    let bot_and_fraud_checks = [
        "c.paypal.com",
        "datadome.co",
        "forter.com",
        "fpjs.io",
        "fpjscdn.net",
        "fpnpmcdn.net",
        "iesnare.com",
        "m.stripe.com",
        "online-metrix.net",
        "perimeterx.net",
        "px-client.net",
        "px-cloud.net",
        "riskified.com",
        "sift.com",
        "siftscience.com",
        "signifyd.com",
    ];
    let mut allowed = bot_and_fraud_checks
        .map(|host| format!("@@||{host}^"))
        .to_vec();
    allowed.push("@@/akam/13/".to_owned());
    set.add_filter_list(allowed.join("\n"), options);
    let output = PathBuf::from(env::var("OUT_DIR")?).join("rules.bin");
    fs::write(output, Engine::new_with_filter_set(set).serialize())?;
    Ok(())
}
