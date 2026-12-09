//! Browser contexts: isolated jobs in one session's browser, each with its own cookies,
//! storage, cache, permissions and proxy. Each context keeps its own record beside the
//! session's, so commands running at once in different contexts never write over each other.

use std::path::PathBuf;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::carried::Carried;
use crate::cdp::Connection;
use crate::commands::{Context, Output};
use crate::failure::{Code, Failure, Result};
use crate::session::{self, Record};
use crate::tab;

#[derive(Subcommand)]
pub(crate) enum ContextAction {
    /// Make an isolated context with one blank tab; `--context <name>` then works in it.
    New {
        name: String,
        /// Proxy server for this context only, such as http://host:port.
        #[arg(long)]
        proxy: Option<String>,
    },
    /// Close the context and every tab in it.
    Close { name: String },
    /// List the session's contexts, with the number of tabs in each.
    List,
}

pub(crate) fn run(context: &Context, action: ContextAction) -> Result<Output> {
    match action {
        ContextAction::New { name, proxy } => new(context, &name, proxy.as_deref()),
        ContextAction::Close { name } => close(context, &name),
        ContextAction::List => list(context),
    }
}

fn new(context: &Context, name: &str, proxy: Option<&str>) -> Result<Output> {
    let path = path(context, name)?;
    if proxy.is_some_and(has_login) {
        return Err(Failure::new(
            Code::Usage,
            "a context's proxy cannot carry a login yet, only the session's `--proxy` can: \
             give the context a proxy without a user and password",
        ));
    }
    let (session, mut connection) = session(context)?;
    if find(context, name, &session).is_ok() {
        return Err(Failure::new(
            Code::Usage,
            format!("context `{name}` exists: close it or pick another name"),
        ));
    }
    let params = match proxy {
        Some(proxy) => json!({"disposeOnDetach": false, "proxyServer": proxy}),
        None => json!({"disposeOnDetach": false}),
    };
    let created = connection.call("Target.createBrowserContext", params, None)?;
    let id = tab::field(&created, "/browserContextId", "Target.createBrowserContext")?;
    let blank = tab::create(&mut connection, "about:blank", Some(&id)).inspect_err(|_| {
        let dispose = json!({"browserContextId": id});
        connection
            .call("Target.disposeBrowserContext", dispose, None)
            .ok();
    })?;
    let output = Output {
        text: format!("{name}  {}  {}", tab::short(&id), blank.short_id()),
        json: json!({"context": name, "id": id, "tab": blank.short_id()}),
    };
    let record = Record {
        owns_profile: false,
        tab: Some(blank.id),
        carried: Carried::default(),
        context_id: Some(id),
        ..session
    };
    session::write(&path, &record)?;
    Ok(output)
}

/// Closes the context's tabs and forgets it.
pub(crate) fn close(context: &Context, name: &str) -> Result<Output> {
    let (session, mut connection) = session(context)?;
    let record = find(context, name, &session)?;
    let dispose = json!({"browserContextId": record.context_id});
    connection.call("Target.disposeBrowserContext", dispose, None)?;
    session::remove(&path(context, name)?)?;
    Ok(Output {
        text: format!("closed context `{name}`"),
        json: json!({"context": name, "closed": true}),
    })
}

fn list(context: &Context) -> Result<Output> {
    let (session, mut connection) = session(context)?;
    let tabs = tab::list(&mut connection)?;
    let (mut lines, mut entries) = (Vec::new(), Vec::new());
    for name in session::names(&context.store.contexts(&context.session)?)? {
        let Ok(Record {
            context_id: Some(id),
            ..
        }) = find(context, &name, &session)
        else {
            continue;
        };
        let count = tabs.iter().filter(|tab| tab.context.as_ref() == Some(&id));
        let count = count.count();
        let unit = if count == 1 { "tab" } else { "tabs" };
        lines.push(format!("{name}  {}  {count} {unit}", tab::short(&id)));
        entries.push(json!({"context": name, "id": id, "tabs": count}));
    }
    Ok(Output {
        text: lines.join("\n"),
        json: Value::Array(entries),
    })
}

/// The record of the context `name` in the session's running browser. A context whose
/// browser is gone went with it.
pub(crate) fn find(context: &Context, name: &str, session: &Record) -> Result<Record> {
    let path = path(context, name)?;
    match session::read(&path)? {
        Some(record) if record.ws_url == session.ws_url => return Ok(record),
        Some(_) => session::remove(&path)?,
        None => {}
    }
    Err(Failure::new(
        Code::NoContext,
        format!("session `{}` has no context `{name}`", context.session),
    ))
}

impl Context {
    /// The record this command works with, unchecked: its context's, else the session's.
    pub(crate) fn record(&self) -> Result<Option<Record>> {
        match &self.within {
            Some(name) => session::read(&path(self, name)?),
            None => self.store.load(&self.session),
        }
    }

