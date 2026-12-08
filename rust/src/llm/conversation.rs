//! The provider-neutral conversation: what is sent to a model and what comes back.

use serde::Deserialize;
use serde_json::Value;

/// One request to a model. There is no default model: the caller always names one.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The provider's model id.
    pub model: String,
    /// The system prompt. Left out of the request when empty.
    pub system: String,
    /// The conversation so far, oldest first.
    pub messages: Vec<Message>,
    /// The tools the model may call. Left out of the request when empty.
    pub tools: Vec<Tool>,
    /// The most tokens the model may generate.
    pub max_tokens: u32,
}

/// One turn of the conversation.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// What the user says.
    User(Vec<Part>),
    /// What the model said earlier: text, tool calls, or both.
    Assistant {
        /// The words the model wrote, possibly empty.
        text: String,
        /// The tools the model asked for.
        tool_calls: Vec<ToolCall>,
    },
    /// The answer to one earlier tool call. Answer every call of an assistant turn, in order.
    Tool(ToolResult),
}

/// A piece of a user message.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Plain text.
    Text(String),
    /// A PNG image, as raw bytes.
    Image(Vec<u8>),
}

/// A tool the model may call.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// The name the model calls it by.
    pub name: String,
    /// What the tool does and when to use it.
    pub description: String,
    /// A JSON Schema object describing the arguments.
    pub parameters: Value,
}

/// The model asking for a tool to run.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// Pairs the call with its [`ToolResult`].
    pub id: String,
    /// The tool's name.
    pub name: String,
    /// The arguments, as a JSON value.
    pub arguments: Value,
}

/// What a tool call produced.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    /// The [`ToolCall::id`] this answers.
    pub call_id: String,
    /// The output, or the failure message when `is_error` is set.
    pub text: String,
    /// A PNG image, such as a screenshot, as raw bytes.
    pub image: Option<Vec<u8>>,
    /// The tool failed.
    pub is_error: bool,
}

/// What a model answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The words the model wrote, possibly empty.
    pub text: String,
    /// The tools the model asked for, in order. Empty when it is done.
    pub tool_calls: Vec<ToolCall>,
    /// What the request cost.
    pub usage: Usage,
}

/// Tokens a request used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Usage {
    /// Tokens the model read.
    #[serde(default, alias = "prompt_tokens")]
    pub input_tokens: u64,
    /// Tokens the model wrote.
    #[serde(default, alias = "completion_tokens")]
    pub output_tokens: u64,
}
