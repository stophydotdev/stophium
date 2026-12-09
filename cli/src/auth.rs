//! The `auth` command: a vault of logins, sealed with the keychain's key, and logging in with
//! one. Passwords and TOTP secrets come in only on stdin and never leave in any output.

use std::io::{self, BufRead as _};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::commands::{Context, Output, current, remember};
use crate::failure::{Code, Failure, Result};
use crate::form::Page;
use crate::launch::Options;
use crate::login;
use crate::page;
use crate::sealed::{self, Key};
use crate::storage::origin_of;
use crate::tab;
use crate::totp::Totp;
use crate::vault::{Login, Vault};

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Save a login. The password is the first line of stdin, a TOTP secret the second.
    Save(Save),
    /// Log in with a saved login in the session's tab, starting the browser if needed.
    Login(LogIn),
    /// List saved logins.
    List,
    /// Print a saved login's address, username and options, never its secrets.
    Show { name: String },
    /// Delete a saved login.
    Delete { name: String },
}

/// Selectors that name the form's fields when the attributes do not.
#[derive(clap::Args)]
#[expect(
    clippy::struct_field_names,
    reason = "clap makes each field's name its flag, and these match agent-browser's flags"
)]
pub(crate) struct Selectors {
    /// The username field.
    #[arg(long)]
    username_selector: Option<String>,
    /// The password field.
    #[arg(long)]
    password_selector: Option<String>,
    /// The element to click to submit. Enter submits otherwise.
    #[arg(long)]
    submit_selector: Option<String>,
}

#[derive(clap::Args)]
pub(crate) struct Save {
    name: String,
    /// The login page's address.
    #[arg(long)]
    url: String,
    #[arg(long)]
    username: String,
    /// Read the password from stdin. Required: a password is never an argument.
    #[arg(long, required = true)]
    password_stdin: bool,
    /// Read a TOTP secret, base32 or an otpauth:// URI, from the next line of stdin.
    #[arg(long)]
    totp_stdin: bool,
    #[command(flatten)]
    selectors: Selectors,
}

#[derive(clap::Args)]
pub(crate) struct LogIn {
    name: String,
    /// Fill the page the tab shows, once it is on the login's origin, instead of opening it.
    #[arg(long)]
    no_navigate: bool,
    #[command(flatten)]
    selectors: Selectors,
    #[command(flatten)]
    launch: crate::Launch,
}

pub(crate) fn run(context: &Context, action: Action) -> Result<Output> {
    let vault = Vault::from_env()?;
    let key = sealed::required_key()?;
    match action {
        Action::Save(save) => saved(&vault, &key, save),
        Action::Login(args) => log_in(context, &vault, &key, args),
        Action::List => list(&vault, &key),
        Action::Show { name } => {
            let login = vault.load(&name, &key)?;
            let totp = if login.totp.is_some() { "yes" } else { "no" };
            Ok(Output {
                text: format!(
                    "url: {}\nusername: {}\ntotp: {totp}",
                    login.url, login.username
                ),
                json: describe(&name, &login),
            })
        }
        Action::Delete { name } => {
            let deleted = vault.delete(&name)?;
            let text = if deleted { "deleted" } else { "there was no" };
            Ok(Output {
                text: format!("{text} login `{name}`"),
                json: json!({"name": name, "deleted": deleted}),
            })
        }
    }
}

/// Saves a login whose password, and TOTP secret if asked for, are lines of stdin.
fn saved(vault: &Vault, key: &Key, save: Save) -> Result<Output> {
    if origin_of(&save.url).is_none() {
        return Err(Failure::new(
            Code::Usage,
            "--url must be an http or https address",
        ));
    }
    let mut stdin = io::stdin().lock().lines();
    let mut line = |what| {
        let line = stdin.next().transpose().ok().flatten().unwrap_or_default();
        let line = line.trim_end_matches('\r').to_owned();
        Some(line)
            .filter(|line| !line.is_empty())
            .ok_or_else(|| Failure::new(Code::Usage, format!("stdin has no {what} line")))
    };
    let password = line("password")?;
    let totp = save.totp_stdin.then(|| line("TOTP secret")).transpose()?;
    if let Some(secret) = &totp {
        Totp::parse(secret).map_err(|error| Failure::new(Code::Usage, error))?;
    }
    let login = Login {
        url: save.url,
        username: save.username,
        password,
        totp,
        username_selector: save.selectors.username_selector,
        password_selector: save.selectors.password_selector,
        submit_selector: save.selectors.submit_selector,
        saved: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
    };
    vault.save(&save.name, &login, key)?;
    Ok(Output {
        text: format!("saved login `{}` for {}", save.name, login.url),
        json: describe(&save.name, &login),
    })
}

