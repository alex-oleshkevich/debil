"""model.py PORT: a scripted model behind an OpenAI-compatible API. It does what the message says.

slow N          writes for N seconds
edit WORD       writes WORD.txt
run it          runs a command
tool NAME {JSON} then {JSON} end    calls a tool, one step after the other
"""
import json
import re
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def begin(self, kind):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.end_headers()

    def do_GET(self):
        self.begin("application/json")
        self.wfile.write(json.dumps({"data": [{"id": "demo-model"}, {"id": "other-model"}]}).encode())

    def say(self, delta, reason=None, usage=None):
        part = {"choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
        if usage:
            part["usage"] = usage
        self.wfile.write(b"data: " + json.dumps(part).encode() + b"\n\n")
        self.wfile.flush()

    def answer(self, asked):
        """What it says or calls. Returns why it stops."""
        messages = asked["messages"]
        last = max((i for i, m in enumerate(messages) if m["role"] == "user"), default=0)
        steps = sum(m["role"] == "tool" for m in messages[last:])
        content = messages[last].get("content")
        text = content if isinstance(content, str) else " ".join(p.get("text", "") for p in content or [])
        call = None
        if not asked.get("tools"):
            self.say({"content": "Title " + (re.findall(r"(?:slow|edit) \w+", text) or ["plain"])[0]})
        elif tool := re.search(r"tool (\w+) (.*?) end", text, re.S):
            each = tool[2].split(" then ")
            call = (tool[1], each[steps]) if steps < len(each) else None
        elif (edit := re.search(r"edit (\w+)", text)) and not steps:
            call = ("write_file", json.dumps({"path": edit[1] + ".txt", "content": edit[1] + "\nsecond line\n"}))
        elif "run it" in text and not steps:
            call = ("bash", json.dumps({"command": "touch made-by-command.txt"}))
        elif slow := re.search(r"slow (\d+)", text):
            for number in range(int(slow[1]) * 5):
                self.say({"content": f"word{number} "})
                time.sleep(0.2)
            return "stop"
        if call:
            function = {"name": call[0], "arguments": call[1]}
            self.say({"tool_calls": [{"index": 0, "id": f"c{len(messages)}", "type": "function", "function": function}]})
            return "tool_calls"
        if asked.get("tools"):
            number = sum(m["role"] == "user" for m in messages)
            self.say({"content": f"Answer to message {number}.\n\nA second paragraph."})
        return "stop"

    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.begin("text/event-stream")
        try:
            reason = self.answer(asked)
            self.say({}, reason, {"prompt_tokens": 5200, "completion_tokens": 140})
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            print("cut off", flush=True)


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Model).serve_forever()
