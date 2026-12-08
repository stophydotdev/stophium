//! A local HTTP server that answers canned replies, and a conversation to send it, for tests
//! that must not reach a provider.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};

use serde_json::{Value, json};

use super::conversation::{Message, Part, Request, Tool, ToolCall, ToolResult};

/// A request with every kind of part: images, a tool call pair, and a failed and an image result.
pub(super) fn conversation() -> Request {
    let call = |id: &str, name: &str, arguments: Value| ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments,
    };
    Request {
        model: "test-model".to_owned(),
        system: "be brief".to_owned(),
        messages: vec![
            Message::User(vec![
                Part::Text("open example.com".to_owned()),
                Part::Image(vec![1, 2, 3]),
            ]),
            Message::Assistant {
                text: "on it".to_owned(),
                tool_calls: vec![
                    call("call_1", "goto", json!({"url": "https://example.com"})),
                    call("call_2", "screenshot", json!({})),
                ],
            },
            Message::Tool(ToolResult {
                call_id: "call_1".to_owned(),
                text: "blocked".to_owned(),
                image: None,
                is_error: true,
            }),
            Message::Tool(ToolResult {
                call_id: "call_2".to_owned(),
                text: String::new(),
                image: Some(vec![4, 5, 6]),
                is_error: false,
            }),
        ],
        tools: vec![Tool {
            name: "goto".to_owned(),
            description: "open a page".to_owned(),
            parameters: json!({"type": "object", "properties": {"url": {"type": "string"}}}),
        }],
        max_tokens: 512,
    }
}

/// What the fake server answers to one request.
#[derive(Clone)]
pub(super) struct Reply {
    status: u16,
    retry_after: Option<&'static str>,
    body: String,
}

impl Reply {
    pub(super) fn ok(body: &Value) -> Self {
        Self::status(200, &body.to_string())
    }

    pub(super) fn status(status: u16, body: &str) -> Self {
        Self {
            status,
            retry_after: None,
            body: body.to_owned(),
        }
    }

    pub(super) fn retry_after(self, seconds: &'static str) -> Self {
        Self {
            retry_after: Some(seconds),
            ..self
        }
    }
}

/// A request the fake server received.
pub(super) struct Received {
    pub(super) path: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Value,
}

impl Received {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Answers one scripted reply per connection, in order, then stops.
pub(super) struct Fake {
    address: String,
    served: JoinHandle<Vec<Received>>,
}

impl Fake {
    pub(super) fn serve(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = thread::spawn(move || serve_all(&listener, &replies));
        Self { address, served }
    }

    pub(super) fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub(super) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url())
    }

    /// Waits until every scripted reply was served and returns what was received.
    pub(super) fn finish(self) -> Vec<Received> {
        self.served.join().unwrap()
    }
}

fn serve_all(listener: &TcpListener, replies: &[Reply]) -> Vec<Received> {
    let mut received = Vec::new();
    for reply in replies {
        let (stream, _) = listener.accept().unwrap();
        received.push(answer(stream, reply));
    }
    received
}

fn answer(stream: TcpStream, reply: &Reply) -> Received {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let path = request_line.split_whitespace().nth(1).unwrap().to_owned();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map_or(0, |(_, value)| value.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let retry_after = reply
        .retry_after
        .map_or_else(String::new, |seconds| format!("retry-after: {seconds}\r\n"));
    let response = format!(
        "HTTP/1.1 {} Reply\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{retry_after}connection: close\r\n\r\n{}",
        reply.status,
        reply.body.len(),
        reply.body,
    );
    reader.get_mut().write_all(response.as_bytes()).unwrap();
    Received {
        path,
        headers,
        body: serde_json::from_slice(&body).unwrap(),
    }
}