fn log_in(context: &Context, vault: &Vault, key: &Key, args: LogIn) -> Result<Output> {
    let mut login = vault.load(&args.name, key)?;
    let chosen = args.selectors;
    login.username_selector = chosen.username_selector.or(login.username_selector);
    login.password_selector = chosen.password_selector.or(login.password_selector);
    login.submit_selector = chosen.submit_selector.or(login.submit_selector);
    let options = args.launch.options();
    let start = (!args.no_navigate).then_some(&options);
    log_in_with(context, &args.name, &login, start)
}

/// Logs in on the session's tab: after opening the login page with `start`, which also
/// starts the browser if needed, or on the page the tab shows when `start` is `None`.
fn log_in_with(
    context: &Context,
    name: &str,
    login: &Login,
    start: Option<&Options>,
) -> Result<Output> {
    let (mut record, mut connection, chosen) = match start {
        Some(options) => {
            let (record, mut connection, _) = context.store.open(&context.session, options)?;
            let tabs = tab::list(&mut connection)?;
            let chosen = tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?;
            (record, connection, chosen)
        }
        None => current(context)?,
    };
    let attached = tab::attach(&mut connection, &chosen)?;
    if start.is_some() {
        page::goto(&mut connection, &attached, &login.url)?;
    }
    let mut form = Page {
        connection: &mut connection,
        session: &attached.session,
        frame: &attached.frame,
    };
    let one_time_code = login::log_in(&mut form, login)?;
    let mut output = remember(context, &mut record, &mut connection, &chosen.id)?;
    output.text = format!("logged in with `{name}`\n{}", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("login".to_owned(), name.into());
        fields.insert("oneTimeCode".to_owned(), one_time_code.into());
    }
    Ok(output)
}

fn list(vault: &Vault, key: &Key) -> Result<Output> {
    let mut lines = Vec::new();
    let mut entries = Vec::new();
    for name in vault.names()? {
        let login = vault.load(&name, key)?;
        lines.push(format!("{name}  {}  {}", login.username, login.url));
        entries.push(describe(&name, &login));
    }
    Ok(Output {
        text: lines.join("\n"),
        json: Value::Array(entries),
    })
}

/// Everything about a login except its password and TOTP secret.
fn describe(name: &str, login: &Login) -> Value {
    json!({
        "name": name,
        "url": login.url,
        "username": login.username,
        "totp": login.totp.is_some(),
        "usernameSelector": login.username_selector,
        "passwordSelector": login.password_selector,
        "submitSelector": login.submit_selector,
        "saved": login.saved,
    })
}

#[cfg(test)]
mod tests {
    use super::log_in_with;
    use crate::commands::{Context, close};
    use crate::failure::Code;
    use crate::identity::{Identity, random_seed};
    use crate::launch::Options;
    use crate::login_site::{self, PASSWORD, SECRET, USERNAME};
    use crate::session::Store;
    use crate::vault::Login;

    fn login(url: String, totp: Option<&str>) -> Login {
        Login {
            url,
            username: USERNAME.to_owned(),
            password: PASSWORD.to_owned(),
            totp: totp.map(str::to_owned),
            username_selector: None,
            password_selector: None,
            submit_selector: None,
            saved: 0,
        }
    }

    #[test]
    fn a_saved_login_signs_in_past_decoys_and_a_one_time_code() {
        let site = login_site::start();
        let chrome = std::env::var_os("STOPHIUM_CHROME")
            .expect("set STOPHIUM_CHROME to a stophium or Chromium binary to run browser tests");
        let options = Options {
            identity: Identity {
                chrome: chrome.into(),
                ..Identity::default()
            },
            ..Options::default()
        };
        let dir = std::env::temp_dir().join(format!("stophium-auth-{:016x}", random_seed()));
        let context = Context {
            store: Store::at(dir.join("sessions")),
            session: "auth".to_owned(),
            tab: None,
        };

        let without_code = login(format!("{site}/login"), None);
        let asked = log_in_with(&context, "site", &without_code, Some(&options));
        let asked = asked.unwrap_err();
        assert_eq!(asked.code, Code::Login, "{}", asked.message);
        assert!(asked.message.contains("one-time code"), "{}", asked.message);

        let full = login(format!("{site}/login"), Some(SECRET));
        let output = log_in_with(&context, "site", &full, Some(&options)).unwrap();
        assert_eq!(output.json["url"], format!("{site}/account"));
        assert_eq!(output.json["oneTimeCode"], true);
        let printed = format!("{}{}", output.text, output.json);
        assert!(!printed.contains(PASSWORD) && !printed.contains(SECRET));

        let elsewhere = login("https://elsewhere.test/login".to_owned(), Some(SECRET));
        let refused = log_in_with(&context, "elsewhere", &elsewhere, None).unwrap_err();
        assert_eq!(refused.code, Code::Login);
        assert!(!refused.message.contains(PASSWORD));
        close(&context).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}
