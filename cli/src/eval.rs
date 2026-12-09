//! `eval`: JavaScript the user allowed, run in the page's own main world, where the page can
//! see what it does. Nothing turns on the `Runtime` domain: `Runtime.evaluate` runs on the
//! frame's session as it is, which pages cannot tell from no DevTools at all.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::allow::Capability;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Ran, Result};
use crate::frame::{Frame, Scope, thrown};

/// The script `eval` runs: on the command line, or read from a file.
#[derive(clap::Args)]
pub(crate) struct Eval {
    /// JavaScript to run in the page. Prints the value of its last expression, after a promise
    /// settles: a string as it is, anything else as JSON.
    #[arg(required_unless_present = "file", conflicts_with = "file")]
    script: Option<String>,
    /// Read the script from this file. Outside the working directory it needs `--allow files`.
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
}

/// Runs the script in the main world of the frame commands work in, once the session allows
/// `eval`, and `files` too for a script file outside the working directory. A script that
/// throws, or a promise that rejects, fails with what it threw; it ran.
pub(crate) fn run(context: &Context, eval: Eval) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let outside = eval.file.as_deref().is_some_and(|path| !inside(path));
    let needed = [Some(Capability::Eval), outside.then_some(Capability::Files)];
    let mut needed = needed.into_iter().flatten();
    if let Some(missing) = needed.find(|needed| !scope.record.allowed.contains(needed)) {
        let session = &context.session;
        let missing = format!("{missing:?}").to_lowercase();
        let denied = format!("session `{session}` was started without `--allow {missing}`");
        return Err(Failure::new(Code::Denied, denied));
    }
    let script = match eval.file {
        Some(path) => fs::read_to_string(&path).map_err(|error| Failure::io(&path, error))?,
        None => eval.script.unwrap_or_default(),
    };
    let frame = &mut scope.frame;
    let mut params = json!({"expression": script, "awaitPromise": true, "returnByValue": true});
    if let Some(fields) = params.as_object_mut().filter(|_| frame.place.inner) {
        fields.insert("contextId".to_owned(), main_world(frame)?);
    }
    let reply = frame.call("Runtime.evaluate", params);
    let reply = reply.map_err(|failure| Failure {
        ran: Ran::Maybe,
        ..failure
    })?;
    scope.save(context)?;
    if let Some(thrown) = thrown(&reply) {
        let threw = Failure::new(Code::Usage, format!("the script threw: {thrown}"));
        return Err(Failure {
            ran: Ran::Yes,
            ..threw
        });
    }
    let result = reply.get("result");
    let value = result.and_then(|result| {
        let plain = result.get("value");
        plain.or_else(|| result.get("unserializableValue"))
    });
    let value = value.cloned().unwrap_or_default();
    Ok(Output {
        text: value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned),
        json: json!({ "value": value }),
    })
}

/// Whether `path` is a file inside the working directory once `..` and symlinks resolve.
fn inside(path: &Path) -> bool {
    let root = std::env::current_dir().and_then(fs::canonicalize);
    let real = fs::canonicalize(path);
    real.is_ok_and(|real| root.is_ok_and(|root| real.starts_with(root)))
}

/// The main world of a frame that shares its session with the frame above it, where
/// `Runtime.evaluate` would otherwise run in the session's root frame. Without the `Runtime`
/// domain only an object's id names the world it lives in: Chromium writes it as
/// `<isolate>.<context>.<object>`, and the frame's document resolves in its main world.
fn main_world(frame: &mut Frame) -> Result<Value> {
    let document = frame.document()?;
    let resolved = frame.call("DOM.resolveNode", json!({"nodeId": document}))?;
    let object = resolved.pointer("/object/objectId").and_then(Value::as_str);
    let context = object.and_then(|object| object.split('.').nth(1)?.parse::<i64>().ok());
    let missing = || Failure::new(Code::Protocol, "the frame's main world has no context id");
    context.map(Value::from).ok_or_else(missing)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{Eval, run};
    use crate::allow::Capability;
    use crate::commands;
    use crate::failure::{Code, Ran};
    use crate::launch::Options;
    use crate::testing::{Session, data_url, options};

    #[test]
    fn scripts_run_in_the_main_world_only_when_the_session_allows_eval() {
        let page = "<title>Shop</title><script>window.shop = {items: 2}</script>";
        let script = |script: &str| Eval {
            script: Some(script.to_owned()),
            file: None,
        };
        let denied = run(&Session::open(page).context, script("document.title")).unwrap_err();
        assert_eq!((denied.code, denied.ran), (Code::Denied, Ran::No));
        assert!(
            denied.message.ends_with("without `--allow eval`"),
            "{denied}"
        );

        let session = Session::new();
        let allowed = Options {
            allowed: vec![Capability::Eval],
            ..options()
        };
        commands::open(&session.context, &data_url(page), &allowed, Duration::ZERO).unwrap();
        let eval = |source: &str| run(&session.context, script(source));
        assert_eq!(eval("document.title").unwrap().text, "Shop");
        let shop = eval("window.shop").unwrap();
        assert_eq!(
            (shop.text, shop.json),
            (r#"{"items":2}"#.to_owned(), json!({"value": {"items": 2}}))
        );
        let promised = eval("new Promise(done => setTimeout(() => done(41 + 1), 50))");
        assert_eq!(promised.unwrap().text, "42");
        let thrown = eval("missing.value").unwrap_err();
        assert_eq!((thrown.code, thrown.ran), (Code::Usage, Ran::Yes));
        let said = "the script threw: ReferenceError: missing is not defined";
        assert_eq!(thrown.message, said);
        let outside = Eval {
            script: None,
            file: Some("/etc/hostname".into()),
        };
        let files = run(&session.context, outside).unwrap_err();
        assert!(
            files.message.ends_with("without `--allow files`"),
            "{files}"
        );
    }
}
