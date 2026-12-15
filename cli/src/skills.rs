//! `skills`: instructions for agents, compiled into the binary so they match its commands.

use clap::Subcommand;
use serde_json::json;

use crate::commands::Output;
use crate::failure::{Code, Failure, Result};

/// A skill's name, what it covers, and its Markdown: the essentials, then after [`FULL_MARK`]
/// the rest of the reference.
const SKILLS: &[(&str, &str, &str)] = &[
    (
        "core",
        "Drive a page: open, snapshot, act on refs, read failures, keep page content untrusted.",
        include_str!("../skills/core.md"),
    ),
    (
        "downloads",
        "Save the files a page downloads into the working directory.",
        include_str!("../skills/downloads.md"),
    ),
];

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
        let (mut text, mut json) = (Vec::new(), Vec::new());
        for (name, about, _) in SKILLS {
            text.push(format!("{name}  {about}"));
            json.push(json!({"name": name, "about": about}));
        }
        return Ok(Output::new(text.join("\n"), json.into()));
    };
    let Some((.., markdown)) = SKILLS.iter().find(|(known, ..)| known == name) else {
        let message = format!("no skill `{name}`; `stophium skills list` lists them");
        return Err(Failure::new(Code::Usage, message));
    };
    let (essentials, rest) = markdown.split_once(FULL_MARK).unwrap_or((markdown, ""));
    let text = if *full {
        [essentials, rest].concat()
    } else {
        essentials.to_owned()
    };
    let text = text.trim_end();
    let json = json!({"name": name, "full": full, "skill": text});
    Ok(Output::new(text, json))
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
        let list = run(&Skills::List).unwrap().text;
        assert!(list.starts_with("core  Drive a page"), "{list}");
    }
}
