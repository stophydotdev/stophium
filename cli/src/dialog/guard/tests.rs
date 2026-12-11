use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Dialogs, Planned};
use crate::cdp::Event;

/// The kept guard of `batch` and `mcp` answers on its own thread while the next command plans
/// for its own tab: a prompt in the tab one command acts on never takes the answer planned
/// for the next command's tab.
#[test]
fn a_prompt_never_takes_the_answer_planned_for_the_next_commands_tab() {
    let mut dialogs = Dialogs::new(Vec::new());
    dialogs.tabs.insert("a".to_owned(), "A".to_owned());
    let shared = Arc::clone(&dialogs.shared);
    let done = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&done);
    let commands = thread::spawn(move || {
        let running = |_: &&str| !stop.load(Ordering::Relaxed);
        for tab in ["A", "B"].into_iter().cycle().take_while(running) {
            let text = Some(tab.to_owned());
            shared.swap(vec![Planned { accept: true, text }]);
            shared.act_on(tab);
        }
    });
    let prompt = Event {
        method: "Page.javascriptDialogOpening".to_owned(),
        session: Some("a".to_owned()),
        params: json!({"type": "prompt"}),
    };
    let (begun, mut wrong) = (Instant::now(), false);
    while !wrong && begun.elapsed() < Duration::from_secs(1) {
        let (_, reply, answered) = dialogs.prepare(&prompt).unwrap();
        wrong = reply["promptText"] == "B";
        dialogs.settle(answered, false);
    }
    done.store(true, Ordering::Relaxed);
    commands.join().unwrap();
    assert!(!wrong, "tab A took the answer planned for tab B");
}
