//! Commands that steer what later commands see: `wait`, `frame` and `dialog`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::carried::Answer;
use crate::commands::{Context, Output, current};
use crate::dialog;
use crate::failure::{Code, Failure, Result};
use crate::frame::Scope;
use crate::target::{self, Target};
use crate::wait::{self, Wait};

#[cfg(test)]
mod tests;

/// Commands that wait, pick a frame or plan a dialog answer.
#[derive(Subcommand)]
pub(crate) enum FlowCommand {
    /// Wait for a time, an element, text, an address or a load state.
    Wait(Wait),
    /// Work inside an iframe, named by a ref or CSS selector, from now on; `main` goes back
    /// to the page.
    Frame { target: String },
    /// Answer the next confirm or prompt: accept, with text for a prompt, or dismiss.
    /// Alerts and leave-page prompts are always accepted.
    Dialog {
        #[command(subcommand)]
        answer: DialogAnswer,
    },
}

#[derive(Subcommand)]
pub(crate) enum DialogAnswer {
    Accept { text: Option<String> },
    Dismiss,
}

pub(crate) fn run(context: &Context, command: FlowCommand) -> Result<Output> {
    match command {
        FlowCommand::Wait(how) => wait::wait(context, how),
        FlowCommand::Frame { target } => choose_frame(context, &target),
        FlowCommand::Dialog { answer } => dialog::plan(
            context,
            match answer {
                DialogAnswer::Accept { text } => Answer { accept: true, text },
                DialogAnswer::Dismiss => Answer {
                    accept: false,
                    text: None,
                },
            },
        ),
    }
}

/// Chooses the iframe `target` names inside the current frame, or the tab's main frame for
/// `main`, for every later command on this tab.
fn choose_frame(context: &Context, target: &str) -> Result<Output> {
    if target == "main" {
        let (mut record, _, tab) = current(context)?;
        record.carried.frames.remove(&tab.id);
        record.carried.mouse = None;
        record.tab = Some(tab.id);
        context.store.save(&context.session, &record)?;
        return Ok(Output {
            text: "main frame".to_owned(),
            json: json!({"frame": "main"}),
        });
    }
    let mut scope = Scope::open(context)?;
    let element = target::find(&mut scope.frame, &Target::parse(target)?)?;
    let described = scope
        .frame
        .call("DOM.describeNode", json!({"backendNodeId": element.node}))?;
    let id = described
        .pointer("/node/frameId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            Failure::new(
                Code::NotEditable,
                format!("{} is not an iframe", element.name),
            )
        })?
        .to_owned();
    scope.frame.enter(&id)?;
    let url = scope
        .frame
        .info()?
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    scope.record.carried.frames.insert(scope.tab.id.clone(), id);
    scope.record.carried.mouse = None;
    scope.save(context)?;
    Ok(Output {
        text: format!("frame {} {url}", element.name),
        json: json!({"frame": element.name, "url": url}),
    })
}
