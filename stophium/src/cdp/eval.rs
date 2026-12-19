//! JavaScript run in the page's own main world, where the page can see what it does. Nothing
//! turns on the `Runtime` domain: `Runtime.evaluate` runs on the frame's session as it is,
//! which pages cannot tell from no DevTools at all.

use serde_json::{Value, json};

use crate::cdp::frame::{Frame, thrown};
use crate::failure::{Code, Failure, Ran, Result};

/// Runs `script` in the main world of the frame and returns its `Runtime.RemoteObject`, after a
/// promise settles. A script that throws fails with what it threw; it ran.
pub(crate) fn evaluate(frame: &mut Frame, script: &str) -> Result<Value> {
    let mut params = json!({"expression": script, "awaitPromise": true, "returnByValue": true});
    if let Some(fields) = params.as_object_mut().filter(|_| frame.place.inner) {
        fields.insert("contextId".to_owned(), main_world(frame)?);
    }
    let reply = frame.call("Runtime.evaluate", params);
    let mut reply = reply.map_err(|failure| Failure {
        ran: Ran::Maybe,
        ..failure
    })?;
    if let Some(thrown) = thrown(&reply) {
        let threw = Failure::new(Code::Usage, format!("the script threw: {thrown}"));
        return Err(Failure {
            ran: Ran::Yes,
            ..threw
        });
    }
    Ok(reply.get_mut("result").map_or_default(Value::take))
}

/// The value of a `Runtime.RemoteObject`: as JSON, or as JavaScript writes one that JSON
/// cannot hold, such as `NaN`.
pub(crate) fn value(result: &Value) -> Value {
    let plain = result.get("value");
    let value = plain.or_else(|| result.get("unserializableValue"));
    value.cloned().unwrap_or_default()
}

/// The main world of a frame that shares its session with the frame above it, where
/// `Runtime.evaluate` would otherwise run in the session's root frame. Without the `Runtime`
/// domain only an object's id names the world it lives in: Chromium writes it as
/// `<isolate>.<context>.<object>`, and the frame's document resolves in its main world.
fn main_world(frame: &mut Frame) -> Result<Value> {
    let document = frame.document()?;
    let resolved = frame.call("DOM.resolveNode", json!({"nodeId": document}))?;
    let object = crate::cdp::text(&resolved, "/object/objectId");
    let context = object.and_then(|object| object.split('.').nth(1)?.parse::<i64>().ok());
    let missing = || Failure::new(Code::Protocol, "the frame's main world has no context id");
    context.map(Value::from).ok_or_else(missing)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::cli::allow::Capability;
    use crate::cli::testing::{Session, data_url, run};
    use crate::failure::{Code, Ran};

    #[test]
    fn scripts_run_in_the_main_world_only_when_the_session_allows_eval() {
        let page = "<title>Shop</title><script>window.shop = {items: 2}</script>";
        let denied = run(&Session::open(page).context, &["eval", "document.title"]).unwrap_err();
        assert_eq!((denied.code, denied.ran), (Code::Denied, Ran::No));
        assert!(
            denied.message.ends_with("without `--allow eval`"),
            "{denied}"
        );

        let session = Session::allowing(&[Capability::Eval], &data_url(page));
        let eval = |source: &str| run(&session.context, &["eval", source]);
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
        let files = run(&session.context, &["eval", "--file", "/etc/hostname"]).unwrap_err();
        assert!(
            files.message.ends_with("without `--allow files`"),
            "{files}"
        );
    }
}
