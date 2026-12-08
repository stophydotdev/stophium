//! What a person does with an element: wait to see it, click it, fill it, press keys in it.

use crate::element::{Attempt, Need};
use crate::error::Result;
use crate::locator::Locator;

/// Focuses the element and selects everything in it, so what is inserted next replaces it.
const SELECT_ALL: &str = "function () {
  this.focus();
  if (this.isContentEditable) getSelection().selectAllChildren(this); else this.select();
}";

impl Locator<'_> {
    /// Waits until the element is visible.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when it is not visible in time.
    pub fn wait_for(&self) -> Result<()> {
        self.retry("wait_for", |element| element.state(&[Need::Visible]))
    }

    /// Clicks the middle of the element with real mouse events, once it is visible, holds
    /// still, is enabled and is what the click would hit. Scrolls it into view first.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when the element is not ready in time, naming what blocked
    /// it, such as another element covering it.
    pub fn click(&self) -> Result<()> {
        let point = self.retry("click", |element| {
            element
                .state(&[Need::Visible, Need::Enabled])?
                .then(|| element.click_point())
        })?;
        self.page.mouse_click(point.x, point.y)
    }

    /// Replaces the text in an input, textarea or editable element with `value`, once it is
    /// visible, enabled and not read-only: focuses it, selects what is there, and inserts
    /// `value` as typing would, firing `input`. `change` fires when focus leaves, as it does
    /// after typing.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Page`] when the element cannot hold text, such as a checkbox, and
    /// [`crate::Error::Timeout`] when it is not ready in time.
    pub fn fill(&self, value: &str) -> Result<()> {
        self.retry("fill", |element| {
            element
                .state(&[Need::Visible, Need::Enabled, Need::Editable])?
                .then(|| element.call::<()>(SELECT_ALL, &[]).map(Attempt::Done))
        })?;
        if value.is_empty() {
            self.page.keyboard_press("Delete")
        } else {
            self.page.keyboard_insert_text(value)
        }
    }

    /// Focuses the element and presses `key` as [`crate::Page::keyboard_press`] does.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Timeout`] when no element appears in time, [`crate::Error::Page`]
    /// when the key is unknown.
    pub fn press(&self, key: &str) -> Result<()> {
        self.retry("press", |element| {
            element
                .call::<()>("function () { this.focus(); }", &[])
                .map(Attempt::Done)
        })?;
        self.page.keyboard_press(key)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::Error;
    use crate::testing::{launch, open};

    #[test]
    fn a_click_scrolls_to_the_element_and_is_trusted() {
        let browser = launch();
        let page = open(
            &browser,
            "<div style='height:3000px'></div>\
             <button onclick='this.textContent = event.isTrusted + \" \" + (scrollY > 0)'>go</button>",
        );
        let button = page.locator("button");
        button.click().unwrap();
        assert_eq!(button.inner_text().unwrap(), "true true");
    }

    #[test]
    fn fill_replaces_the_text_and_fires_input() {
        let browser = launch();
        let page = open(
            &browser,
            "<input value='old' oninput='document.body.dataset.inputs += event.isTrusted' \
             onkeydown='document.body.dataset.key = event.key'><input type=checkbox>\
             <script>document.body.dataset.inputs = ''</script>",
        );
        let input = page.locator("input").first();
        let value = "document.querySelector('input').value";
        input.fill("new").unwrap();
        assert_eq!(page.evaluate(value).unwrap(), "new");
        input.fill("").unwrap();
        assert_eq!(page.evaluate(value).unwrap(), "");
        input.press("Enter").unwrap();
        assert_eq!(
            page.evaluate("[document.body.dataset.inputs, document.body.dataset.key]")
                .unwrap(),
            serde_json::json!(["truetrue", "Enter"])
        );
        let checkbox = page.locator("input").nth(1).fill("x").unwrap_err();
        assert!(
            matches!(&checkbox, Error::Page(message) if message.contains("<input type=checkbox> cannot be filled")),
            "{checkbox}"
        );
    }

    #[test]
    fn a_click_waits_for_the_element_to_appear_and_be_enabled() {
        let browser = launch();
        let page = open(
            &browser,
            "<script>setTimeout(() => {\
               const button = document.createElement('button');\
               button.disabled = true;\
               button.textContent = 'late';\
               button.onclick = () => button.textContent = 'clicked';\
               document.body.append(button);\
               setTimeout(() => button.disabled = false, 300);\
             }, 300)</script>",
        );
        page.get_by_role("button", "late").click().unwrap();
        assert_eq!(page.locator("button").inner_text().unwrap(), "clicked");
    }

    #[test]
    fn actions_that_cannot_happen_say_what_blocked_them() {
        let browser = launch();
        let page = open(
            &browser,
            "<button onclick='this.textContent = 1'>under</button>\
             <div id='cover' class='modal' style='position:fixed;inset:0'></div>",
        );
        let short = Duration::from_millis(400);
        let covered = page
            .locator("button")
            .with_timeout(short)
            .click()
            .unwrap_err();
        assert!(
            matches!(&covered, Error::Timeout(message)
                if message == r#"click locator("button"): <div id="cover" class="modal"> intercepts pointer events"#),
            "{covered}"
        );
        assert_eq!(page.locator("button").inner_text().unwrap(), "under");
        let missing = page
            .locator("main")
            .with_timeout(short)
            .wait_for()
            .unwrap_err();
        assert!(
            matches!(&missing, Error::Timeout(message)
                if message == r#"wait_for locator("main"): no element matches"#),
            "{missing}"
        );
    }
}
