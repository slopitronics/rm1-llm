#!/usr/bin/env python3
"""Mock OpenAI-compatible vLLM server for tests (specs/testing.md). Python 3 stdlib only.

    tools/mock_vllm.py [--host 0.0.0.0] [--port 8001] [--scenario ok] [--save DIR]
                       [--expect-size 1404x1872] [--port-file FILE]

Pick the scenario per run (--scenario), per request (header X-Mock-Scenario), or for all
later requests with  POST /mock/scenario  {"scenario": "stall"}  (used by the device e2e,
since the app doesn't send the header). GET /mock/requests lists saved requests.

--port 0 picks a free port; with --port-file the chosen port is written there (for tests).
"""
import argparse
import base64
import json
import os
import struct
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

OK_TEXT = ("The circled code limits how many API calls run at once. asyncio.Semaphore(10) "
           "hands out ten permits; each call_llm waits for one inside 'async with', so even "
           "with 100 tasks only ten requests are in flight.\n\nWhen a call finishes its permit "
           "is released and the next waiting task starts. num_retries=3 separately retries "
           "transient failures with backoff.")
LONG_TEXT = "\n\n".join(f"Paragraph {i}. " + ("This sentence fills space on the panel. " * 12)
                        for i in range(1, 9))
UNICODE_TEXT = "Naïve café — “quotes” and ünïcödé, plus emoji-free symbols: ±×÷ → ✓."

state = {"scenario": "ok", "save": None, "expect": None, "count": 0}
lock = threading.Lock()


