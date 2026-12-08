//! A blocking client for language models, for agents that drive a [`Page`](crate::Page).
//!
//! One [`Request`] type goes to any [`Model`]: [`Anthropic`] for the Messages API, [`OpenAi`]
//! for Chat Completions and the servers that copy it (OpenRouter, Ollama, vLLM). The caller
//! always names the model id.
//!
//! ```no_run
//! use stophium::llm::{Anthropic, Message, Model, Part, Request};
//!
//! let model = Anthropic::from_env()?;
//! let response = model.complete(&Request {
//!     model: "claude-sonnet-5-5".into(),
//!     system: "Answer in one word.".into(),
//!     messages: vec![Message::User(vec![Part::Text("Capital of France?".into())])],
//!     tools: vec![],
//!     max_tokens: 64,
//! })?;
//! println!("{}", response.text);
//! # Ok::<(), stophium::Error>(())
//! ```

mod anthropic;
mod conversation;
#[cfg(test)]
mod fake;
mod http;
mod openai;

pub use anthropic::Anthropic;
pub use conversation::{Message, Part, Request, Response, Tool, ToolCall, ToolResult, Usage};
pub use openai::OpenAi;

use crate::error::Result;

/// A language model that answers one [`Request`] at a time.
pub trait Model {
    /// Sends the conversation and waits for the whole answer. Rate limits and server errors
    /// are retried a few times first.
    ///
    /// # Errors
    ///
    /// [`Error::Model`](crate::Error::Model) when the provider cannot be reached, answers with
    /// an error status, or sends something that is not a valid answer.
    fn complete(&self, request: &Request) -> Result<Response>;
}
