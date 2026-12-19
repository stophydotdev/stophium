//! Telling Chromium's messages apart: answers, by the id of the command they answer, and
//! events.

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use super::Event;
use crate::failure::{self, Code, Failure};

/// One message from Chromium.
#[derive(Debug)]
pub(super) enum Incoming {
    /// The answer to the command with this id.
    Answer(u64, Outcome),
    Event(Event),
    /// A control frame, an event the byte meter took, or text that is not a message.
    Other,
}

/// A command's result, still as JSON text so the caller reads it into the type it wants, or
/// Chromium's error message.
pub(super) type Outcome = Result<Box<RawValue>, String>;

#[derive(Deserialize)]
struct Raw {
    id: Option<u64>,
    method: Option<String>,
    #[serde(rename = "sessionId")]
    session: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Box<RawValue>,
    error: Option<RawError>,
}

#[derive(Deserialize)]
struct RawError {
    message: String,
}

impl Incoming {
    pub(super) fn parse(text: &str) -> Self {
        let Ok(raw) = serde_json::from_str::<Raw>(text) else {
            return Self::Other;
        };
        match (raw.id, raw.method) {
            (Some(id), _) => Self::Answer(id, raw.error.map_or(Ok(raw.result), |e| Err(e.message))),
            (None, Some(method)) => Self::Event(Event {
                method,
                session: raw.session,
                params: raw.params,
                size: text.len(),
            }),
            (None, None) => Self::Other,
        }
    }
}

impl Event {
    /// An event as a test makes one, from no message.
    #[cfg(test)]
    pub(crate) fn made(method: &str, session: &str, params: Value) -> Self {
        Self {
            method: method.to_owned(),
            session: Some(session.to_owned()),
            params,
            size: 0,
        }
    }
}

/// The string at `pointer` in `value`, if there is one.
pub(crate) fn text<'v>(value: &'v Value, pointer: &str) -> Option<&'v str> {
    value.pointer(pointer)?.as_str()
}

/// The string at `pointer` in the reply to `method`, or a `protocol` failure.
pub(crate) fn field(reply: &Value, pointer: &str, method: &str) -> failure::Result<String> {
    let value = text(reply, pointer).map(str::to_owned);
    value.ok_or_else(|| Failure::new(Code::Protocol, format!("{method} returned no {pointer}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Event, Incoming};

    #[test]
    fn responses_events_and_errors_are_told_apart() {
        let answer = |text| match Incoming::parse(text) {
            Incoming::Answer(id, outcome) => Some((id, outcome.map(|raw| raw.to_string()))),
            Incoming::Event(_) | Incoming::Other => None,
        };
        let frame = Ok(r#"{"frameId":"F"}"#.to_owned());
        assert_eq!(
            answer(r#"{"id":3,"result":{"frameId":"F"}}"#),
            Some((3, frame))
        );
        assert_eq!(answer(r#"{"id":5}"#), Some((5, Ok("null".to_owned()))));
        let error = r#"{"id":4,"error":{"code":-32000,"message":"No target"}}"#;
        assert_eq!(answer(error), Some((4, Err("No target".to_owned()))));
        let event = r#"{"method":"Page.lifecycleEvent","sessionId":"S","params":{}}"#;
        let Incoming::Event(event) = Incoming::parse(event) else {
            panic!("not an event");
        };
        let session = Some("S".to_owned());
        let method = "Page.lifecycleEvent".to_owned();
        assert_eq!(
            event,
            Event {
                method,
                session,
                params: json!({}),
                size: event.size,
            }
        );
        assert!(matches!(Incoming::parse("not json"), Incoming::Other));
    }
}
