//! The `auth` command: a vault of logins, sealed with the keychain's key, and logging in with
//! one. Passwords and TOTP secrets come in only on stdin and never leave in any output.

mod form;
mod login;
pub(crate) mod totp;
mod vault;

use std::io::{self, BufRead as _};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::browser::launch::Options;
use crate::cli::commands::{Context, Output, current_attached, remember};
use crate::failure::{Code, Failure, Result};
use crate::state::sealed::{self, Key};
use crate::state::storage::origin_of;
use crate::{browser::page, browser::tab};
use form::Page;
use totp::Totp;
use vault::{Login, Vault};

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

/// Selectors that name the form's fields when the attributes do not. A saved login keeps them
/// under these names too.
#[derive(clap::Args, Default, Serialize, Deserialize)]
#[expect(
    clippy::struct_field_names,
    reason = "clap makes each field's name its flag, and these match agent-browser's flags"
)]
pub(crate) struct Selectors {
    /// The username field.
    #[arg(long)]
    pub(crate) username_selector: Option<String>,
    /// The password field.
    #[arg(long)]
    pub(crate) password_selector: Option<String>,
    /// The element to click to submit. Enter submits otherwise.
    #[arg(long)]
    pub(crate) submit_selector: Option<String>,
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
    launch: Box<crate::browser::launch::Launch>,
}

pub(crate) fn run(context: &Context, action: Action) -> Result<Output> {
    let vault = Vault::from_env()?;
    let key = sealed::required_key()?;
    let (text, json) = match action {
        Action::Save(save) => return saved(&vault, &key, save),
        Action::Login(args) => {
            let mut login = vault.load(&args.name, &key)?;
            let (chosen, saved) = (args.selectors, login.selectors);
            login.selectors = Selectors {
                username_selector: chosen.username_selector.or(saved.username_selector),
                password_selector: chosen.password_selector.or(saved.password_selector),
                submit_selector: chosen.submit_selector.or(saved.submit_selector),
            };
            let options = args.launch.options()?;
            let start = (!args.no_navigate).then_some(&options);
            return log_in(context, &args.name, &login, start);
        }
        Action::List => {
            let names = vault.names()?;
            let logins = names.iter().map(|name| vault.load(name, &key));
            let logins = logins.collect::<Result<Vec<_>>>()?;
            let each = || names.iter().zip(&logins);
            let lines =
                each().map(|(name, login)| format!("{name}  {}  {}", login.username, login.url));
            let lines: Vec<String> = lines.collect();
            (
                lines.join("\n"),
                each().map(|(name, login)| describe(name, login)).collect(),
            )
        }
        Action::Show { name } => {
            let login = vault.load(&name, &key)?;
            let totp = if login.totp.is_some() { "yes" } else { "no" };
            let text = format!(
                "url: {}\nusername: {}\ntotp: {totp}",
                login.url, login.username
            );
            (text, describe(&name, &login))
        }
        Action::Delete { name } => {
            let deleted = vault.delete(&name)?;
            let what = if deleted { "deleted" } else { "there was no" };
            (
                format!("{what} login `{name}`"),
                json!({"name": name, "deleted": deleted}),
            )
        }
    };
    Ok(Output { text, json })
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
        let line = Some(line.trim_end_matches('\r').to_owned()).filter(|line| !line.is_empty());
        line.ok_or_else(|| Failure::new(Code::Usage, format!("stdin has no {what} line")))
    };
    let password = line("password")?;
    let totp = save.totp_stdin.then(|| line("TOTP secret")).transpose()?;
    if let Some(secret) = &totp {
        Totp::parse(secret).map_err(|error| Failure::new(Code::Usage, error))?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let (url, username, selectors) = (save.url, save.username, save.selectors);
    let saved = now.map_or(0, |since| since.as_secs());
    let login = Login {
        url,
        username,
        password,
        totp,
        selectors,
        saved,
    };
    vault.save(&save.name, &login, key)?;
    let text = format!("saved login `{}` for {}", save.name, login.url);
    Ok(Output {
        text,
        json: describe(&save.name, &login),
    })
}

/// Logs in on the session's tab: after opening the login page with `start`, which also
/// starts the browser if needed, or on the page the tab shows when `start` is `None`.
fn log_in(context: &Context, name: &str, login: &Login, start: Option<&Options>) -> Result<Output> {
    if let Some(options) = start
        && context.browser()?.is_none()
    {
        context.store.open(&context.session, options)?;
    }
    let (mut record, mut connection, chosen, attached) = current_attached(context)?;
    tab::enable(&mut connection, &attached)?;
    if start.is_some() {
        page::goto(&mut connection, &attached, &login.url)?;
    }
    let (session, frame) = (&attached.session, &attached.id);
    let one_time_code = login::log_in(
        &mut Page {
            connection: &mut connection,
            session,
            frame,
        },
        login,
    )?;
    let mut output = remember(context, &mut record, &mut connection, &chosen.id)?;
    output.text = format!("logged in with `{name}`\n{}", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("login".to_owned(), name.into());
        fields.insert("oneTimeCode".to_owned(), one_time_code.into());
    }
    Ok(output)
}

/// Everything about a login except its password and TOTP secret.
fn describe(name: &str, login: &Login) -> Value {
    let chosen = &login.selectors;
    json!({
        "name": name,
        "url": login.url,
        "username": login.username,
        "totp": login.totp.is_some(),
        "usernameSelector": chosen.username_selector,
        "passwordSelector": chosen.password_selector,
        "submitSelector": chosen.submit_selector,
        "saved": login.saved,
    })
}

#[cfg(test)]
mod tests {
    use super::log_in;
    use super::vault::Login;
    use crate::browser::identity::random_seed;
    use crate::cli::commands::{Context, close};
    use crate::cli::login_site::{self, PASSWORD, SECRET, USERNAME};
    use crate::cli::session::Store;
    use crate::cli::testing::options;
    use crate::failure::Code;

    fn login(url: &str, totp: Option<&str>) -> Login {
        Login {
            url: url.to_owned(),
            username: USERNAME.to_owned(),
            password: PASSWORD.to_owned(),
            totp: totp.map(str::to_owned),
            selectors: super::Selectors::default(),
            saved: 0,
        }
    }

    #[test]
    fn a_saved_login_signs_in_past_decoys_and_a_one_time_code() {
        let url = format!("{}/login", login_site::start());
        let dir = std::env::temp_dir().join(format!("stophium-auth-{:016x}", random_seed()));
        let context = Context::new(Store::at(dir.join("sessions")), "auth");
        let options = options();

        let asked = log_in(&context, "site", &login(&url, None), Some(&options)).unwrap_err();
        assert_eq!(asked.code, Code::Login, "{}", asked.message);
        assert!(asked.message.contains("one-time code"), "{}", asked.message);

        let output = log_in(&context, "site", &login(&url, Some(SECRET)), Some(&options)).unwrap();
        assert_eq!(output.json["url"], url.replace("/login", "/account"));
        assert_eq!(output.json["oneTimeCode"], true);
        let printed = format!("{}{}", output.text, output.json);
        assert!(!printed.contains(PASSWORD) && !printed.contains(SECRET));

        let elsewhere = login("https://elsewhere.test/login", Some(SECRET));
        let refused = log_in(&context, "elsewhere", &elsewhere, None).unwrap_err();
        assert_eq!(refused.code, Code::Login);
        assert!(!refused.message.contains(PASSWORD));
        close(&context).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}
