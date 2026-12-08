//! What a locator reads from its element: visibility, text and attributes.

use serde_json::json;

use crate::element::{Attempt, Need};
use crate::error::Result;
use crate::locator::Locator;

impl Locator<'_> {
    /// Whether the element is visible now, without waiting. `false` when nothing matches.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Page`] when several elements match.
    pub fn is_visible(&self) -> Result<bool> {
        let Some(element) = self.find()? else {
            return Ok(false);
        };
        Ok(matches!(
            element.state(&[Need::Visible])?,
            Attempt::Done(())
        ))
    }

    /// The element's rendered text, as `innerText` gives it, once it exists.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when no element appears in time, [`crate::Error::Page`]
    /// when several match.
    pub fn inner_text(&self) -> Result<String> {
        self.retry("inner_text", |element| {
            element
                .call("function () { return this.innerText; }", &[])
                .map(Attempt::Done)
        })
    }

    /// All the text in the element, hidden or not, as `textContent` gives it, once it exists.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when no element appears in time, [`crate::Error::Page`]
    /// when several match.
    pub fn text_content(&self) -> Result<String> {
        self.retry("text_content", |element| {
            element
                .call("function () { return this.textContent; }", &[])
                .map(Attempt::Done)
        })
    }

    /// The element's attribute `name`, once the element exists. `None` when it lacks one.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when no element appears in time, [`crate::Error::Page`]
    /// when several match.
    pub fn get_attribute(&self, name: &str) -> Result<Option<String>> {
        self.retry("get_attribute", |element| {
            element
                .call(
                    "function (name) { return this.getAttribute(name); }",
                    &[json!(name)],
                )
                .map(Attempt::Done)
        })
    }
}