def png_info(data: bytes):
    """Return (width, height, bit_depth, colour_type) from a PNG header, or raise."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    length, tag = struct.unpack(">I4s", data[8:16])
    if tag != b"IHDR":
        raise ValueError("no IHDR")
    w, h, depth, ctype = struct.unpack(">IIBB", data[16:26])
    # Validate it fully decompresses (catches truncated uploads).
    idat = b""
    pos = 8
    while pos < len(data):
        ln, tg = struct.unpack(">I4s", data[pos:pos + 8])
        if tg == b"IDAT":
            idat += data[pos + 8:pos + 8 + ln]
        pos += 12 + ln
    raw = zlib.decompress(idat)
    row = (w * depth + 7) // 8 + 1
    if len(raw) != row * h:
        raise ValueError(f"decoded size {len(raw)} != {row * h}")
    return w, h, depth, ctype


MAX_IMAGES = 8  # like the Spark's vLLM (--limit-mm-per-prompt image 8), CV-13


def validate(body: dict):
    """LLM-1 / CV-11 shape check. Returns (ok, reason, pngs): every image, in order; the first
    is the page."""
    try:
        assert body.get("stream") is True, "stream must be true"
        assert isinstance(body.get("model"), str) and body["model"], "model missing"
        msgs = body["messages"]
        assert msgs[0]["role"] == "system", "first message must be system"
        roles = [m["role"] for m in msgs[1:]]
        want = ["user" if i % 2 == 0 else "assistant" for i in range(len(roles))]
        assert roles == want and roles[-1] == "user", f"roles {roles}: want user/assistant turns ending with user"
        user = msgs[1]
        texts = [p for p in user["content"] if p["type"] == "text"]
        assert texts and texts[0]["text"], "user text missing"
        pngs = []
        prefix = "data:image/png;base64,"
        for m in msgs[1:]:
            if m["role"] == "assistant":
                assert isinstance(m["content"], str), "assistant content must be text"
                continue
            for p in m["content"]:
                if p["type"] != "image_url":
                    continue
                url = p["image_url"]["url"]
                assert url.startswith(prefix), "image must be a base64 PNG data URL"
                png = base64.b64decode(url[len(prefix):], validate=True)
                w, h, depth, ctype = png_info(png)
                assert ctype == 0, f"PNG colour type {ctype}, want 0 (greyscale)"
                assert depth == 4, f"PNG bit depth {depth}, want 4"
                pngs.append(png)
        assert pngs, "no image"
        assert len(pngs) <= MAX_IMAGES, f"{len(pngs)} images, limit {MAX_IMAGES}"
        if state["expect"]:
            w, h, _, _ = png_info(pngs[0])
            assert (w, h) == state["expect"], f"PNG size {w}x{h}, want {state['expect']}"
        return True, "", pngs
    except (AssertionError, KeyError, IndexError, TypeError, ValueError) as e:
        return False, str(e) or type(e).__name__, None


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        if os.environ.get("MOCK_VERBOSE"):
            super().log_message(fmt, *args)

    def send_json(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/v1/models":
            self.send_json(200, {"object": "list", "data": [{"id": "mock", "object": "model"}]})
        elif self.path == "/mock/requests":
            self.send_json(200, {"count": state["count"], "scenario": state["scenario"]})
        else:
            self.send_json(404, {"error": {"message": "not found"}})

    def read_body(self):
        n = int(self.headers.get("Content-Length", "0"))
        return self.rfile.read(n)

    def do_POST(self):
        raw = self.read_body()
        if self.path == "/mock/scenario":
            state["scenario"] = json.loads(raw)["scenario"]
            return self.send_json(200, {"scenario": state["scenario"]})
        if self.path != "/v1/chat/completions":
            return self.send_json(404, {"error": {"message": "not found"}})
        try:
            body = json.loads(raw)
        except ValueError:
            return self.send_json(400, {"error": {"message": "body is not JSON"}})
        ok, reason, pngs = validate(body)
        with lock:
            state["count"] += 1
            n = state["count"]
        if state["save"]:
            os.makedirs(state["save"], exist_ok=True)
            with open(os.path.join(state["save"], f"req{n:03d}.json"), "w") as f:
                slim = json.loads(json.dumps(body))
                for m in slim.get("messages", []):
                    for p in m.get("content") if isinstance(m.get("content"), list) else []:
                        if isinstance(p, dict) and "image_url" in p:
                            p["image_url"]["url"] = "<png>"
                json.dump({"valid": ok, "reason": reason, "body": slim}, f, indent=1)
            # reqNNN.png is the page; later images (view, question) are reqNNN-2.png, ...
            for i, png in enumerate(pngs or []):
                name = f"req{n:03d}.png" if i == 0 else f"req{n:03d}-{i + 1}.png"
                with open(os.path.join(state["save"], name), "wb") as f:
                    f.write(png)
        if not ok:
            return self.send_json(400, {"error": {"message": f"mock: invalid request: {reason}"}})
        scenario = self.headers.get("X-Mock-Scenario") or state["scenario"]
        getattr(self, "s_" + scenario, self.s_unknown)()

    # --- streaming helpers -------------------------------------------------
    def start_stream(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()

    def raw_chunk(self, data: bytes):
        self.wfile.write(b"%x\r\n" % len(data) + data + b"\r\n")
        self.wfile.flush()

    def event(self, delta=None, finish=None, obj=None):
        if obj is None:
            obj = {"id": "mock", "object": "chat.completion.chunk", "model": "mock",
                   "choices": [{"index": 0, "delta": delta or {}, "finish_reason": finish}]}
        self.raw_chunk(b"data: " + json.dumps(obj).encode() + b"\n\n")

    def end_stream(self, done=True):
        if done:
            self.raw_chunk(b"data: [DONE]\n\n")
        self.wfile.write(b"0\r\n\r\n")
        self.wfile.flush()

    def stream_text(self, text, piece=12, delay=0.02, finish="stop"):
        self.start_stream()
        self.event({"role": "assistant", "content": ""})
        for i in range(0, len(text), piece):
            self.event({"content": text[i:i + piece]})
            time.sleep(delay)
        self.event({}, finish=finish)
        self.end_stream()

    # --- scenarios -----------------------------------------------------------
    def s_ok(self):
        self.stream_text(OK_TEXT)

    def s_long(self):
        self.stream_text(LONG_TEXT, piece=40, delay=0.01)

    def s_unicode(self):
        self.stream_text(UNICODE_TEXT, piece=3)

    def s_reasoning(self):
        self.start_stream()
        for w in "Let me look at the circled part first .".split():
            self.event({"reasoning_content": w + " "})
            time.sleep(0.02)
        for w in OK_TEXT.split(" ")[:12]:
            self.event({"content": w + " "})
        self.event({}, finish="stop")
        self.end_stream()

    def s_split(self):
        # Chunks cut mid-line and mid-UTF-8 character, CRLF line ends, comments.
        payload = (b": keep-alive\r\n\r\n"
                   + b"data: " + json.dumps({"choices": [{"delta": {"content": "café — "}}]}, ensure_ascii=False).encode() + b"\r\n\r\n"
                   + b"data: " + json.dumps({"choices": [{"delta": {"content": "done"}}]}).encode() + b"\r\n\r\n"
                   + b"data: [DONE]\r\n\r\n")
        self.start_stream()
        for i in range(0, len(payload), 5):
            self.raw_chunk(payload[i:i + 5])
            time.sleep(0.005)
        self.wfile.write(b"0\r\n\r\n")

    def s_truncated(self):
        self.stream_text("This answer is cut", finish="length")

    def s_slow_first(self):
        self.start_stream()
        time.sleep(float(os.environ.get("MOCK_SLOW_S", "5")))
        self.event({"content": "too late"})
        self.end_stream()

    def s_stall(self):
        self.start_stream()
        self.event({"content": "Partial answer "})
        time.sleep(float(os.environ.get("MOCK_STALL_S", "30")))
        self.end_stream()

    def s_http_500(self):
        self.send_json(500, {"error": {"message": "mock internal error", "type": "InternalServerError"}})

    def s_http_400(self):
        self.send_json(400, {"error": {"message": "This model's maximum context length is 32768 tokens", "type": "BadRequestError"}})

    def s_garbage(self):
        self.start_stream()
        self.event({"content": "ok so far "})
        self.raw_chunk(b"data: {this is not json\n\n")
        self.end_stream()

    def s_drop(self):
        self.start_stream()
        self.event({"content": "Partial "})
        self.wfile.flush()
        self.connection.shutdown(2)
        self.close_connection = True

    def s_no_done(self):
        self.start_stream()
        self.event({"content": "Answer without DONE"})
        self.end_stream(done=False)

    def s_unknown(self):
        self.send_json(500, {"error": {"message": f"mock: unknown scenario {state['scenario']}"}})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8001)
    ap.add_argument("--scenario", default="ok")
    ap.add_argument("--save", default=None, help="directory to save requests + PNGs")
    ap.add_argument("--expect-size", default=None, help="WxH the PNG must have")
    ap.add_argument("--port-file", default=None)
    a = ap.parse_args()
    state["scenario"] = a.scenario
    state["save"] = a.save
    if a.expect_size:
        w, h = a.expect_size.lower().split("x")
        state["expect"] = (int(w), int(h))
    srv = ThreadingHTTPServer((a.host, a.port), Handler)
    srv.daemon_threads = True
    port = srv.server_address[1]
    if a.port_file:
        tmp = a.port_file + ".tmp"
        with open(tmp, "w") as f:
            f.write(str(port))
        os.replace(tmp, a.port_file)
    print(f"mock vLLM on {a.host}:{port} scenario={a.scenario}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
