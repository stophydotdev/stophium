//! `tab`: list, open, select and close the tabs of the command's browser context.

use serde_json::json;

use super::{Context, Output, current, remember, running};
use crate::failure::Result;
use crate::page;
use crate::tab;

pub(crate) fn tabs(context: &Context) -> Result<Output> {
    let (record, mut connection) = running(context)?;
    let tabs = tab::list(&mut connection, record.context_id.as_deref())?;
    let selected = tab::pick(&tabs, None, record.tab.as_deref()).map(|tab| tab.id);
    let (mut text, mut json) = (Vec::new(), Vec::new());
    for tab in &tabs {
        let chosen = selected.as_ref().ok() == Some(&tab.id);
        let (id, title, url) = (tab.short_id(), &tab.title, &tab.url);
        let mark = if chosen { '*' } else { ' ' };
        text.push(format!("{mark} {id}  {title}  {url}"));
        json.push(json!({"tab": id, "url": url, "title": title, "selected": chosen}));
    }
    Ok(Output::new(text.join("\n"), json.into()))
}

/// Opens a tab, in a window of its own when `window`, and uses it from now on.
pub(crate) fn new_tab(context: &Context, url: Option<&str>, window: bool) -> Result<Output> {
    let (mut record, mut connection) = running(context)?;
    let within = record.context_id.as_deref();
    let created = tab::create(&mut connection, "about:blank", within, window)?;
    crate::dialog::act_on(context, &created.id);
    let attached = tab::attach(&mut connection, &created)?;
    tab::focus(&mut connection, &attached)?;
    if let Some(url) = url {
        page::goto(&mut connection, &attached, url)?;
        page::quiet(&mut connection, &attached)?;
    }
    remember(context, &mut record, &mut connection, &created.id)
}

pub(crate) fn select_tab(context: &Context, wanted: &str) -> Result<Output> {
    let (mut record, mut connection) = running(context)?;
    let tabs = tab::list(&mut connection, record.context_id.as_deref())?;
    let chosen = tab::pick(&tabs, Some(wanted), None)?;
    let attached = tab::attach(&mut connection, &chosen)?;
    tab::focus(&mut connection, &attached)?;
    remember(context, &mut record, &mut connection, &chosen.id)
}

pub(crate) fn close_tab(context: &Context) -> Result<Output> {
    let (mut record, mut connection, chosen) = current(context)?;
    tab::close(&mut connection, &chosen)?;
    if record.tab.as_deref() == Some(&chosen.id) {
        record.tab = None;
        context.save(&record)?;
    }
    let (id, text) = (
        chosen.short_id(),
        format!("closed tab {}", chosen.short_id()),
    );
    Ok(Output::new(text, json!({"closed": id})))
}
