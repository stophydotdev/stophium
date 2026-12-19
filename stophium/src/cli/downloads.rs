//! Downloads: denied in every browser context of a session's browser unless the session
//! started with `--allow downloads`, which leaves Chromium's own behaviour in place.

use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::cli::allow::Capability;
use crate::failure::Result;

/// Denies downloads in the default context and in each context the browser lists, unless
/// `allowed` holds [`Capability::Downloads`].
///
/// Chromium drops a `Browser.setDownloadBehavior` override when the DevTools connection that
/// set it closes, so every connection a command runs on sets it again.
pub(crate) fn settle(connection: &mut Connection, allowed: &[Capability]) -> Result<()> {
    if allowed.contains(&Capability::Downloads) {
        return Ok(());
    }
    let listed = connection.call("Target.getBrowserContexts", json!({}), None)?;
    let ids: Vec<&str> = listed
        .get("browserContextIds")
        .and_then(Value::as_array)
        .map_or_default(|ids| ids.iter().filter_map(Value::as_str).collect());
    for params in denials(allowed, &ids) {
        connection.call("Browser.setDownloadBehavior", params, None)?;
    }
    Ok(())
}

/// The `Browser.setDownloadBehavior` parameters that deny downloads in the default context
/// and in each of `contexts`, or none when `allowed` holds [`Capability::Downloads`].
fn denials(allowed: &[Capability], contexts: &[&str]) -> Vec<Value> {
    if allowed.contains(&Capability::Downloads) {
        return Vec::new();
    }
    let each = contexts
        .iter()
        .map(|id| json!({"behavior": "deny", "browserContextId": id}));
    std::iter::once(json!({"behavior": "deny"}))
        .chain(each)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::denials;
    use crate::cli::allow::Capability;
    use crate::cli::testing::{Session, data_url};

    #[test]
    fn downloads_are_denied_in_every_context_unless_the_session_allows_them() {
        let contexts = ["A", "B"];
        let allowed = denials(&[Capability::Eval, Capability::Downloads], &contexts);
        assert_eq!(allowed, Vec::<serde_json::Value>::new());
        let denied = vec![
            json!({"behavior": "deny"}),
            json!({"behavior": "deny", "browserContextId": "A"}),
            json!({"behavior": "deny", "browserContextId": "B"}),
        ];
        assert_eq!(denials(&[Capability::Eval], &contexts), denied);
        assert_eq!(denials(&[], &[]), [json!({"behavior": "deny"})]);
    }

    #[test]
    fn a_download_the_page_starts_between_commands_lands_only_when_allowed() {
        let downloads =
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("Downloads");
        for (allowed, lands) in [(vec![], false), (vec![Capability::Downloads], true)] {
            let name = format!(
                "stophium-{:016x}.bin",
                crate::browser::identity::random_seed()
            );
            let html = format!(
                "<a id=a download={name} href='data:application/octet-stream,hi'>x</a>\
                 <script>setTimeout(() => a.click(), 2000)</script>"
            );
            let session = Session::allowing(&allowed, &data_url(&html));
            std::thread::sleep(std::time::Duration::from_secs(5));
            let landed = downloads.join(&name).exists();
            std::fs::remove_file(downloads.join(&name)).ok();
            drop(session);
            assert_eq!(landed, lands, "allowed: {allowed:?}");
        }
    }
}
