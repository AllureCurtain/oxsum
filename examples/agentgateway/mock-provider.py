#!/usr/bin/env python3
"""Loopback-only deterministic OpenAI chat fixture; no credentials or paid calls."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import argparse
import json

MAX_BODY = 2 * 1024 * 1024


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def read_chat_body(self):
        encoding = self.headers.get("Transfer-Encoding", "").lower()
        if not encoding:
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= MAX_BODY:
                raise OverflowError
            return self.rfile.read(size)
        if encoding != "chunked" or self.headers.get("Content-Length") is not None:
            raise ValueError("unsupported request framing")
        body = bytearray()
        while True:
            line = self.rfile.readline(128)
            if not line.endswith(b"\r\n"):
                raise ValueError("incomplete chunk header")
            digits = line[:-2].split(b";", 1)[0]
            if not digits or any(c not in b"0123456789abcdefABCDEF" for c in digits):
                raise ValueError("invalid chunk size")
            size = int(digits, 16)
            if size > MAX_BODY - len(body):
                raise OverflowError
            if size == 0:
                if self.rfile.readline(128) != b"\r\n":
                    raise ValueError("unexpected request trailers")
                return body
            chunk = self.rfile.read(size)
            if len(chunk) != size or self.rfile.read(2) != b"\r\n":
                raise ValueError("incomplete chunk")
            body.extend(chunk)

    def do_POST(self):
        if self.path != "/chat/completions":
            self.send_error(404)
            return
        try:
            request = json.loads(self.read_chat_body())
            model = request["model"]
        except OverflowError:
            self.send_error(413)
            return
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=18081)
    server = ThreadingHTTPServer(("127.0.0.1", parser.parse_args().port), Provider)
    print(f"http://127.0.0.1:{server.server_port}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
