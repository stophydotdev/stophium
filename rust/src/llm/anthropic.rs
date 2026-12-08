//! The Anthropic Messages API.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Model;
use super::conversation::{Message, Part, Request, Response, Tool, ToolCall, ToolResult, Usage};
use super::http::{key_from_env, post_json};
use crate::error::{Error, Result};

const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const API_VERSION: &str = "2023-06-01";

/// Claude models through `{base_url}/v1/messages`.
pub struct Anthropic {
    api_key: String,
    base_url: String,
}

impl Anthropic {
    /// Uses `api_key` against `https://api.anthropic.com`.
    #[must_use]
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
        }
    }

    /// Reads the key from `ANTHROPIC_API_KEY`.
    ///
    /// # Errors
    ///
    /// [`Error::Model`] when the variable is not set.
    pub fn from_env() -> Result<Self> {
        Ok(Self::new(key_from_env("ANTHROPIC_API_KEY")?))
    }

    /// Sends requests to another server that speaks the same API, such as a gateway.
    #[must_use]
    pub fn with_base_url(self, base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            ..self
        }
    }
}

impl fmt::Debug for Anthropic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Anthropic")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Model for Anthropic {
    fn complete(&self, request: &Request) -> Result<Response> {
        let url = format!("{}/v1/messages", self.base_url.trim_end_matches('/'));
        let headers = [
            ("x-api-key", self.api_key.as_str()),
            ("anthropic-version", API_VERSION),
        ];
        read_reply(post_json(&url, &headers, &request_body(request))?)
    }
}

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    system: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    messages: Vec<Value>,
}

fn request_body(request: &Request) -> Body<'_> {
    Body {
        model: &request.model,
        max_tokens: request.max_tokens,
        system: &request.system,
        tools: request.tools.iter().map(tool).collect(),
        messages: turns(&request.messages),
    }
}

fn tool(tool: &Tool) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": tool.parameters,
    })
}

fn turns(messages: &[Message]) -> Vec<Value> {
    let mut turns: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            Message::User(parts) => {
                let content: Vec<Value> = parts.iter().map(part).collect();
                turns.push(json!({"role": "user", "content": content}));
            }
            Message::Assistant { text, tool_calls } => {
                turns.push(
                    json!({"role": "assistant", "content": assistant_blocks(text, tool_calls)}),
                );
            }
            Message::Tool(result) => push_tool_result(&mut turns, tool_result(result)),
        }
    }
    turns
}

fn push_tool_result(turns: &mut Vec<Value>, block: Value) {
    let open = turns
        .last_mut()
        .filter(|turn| turn["role"] == "user")
        .and_then(|turn| turn["content"].as_array_mut());
    match open {
        Some(blocks) => blocks.push(block),
        None => turns.push(json!({"role": "user", "content": [block]})),
    }
}

fn part(part: &Part) -> Value {
    match part {
        Part::Text(text) => text_block(text),
        Part::Image(png) => image_block(png),
    }
}

fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn image_block(png: &[u8]) -> Value {
    json!({
        "type": "image",
        "source": {"type": "base64", "media_type": "image/png", "data": STANDARD.encode(png)},
    })
}

fn assistant_blocks(text: &str, tool_calls: &[ToolCall]) -> Vec<Value> {
    let words = (!text.is_empty()).then(|| text_block(text));
    let calls = tool_calls.iter().map(|call| {
        json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments})
    });
    words.into_iter().chain(calls).collect()
}

fn tool_result(result: &ToolResult) -> Value {
    let words = (!result.text.is_empty()).then(|| text_block(&result.text));
    let image = result.image.as_deref().map(image_block);
    let content: Vec<Value> = words.into_iter().chain(image).collect();
    json!({
        "type": "tool_result",
        "tool_use_id": result.call_id,
        "content": content,
        "is_error": result.is_error,
    })
}

#[derive(Deserialize)]
struct Reply {
    content: Vec<Block>,
    #[serde(default)]
    usage: Usage,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    #[serde(other)]
    Other,
}

fn read_reply(reply: Value) -> Result<Response> {
    let reply: Reply = serde_json::from_value(reply)
        .map_err(|error| Error::Model(format!("anthropic: unexpected answer: {error}")))?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for block in reply.content {
        match block {
            Block::Text { text: more } => text.push_str(&more),
            Block::ToolUse { id, name, input } => tool_calls.push(ToolCall {
                id,
                name,
                arguments: input,
            }),
            Block::Other => {}
        }
    }
    Ok(Response {
        text,
        tool_calls,
        usage: reply.usage,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Anthropic;
    use crate::llm::Model;
    use crate::llm::fake::{Fake, Reply, conversation};

    #[test]
    fn request_carries_tools_images_and_merged_tool_results() {
        let fake = Fake::serve(vec![Reply::ok(&json!({"content": [], "usage": {}}))]);
        let model = Anthropic::new("test-key").with_base_url(fake.base_url());
        model.complete(&conversation()).unwrap();
        let sent = fake.finish().remove(0);
        assert_eq!(sent.path, "/v1/messages");
        assert_eq!(sent.header("x-api-key"), Some("test-key"));
        assert_eq!(sent.header("anthropic-version"), Some("2023-06-01"));
        let image = |data: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}});
        assert_eq!(
            sent.body,
            json!({
                "model": "test-model",
                "max_tokens": 512,
                "system": "be brief",
                "tools": [{
                    "name": "goto",
                    "description": "open a page",
                    "input_schema": {"type": "object", "properties": {"url": {"type": "string"}}},
                }],
                "messages": [
                    {"role": "user", "content": [
                        {"type": "text", "text": "open example.com"},
                        image("AQID"),
                    ]},
                    {"role": "assistant", "content": [
                        {"type": "text", "text": "on it"},
                        {"type": "tool_use", "id": "call_1", "name": "goto", "input": {"url": "https://example.com"}},
                        {"type": "tool_use", "id": "call_2", "name": "screenshot", "input": {}},
                    ]},
                    {"role": "user", "content": [
                        {"type": "tool_result", "tool_use_id": "call_1", "is_error": true,
                         "content": [{"type": "text", "text": "blocked"}]},
                        {"type": "tool_result", "tool_use_id": "call_2", "is_error": false,
                         "content": [image("BAUG")]},
                    ]},
                ],
            })
        );
    }

    #[test]
    fn answer_is_read_into_text_tool_calls_and_usage() {
        let fake = Fake::serve(vec![Reply::ok(&json!({
            "content": [
                {"type": "thinking", "thinking": "hmm"},
                {"type": "text", "text": "Opening it."},
                {"type": "tool_use", "id": "toolu_1", "name": "goto", "input": {"url": "https://example.com"}},
            ],
            "usage": {"input_tokens": 12, "output_tokens": 7},
        }))]);
        let model = Anthropic::new("test-key").with_base_url(format!("{}/", fake.base_url()));
        let response = model.complete(&conversation()).unwrap();
        assert_eq!(response.text, "Opening it.");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].id, "toolu_1");
        assert_eq!(response.tool_calls[0].name, "goto");
        assert_eq!(
            response.tool_calls[0].arguments,
            json!({"url": "https://example.com"})
        );
        assert_eq!(response.usage.input_tokens, 12);
        assert_eq!(response.usage.output_tokens, 7);
        fake.finish();
    }

    #[test]
    fn debug_output_hides_the_key() {
        let shown = format!("{:?}", Anthropic::new("test-key"));
        assert!(!shown.contains("test-key"), "{shown}");
    }
}
