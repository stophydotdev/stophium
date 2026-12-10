//! Sessions: attaching to a target, or using the session attached to it before.

use serde_json::{Value, json};

use super::{Connection, field};
use crate::failure::Result;

impl Connection {
    /// A session on the target: the one this connection attached before, while Chromium keeps
    /// it, else a new one.
    pub(crate) fn attach(&mut self, target: &str) -> Result<String> {
        if let Some(session) = self.link.borrow().sessions.get(target) {
            return Ok(session.clone());
        }
        let params = json!({"targetId": target, "flatten": true});
        let attached = self.call("Target.attachToTarget", params, None);
        self.attached(target, attached)
    }

    /// The session in an answer to `Target.attachToTarget`, kept for `target`.
    fn attached(&mut self, target: &str, attached: Result<Value>) -> Result<String> {
        let session = field(&attached?, "/sessionId", "Target.attachToTarget")?;
        (self.link.borrow_mut().sessions).insert(target.to_owned(), session.clone());
        Ok(session)
    }
}
