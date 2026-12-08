//! OpenAI Chat Completions, and the servers that copy it.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Model;
use super::conversation::{Message, Part, Request, Response, Tool, ToolCall, ToolResult, Usage};
use super::http::{key_from_env, post_json};
use crate::error::{Error, Result};

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// Chat Completions through `{base_url}/chat/completions`.
///
/// The token limit is sent as `max_completion_tokens`, which current OpenAI models require.
/// Servers that only know `max_tokens` ignore it and use their own limit.
pub struct OpenAi {
    api_key: String,
    base_url: String,
}

impl OpenAi {
    /// Uses `api_key` against `https://api.openai.com/v1`. An empty key sends no
    /// `Authorization` header, for local servers that need none.
    #[must_use]
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
        }
    }

    /// Reads the key from `OPENAI_API_KEY`, and the server from `OPENAI_BASE_URL` when set.
    ///
    /// # Errors
    ///
    /// [`Error::Model`] when `OPENAI_API_KEY` is not set.
    pub fn from_env() -> Result<Self> {
        let model = Self::new(key_from_env("OPENAI_API_KEY")?);
        Ok(match std::env::var("OPENAI_BASE_URL") {
            Ok(base_url) => model.with_base_url(base_url),
            Err(_) => model,
        })
    }

    /// Sends requests to another server, such as `https://openrouter.ai/api/v1` or
    /// `http://localhost:11434/v1`. The address includes the version path, not `/chat/completions`.
    #[must_use]
    pub fn with_base_url(self, base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            ..self
        }
    }
}

impl fmt::Debug for OpenAi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAi")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Model for OpenAi {
    fn complete(&self, request: &Request) -> Result<Response> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let authorization = format!("Bearer {}", self.api_key);
        let mut headers = Vec::new();
        if !self.api_key.is_empty() {
            headers.push(("authorization", authorization.as_str()));
        }
        read_reply(post_json(&url, &headers, &request_body(request))?)
    }
}

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    max_completion_tokens: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    messages: Vec<Value>,
}

fn request_body(request: &Request) -> Body<'_> {
    let mut messages = Vec::new();
    if !request.system.is_empty() {
        messages.push(json!({"role": "system", "content": request.system}));
    }
    messages.extend(turns(&request.messages));
    Body {
        model: &request.model,
        max_completion_tokens: request.max_tokens,
        tools: request.tools.iter().map(tool).collect(),
        messages,
    }
}

fn tool(tool: &Tool) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        },
    })
}

/// Tool messages can only carry text, so the images of a run of tool results follow it
/// together in one user message.
fn turns(messages: &[Message]) -> Vec<Value> {
    let mut turns = Vec::new();
    let mut tool_images = Vec::new();
    for message in messages {
        if !matches!(message, Message::Tool(_)) {
            flush_images(&mut turns, &mut tool_images);
        }
        match message {
            Message::User(parts) => {
                let content: Vec<Value> = parts.iter().map(part).collect();
                turns.push(json!({"role": "user", "content": content}));
            }
            Message::Assistant { text, tool_calls } => turns.push(assistant(text, tool_calls)),
            Message::Tool(result) => {
                turns.push(tool_message(result));
                tool_images.extend(result_image(result));
            }
        }
    }
    flush_images(&mut turns, &mut tool_images);
    turns
}

fn result_image(result: &ToolResult) -> Vec<Value> {
    let caption = format!("Image from tool call {}:", result.call_id);
    result
        .image
        .iter()
        .flat_map(|png| [json!({"type": "text", "text": caption}), image_part(png)])
        .collect()
}

fn flush_images(turns: &mut Vec<Value>, images: &mut Vec<Value>) {
    if !images.is_empty() {
        turns.push(json!({"role": "user", "content": std::mem::take(images)}));
    }
}

fn part(part: &Part) -> Value {
    match part {
        Part::Text(text) => json!({"type": "text", "text": text}),
        Part::Image(png) => image_part(png),
    }
}

fn image_part(png: &[u8]) -> Value {
    let url = format!("data:image/png;base64,{}", STANDARD.encode(png));
    json!({"type": "image_url", "image_url": {"url": url}})
}

fn assistant(text: &str, tool_calls: &[ToolCall]) -> Value {
    let content = (!text.is_empty()).then_some(text);
    if tool_calls.is_empty() {
        return json!({"role": "assistant", "content": content});
    }
    let calls: Vec<Value> = tool_calls
        .iter()
        .map(|call| {
            json!({
                "id": call.id,
                "type": "function",
                "function": {"name": call.name, "arguments": call.arguments.to_string()},
            })
        })
        .collect();
    json!({"role": "assistant", "content": content, "tool_calls": calls})
}

