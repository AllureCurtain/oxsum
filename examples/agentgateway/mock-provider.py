#!/usr/bin/env python3
"""Loopback-only deterministic OpenAI chat fixture; no credentials or paid calls."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        if self.path != "/chat/completions":
            self.send_error(404)
            return
        try:
            length = int(self.headers.get("content-length", "0"))
            if not 0 < length <= 1024 * 1024:
                self.send_error(413)
                return
            request = json.loads(self.rfile.read(length))
            model = request["model"]
        except (ValueError, KeyError, TypeError):
            self.send_error(400)
            return
        usage = {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
        identity = {"id": "chatcmpl-oxsum-relay-fixture", "model": model}
        if request.get("stream"):
            identity["object"] = "chat.completion.chunk"
            frames = [
                dict(identity, choices=[{"index": 0, "delta": {"role": "assistant", "content": "Hello from the fixture."}, "finish_reason": None}]),
                dict(identity, choices=[{"index": 0, "delta": {}, "finish_reason": "stop"}]),
                dict(identity, choices=[], usage=usage),
            ]
            body = ("".join(f"data: {json.dumps(frame)}\n\n" for frame in frames)
                    + "data: [DONE]\n\n").encode()
            content_type = "text/event-stream"
        else:
            body = json.dumps(dict(identity, object="chat.completion", usage=usage,
                choices=[{"index": 0, "message": {"role": "assistant", "content": "Hello from the fixture."}, "finish_reason": "stop"}])).encode()
            content_type = "application/json"
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    server = ThreadingHTTPServer(("127.0.0.1", 18081), Provider)
    print("Synthetic provider on 127.0.0.1:18081; press Ctrl-C to stop.", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
