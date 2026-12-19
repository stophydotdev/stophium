//! What the recorder writes: a request that failed or matched, and what the page reported.

use serde_json::{Value, json};

use super::{BODY_BYTES, CONSOLE, Finished, NETWORK, REQUEST, Recording, append};
use crate::cdp::{Connection, text};

impl Finished {
    /// The call for the request's body, and the session it goes to; `None` for a request that
    /// got no response.
    pub(super) fn body(&self) -> Option<(&'static str, Value, &str)> {
        let status = self.request.response.get("status").and_then(Value::as_i64);
        let asked = json!({"requestId": self.id});
        status.map(|_| {
            (
                "Network.getResponseBody",
                asked,
                self.request.session.as_str(),
            )
        })
    }
}

impl Recording {
    /// Writes a request that finished or failed to the console file when it failed; gives
    /// back one that matched, which goes to the network file with its body. A request
    /// canceled before an error status came, as by a navigation, did not fail.
    pub(super) fn ended(&mut self, id: &str, params: &Value) -> Option<Finished> {
        let request = self.pending.remove(id)?;
        let sent = &request.sent;
        let status = request.response.get("status").and_then(Value::as_i64);
        let error = text(params, "/errorText");
        let method = text(sent, "/request/method").unwrap_or_default();
        let url = text(sent, "/request/url").unwrap_or_default();
        let time = sent
            .get("wallTime")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        let tab = self.tabs.get(&request.session).cloned().unwrap_or_default();
        let canceled = params.get("canceled") == Some(&Value::Bool(true));
        let failure = match (status, error) {
            (Some(status), _) if status >= 400 => Some(status.to_string()),
            (_, Some(error)) if !canceled => Some(error.to_owned()),
            _ => None,
        };
        if let Some(failure) = failure {
            let text = format!("{method} {failure}");
            let failed = json!({"time": time, "tab": tab, "level": "error", "source": REQUEST,
                "text": text, "url": url});
            append(&self.folder.join(CONSOLE), &failed).ok();
        }
        self.count(0, usize::from(request.matched));
        let (id, params) = (id.to_owned(), params.clone());
        request.matched.then_some(Finished {
            id,
            tab,
            params,
            request,
        })
    }

    /// Writes a matched request with its body to the network file.
    pub(super) fn write(&self, connection: &mut Connection, finished: Finished) {
        let reply = match finished.body() {
            Some((method, params, session)) => connection.call(method, params, Some(session)),
            None => Ok(Value::Null),
        };
        self.written(finished, &reply.unwrap_or_default());
    }

    /// Writes a matched request to the network file, with the body in `reply`, Chromium's
    /// answer to [`Finished::body`].
    pub(super) fn written(&self, finished: Finished, reply: &Value) {
        let Finished {
            tab,
            params,
            request,
            ..
        } = finished;
        let (sent, response) = (request.sent, request.response);
        let number = |value: &Value, key| value.get(key).and_then(Value::as_f64);
        let status = response.get("status").and_then(Value::as_i64);
        let error = text(&params, "/errorText");
        let method = text(&sent, "/request/method").unwrap_or_default();
        let url = text(&sent, "/request/url").unwrap_or_default();
        let time = number(&sent, "wallTime").unwrap_or_default();
        let body = text(reply, "/body").map(cut);
        let base64 = body.is_some() && reply.get("base64Encoded") == Some(&Value::Bool(true));
        let ms = number(&params, "timestamp").zip(number(&sent, "timestamp"));
        let entry = json!({
            "time": time, "tab": tab, "method": method, "url": url, "status": status,
            "type": text(&sent, "/type").unwrap_or_default(),
            "mime": text(&response, "/mimeType"),
            "size": number(&params, "encodedDataLength"),
            "ms": ms.map(|(ended, started)| (ended - started) * 1000.0),
            "request_headers": object(&sent, "/request/headers"),
            "response_headers": object(&response, "/headers"),
            "base64": base64, "truncated": body.is_some_and(|(_, truncated)| truncated),
        });
        let (posted, body) = (text(&sent, "/request/postData"), body.map(|(body, _)| body));
        let optional = [("post_data", posted), ("error", error), ("body", body)];
        append(&self.folder.join(NETWORK), &with(entry, optional)).ok();
    }

    pub(super) fn logged(&self, session: &str, params: &Value) {
        let entry = params.get("entry").unwrap_or(&Value::Null);
        let at = entry.get("timestamp").and_then(Value::as_f64);
        let Some(at) = at.filter(|at| *at >= self.since) else {
            return;
        };
        let tab = self.tabs.get(session).cloned().unwrap_or_default();
        let field = |key| entry.get(key).cloned().unwrap_or_default();
        let reported = json!({"time": at / 1000.0, "tab": tab, "level": field("level"),
            "source": field("source"), "text": field("text")});
        let reported = with(reported, [("url", text(entry, "/url"))]);
        append(&self.folder.join(CONSOLE), &reported).ok();
    }
}

/// `body` cut to at most [`BODY_BYTES`], and whether it was cut.
pub(in crate::cli::network) fn cut(body: &str) -> (&str, bool) {
    let kept = body.floor_char_boundary(BODY_BYTES);
    (body.get(..kept).unwrap_or_default(), kept < body.len())
}

/// `entry` with each field of `optional` that is there.
fn with<const N: usize>(mut entry: Value, optional: [(&str, Option<&str>); N]) -> Value {
    let present = optional
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.into())));
    if let Value::Object(fields) = &mut entry {
        fields.extend(present);
    }
    entry
}

fn object(value: &Value, pointer: &str) -> Value {
    let found = value.pointer(pointer).filter(|found| found.is_object());
    found.cloned().unwrap_or_else(|| json!({}))
}
