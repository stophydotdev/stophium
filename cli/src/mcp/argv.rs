//! Each tool call as the argv of its session command, read from the tool's entry in
//! `tools.json`: its `argv` words, each `{name}` standing for the choice given as `name`, or for
//! that choice's `words`; then each argument whose `argv` is a flag, written `--flag=value`;
//! then `--` and each argument whose `argv` is a position, in that order, so nothing a tool is
//! given can pass for a flag. An argument with `for` or `not` goes only with, or only without,
//! one of those choices; a boolean left out takes its schema's `default`.

use serde_json::Value;

use super::tools::Tool;
use crate::failure::{Code, Failure, Result};

/// The argument `key` of a tool call as text: a string, or a number as JSON writes it.
pub(super) fn text(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::Bool(_) | Value::Array(_) | Value::Object(_)) => Err(wrong(key, "a string")),
    }
}

pub(super) fn required(args: &Value, key: &str) -> Result<String> {
    text(args, key)?.ok_or_else(|| wrong(key, "given"))
}

/// Each string of the array argument `key`.
pub(super) fn texts(args: &Value, key: &str) -> Result<Vec<String>> {
    let items = args.get(key).cloned().unwrap_or_default();
    let wrong = |_| wrong(key, "an array of strings");
    let items: Option<_> = serde_json::from_value(items).map_err(wrong)?;
    Ok(items.unwrap_or_default())
}

fn wrong(key: &str, what: &str) -> Failure {
    Failure::new(Code::Usage, format!("`{key}` must be {what}"))
}

/// The argv for a call of `tool` with `args`, with `last` after every other value.
pub(super) fn argv(tool: &Tool, args: &Value, last: Option<String>) -> Result<Vec<String>> {
    let (mut words, mut chosen) = (Vec::new(), String::new());
    for word in &tool.argv {
        let Some(name) = word.strip_prefix('{') else {
            words.push(word.clone());
            continue;
        };
        let name = name.trim_end_matches('}');
        let arg = tool.args.get(name).unwrap_or(&Value::Null);
        chosen = choose(args, name, field(arg, "enum"))?;
        let spelled = field(field(arg, "words"), &chosen).as_str();
        words.extend(spelled.unwrap_or(&chosen).split(' ').map(str::to_owned));
    }
    let mut positions = Vec::new();
    for (name, arg) in tool.args.iter().filter(|(_, arg)| goes(arg, &chosen)) {
        let kind = field(arg, "type");
        let values = || values(args, name, kind == "array");
        match field(arg, "argv") {
            Value::String(flag) if kind == "boolean" => {
                let given = args.get(name).unwrap_or(field(arg, "default"));
                words.extend((given == &Value::Bool(true)).then(|| flag.clone()));
            }
            Value::String(flag) => {
                words.extend(values()?.iter().map(|value| format!("{flag}={value}")));
            }
            Value::Number(at) => positions.push((at.as_u64(), values()?)),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {}
        }
    }
    positions.sort_by_key(|(at, _)| *at);
    let values = positions.into_iter().flat_map(|(_, values)| values);
    let values: Vec<_> = values.chain(last).collect();
    if !values.is_empty() {
        words.push("--".to_owned());
        words.extend(values);
    }
    Ok(words)
}

/// The choice given as `name`, which must be one of `choices`.
fn choose(args: &Value, name: &str, choices: &Value) -> Result<String> {
    let choices = strings(choices);
    let chosen = text(args, name)?.filter(|chosen| choices.contains(&chosen.as_str()));
    chosen.ok_or_else(|| wrong(name, &format!("one of {}", choices.join(", "))))
}

/// Each text the argument `name` gives: every item of an array, or its one text.
fn values(args: &Value, name: &str, array: bool) -> Result<Vec<String>> {
    if array {
        return texts(args, name);
    }
    Ok(text(args, name)?.into_iter().collect())
}

/// Whether the argument goes with the tool's choice.
fn goes(arg: &Value, chosen: &str) -> bool {
    let listed = |key| strings(field(arg, key)).contains(&chosen);
    (field(arg, "for").is_null() || listed("for")) && !listed("not")
}

fn strings(list: &Value) -> Vec<&str> {
    let items = list.as_array().into_iter().flatten();
    items.filter_map(Value::as_str).collect()
}

/// The value of `key` in the object `value`, or `null`.
fn field<'v>(value: &'v Value, key: &str) -> &'v Value {
    value.get(key).unwrap_or(&Value::Null)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::argv;
    use crate::failure::Code;
    use crate::mcp::tools;

    #[test]
    fn values_follow_a_double_dash_so_they_cannot_pass_for_flags() {
        let cases = json!([
            ["act", {"action": "fill", "ref": "@e1", "text": "--session=x"}, "fill -- @e1 --session=x"],
            ["wait", {"text": "--url=x", "timeout": 500}, "wait --text=--url=x --timeout=500"],
            ["get", {"what": "checked", "ref": "#a"}, "is checked -- #a"],
            ["act", {"action": "click", "ref": "@e1", "capture": ["*/api/*", "--x"]},
                "click --capture=*/api/* --capture=--x -- @e1"],
            ["act", {"action": "press", "key": "Enter", "ref": "@e1"}, "press -- Enter"],
            ["act", {"action": "scroll", "direction": "down", "pixels": 500, "to": "x"},
                "scroll -- down 500"],
            ["act", {"action": "scroll", "ref": "@e1", "until_end": true}, "scroll --until-end -- @e1"],
            ["act", {"action": "scroll", "ref": "#log", "direction": "up"}, "scroll -- #log up"],
            ["act", {"action": "type", "text": "-x"}, "type -- -x"],
            ["tabs", {"action": "select", "tab": "AB12", "url": "x"}, "tab select -- AB12"],
            ["network_responses", {"match": "*/items", "body": true},
                "network responses --body --match=*/items"],
            ["screenshot", {"full": true}, "screenshot --full"],
            ["snapshot", {}, "snapshot --interactive"],
            ["snapshot", {"interactive": false}, "snapshot"],
            ["tabs", {"action": "window", "url": "https://a"}, "window new -- https://a"],
            ["get", {"what": "styles", "ref": "#a", "properties": ["color"], "name": "x"},
                "get styles -- #a color"],
            ["set", {"what": "geo", "latitude": 1.5, "longitude": -2, "width": 3},
                "set geo -- 1.5 -2"],
            ["network_route", {"action": "route", "pattern": "*/api/*", "headers": ["a:b"]},
                "network route --header=a:b -- */api/*"],
        ]);
        for case in cases.as_array().unwrap() {
            let tool = tools::find(case[0].as_str().unwrap()).unwrap();
            assert_eq!(argv(&tool, &case[1], None).unwrap().join(" "), case[2]);
        }
        let open = json!({"action": "open", "ref": "https://example.com"});
        let act = tools::find("act").unwrap();
        assert_eq!(argv(&act, &open, None).unwrap_err().code, Code::Usage);
        let shot = tools::find("screenshot").unwrap();
        let shot = argv(&shot, &json!({"full": true}), Some("a b".to_owned())).unwrap();
        assert_eq!(shot, ["screenshot", "--full", "--", "a b"]);
    }
}
