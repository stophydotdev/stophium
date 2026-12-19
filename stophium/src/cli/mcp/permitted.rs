//! What an MCP client may run: in a batch, the commands its tools build and nothing more, and
//! never a program of its choosing. The client is an agent reading untrusted pages.

use crate::cli::act::ActCommand;
use crate::cli::capture::CaptureCommand;
use crate::cli::dispatch::SessionCommand;
use crate::cli::flow::FlowCommand;
use crate::cli::state;
use crate::failure::{Code, Failure, Result};

/// Fails unless a batch from the client may run `command`: `usage` for `open`, which only the
/// `open` tool runs, with the server's own browser and switches; `denied` for a program the
/// client chose or a command no tool builds.
pub(super) fn check(command: &SessionCommand) -> Result<()> {
    if matches!(command, SessionCommand::Open { .. }) {
        let message = "open pages with the open tool, not in a batch";
        return Err(Failure::new(Code::Usage, message));
    }
    if let SessionCommand::State {
        action: state::Action::Import(args),
    } = command
        && args.chooses_program()
    {
        let message = "an MCP client never chooses the browser or the switches it runs with";
        return Err(Failure::new(Code::Denied, message));
    }
    if !built_by_a_tool(command) {
        let message = "a batch runs only the commands the MCP tools run";
        return Err(Failure::new(Code::Denied, message));
    }
    Ok(())
}

/// Whether one of the tools in `tools.json` or `overrides.json` builds `command`.
fn built_by_a_tool(command: &SessionCommand) -> bool {
    match command {
        SessionCommand::Act(act) => !matches!(
            act,
            ActCommand::Mouse { .. } | ActCommand::Keyboard { .. } | ActCommand::Find { .. }
        ),
        SessionCommand::Flow(flow) => !matches!(flow, FlowCommand::Frame { .. }),
        SessionCommand::Capture(capture) => matches!(capture, CaptureCommand::Content { .. }),
        SessionCommand::Read(_)
        | SessionCommand::Get { .. }
        | SessionCommand::Tab { .. }
        | SessionCommand::Window { .. }
        | SessionCommand::Screenshot { .. }
        | SessionCommand::Challenge
        | SessionCommand::Close
        | SessionCommand::Context { .. }
        | SessionCommand::Eval(_)
        | SessionCommand::Set { .. }
        | SessionCommand::Highlight { .. }
        | SessionCommand::Report(_)
        | SessionCommand::Recording(_) => true,
        SessionCommand::Open { .. }
        | SessionCommand::Back(_)
        | SessionCommand::Forward(_)
        | SessionCommand::Reload(_)
        | SessionCommand::Sessions
        | SessionCommand::Cookies { .. }
        | SessionCommand::Storage { .. }
        | SessionCommand::State { .. }
        | SessionCommand::Auth { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::check;
    use crate::cli::allow::Capability;
    use crate::cli::batch::Line;
    use crate::cli::commands::Context;
    use crate::cli::mcp::{argv, tools};
    use crate::cli::testing::{Session, run};
    use crate::failure::Code;

    /// `open` is refused before its flags matter, so `STOPHIUM_CHROME` changes nothing.
    fn code(words: &[&str]) -> Option<Code> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        check(&Line::parse(&words).unwrap().command)
            .err()
            .map(|failure| failure.code)
    }

    #[test]
    fn a_batch_runs_what_the_tools_run_and_nothing_else() {
        let calls = json!([
            ["snapshot", {}], ["act", {"action": "click", "ref": "@e1"}], ["next_page", {}],
            ["get", {"what": "visible", "ref": "#a"}], ["get", {"what": "title"}],
            ["content", {"markdown": true}], ["eval", {"script": "1"}], ["wait", {"ms": 5}],
            ["tabs", {"action": "window"}], ["tabs", {"action": "list"}],
            ["dialog", {"action": "accept"}], ["challenge", {}], ["close", {}],
            ["network_requests", {}], ["network_responses", {}], ["console", {}],
            ["errors", {}], ["record_start", {}], ["record_stop", {}], ["trace_start", {}],
            ["trace_stop", {}], ["contexts", {"action": "list"}], ["screenshot", {}],
            ["set", {"what": "offline", "offline": "on"}], ["highlight", {}],
            ["network_route", {"action": "unroute"}],
        ]);
        for call in calls.as_array().unwrap() {
            let tool = tools::find(call[0].as_str().unwrap()).unwrap();
            let words = argv::argv(&tool, &call[1], None).unwrap();
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            assert_eq!(code(&words), None, "{words:?}");
        }
        let others: [&[&str]; 13] = [
            &["state", "save", "s.json"],
            &["state", "load", "s.json"],
            &["auth", "list"],
            &["auth", "login", "site"],
            &["cookies"],
            &["storage", "local"],
            &["sessions"],
            &["back"],
            &["reload"],
            &["pdf", "a.pdf"],
            &["frame", "#f"],
            &["mouse", "move", "1", "2"],
            &["find", "text", "Go", "click"],
        ];
        for words in others {
            assert_eq!(code(words), Some(Code::Denied), "{words:?}");
        }
        assert_eq!(code(&["open", "https://a"]), Some(Code::Usage));
    }

    #[test]
    fn a_client_never_chooses_a_program() {
        let opens: [&[&str]; 2] = [
            &["open", "--chrome=/bin/sh", "https://a"],
            &["open", "https://a", "--", "--renderer-cmd-prefix=/bin/sh"],
        ];
        for words in opens {
            assert_eq!(code(words), Some(Code::Usage), "{words:?}");
        }
        let chosen: [&[&str]; 2] = [
            &[
                "state",
                "import",
                "--from-chrome",
                "--browser=/bin/sh",
                "s.json",
            ],
            &[
                "state",
                "import",
                "--from-chrome",
                "s.json",
                "--",
                "--gpu-launcher=x",
            ],
        ];
        for words in chosen {
            assert_eq!(code(words), Some(Code::Denied), "{words:?}");
        }
    }

    #[test]
    fn state_and_auth_need_a_grant_from_mcp_but_not_from_the_command_line() {
        let session = Session::new();
        let with = |granted: Option<Vec<Capability>>, words: &[&str]| {
            let context = Context {
                granted,
                ..session.command()
            };
            run(&context, words).unwrap_err()
        };
        for (words, capability) in [
            (&["state", "save", "s.json"][..], Capability::State),
            (
                &["auth", "show", "stophium-test-none"][..],
                Capability::Auth,
            ),
        ] {
            assert_ne!(with(None, words).code, Code::Denied, "{words:?}");
            let denied = with(Some(vec![Capability::Eval]), words);
            assert_eq!(denied.code, Code::Denied, "{words:?}");
            assert_ne!(with(Some(vec![capability]), words).code, Code::Denied);
        }
    }
}
