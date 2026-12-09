//! Each tool call as the argv of its session command: the command's words, then flags written
//! `--name=value`, then `--` and the values, so nothing a tool is given can pass for a flag.

use serde_json::Value;

use crate::failure::{Code, Failure, Result};

const ACTIONS: &[&str] = &[
    "click",
    "dblclick",
    "fill",
    "type",
    "press",
    "hover",
    "focus",
    "select",
    "check",
    "uncheck",
    "scroll",
    "scrollintoview",
    "drag",
    "upload",
];
const READS: &[&str] = &["url", "title", "text", "html", "value", "attr"];
const STATES: &[&str] = &["visible", "enabled", "checked"];

/// A tool call's `arguments`.
pub(super) struct Args<'a>(pub(super) &'a Value);

impl Args<'_> {
    /// The argument as text: a string, or a number as JSON writes it.
    pub(super) fn text(&self, key: &str) -> Result<Option<String>> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(Value::Number(number)) => Ok(Some(number.to_string())),
            Some(Value::Bool(_) | Value::Array(_) | Value::Object(_)) => {
                Err(wrong(key, "a string"))
            }
        }
    }

    pub(super) fn required(&self, key: &str) -> Result<String> {
        self.text(key)?.ok_or_else(|| wrong(key, "given"))
    }

    fn flag(&self, key: &str) -> bool {
        self.0.get(key) == Some(&Value::Bool(true))
    }

    pub(super) fn texts(&self, key: &str) -> Result<Vec<String>> {
        let Some(items) = self.0.get(key).filter(|items| !items.is_null()) else {
            return Ok(Vec::new());
        };
        serde_json::from_value(items.clone()).map_err(|_| wrong(key, "an array of strings"))
    }

    fn choice(&self, key: &str, choices: &[&str]) -> Result<String> {
        let chosen = self.text(key)?;
        chosen
            .filter(|chosen| choices.contains(&chosen.as_str()))
            .ok_or_else(|| wrong(key, &format!("one of {}", choices.join(", "))))
    }
}

fn wrong(key: &str, what: &str) -> Failure {
    Failure::new(Code::Usage, format!("`{key}` must be {what}"))
}

/// An argv being built.
pub(super) struct Argv {
    words: Vec<String>,
    values: Vec<String>,
}

impl Argv {
    fn new(words: &[&str]) -> Self {
        Self {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            values: Vec::new(),
        }
    }

    fn flag(mut self, name: &str, on: bool) -> Self {
        if on {
            self.words.push(format!("--{name}"));
        }
        self
    }

    fn option(mut self, name: &str, value: Option<String>) -> Self {
        self.words
            .extend(value.map(|value| format!("--{name}={value}")));
        self
    }

    fn options(mut self, name: &str, values: Vec<String>) -> Self {
        let flags = values.into_iter().map(|value| format!("--{name}={value}"));
        self.words.extend(flags);
        self
    }

    pub(super) fn value(mut self, value: Option<String>) -> Self {
        self.values.extend(value);
        self
    }

    fn values(mut self, values: Vec<String>) -> Self {
        self.values.extend(values);
        self
    }

    pub(super) fn into_vec(mut self) -> Vec<String> {
        if !self.values.is_empty() {
            self.words.push("--".to_owned());
            self.words.append(&mut self.values);
        }
        self.words
    }
}

/// The argv for the tool `name`, one of those that run a single command on a tab, with the
/// `capture` patterns it was given.
pub(super) fn argv(name: &str, args: &Args<'_>) -> Result<Argv> {
    Ok(command(name, args)?.options("capture", args.texts("capture")?))
}

