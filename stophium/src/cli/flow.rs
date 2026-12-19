//! Commands that steer what later commands see: `wait`, `frame` and `dialog`.

use clap::Subcommand;
use serde_json::{Value, json};

use crate::cdp::target::{self, Target};
use crate::cli::carried::Answer;
use crate::cli::commands::{Context, Output, current};
use crate::cli::dialog;
use crate::cli::scope::Scope;
use crate::cli::wait::{self, Wait};
use crate::failure::{Code, Failure, Result};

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
    /// Plan answers for the next confirms and prompts, one per dialog in order: accept, with
    /// text for a prompt, or dismiss. They answer the tab the next action acts on and the popups
    /// it opens. Alerts and leave-page prompts are always accepted.
    Dialog {
        #[command(subcommand)]
        answer: DialogAnswer,
    },
}

#[derive(Subcommand)]
pub(crate) enum DialogAnswer {
    Accept {
        text: Option<String>,
    },
    Dismiss,
    /// Drop the answers no dialog took yet.
    Clear,
}

pub(crate) fn run(context: &Context, command: FlowCommand) -> Result<Output> {
    match command {
        FlowCommand::Wait(how) => wait::wait(context, how),
        FlowCommand::Frame { target } if target == "main" => main_frame(context),
        FlowCommand::Frame { target } => choose_frame(context, &target),
        FlowCommand::Dialog { answer } => {
            let answer = match answer {
                DialogAnswer::Accept { text } => Some(Answer { accept: true, text }),
                DialogAnswer::Dismiss => Some(Answer {
                    accept: false,
                    text: None,
                }),
                DialogAnswer::Clear => None,
            };
            dialog::plan(context, answer)
        }
    }
}

/// Goes back to the tab's main frame for every later command on this tab.
fn main_frame(context: &Context) -> Result<Output> {
    let (mut record, _, tab) = current(context)?;
    record.carried.frames.remove(&tab.id);
    record.carried.mouse = None;
    context.keep(&mut record, &tab.id)?;
    Ok(Output {
        text: "main frame".to_owned(),
        json: json!({"frame": "main"}),
    })
}

/// Chooses the iframe `target` names inside the current frame for every later command on
/// this tab.
fn choose_frame(context: &Context, target: &str) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let element = target::find(&mut scope.frame, &Target::parse(target)?)?;
    if !scope.frame.enter_owned(element.node)? {
        let message = format!("{} is not an iframe", element.name);
        return Err(Failure::new(Code::NotEditable, message));
    }
    let info = scope.frame.info()?;
    let url = info.get("url").and_then(Value::as_str).unwrap_or_default();
    let id = scope.frame.place.id.clone();
    scope.record.carried.frames.insert(scope.tab.id.clone(), id);
    scope.record.carried.mouse = None;
    scope.save(context)?;
    Ok(Output {
        text: format!("frame {} {url}", element.name),
        json: json!({"frame": element.name, "url": url}),
    })
}