    pub(crate) fn save(&self, record: &Record) -> Result<()> {
        match &self.within {
            Some(name) => session::write(&path(self, name)?, record),
            None => self.store.save(&self.session, record),
        }
    }
}

/// The session's running browser and record, whatever context the command names.
fn session(context: &Context) -> Result<(Record, Connection)> {
    context.session_browser()?.ok_or_else(|| {
        Failure::new(
            Code::NoSession,
            format!("session `{}` is not running", context.session),
        )
    })
}

fn path(context: &Context, name: &str) -> Result<PathBuf> {
    let dir = context.store.contexts(&context.session)?;
    Ok(dir.join(session::file_name(name, "context")?))
}

/// Whether a proxy address carries a user or password, as in `http://user:pass@host:port`.
fn has_login(proxy: &str) -> bool {
    let address = proxy.split_once("://").map_or(proxy, |(_, rest)| rest);
    address
        .split('/')
        .next()
        .is_some_and(|host| host.contains('@'))
}

#[cfg(test)]
mod tests {
    use crate::allow;
    use crate::batch::Line;
    use crate::commands::{Context, Output};
    use crate::failure::{Code, Ran, Result};
    use crate::testing::{Session, serve};

    /// Sets a `job` cookie from the query, then shows the page's cookies.
    const COOKIE_PAGE: &str = "<p id=out></p><script>if (location.search) document.cookie = \
        'job=' + location.search.slice(1); out.textContent = document.cookie || 'none'</script>";

    fn within(session: &Session, name: Option<&str>) -> Context {
        Context {
            store: session.context.store.clone(),
            session: session.context.session.clone(),
            within: name.map(str::to_owned),
            tab: None,
            held: None,
            capture: Vec::new(),
            budget: std::rc::Rc::default(),
        }
    }

    fn cli(context: &Context, words: &[&str]) -> Result<Output> {
        let argv: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        allow::run(Line::parse(&argv)?.command, context)
    }

    #[test]
    fn each_context_keeps_its_own_cookies_and_tabs_until_it_or_its_browser_closes() {
        let site = format!("http://127.0.0.1:{}/", serve(|_, _| COOKIE_PAGE.to_owned()));
        let session = Session::open("<p>default</p>");
        let [default, a, b] = [None, Some("a"), Some("b")].map(|name| within(&session, name));
        cli(&default, &["context", "new", "a"]).unwrap();
        cli(&default, &["context", "new", "b"]).unwrap();
        for (context, job) in [(&a, "a"), (&b, "b")] {
            cli(context, &["open", &format!("{site}?{job}")]).unwrap();
        }
        for (context, cookie) in [(&a, "job=a"), (&b, "job=b"), (&default, "none")] {
            cli(context, &["open", &site]).unwrap();
            assert_eq!(cli(context, &["get", "text", "#out"]).unwrap().text, cookie);
        }

        cli(&a, &["tab", "new"]).unwrap();
        let tabs = |context| cli(context, &["tab", "list"]).unwrap().json;
        let count = |context| tabs(context).as_array().map(Vec::len);
        assert_eq!(
            [count(&default), count(&a), count(&b)],
            [Some(1), Some(2), Some(1)]
        );
        let listed = cli(&default, &["context", "list"]).unwrap().json;
        let entry = |at: usize| (listed[at]["context"].clone(), listed[at]["tabs"].clone());
        assert_eq!(
            [entry(0), entry(1)],
            [("a".into(), 2.into()), ("b".into(), 1.into())]
        );

        assert_eq!(cli(&a, &["close"]).unwrap().json["closed"], true);
        let gone = cli(&a, &["get", "url"]).unwrap_err();
        assert_eq!((gone.code, gone.ran), (Code::NoContext, Ran::No));
        assert_eq!(cli(&b, &["get", "text", "#out"]).unwrap().text, "job=b");

        cli(&default, &["close"]).unwrap();
        session.goto("<p>restarted</p>");
        assert_eq!(cli(&b, &["get", "url"]).unwrap_err().code, Code::NoContext);
    }

    #[test]
    fn a_context_proxy_carries_only_that_context_and_a_login_waits_for_the_relay() {
        let port = serve(|path, _| format!("<p id=out>proxied {path}</p>"));
        let session = Session::open("<p>default</p>");
        let [default, job] = [None, Some("job")].map(|name| within(&session, name));
        let new = |proxy: &str| cli(&default, &["context", "new", "job", "--proxy", proxy]);
        let login = new(&format!("http://user:pw@127.0.0.1:{port}")).unwrap_err();
        assert_eq!((login.code, login.ran), (Code::Usage, Ran::No));

        new(&format!("http://127.0.0.1:{port}")).unwrap();
        cli(&job, &["open", "http://stophium.test/page"]).unwrap();
        let read = cli(&job, &["get", "text", "#out"]).unwrap();
        assert_eq!(read.text, "proxied http://stophium.test/page");
        let direct = cli(&default, &["open", "http://stophium.test/page"]).unwrap_err();
        assert_eq!(direct.code, Code::Navigation);
    }
}
