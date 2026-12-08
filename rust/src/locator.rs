//! Locators: describe an element the way a person would, find it again each time it is used,
//! and wait until it can be used.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::element::{self, Attempt, Element};
use crate::error::{Error, Result};
use crate::page::Page;

/// How long an action waits for its element unless [`Locator::with_timeout`] says otherwise.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The pause between tries while an action waits.
const RETRY_PAUSE: Duration = Duration::from_millis(50);

/// Finds every element the steps match, in document order. Runs in the isolated world.
const QUERY: &str = include_str!("query.js");

#[derive(Clone, Serialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Css(String),
    Text(String),
    Role { role: String, name: String },
    Nth(usize),
}

/// Elements on a [`Page`], described by CSS, text or role and found again each time the
/// locator is used, so it outlives re-renders and navigation.
///
/// Actions wait for their element, like Playwright's. [`Locator::click`] waits until exactly
/// one element matches and it is visible, holds still for two animation frames, is enabled,
/// and is what the click would hit; [`Locator::fill`] waits until it is editable too.
/// They give up after 30 seconds, or what [`Locator::with_timeout`] sets, with
/// [`Error::Timeout`] saying what they were still waiting for. A locator that matches several
/// elements fails at once with [`Error::Page`]; narrow it, or pick one with
/// [`Locator::nth`].
///
/// Every query runs in the isolated world, so the page sees neither the script nor its
/// results.
#[derive(Clone)]
pub struct Locator<'p> {
    pub(crate) page: &'p Page<'p>,
    steps: Vec<Step>,
    timeout: Duration,
}

impl Page<'_> {
    /// Elements that match the CSS selector `css`.
    #[must_use]
    pub fn locator(&self, css: &str) -> Locator<'_> {
        Locator::on(self, Step::Css(css.to_owned()))
    }

    /// The innermost elements whose text contains `text`, ignoring case and runs of
    /// whitespace. Text in scripts and styles does not count.
    #[must_use]
    pub fn get_by_text(&self, text: &str) -> Locator<'_> {
        Locator::on(self, Step::Text(text.to_owned()))
    }

    /// Visible elements with the ARIA `role`, written in lowercase such as `button` or
    /// `link`, whose accessible name contains `name`, ignoring case. `""` matches any name.
    /// Roles come from the `role` attribute or the element's tag; names from `aria-label`,
    /// labels, `alt`, or the element's text.
    #[must_use]
    pub fn get_by_role(&self, role: &str, name: &str) -> Locator<'_> {
        Locator::on(self, role_step(role, name))
    }
}

impl<'p> Locator<'p> {
    fn on(page: &'p Page<'p>, step: Step) -> Self {
        Self {
            page,
            steps: vec![step],
            timeout: TIMEOUT,
        }
    }

    fn then(&self, step: Step) -> Self {
        let mut next = self.clone();
        next.steps.push(step);
        next
    }

    /// Elements inside these that match the CSS selector `css`.
    #[must_use]
    pub fn locator(&self, css: &str) -> Self {
        self.then(Step::Css(css.to_owned()))
    }

    /// Elements inside these that [`Page::get_by_text`] would find.
    #[must_use]
    pub fn get_by_text(&self, text: &str) -> Self {
        self.then(Step::Text(text.to_owned()))
    }

    /// Elements inside these that [`Page::get_by_role`] would find.
    #[must_use]
    pub fn get_by_role(&self, role: &str, name: &str) -> Self {
        self.then(role_step(role, name))
    }

    /// The match at `index`, counting from 0 in document order.
    #[must_use]
    pub fn nth(&self, index: usize) -> Self {
        self.then(Step::Nth(index))
    }

    /// The first match in document order.
    #[must_use]
    pub fn first(&self) -> Self {
        self.nth(0)
    }

    /// The same elements, with actions waiting at most `timeout` for them.
    #[must_use]
    pub fn with_timeout(&self, timeout: Duration) -> Self {
        Self {
            timeout,
            ..self.clone()
        }
    }

    /// How many elements match now, without waiting.
    ///
    /// # Errors
    ///
    /// [`Error::Page`] when the CSS selector is invalid.
    pub fn count(&self) -> Result<usize> {
        let count = self
            .page
            .evaluate(&format!("({QUERY})({}).length", json!(self.steps)))?;
        serde_json::from_value(count).map_err(|error| Error::Page(error.to_string()))
    }

