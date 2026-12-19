//! What a command reports of the limits it spent.

use serde_json::json;

use crate::browser::limit::{Budget, SIZES, written};
use crate::cli::commands::Output;
use crate::failure::{Code, Failure, Result};

/// The command's result once its limits are counted: a renderer it killed turns any result
/// into that failure, and refused requests are said in the output or the failure. The memory
/// watch stops first, so it cannot kill a renderer after this reports.
pub(crate) fn finish(budget: &Budget, outcome: Result<Output>) -> Result<Output> {
    budget.stop(matches!(&outcome, Err(failure) if failure.code == Code::Limit))?;
    let Some(received) = budget.refused() else {
        return outcome;
    };
    let (got, cap) = (
        written(received, &SIZES),
        written(budget.bytes().unwrap_or(0), &SIZES),
    );
    let note = format!(
        "limit bytes reached: the tab received {got} of `--limit bytes={cap}`, so stophium refused its later requests and stopped its loads"
    );
    let mut output = outcome.map_err(|failure| Failure {
        message: format!("{}; {note}", failure.message),
        ..failure
    })?;
    output.text = format!("{}\n{note}", output.text);
    if let Some(fields) = output.json.as_object_mut() {
        let limit = json!({"reached": "bytes", "received": received});
        fields.insert("limit".to_owned(), limit);
    }
    Ok(output)
}
