//! Sessions: attaching to a target, or using the session attached to it before.

use serde_json::{Value, json};

use super::{Connection, field};
use crate::failure::Result;

impl Connection {
    /// A session on the target: the one this connection attached before, while Chromium keeps
    /// it, else a new one. Under a byte cap it turns on the network events the cap counts,
    /// which changes nothing a page can observe.
    pub(crate) fn attach(&mut self, target: &str) -> Result<String> {
        if let Some(session) = self.link.borrow().sessions.get(target) {
            return Ok(session.clone());
        }
        let params = json!({"targetId": target, "flatten": true});
        let attached = self.call("Target.attachToTarget", params, None);
        self.attached(target, attached)
    }

    /// [`Connection::attach`], with `call` sent to the browser at the same time, so both take
    /// one round trip. Returns `call`'s result, and the session or why the attach failed.
    pub(crate) fn attach_with(
        &mut self,
        target: &str,
        (method, params): (&str, Value),
    ) -> Result<(Value, Result<String>)> {
        if self.link.borrow().sessions.contains_key(target) {
            let answer = self.call(method, params, None)?;
            return Ok((answer, self.attach(target)));
        }
        let attach = json!({"targetId": target, "flatten": true});
        let calls = [(method, params), ("Target.attachToTarget", attach)];
        let [answer, attached] = self.together(calls, None)?;
        Ok((answer?, self.attached(target, attached)))
    }

    /// The session in an answer to `Target.attachToTarget`, kept for `target`.
    fn attached(&mut self, target: &str, attached: Result<Value>) -> Result<String> {
        let session = field(&attached?, "/sessionId", "Target.attachToTarget")?;
        (self.link.borrow_mut().sessions).insert(target.to_owned(), session.clone());
        if self.metering() {
            self.call("Network.enable", json!({}), Some(&session))?;
        }
        Ok(session)
    }

    /// Detaches `session` and forgets it, with the calls sent to it early: Chromium does not
    /// report a detach it was asked for.
    pub(crate) fn detach(&mut self, session: &str) -> Result<()> {
        let detach = json!({"sessionId": session});
        self.call("Target.detachFromTarget", detach, None)?;
        let link = &mut *self.link.borrow_mut();
        link.sessions.retain(|_, kept| kept != session);
        link.forget_early(Some(session));
        Ok(())
    }
}
