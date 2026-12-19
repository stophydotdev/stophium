//! Logging in with a saved login: the username and password form, a second page for the
//! password when the site splits them, then a one-time code when the site asks for one.

use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use super::form::Page;
use super::totp::Totp;
use super::vault::Login;
use crate::failure::{Code, Failure, Result};
use crate::state::storage::origin_of;

const USERNAME: &[&str] = &[
    "input[autocomplete~=username]",
    "input[type=email]",
    "input[name*=user i]",
    "input[id*=user i]",
    "input[name*=email i]",
    "input[id*=email i]",
    "input[name*=login i]",
    "input[type=text]",
];
const PASSWORD: &[&str] = &[
    "input[autocomplete~=current-password]",
    "input[type=password]",
];
const ONE_TIME_CODE: &[&str] = &[
    "input[autocomplete~=one-time-code]",
    "input[name*=otp i]",
    "input[id*=otp i]",
    "input[name*=code i]",
    "input[id*=code i]",
    "input[inputmode=numeric]",
];

/// Fills and submits the login form the tab shows, then a one-time code if the site asks.
/// Every secret is typed only while the page is on the login's own origin. Returns whether a
/// one-time code was filled.
pub(crate) fn log_in(page: &mut Page<'_>, login: &Login) -> Result<bool> {
    let usage = |message: String| Failure::new(Code::Usage, message);
    let totp = login
        .totp
        .as_deref()
        .map(Totp::parse)
        .transpose()
        .map_err(usage)?;
    let origin = origin_of(&login.url);
    let origin =
        origin.ok_or_else(|| usage("the login's address is not http or https".to_owned()))?;
    let chosen = &login.selectors;
    let usernames = selectors(chosen.username_selector.as_deref(), USERNAME);
    let passwords = selectors(chosen.password_selector.as_deref(), PASSWORD);
    let submit = chosen.submit_selector.as_deref();
    page.call("DOM.enable", json!({}))?;
    page.call("CSS.enable", json!({}))?;
    let nothing_typed = |failure: Failure| Failure::new(failure.code, failure.message);
    page.on_origin(&origin).map_err(nothing_typed)?;
    let form = page.wait("login form", |page| {
        let found = page.find([&usernames, &passwords])?;
        Ok(found.iter().any(Option::is_some).then_some(found))
    });
    let [username, password] = form.map_err(nothing_typed)?;
    page.on_origin(&origin)?;
    if let Some(username) = username {
        page.type_into(username, &login.username)?;
    }
    let password = match (password, username) {
        (Some(password), _) => password,
        (None, Some(username)) => {
            page.submit(username, submit)?;
            let asked = page.wait("password field", |page| {
                let [found] = page.find([&passwords])?;
                Ok(found)
            })?;
            page.on_origin(&origin)?;
            asked
        }
        (None, None) => return Err(usage("no login fields".to_owned())),
    };
    page.type_into(password, &login.password)?;
    page.submit(password, submit)?;
    let code_field = page.wait("page after the password", |page| {
        Ok(match page.find([ONE_TIME_CODE, &passwords])? {
            [Some(code), _] => Some(Some(code)),
            [None, None] => Some(None),
            [None, Some(_)] => None,
        })
    })?;
    let Some(code_field) = code_field else {
        return Ok(false);
    };
    let totp = totp.ok_or_else(|| {
        let message = "the site asks for a one-time code: save the login with --totp-stdin";
        Failure::maybe_ran(Code::Login, message)
    })?;
    page.on_origin(&origin)?;
    page.type_into(code_field, &fresh_code(&totp))?;
    page.submit(code_field, None)?;
    page.wait("page after the one-time code", |page| {
        let [code] = page.find([ONE_TIME_CODE])?;
        Ok(code.is_none().then_some(()))
    })?;
    Ok(true)
}

fn selectors<'a>(chosen: Option<&'a str>, defaults: &[&'a str]) -> Vec<&'a str> {
    chosen.map_or_else(|| defaults.to_vec(), |selector| vec![selector])
}

/// The code for now, or for the next period when this one ends within three seconds.
fn fresh_code(totp: &Totp) -> String {
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    };
    let left = totp.seconds_left(now());
    if left < 3 {
        thread::sleep(Duration::from_secs(left));
    }
    totp.code(now())
}