    /// Tries `attempt` on the one matching element until it is done or the timeout passes.
    pub(crate) fn retry<T>(
        &self,
        action: &str,
        mut attempt: impl FnMut(&Element<'p>) -> Result<Attempt<T>>,
    ) -> Result<T> {
        let deadline = Instant::now() + self.timeout;
        poll(deadline, &format!("{action} {self}"), || {
            match self.find()? {
                Some(element) => attempt(&element),
                None => Ok(Attempt::Waiting("no element matches".to_owned())),
            }
        })
    }

    /// The one element that matches now, if any.
    pub(crate) fn find(&self) -> Result<Option<Element<'p>>> {
        let expression = format!(
            "((found) => found.length > 1 ? found.length : found[0] ?? null)(({QUERY})({}))",
            json!(self.steps)
        );
        let found = element::evaluate_handle(self.page, &expression)?;
        if let Some(count) = found.get("value").and_then(Value::as_u64) {
            return Err(Error::Page(format!(
                "{self} matches {count} elements: narrow it, or pick one with nth or first"
            )));
        }
        Ok(found
            .get("objectId")
            .and_then(Value::as_str)
            .map(|object| Element::new(self.page, object.to_owned())))
    }
}

/// Tries `attempt` until it is done or `deadline` passes, then fails with why it still
/// waited. DevTools errors, as when a navigation takes the element away mid-try, count as
/// waiting; errors from script do not.
fn poll<T>(
    deadline: Instant,
    action: &str,
    mut attempt: impl FnMut() -> Result<Attempt<T>>,
) -> Result<T> {
    loop {
        let waiting = match attempt() {
            Ok(Attempt::Done(value)) => return Ok(value),
            Ok(Attempt::Waiting(reason))
            | Err(Error::Protocol {
                message: reason, ..
            }) => reason,
            Err(error) => return Err(error),
        };
        if Instant::now() >= deadline {
            return Err(Error::Timeout(format!("{action}: {waiting}")));
        }
        thread::sleep(RETRY_PAUSE);
    }
}

fn role_step(role: &str, name: &str) -> Step {
    Step::Role {
        role: role.to_owned(),
        name: name.to_owned(),
    }
}

/// Written the way the locator was built, such as `locator("form").get_by_text("Send")`.
impl fmt::Display for Locator<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for step in &self.steps {
            write!(f, "{separator}{step}")?;
            separator = ".";
        }
        Ok(())
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Css(css) => write!(f, "locator({css:?})"),
            Self::Text(text) => write!(f, "get_by_text({text:?})"),
            Self::Role { role, name } => write!(f, "get_by_role({role:?}, {name:?})"),
            Self::Nth(0) => f.write_str("first()"),
            Self::Nth(index) => write!(f, "nth({index})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::testing::{launch, open};

    const SHOP: &str = r#"<nav><a href="/home">Home</a> <a href="/plans" aria-label="Pricing plans">$</a></nav>
        <form><label>Email <input name="email"></label>
        <button type="submit">Sign
          in</button><button hidden>Sign in</button></form>
        <ul><li>one</li><li>two <b>Three</b></li></ul>
        <script>document.write('<p>sign in later</p>')</script>"#;

    #[test]
    fn locators_find_by_css_text_and_role() {
        let browser = launch();
        let page = open(&browser, SHOP);
        assert_eq!(page.locator("li").count().unwrap(), 2);
        assert_eq!(page.locator("li").nth(1).inner_text().unwrap(), "two Three");
        assert_eq!(page.get_by_text("three").text_content().unwrap(), "Three");
        assert_eq!(page.get_by_text("later").count().unwrap(), 1);
        let pricing = page.get_by_role("link", "pricing");
        assert_eq!(
            pricing.get_attribute("href").unwrap().as_deref(),
            Some("/plans")
        );
        let email = page.get_by_role("textbox", "email");
        assert_eq!(
            email.get_attribute("name").unwrap().as_deref(),
            Some("email")
        );
        assert_eq!(email.get_attribute("type").unwrap(), None);
        let sign_in = page.locator("form").get_by_role("button", "SIGN IN");
        assert_eq!(sign_in.count().unwrap(), 1);
        assert!(sign_in.is_visible().unwrap());
        assert!(!page.locator("button[hidden]").is_visible().unwrap());
        assert!(!page.locator("table").is_visible().unwrap());
    }

    #[test]
    fn a_locator_for_several_elements_names_itself_and_fails() {
        let browser = launch();
        let page = open(&browser, SHOP);
        let items = page.locator("ul").get_by_role("listitem", "").first();
        assert_eq!(
            items.to_string(),
            r#"locator("ul").get_by_role("listitem", "").first()"#
        );
        let several = page.get_by_text("sign in").text_content().unwrap_err();
        assert!(
            matches!(&several, Error::Page(message)
                if message == r#"get_by_text("sign in") matches 3 elements: narrow it, or pick one with nth or first"#),
            "{several}"
        );
    }
}
