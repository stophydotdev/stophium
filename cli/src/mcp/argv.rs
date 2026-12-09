//! Each tool call as the argv of its session command, read from the tool's entry in
//! `tools.json`: its `argv` words, each `{name}` standing for the choice given as `name`, or for
//! that choice's `words`; then each argument whose `argv` is a flag, written `--flag=value`;
//! then `--` and each argument whose `argv` is a position, in that order, so nothing a tool is
//! given can pass for a flag. An argument with `for` or `not` goes only with, or only without,
//! one of those choices.

use serde_json::{Map, Value};

use super::tools::field;
use crate::failure::{Code, Failure, Result};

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

    /// Each item of an array argument, or the one text of another.
    fn values(&self, key: &str, many: bool) -> Result<Vec<String>> {
        if many {
            self.texts(key)
        } else {
            Ok(self.text(key)?.into_iter().collect())
        }
    }

    pub(super) fn texts(&self, key: &str) -> Result<Vec<String>> {
        let Some(items) = self.0.get(key).filter(|items| !items.is_null()) else {
            return Ok(Vec::new());
        };
        serde_json::from_value(items.clone()).map_err(|_| wrong(key, "an array of strings"))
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
    fn new(words: Vec<String>) -> Self {
        Self {
            words,
            values: Vec::new(),
        }
    }

    fn flag(mut self, flag: &str, on: bool) -> Self {
        if on {
            self.words.push(flag.to_owned());
        }
        self
    }

    fn options(mut self, flag: &str, values: Vec<String>) -> Self {
        let flags = values.into_iter().map(|value| format!("{flag}={value}"));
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

/// The argv for `tool`, an entry of the tool table.
pub(super) fn argv(tool: &Value, args: &Args<'_>) -> Result<Argv> {
    let empty = Map::new();
    let declared = field(tool, "args").as_object().unwrap_or(&empty);
    let mut words = Vec::new();
    let mut chosen = None;
    for word in strings(field(tool, "argv")) {
        let Some(name) = word
            .strip_prefix('{')
            .and_then(|word| word.strip_suffix('}'))
        else {
            words.push(word.to_owned());
            continue;
        };
        let (choice, spelled) = choose(args, name, declared.get(name).unwrap_or(&Value::Null))?;
        words.extend(spelled.split(' ').map(str::to_owned));
        chosen = Some(choice);
    }
    let mut built = Argv::new(words);
    let mut positions = Vec::new();
    for (name, arg) in declared
        .iter()
        .filter(|(_, arg)| goes(arg, chosen.as_deref()))
    {
        let kind = field(arg, "type").as_str();
        let many = kind == Some("array");
        match field(arg, "argv") {
            Value::String(flag) if kind == Some("boolean") => {
                built = built.flag(flag, args.flag(name));
            }
            Value::String(flag) => built = built.options(flag, args.values(name, many)?),
            Value::Number(at) => positions.push((at.as_u64(), args.values(name, many)?)),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {}
        }
    }
    positions.sort_by_key(|(at, _)| *at);
    Ok(positions
        .into_iter()
        .fold(built, |built, (_, values)| built.values(values)))
}

/// The chosen value of the choice argument `name`, and the command words it stands for.
fn choose(args: &Args<'_>, name: &str, arg: &Value) -> Result<(String, String)> {
    let choices = strings(field(arg, "enum"));
    let chosen = args.text(name)?;
    let chosen = chosen
        .filter(|chosen| choices.contains(&chosen.as_str()))
        .ok_or_else(|| wrong(name, &format!("one of {}", choices.join(", "))))?;
    let spelled = field(field(arg, "words"), &chosen).as_str();
    let spelled = spelled.unwrap_or(&chosen).to_owned();
    Ok((chosen, spelled))
}

/// Whether the argument goes with the tool's choice.
fn goes(arg: &Value, chosen: Option<&str>) -> bool {
    let listed = |key| strings(field(arg, key)).contains(&chosen.unwrap_or_default());
    (field(arg, "for").is_null() || listed("for")) && !listed("not")
}

fn strings(list: &Value) -> Vec<&str> {
    let items = list.as_array().into_iter().flatten();
    items.filter_map(Value::as_str).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Args, argv};
    use crate::failure::Code;
    use crate::mcp::tools;

    fn built(name: &str, args: &serde_json::Value) -> Vec<String> {
        let tool = tools::find(name).unwrap();
        argv(&tool, &Args(args)).unwrap().into_vec()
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
        let act = tools::find("act").unwrap();
        assert_eq!(argv(&act, &Args(&open)).err().unwrap().code, Code::Usage);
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
        let press = json!({"action": "press", "key": "Enter", "ref": "@e1abc"});
        assert_eq!(built("act", &press), ["press", "--", "Enter"]);
        let scroll = json!({"action": "scroll", "direction": "down", "pixels": 500, "to": "x"});
        assert_eq!(built("act", &scroll), ["scroll", "--", "down", "500"]);
        let select = json!({"action": "select", "tab": "AB12", "url": "x"});
        assert_eq!(built("tabs", &select), ["tab", "select", "--", "AB12"]);
        let responses = json!({"match": "*/items", "body": true});
        assert_eq!(
            built("network_responses", &responses),
            ["network", "responses", "--body", "--match=*/items"]
        );
    }
}
