//! `tab`: list, open, select and close the tabs of the command's browser context.

use serde_json::{Value, json};

use super::{Context, Output, current, remember, running};
use crate::failure::Result;
use crate::page;
use crate::tab::{self, Tab};

pub(crate) fn tabs(context: &Context) -> Result<Output> {
    let (record, mut connection) = running(context)?;
    let tabs = tab::list_in(&mut connection, record.context_id.as_deref())?;
    let selected = tab::pick(&tabs, None, record.tab.as_deref()).ok();
    let is_selected = |candidate: &Tab| selected.as_ref().is_some_and(|tab| tab.id == candidate.id);
    let text = tabs
        .iter()
        .map(|tab| {
            let mark = if is_selected(tab) { '*' } else { ' ' };
            format!("{mark} {}  {}  {}", tab.short_id(), tab.title, tab.url)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let json = tabs
        .iter()
        .map(|tab| {
            let mut entry = tab.json();
            if let Some(fields) = entry.as_object_mut() {
                fields.insert("selected".to_owned(), is_selected(tab).into());
            }
            entry
        })
        .collect();
    Ok(Output {
        text,
        json: Value::Array(json),
    })
}

pub(crate) fn new_tab(context: &Context, url: Option<&str>) -> Result<Output> {
    let (mut record, mut connection) = running(context)?;
    let created = tab::create(&mut connection, "about:blank", record.context_id.as_deref())?;
    let attached = tab::attach(&mut connection, &created)?;
    tab::focus(&mut connection, &attached)?;
    if let Some(url) = url {
        page::goto(&mut connection, &attached, url)?;
    }
    remember(context, &mut record, &mut connection, &created.id)
}

pub(crate) fn select_tab(context: &Context, wanted: &str) -> Result<Output> {
    let (mut record, mut connection) = running(context)?;
    let tabs = tab::list_in(&mut connection, record.context_id.as_deref())?;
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
    Ok(Output {
        text: format!("closed tab {}", chosen.short_id()),
        json: json!({"closed": chosen.short_id()}),
    })
}
