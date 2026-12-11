#!/usr/bin/env python3
"""A stand-in for mac.py (same protocol, standard library only), to try the tablet's Mac mode
without the emulator (plan C12, specs/mac.md MAC-10): a 512 × 342 screen where a square bounces
(steady motion, to measure frame rates), the arrow keys move a second square, and the mouse
button draws. Run it on the dev box:

    python3 tools/mac/fake_mac.py --port 8093 [--fps 30]
"""
import argparse, json, sys, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

W, H = 512, 342
KEEP = 256


class Screen:
    def __init__(self, fps: float):
        self.px = bytearray(W * H)  # 1 = black
        self.cond = threading.Condition()
        self.seq = 1
        self.changes: dict[int, tuple[int, int, int, int]] = {}  # seq → rect changed to reach it
        self.ball = [40, 40, 5, 3]  # x, y, dx, dy
        self.box = [240, 160]
        self.pointer = (0, 0)
        self.button = False
        self.held: set[str] = set()
        self.fps = fps
        self._rect(0, 0, W, H, 0)
        self._rect(*self.box, 32, 32, 1)
        threading.Thread(target=self.run, daemon=True).start()

    def _rect(self, x, y, w, h, v):
        x0, y0, x1, y1 = max(0, x), max(0, y), min(W, x + w), min(H, y + h)
        for yy in range(y0, y1):
            self.px[yy * W + x0: yy * W + x1] = bytes([v]) * (x1 - x0)

    def _changed(self, x, y, w, h):
        """Call with the lock held."""
        x0, y0, x1, y1 = max(0, x), max(0, y), min(W, x + w), min(H, y + h)
        if x1 <= x0 or y1 <= y0:
            return
        self.seq += 1
        self.changes[self.seq] = (x0, y0, x1, y1)
        self.changes.pop(self.seq - KEEP, None)
        self.cond.notify_all()

    def run(self):
        while True:
            time.sleep(1 / self.fps)
            with self.cond:
                x, y, dx, dy = self.ball
                self._rect(x, y, 24, 24, 0)
                nx, ny = x + dx, y + dy
                if not 0 <= nx <= W - 24:
                    dx, nx = -dx, x - dx
                if not 0 <= ny <= H - 24:
                    dy, ny = -dy, y - dy
                self.ball = [nx, ny, dx, dy]
                self._rect(nx, ny, 24, 24, 1)
                self._changed(min(x, nx), min(y, ny), 24 + abs(dx), 24 + abs(dy))
                # The arrows move the other square while held.
                bx, by = self.box
                mx = ("ArrowRight" in self.held) - ("ArrowLeft" in self.held)
                my = ("ArrowDown" in self.held) - ("ArrowUp" in self.held)
                if mx or my:
                    self._rect(bx, by, 32, 32, 0)
                    self.box = [min(max(bx + 4 * mx, 0), W - 32), min(max(by + 4 * my, 0), H - 32)]
                    self._rect(*self.box, 32, 32, 1)
                    self._changed(min(bx, self.box[0]), min(by, self.box[1]), 36, 36)

    def input(self, events):
        with self.cond:
            for ev in events:
                if ev[0] == "m":
                    self.pointer = (min(max(ev[1], 0), W - 1), min(max(ev[2], 0), H - 1))
                    if self.button:
                        self._dot()
                elif ev[0] in "du":
                    self.button = ev[0] == "d"
                    if self.button:
                        self._dot()
                elif ev[0] == "t":
                    pass
                elif ev[2]:
                    self.held.add(ev[1])
                else:
                    self.held.discard(ev[1])
            print(f"input {events}", file=sys.stderr, flush=True)

    def _dot(self):
        x, y = self.pointer
        self._rect(x - 2, y - 2, 5, 5, 1)
        self._changed(x - 2, y - 2, 5, 5)

    def frame(self, since: int, wait: float):
        deadline = time.monotonic() + wait
        with self.cond:
            while self.seq == since and (left := deadline - time.monotonic()) > 0:
                self.cond.wait(left)
            meta = {"seq": self.seq, "state": "running", "msg": "", "w": W, "h": H, "x": 0, "y": 0, "rw": 0, "rh": 0}
            if self.seq == since:
                return meta, b""
            if 0 < since < self.seq and all(s in self.changes for s in range(since + 1, self.seq + 1)):
                rs = [self.changes[s] for s in range(since + 1, self.seq + 1)]
                x0, y0 = min(r[0] for r in rs), min(r[1] for r in rs)
                x1, y1 = max(r[2] for r in rs), max(r[3] for r in rs)
            else:
                x0, y0, x1, y1 = 0, 0, W, H
            meta.update(x=x0, y=y0, rw=x1 - x0, rh=y1 - y0)
            out = bytearray()
            for y in range(y0, y1):
                row = self.px[y * W + x0: y * W + x1]
                for i in range(0, len(row), 8):
                    b = 0
                    for j, v in enumerate(row[i:i + 8]):
                        b |= v << (7 - j)
                    out.append(b)
            return meta, bytes(out)


def parse(e: str):
    out = []
    for tok in filter(None, e.split(",")):
        p = tok.split(":")
        if p[0] == "m":
            out.append(("m", int(p[1]), int(p[2])))
        elif p[0] in ("d", "u"):
            out.append((p[0],))
        elif p[0] == "k":
            out.append(("k", p[1], p[2] == "1"))
        elif p[0] == "t":
            out.append(("t", p[1], p[2] == "1"))  # MAC-19: logged only
        else:
            raise ValueError(tok)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8093)
    ap.add_argument("--fps", type=float, default=30)
    args = ap.parse_args()
    scr = Screen(args.fps)

    class H(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *a):
            pass

        def reply(self, code, body, kind="text/plain"):
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)
            self.close_connection = True

        def do_GET(self):
            u = urllib.parse.urlsplit(self.path)
            q = {k: v[0] for k, v in urllib.parse.parse_qs(u.query).items()}
            try:
                if u.path == "/frame":
                    meta, bits = scr.frame(int(q.get("v", 0)), int(q.get("wait", 8000)) / 1000)
                    self.reply(200, json.dumps(meta).encode() + b"\n" + bits, "application/octet-stream")
                elif u.path == "/input":
                    scr.input(parse(q.get("e", "")))
                    self.reply(200, b"ok")
                else:
                    self.reply(200, b"fake rm1-mac")
            except (ValueError, IndexError) as e:
                self.reply(400, str(e).encode())
            except (BrokenPipeError, ConnectionResetError):
                pass

    srv = ThreadingHTTPServer((args.host, args.port), H)
    srv.daemon_threads = True
    print(f"fake rm1-mac on {args.host}:{args.port}, {args.fps} fps", file=sys.stderr, flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
