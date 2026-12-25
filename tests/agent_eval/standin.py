"""A local server in place of the Anthropic API, for testing the harness without a model or money.

It plays each task's scripted solution and refuses what the real model refuses: options it rejects, and any
change to what was sent before. Its results say nothing about how well a model does.
"""

import http.server
import json
import threading

from gate import without_cache_marks


class StandIn:
    def __init__(self):
        self.usage = {}  # changes to the made-up token counts
        self.scripts, self.sent, self.problems, self.requests, self.lock = {}, {}, [], [], threading.Lock()
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):
                raw = self.rfile.read(int(self.headers["content-length"]))
                try:
                    answer, status = outer.answer(json.loads(raw)), 200
                except ValueError as error:
                    outer.problems.append(str(error))
                    answer, status = {"type": "error", "error": {"type": "invalid_request_error", "message": str(error)}}, 400
                data = json.dumps(answer).encode()
                self.send_response(status)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_port}"

    def answer(self, body):
        self.requests.append({key: value for key, value in body.items() if key != "messages"})
        if {"temperature", "top_p", "top_k"} & set(body):
            raise ValueError("sampling options are not supported")
        if (body.get("tool_choice") or {}).get("type") in ("any", "tool"):
            raise ValueError("a forced tool_choice is not supported for this model")
        if (body.get("thinking") or {"type": "adaptive"})["type"] != "adaptive":
            raise ValueError("thinking must be adaptive")
        if (body.get("output_config") or {}).get("effort") != "medium":
            raise ValueError("the effort is not set")
        if body["messages"][-1]["role"] == "assistant":
            raise ValueError("a prefilled answer is not supported")
        plain = without_cache_marks(body)
        messages, setup = plain["messages"], [plain.get("system"), plain["tools"]]
        with self.lock:
            script = next(((task, code) for task, code in self.scripts.items() if task in json.dumps(messages[0], ensure_ascii=False)), None)
        if script is None:
            raise ValueError("no script for this task")
        turn = sum(message["role"] == "assistant" for message in messages)
        if turn:
            before = self.sent.get(script[0])
            if not before or before[0] != setup or messages[: len(before[1])] != before[1]:
                raise ValueError("the system prompt, tools or earlier messages changed")
        self.sent[script[0]] = (setup, messages)
        call = ("python", {"code": script[1]}) if turn == 0 else ("finish_from_repl", {"expression": "ANSWER"})
        if turn > 1:
            call = ("finish", {"result": "CANNOT: the scripted solution failed", "success": False})
        return {
            "id": f"msg_{turn}", "type": "message", "role": "assistant", "model": body["model"],
            "content": [{"type": "thinking", "thinking": "", "signature": "c3RhbmQtaW4="},
                        {"type": "tool_use", "id": f"toolu_{turn}", "name": call[0], "input": call[1]}],
            "stop_reason": "tool_use", "stop_sequence": None,
            "usage": {"input_tokens": 10, "output_tokens": 100, "cache_creation_input_tokens": 1000 if turn else 6000,
                      "cache_read_input_tokens": 6000 if turn else 0, **self.usage},
        }  # fmt: skip
