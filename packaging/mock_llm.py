#!/usr/bin/env python3
"""Scripted OpenAI-compatible endpoint for smoke tests (stdlib only).

Last user message:
  TOOL <name> <json>   -> one tool call (e.g. terminal, mcp__crew__message_bot)
  anything else        -> "Echo: <message>"
After a tool result      -> "Tool result: <first 600 chars>"
"""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _json(self, obj):
        b = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        self._json({"object": "list", "data": [{"id": "mock-model", "object": "model"}]})

    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(n) or b"{}")
        msgs = body.get("messages", [])
        last = msgs[-1] if msgs else {}
        content = last.get("content")
        content = content if isinstance(content, str) else json.dumps(content)
        call = None
        if last.get("role") == "tool":
            text = "Tool result: " + content[:600]
        elif "TOOL " in content:
            rest = content.split("TOOL ", 1)[1].strip()
            name, _, args = rest.partition(" ")
            call = {"id": "call_1", "type": "function", "function": {"name": name, "arguments": args or "{}"}}
            text = None
        else:
            text = "Echo: " + content[-300:]
        if body.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            base = {"id": "x", "object": "chat.completion.chunk", "created": 1, "model": "mock-model"}

            def ev(d):
                self.wfile.write(b"data: " + json.dumps(d).encode() + b"\n\n")

            if call:
                ev({**base, "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{"index": 0, **call}]}, "finish_reason": None}]})
                ev({**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})
            else:
                for i in range(0, len(text), 24):
                    ev({**base, "choices": [{"index": 0, "delta": {"content": text[i:i + 24]}, "finish_reason": None}]})
                ev({**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}})
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            return
        msg = {"role": "assistant", "content": text}
        if call:
            msg["tool_calls"] = [call]
        self._json({"id": "x", "object": "chat.completion", "created": 1, "model": "mock-model", "choices": [{"index": 0, "message": msg, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}})


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
