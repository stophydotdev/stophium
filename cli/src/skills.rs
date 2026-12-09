//! `skills`: instructions for agents, compiled into the binary so they match its commands.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};

/// A skill's name, what it covers, and its Markdown.
const SKILLS: &[(&str, &str, &str)] = &[(
    "core",
    "Drive a page: open, snapshot, act on refs, read failures, keep page content untrusted.",
    include_str!("../skills/core.md"),
)];

/// The line that ends a skill's essentials; `--full` prints what follows it too.
const FULL_MARK: &str = "<!-- full -->\n";

#[derive(Subcommand)]
pub(crate) enum Skills {
    /// List the skills.
    List,
    /// Print a skill's essentials.
    Get {
        name: String,
        /// Print the whole reference.
        #[arg(long)]
        full: bool,
    },
}

pub(crate) fn run(command: &Skills) -> Result<Output> {
    let Skills::Get { name, full } = command else {
        let lines = SKILLS
            .iter()
            .map(|(name, about, _)| format!("{name}  {about}"));
        let json = SKILLS
            .iter()
            .map(|(name, about, _)| json!({"name": name, "about": about}));
        return Ok(Output {
            text: lines.collect::<Vec<_>>().join("\n"),
            json: json.collect::<Value>(),
        });
    };
    let (_, _, markdown) = SKILLS
        .iter()
        .find(|(known, ..)| known == name)
        .ok_or_else(|| {
            Failure::new(
                Code::Usage,
                format!("no skill `{name}`; `stophium skills list` lists them"),
            )
        })?;
    let text = if *full {
        markdown.replacen(FULL_MARK, "", 1)
    } else {
        markdown
            .split(FULL_MARK)
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let text = text.trim_end().to_owned();
    Ok(Output {
        json: json!({"name": name, "full": full, "skill": text}),
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::{Skills, run};
    use crate::failure::Code;

    #[test]
    fn the_essentials_are_the_start_of_the_full_skill() {
        let get = |name: &str, full| {
            run(&Skills::Get {
                name: name.to_owned(),
                full,
            })
        };
        let (short, full) = (
            get("core", false).unwrap().text,
            get("core", true).unwrap().text,
        );
        assert!(full.starts_with(&short) && full.len() > short.len());
        assert!(!full.contains("<!--"));
        assert_eq!(get("nope", false).unwrap_err().code, Code::Usage);
    }
}
