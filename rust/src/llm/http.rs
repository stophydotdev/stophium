//! One blocking JSON POST with bounded retries, shared by every provider.

use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use ureq::Agent;

use crate::error::{Error, Result};

/// How long one HTTP request may take, from connecting to the last byte.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// Retries after the first attempt, so a request is sent at most this many times plus one.
const MAX_RETRIES: u32 = 3;

/// The wait before the first retry when the provider names none. It doubles each retry.
const FIRST_BACKOFF: Duration = Duration::from_millis(500);

/// The longest wait before a retry, even when the provider asks for more.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// Characters of an error body kept in the error message.
const ERROR_BODY_CHARS: usize = 2_000;

/// What a provider answered, before it is read as JSON.
struct Answer {
    status: u16,
    retry_after: Option<Duration>,
    body: String,
}

/// Reads an API key from the environment.
pub(super) fn key_from_env(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| Error::Model(format!("{name} is not set")))
}

/// Sends `body` as JSON and returns the JSON answer. Rate limits (429) and server errors
/// (5xx) are retried a few times, waiting as long as `retry-after` says.
pub(super) fn post_json(
    url: &str,
    headers: &[(&str, &str)],
    body: &impl Serialize,
) -> Result<Value> {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build();
    let agent = Agent::new_with_config(config);
    let payload = serde_json::to_string(body)
        .map_err(|error| Error::Model(format!("{url}: unserializable request: {error}")))?;
    let mut backoff = FIRST_BACKOFF;
    let mut retries = 0;
    loop {
        let answer = send(&agent, url, headers, &payload)?;
        if (200..300).contains(&answer.status) {
            return serde_json::from_str(&answer.body)
                .map_err(|error| Error::Model(format!("{url}: unreadable answer: {error}")));
        }
        if retries == MAX_RETRIES || !is_retryable(answer.status) {
            let shown: String = answer.body.trim().chars().take(ERROR_BODY_CHARS).collect();
            return Err(Error::Model(format!(
                "{url}: HTTP {}: {shown}",
                answer.status
            )));
        }
        thread::sleep(answer.retry_after.unwrap_or(backoff).min(LONGEST_WAIT));
        backoff *= 2;
        retries += 1;
    }
}

fn is_retryable(status: u16) -> bool {
    status == 429 || status >= 500
}

fn send(agent: &Agent, url: &str, headers: &[(&str, &str)], payload: &str) -> Result<Answer> {
    let mut request = agent.post(url).content_type("application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = request
        .send(payload)
        .map_err(|error| Error::Model(format!("{url}: {error}")))?;
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|seconds| seconds.trim().parse().ok())
        .map(Duration::from_secs);
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| Error::Model(format!("{url}: {error}")))?;
    Ok(Answer {
        status: response.status().as_u16(),
        retry_after,
        body,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::post_json;
    use crate::error::Error;
    use crate::llm::fake::{Fake, Reply};

    #[test]
    fn rate_limit_is_retried_then_succeeds() {
        let fake = Fake::serve(vec![
            Reply::status(429, "slow down").retry_after("0"),
            Reply::ok(&json!({"done": true})),
        ]);
        let answer = post_json(&fake.url("/x"), &[("x-key", "k")], &json!({"a": 1})).unwrap();
        assert_eq!(answer, json!({"done": true}));
        let requests = fake.finish();
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|request| request.body == json!({"a": 1}))
        );
    }

    #[test]
    fn server_errors_stop_after_the_retry_bound() {
        let fake = Fake::serve(vec![Reply::status(503, "busy").retry_after("0"); 4]);
        let Err(Error::Model(message)) = post_json(&fake.url("/x"), &[], &json!({})) else {
            panic!("expected a model error");
        };
        assert!(message.contains("HTTP 503: busy"), "{message}");
        assert_eq!(fake.finish().len(), 4);
    }

    #[test]
    fn client_errors_surface_the_body_without_retrying() {
        let body = r#"{"error":{"message":"unknown model"}}"#;
        let fake = Fake::serve(vec![Reply::status(400, body)]);
        let Err(Error::Model(message)) =
            post_json(&fake.url("/x"), &[("x-key", "secret")], &json!({}))
        else {
            panic!("expected a model error");
        };
        assert!(message.contains("HTTP 400"), "{message}");
        assert!(message.contains("unknown model"), "{message}");
        assert!(!message.contains("secret"), "{message}");
        assert_eq!(fake.finish().len(), 1);
    }
}
