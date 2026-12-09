//! Telling Chromium's messages apart: responses, by the id of the command they answer, and
//! events.

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

/// An event Chromium sent, with the session it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) session: Option<String>,
    pub(crate) params: Value,
}

/// One message from Chromium.
#[derive(Debug)]
pub(super) enum Incoming {
    Response { id: u64, outcome: Outcome },
    Event(Event),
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
            (Some(id), _) => Self::Response {
                id,
                outcome: raw.error.map_or(Ok(raw.result), |error| Err(error.message)),
            },
            (None, Some(method)) => Self::Event(Event {
                method,
                session: raw.session,
                params: raw.params,
            }),
            (None, None) => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Event, Incoming};

    fn response(text: &str) -> Option<(u64, Result<String, String>)> {
        match Incoming::parse(text) {
            Incoming::Response { id, outcome } => Some((id, outcome.map(|raw| raw.to_string()))),
            Incoming::Event(_) | Incoming::Other => None,
        }
    }

    #[test]
    fn responses_events_and_errors_are_told_apart() {
        assert_eq!(
            response(r#"{"id":3,"result":{"frameId":"F"}}"#),
            Some((3, Ok(r#"{"frameId":"F"}"#.to_owned())))
        );
        assert_eq!(response(r#"{"id":5}"#), Some((5, Ok("null".to_owned()))));
        assert_eq!(
            response(r#"{"id":4,"error":{"code":-32000,"message":"No target"}}"#),
            Some((4, Err("No target".to_owned())))
        );
        let Incoming::Event(event) =
            Incoming::parse(r#"{"method":"Page.lifecycleEvent","sessionId":"S","params":{}}"#)
        else {
            panic!("not an event");
        };
        assert_eq!(
            event,
            Event {
                method: "Page.lifecycleEvent".to_owned(),
                session: Some("S".to_owned()),
                params: json!({}),
            }
        );
        assert!(matches!(Incoming::parse("not json"), Incoming::Other));
    }
}