fn command(name: &str, args: &Args<'_>) -> Result<Argv> {
    Ok(match name {
        "snapshot" => Argv::new(&["snapshot"])
            .flag("interactive", args.flag("interactive"))
            .option("max-chars", args.text("max_chars")?),
        "act" => act(args)?,
        "get" => {
            let what = args.choice("what", &[READS, STATES].concat())?;
            let command = if STATES.contains(&what.as_str()) {
                "is"
            } else {
                "get"
            };
            let read = Argv::new(&[command, &what]).value(args.text("ref")?);
            read.value(args.text("name")?)
        }
        "content" => Argv::new(&["content"]).flag("markdown", args.flag("markdown")),
        "screenshot" => Argv::new(&["screenshot"])
            .flag("full", args.flag("full"))
            .flag("marks", args.flag("marks")),
        "wait" => Argv::new(&["wait"])
            .option("ref", args.text("ref")?)
            .option("text", args.text("text")?)
            .option("url", args.text("url")?)
            .option("load", args.text("load")?)
            .option("timeout", args.text("timeout")?)
            .value(args.text("ms")?),
        "tabs" => {
            let action = args.choice("action", &["list", "new", "select", "close"])?;
            let tab = Argv::new(&["tab", &action]);
            match action.as_str() {
                "new" => tab.value(args.text("url")?),
                "select" => tab.value(args.text("tab")?),
                _ => tab,
            }
        }
        "dialog" => {
            let action = args.choice("action", &["accept", "dismiss"])?;
            Argv::new(&["dialog", &action]).value(args.text("text")?)
        }
        "next_page" => Argv::new(&["next-page"]),
        "record_start" => Argv::new(&["record", "start"]).value(args.text("path")?),
        "record_stop" => Argv::new(&["record", "stop"]),
        "trace_start" => {
            Argv::new(&["trace", "start"]).option("categories", args.text("categories")?)
        }
        "trace_stop" => Argv::new(&["trace", "stop"]).value(args.text("path")?),
        "contexts" => {
            let action = args.choice("action", &["new", "close", "list"])?;
            let context = Argv::new(&["context", &action]).option("proxy", args.text("proxy")?);
            context.value(args.text("name")?)
        }
        "challenge" => Argv::new(&["challenge"]),
        "close" => Argv::new(&["close"]),
        "network_requests" => Argv::new(&["network", "requests"])
            .option("match", args.text("match")?)
            .flag("clear", args.flag("clear")),
        "network_responses" => Argv::new(&["network", "responses"])
            .option("match", args.text("match")?)
            .flag("body", args.flag("body")),
        "console" => Argv::new(&["console"]),
        "errors" => Argv::new(&["errors"]),
        _ => return Err(Failure::new(Code::Usage, format!("no tool `{name}`"))),
    })
}

/// Each action takes what it needs, in the order its command reads them; clap refuses any
/// argument an action does not take.
fn act(args: &Args<'_>) -> Result<Argv> {
    let action = args.choice("action", ACTIONS)?;
    let words = Argv::new(&[&action]);
    Ok(match action.as_str() {
        "press" => words.value(args.text("key")?),
        "scroll" => words
            .flag("until-end", args.flag("until_end"))
            .value(args.text("direction")?)
            .value(args.text("pixels")?),
        _ => words
            .value(args.text("ref")?)
            .value(args.text("text")?)
            .values(args.texts("values")?)
            .value(args.text("to")?),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Args, argv};
    use crate::failure::Code;

    fn built(name: &str, args: &serde_json::Value) -> Vec<String> {
        argv(name, &Args(args)).unwrap().into_vec()
    }

    #[test]
    fn values_follow_a_double_dash_so_they_cannot_pass_for_flags() {
        let fill = json!({"action": "fill", "ref": "@e1abc", "text": "--session=other"});
        assert_eq!(
            built("act", &fill),
            ["fill", "--", "@e1abc", "--session=other"]
        );
        let wait = json!({"text": "--url=x", "timeout": 500});
        assert_eq!(
            built("wait", &wait),
            ["wait", "--text=--url=x", "--timeout=500"]
        );
        assert_eq!(
            built("get", &json!({"what": "checked", "ref": "#a"})),
            ["is", "checked", "--", "#a"]
        );
        let open = json!({"action": "open", "ref": "https://example.com"});
        assert_eq!(argv("act", &Args(&open)).err().unwrap().code, Code::Usage);
        let click = json!({"action": "click", "ref": "@e1abc", "capture": ["*/api/*", "--x"]});
        assert_eq!(
            built("act", &click),
            [
                "click",
                "--capture=*/api/*",
                "--capture=--x",
                "--",
                "@e1abc"
            ]
        );
        let responses = json!({"match": "*/items", "body": true});
        assert_eq!(
            built("network_responses", &responses),
            ["network", "responses", "--match=*/items", "--body"]
        );
    }
}