fn tool_message(result: &ToolResult) -> Value {
    let content = if result.is_error {
        format!("Error: {}", result.text)
    } else {
        result.text.clone()
    };
    json!({"role": "tool", "tool_call_id": result.call_id, "content": content})
}

#[derive(Deserialize)]
struct Reply {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: Answer,
}

#[derive(Deserialize)]
struct Answer {
    content: Option<String>,
    tool_calls: Option<Vec<WireCall>>,
}

#[derive(Deserialize)]
struct WireCall {
    id: String,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    arguments: String,
}

fn read_reply(reply: Value) -> Result<Response> {
    let reply: Reply = serde_json::from_value(reply)
        .map_err(|error| Error::Model(format!("openai: unexpected answer: {error}")))?;
    let answer = reply
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| Error::Model("openai: the answer has no choices".to_owned()))?
        .message;
    let tool_calls = answer
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .map(read_call)
        .collect::<Result<_>>()?;
    Ok(Response {
        text: answer.content.unwrap_or_default(),
        tool_calls,
        usage: reply.usage.unwrap_or_default(),
    })
}

fn read_call(call: WireCall) -> Result<ToolCall> {
    let arguments = if call.function.arguments.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&call.function.arguments).map_err(|error| {
            Error::Model(format!(
                "openai: arguments of tool call {} are not JSON: {error}",
                call.function.name
            ))
        })?
    };
    Ok(ToolCall {
        id: call.id,
        name: call.function.name,
        arguments,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::OpenAi;
    use crate::llm::Model;
    use crate::llm::fake::{Fake, Reply, conversation};

    #[test]
    fn request_carries_tools_data_urls_and_tool_results() {
        let fake = Fake::serve(vec![Reply::ok(&json!({"choices": [{"message": {}}]}))]);
        let model = OpenAi::new("test-key").with_base_url(format!("{}/v1/", fake.base_url()));
        model.complete(&conversation()).unwrap();
        let sent = fake.finish().remove(0);
        assert_eq!(sent.path, "/v1/chat/completions");
        assert_eq!(sent.header("authorization"), Some("Bearer test-key"));
        assert_eq!(
            sent.body,
            json!({
                "model": "test-model",
                "max_completion_tokens": 512,
                "tools": [{"type": "function", "function": {
                    "name": "goto",
                    "description": "open a page",
                    "parameters": {"type": "object", "properties": {"url": {"type": "string"}}},
                }}],
                "messages": [
                    {"role": "system", "content": "be brief"},
                    {"role": "user", "content": [
                        {"type": "text", "text": "open example.com"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AQID"}},
                    ]},
                    {"role": "assistant", "content": "on it", "tool_calls": [
                        {"id": "call_1", "type": "function",
                         "function": {"name": "goto", "arguments": "{\"url\":\"https://example.com\"}"}},
                        {"id": "call_2", "type": "function",
                         "function": {"name": "screenshot", "arguments": "{}"}},
                    ]},
                    {"role": "tool", "tool_call_id": "call_1", "content": "Error: blocked"},
                    {"role": "tool", "tool_call_id": "call_2", "content": ""},
                    {"role": "user", "content": [
                        {"type": "text", "text": "Image from tool call call_2:"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,BAUG"}},
                    ]},
                ],
            })
        );
    }

    #[test]
    fn answer_is_read_into_text_tool_calls_and_usage() {
        let fake = Fake::serve(vec![Reply::ok(&json!({
            "choices": [{"message": {
                "content": "Opening it.",
                "tool_calls": [{"id": "call_9", "type": "function",
                    "function": {"name": "goto", "arguments": "{\"url\":\"https://example.com\"}"}}],
            }}],
            "usage": {"prompt_tokens": 21, "completion_tokens": 4},
        }))]);
        let model = OpenAi::new("test-key").with_base_url(fake.base_url());
        let response = model.complete(&conversation()).unwrap();
        assert_eq!(response.text, "Opening it.");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].id, "call_9");
        assert_eq!(response.tool_calls[0].name, "goto");
        assert_eq!(
            response.tool_calls[0].arguments,
            json!({"url": "https://example.com"})
        );
        assert_eq!(response.usage.input_tokens, 21);
        assert_eq!(response.usage.output_tokens, 4);
        fake.finish();
    }

    #[test]
    fn empty_key_sends_no_authorization_header() {
        let fake = Fake::serve(vec![Reply::ok(&json!({"choices": [{"message": {}}]}))]);
        OpenAi::new("")
            .with_base_url(fake.base_url())
            .complete(&conversation())
            .unwrap();
        assert_eq!(fake.finish()[0].header("authorization"), None);
    }

    #[test]
    fn debug_output_hides_the_key() {
        let shown = format!("{:?}", OpenAi::new("test-key"));
        assert!(!shown.contains("test-key"), "{shown}");
    }
}
