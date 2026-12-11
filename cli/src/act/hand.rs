//! Running an action with the session's hand: on the element a target names, watching what
//! it does to the page, and saying so in its output.

use serde_json::json;

use super::effect::{Effect, Seen, Watch};
use super::perform::{self, Action, Detail, perform};
use crate::carried::Pointer;
use crate::commands::{Context, Output};
use crate::failure::{Failure, Ran, Result};
use crate::frame::{Frame, Scope};
use crate::input::Hand;
use crate::tab;
use crate::target::{self, Element, Target};

/// How [`with_hand`] watches what an action does to the page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Watched {
    /// Not at all: holding a key does nothing to see, and some commands say what they did.
    Not,
    Acting,
    /// Typing, whose own changes say nothing about how the page took them.
    Typing,
    /// Hovering, which can show what CSS reveals under the pointer without a DOM change.
    Hovering,
    /// Focusing or scrolling an element into view, which done right often changes nothing
    /// to see, so it says what it did only when something changed.
    Quietly,
}

impl Watched {
    pub(super) fn of(action: &Action) -> Self {
        match action {
            Action::Fill(_) | Action::Type(_) => Self::Typing,
            Action::Hover => Self::Hovering,
            Action::Focus | Action::ScrollIntoView => Self::Quietly,
            Action::Click
            | Action::Dblclick
            | Action::Check
            | Action::Uncheck
            | Action::Select(_)
            | Action::Upload(_) => Self::Acting,
        }
    }
}

/// How [`with_hand`] finds the element a target names: [`target::find_placing`] for an action
/// that reads its box next, else [`target::find`].
pub(super) type Finder = fn(&mut Frame, &Target) -> Result<Element>;

/// Runs `act` in the session's frame with its hand, on the element `target` names with its
/// finder when it names one, then waits for the page to settle and says what the action did, as `watched`
/// asks. Saves the tab, or a tab the action opened, and where the mouse ended up, even when the
/// action failed partway. File pickers stay closed while it runs.
pub(super) fn with_hand(
    context: &Context,
    target: Option<(&Target, Finder)>,
    watched: Watched,
    act: impl FnOnce(&mut Frame, &mut Hand, Option<Element>) -> Result<Output>,
) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let tab = scope.tab.id.clone();
    let last = scope.record.carried.mouse.take();
    let last = last.filter(|pointer| pointer.tab == tab);
    let last_at = last.as_ref().map(|pointer| (pointer.at, pointer.held));
    let mut hand = Hand::new(&mut scope.frame, last_at)?;
    hand.keys = last.map_or_default(|pointer| pointer.keys);
    let intercept = json!({"enabled": true});
    scope
        .frame
        .top_send("Page.setInterceptFileChooserDialog", intercept)?;
    let within = scope.record.context_id.clone();
    let outcome = (|| {
        let element = target.map(|(target, find)| find(&mut scope.frame, target));
        let element = element.transpose()?;
        let watch = (watched != Watched::Not).then(|| {
            Watch::start(
                &mut scope.frame,
                element.as_ref(),
                within.as_deref(),
                watched,
            )
        });
        let watch = watch.transpose()?;
        let output = act(&mut scope.frame, &mut hand, element)?;
        let Some(watch) = watch else {
            return Ok(output);
        };
        let effect = match watch.settle(&mut scope.frame, within.as_deref()) {
            Ok(effect) => effect,
            Err(failure) => closed(&mut scope.frame, &tab, within.as_deref())
                .and_then(|closed| closed.ok_or(failure))
                .map_err(|failure| Failure {
                    ran: Ran::Yes,
                    ..failure
                })?,
        };
        if let Seen::Opened(now) | Seen::Closed(Some(now)) = &effect.seen {
            scope.tab = now.clone();
        }
        let quiet = watched == Watched::Quietly && effect.seen == Seen::Unchanged;
        Ok(told(output, &effect, quiet))
    })();
    let (at, held, keys) = (hand.mouse, hand.held, hand.keys);
    scope.record.carried.mouse = Some(Pointer {
        tab,
        at,
        held,
        keys,
    });
    match (outcome, scope.save(context)) {
        (outcome, Ok(())) => outcome,
        (Ok(_), Err(failure)) => Err(Failure {
            ran: Ran::Maybe,
            ..failure
        }),
        (Err(failure), Err(_)) => Err(failure),
    }
}

/// What an action whose settling failed did when that was because it closed the tab `tab`, as
/// a popup's close button does: `None` while the tab is still open.
fn closed(frame: &mut Frame, tab: &str, within: Option<&str>) -> Result<Option<Effect>> {
    let open = tab::list(&mut frame.connection, within)?;
    if open.iter().any(|each| each.id == tab) {
        return Ok(None);
    }
    let seen = Seen::Closed(open.into_iter().next());
    Ok(Some(Effect {
        seen,
        settled: true,
    }))
}

/// The output with what the action did to the page: in place of a bare `ok`, or on the line
/// after the first, unless it is `quiet`; and in its JSON as `effect`.
fn told(mut output: Output, effect: &Effect, quiet: bool) -> Output {
    if let Some(said) = effect.said().filter(|_| !quiet) {
        output.text = match output.text.split_once('\n') {
            _ if output.text == "ok" => said,
            Some((first, rest)) => format!("{first}\n{said}\n{rest}"),
            None => format!("{}\n{said}", output.text),
        };
    }
    if let Some(fields) = output.json.as_object_mut() {
        fields.insert("effect".to_owned(), effect.json());
    }
    output
}

/// Input that needs no element: the JSON says what `act` did and where the mouse is; the text,
/// only what it did to the page, as the agent knows what it asked for.
pub(super) fn freehand(
    context: &Context,
    watched: Watched,
    act: impl FnOnce(&mut Frame, &mut Hand) -> Result<String>,
) -> Result<Output> {
    with_hand(context, None, watched, |frame, hand, _| {
        let done = act(frame, hand)?;
        let mouse = json!({"x": hand.mouse.x, "y": hand.mouse.y});
        Ok(Output::new("ok", json!({"action": done, "mouse": mouse})))
    })
}

/// Does `action` to the element `target` names.
pub(super) fn on(context: &Context, target: &str, action: &Action) -> Result<Output> {
    let target = Target::parse(target)?;
    let find: Finder = if action.places() {
        target::find_placing
    } else {
        target::find
    };
    with_hand(
        context,
        Some((&target, find)),
        Watched::of(action),
        |frame, hand, found| {
            let element = found.map_or_else(|| find(frame, &target), Ok)?;
            let detail = perform(frame, hand, &element, action)?;
            Ok(done(action, &element.name, None, detail))
        },
    )
}

/// What an action on the element `name` prints, with the fields `details` add to its JSON. The
/// text says `ok`, and `shown` after it: what the agent did not name itself.
pub(super) fn done(
    action: &Action,
    name: &str,
    shown: Option<&str>,
    details: impl IntoIterator<Item = Detail>,
) -> Output {
    let mut text = shown.map_or_else(|| "ok".to_owned(), |shown| format!("ok {shown}"));
    let mut json = json!({"action": action.done(), "target": name});
    for (key, value) in details {
        if key == "file_chooser" {
            text = format!("{text}\n{}", perform::CHOOSER_KEPT_CLOSED);
        }
        if let Some(fields) = json.as_object_mut() {
            fields.insert(key.to_owned(), value);
        }
    }
    Output { text, json }
}
