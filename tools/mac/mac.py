#!/usr/bin/env python3
"""A classic Mac for the reMarkable (plan C12, specs/mac.md): Infinite Mac (an emulated Mac in a
web page) runs in a headless Chromium on this machine; the tablet gets its 1-bit screen as
changed rectangles and sends back the pen as the mouse and its keys. Separate from the web
renderer (tools/web/) on purpose: own container, own browser, own code, so that the emulator can
later be swapped (a native Basilisk II / Mini vMac) without touching the web.

Protocol (plain HTTP GET, LAN only):
    /frame?v=SEQ&wait=MS   the screen once it differs from what the tablet has (SEQ, 0 = none),
                           or after MS milliseconds: one line of JSON, a newline, then the bits.
                           JSON: {"seq", "state", "msg", "w", "h", "x", "y", "rw", "rh"}: the
                           Mac screen is w × h; the bits are the rw × rh rectangle at (x, y),
                           row by row, each row padded to whole bytes, MSB first, 1 = black.
                           rw = 0: nothing new (only "state"/"msg" may have changed).
    /input?e=EVENTS        comma-separated: m:X:Y (pointer to Mac pixel X, Y), d / u (button
                           down / up), k:KEY:1 / k:KEY:0 (KEY, a DOM key name, down / up),
                           t:KEY:1 / t:KEY:0 (MAC-19: type KEY, with Shift or not, one after another).
    /                      "rm1-mac" (health check)

The page starts on the first /frame and keeps running between visits (a game stays where it was
left) until nobody has asked for IDLE seconds. The browser profile lives on a volume, so
Infinite Mac's "Saved HD" survives restarts. Only the configured site may be the page: other
top-level navigations are refused; the container's firewall keeps it off the LAN (MAC-9).
"""
import argparse, base64, collections, json, os, queue, sys, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import numpy as np
from playwright.sync_api import Error as PwError, sync_playwright

from keytime import KeyTimer

URL = "https://infinitemac.org/1988/System%206.0"
IDLE = 30 * 60  # s without a request: close the page (the emulator stops)
WATCHED = 5.0  # s after the last /frame: keep grabbing the screen
KEEP = 64  # frames kept to diff against

# MAC-3: the emulator's screen, 1 bit per pixel, packed like the protocol's rows. The canvas is
# read where it is drawn (2-D) or copied first (WebGL); nothing else of the page is captured.
GRAB_JS = r"""() => {
  const cs = [...document.querySelectorAll('canvas')].filter(c => c.width >= 256 && c.height >= 128);
  const c = document.querySelector('canvas.Mac-Screen') || cs.sort((a, b) => b.width * b.height - a.width * a.height)[0];
  if (!c) {
    // The page's own progress line ("Loading data files… (3/4)"), not its menu.
    const lines = (document.body ? document.body.innerText : '').split('\n').map(l => l.trim());
    const t = lines.find(l => /loading|starting|downloading|booting/i.test(l)) || 'Starting the Mac…';
    return {msg: t.slice(0, 80)};
  }
  const W = c.width, H = c.height;
  let data, how = '2d';
  const g = c.getContext('2d');
  if (g) {
    data = g.getImageData(0, 0, W, H).data;
  } else {
    how = 'copy';
    if (!window.__rm1 || window.__rm1.width !== W || window.__rm1.height !== H) window.__rm1 = new OffscreenCanvas(W, H);
    const o = window.__rm1.getContext('2d', {willReadFrequently: true});
    o.drawImage(c, 0, 0);
    data = o.getImageData(0, 0, W, H).data;
  }
  const rb = (W + 7) >> 3, out = new Uint8Array(rb * H);
  for (let y = 0, i = 0; y < H; y++) {
    const row = y * rb;
    for (let x = 0; x < W; x++, i += 4) {
      if (data[i] + data[i + 1] + data[i + 2] < 384) out[row + (x >> 3)] |= 0x80 >> (x & 7);
    }
  }
  let s = '';
  for (let i = 0; i < out.length; i += 0x8000) s += String.fromCharCode.apply(null, out.subarray(i, i + 0x8000));
  const r = c.getBoundingClientRect();
  return {w: W, h: H, b: btoa(s), how, left: r.left, top: r.top, cw: r.width, ch: r.height};
}"""


def log(*a):
    print(*a, file=sys.stderr, flush=True)


def bounds(d: np.ndarray):
    """The smallest rectangle (x, y, w, h) holding every True of `d`, or None."""
    rows, cols = np.flatnonzero(d.any(axis=1)), np.flatnonzero(d.any(axis=0))
    if not len(rows):
        return None
    return int(cols[0]), int(rows[0]), int(cols[-1] - cols[0] + 1), int(rows[-1] - rows[0] + 1)


def parse_events(e: str) -> list[tuple]:
    """MAC-5, MAC-6: the /input events, checked (anything else is a ValueError)."""
    out = []
    for tok in filter(None, e.split(",")):
        p = tok.split(":")
        if p[0] == "m" and len(p) == 3:
            out.append(("m", int(p[1]), int(p[2])))
        elif p[0] in ("d", "u") and len(p) == 1:
            out.append((p[0],))
        elif p[0] == "k" and len(p) == 3 and p[2] in ("0", "1") and 0 < len(p[1]) <= 12:
            out.append(("k", p[1], p[2] == "1"))
        elif p[0] == "t" and len(p) == 3 and p[2] in ("0", "1") and 0 < len(p[1]) <= 12:
            out.append(("t", p[1], p[2] == "1"))  # MAC-19: typed, 1 = with Shift
        else:
            raise ValueError(f"bad event {tok!r}")
    return out


class Mac:
    """The page and its screen. Playwright's sync API belongs to one thread: `run` does every
    browser call; HTTP threads only queue input and wait for new frames."""

    def __init__(self, url: str, profile: str, poll_s: float, min_hold_s: float):
        self.url, self.profile, self.poll_s = url, profile, poll_s
        self.keys = KeyTimer(min_hold=min_hold_s)  # MAC-11
        self.inputs: queue.Queue = queue.Queue()
        self.cond = threading.Condition()
        self.seq = 0  # bumped on every change of the screen, the state or the message
        self.frames: collections.OrderedDict[int, np.ndarray] = collections.OrderedDict()
        self.state, self.msg = "starting", "Starting the Mac…"
        self.wanted = 0.0  # time of the last /frame
        self.asked = 0.0  # time of the last request of any kind
        self.geom = None  # the canvas on the page: (left, top, css w, css h, mac w, mac h)
        self.held: set[str] = set()
        self.stats = collections.Counter()
        threading.Thread(target=self.run, daemon=True).start()

    # --- HTTP threads -----------------------------------------------------------------------
    def want(self):
        now = time.monotonic()
        self.wanted = self.asked = now

    def frame(self, since: int, wait_s: float) -> tuple[dict, bytes]:
        self.want()
        deadline = time.monotonic() + wait_s
        with self.cond:
            while self.seq == since and (left := deadline - time.monotonic()) > 0:
                self.cond.wait(left)
                self.wanted = time.monotonic()
            meta = {"seq": self.seq, "state": self.state, "msg": self.msg, "w": 0, "h": 0, "x": 0, "y": 0, "rw": 0, "rh": 0}
            cur = next(reversed(self.frames.values()), None)
            if cur is None or self.seq == since:
                return meta, b""
            meta["h"], meta["w"] = cur.shape
            base = self.frames.get(since)
            if base is None or base.shape != cur.shape:
                r = (0, 0, cur.shape[1], cur.shape[0])
            else:
                r = bounds(base != cur)
            if r is None:
                return meta, b""
            x, y, w, h = r
            meta.update(x=x, y=y, rw=w, rh=h)
            return meta, np.packbits(cur[y:y + h, x:x + w], axis=1).tobytes()

    def input(self, events: list[tuple]):
        self.asked = time.monotonic()
        self.inputs.put(events)

    def _publish(self, state=None, msg=None, bits=None):
        with self.cond:
            changed = False
            if state is not None and (state, msg) != (self.state, self.msg):
                self.state, self.msg = state, msg
                changed = True
            last = next(reversed(self.frames.values()), None)
            if bits is not None and (last is None or last.shape != bits.shape or (last != bits).any()):
                last = bits
                changed = True
            if changed:
                self.seq += 1
                if last is not None:
                    self.frames[self.seq] = last
                    while len(self.frames) > KEEP:
                        self.frames.popitem(last=False)
                self.cond.notify_all()
            return changed

    # --- the browser thread -----------------------------------------------------------------
    def run(self):
        pw = sync_playwright().start()
        ctx = page = None
        last_stats = time.monotonic()
        while True:
            now = time.monotonic()
            try:
                if page is None:
                    if now - self.wanted > WATCHED:
                        self._drain(None, block=1.0)  # input with no page: dropped
                        continue
                    ctx, page = self.open(pw)
                if now - self.asked > IDLE:
                    log("idle: closing the page")
                    self.close(ctx)
                    ctx = page = None
                    self._publish("starting", "Starting the Mac…")
                    continue
                self._drain(page, block=0)
                if now - self.wanted < WATCHED:
                    t0 = time.monotonic()
                    self.grab(page)
                    self.stats["grab ms"] += int((time.monotonic() - t0) * 1000)
                    self.stats["grabs"] += 1
                    # Sleep until the next grab, but wake for input at once.
                    self._drain(page, block=max(0.0, self.poll_s - (time.monotonic() - t0)))
                else:
                    self._drain(page, block=0.5)
            except PwError as e:
                msg = str(e).split("\n")[0][:120]
                log(f"browser error: {msg}")
                self._publish("error", f"The Mac stopped: {msg}")
                self.close(ctx)
                ctx = page = None
                time.sleep(5)
            if now - last_stats >= 10 and self.stats["grabs"]:
                s, n = self.stats, self.stats["grabs"]
                log(f"{n / (now - last_stats):.1f} grabs/s ({s['grab ms'] / n:.0f} ms each), "
                    f"{s['changes'] / (now - last_stats):.1f} changes/s, {s['inputs']} inputs [{s['how']}]")
                self.stats = collections.Counter(how=s["how"])
                last_stats = now

    def open(self, pw):
        log(f"opening {self.url}")
        self._publish("starting", "Starting the Mac…")
        # A container stopped while the browser ran (a restart after an edit) leaves Chromium's
        # "profile in use" locks behind, naming the old container's hostname; the next browser
        # then refuses the profile. Only this service uses it: clear them.
        for name in ("SingletonLock", "SingletonSocket", "SingletonCookie"):
            path = os.path.join(self.profile, name)
            if os.path.lexists(path):
                os.remove(path)
        ctx = pw.chromium.launch_persistent_context(
            self.profile, channel="chromium", args=["--disable-dev-shm-usage"],
            viewport={"width": 1100, "height": 800}, device_scale_factor=1,
            color_scheme="light", locale="en-US", accept_downloads=False)
        site = urllib.parse.urlsplit(self.url).hostname

        def route(r):
            # MAC-9: the page stays on the site (it may load its parts from anywhere public).
            if r.request.is_navigation_request() and r.request.frame.parent_frame is None:
                if urllib.parse.urlsplit(r.request.url).hostname != site:
                    return r.abort("blockedbyclient")
            return r.continue_()
        ctx.route("**/*", route)
        page = ctx.pages[0] if ctx.pages else ctx.new_page()
        page.goto(self.url, wait_until="domcontentloaded", timeout=30_000)
        self.held.clear()
        self.keys.clear()
        return ctx, page

    def close(self, ctx):
        self.geom = None
        if ctx is not None:
            try:
                ctx.close()
            except PwError:
                pass

    def grab(self, page):
        g = page.evaluate(GRAB_JS)
        if "b" not in g:
            self._publish("starting", g.get("msg", ""))
            return
        w, h = g["w"], g["h"]
        self.geom = (g["left"], g["top"], g["cw"], g["ch"], w, h)
        self.stats["how"] = g["how"]
        packed = np.frombuffer(base64.b64decode(g["b"]), dtype=np.uint8).reshape(h, (w + 7) // 8)
        bits = np.unpackbits(packed, axis=1)[:, :w].astype(bool)
        if self._publish("running", "", bits):
            self.stats["changes"] += 1

    def _drain(self, page, block: float):
        """Do the queued input (waiting up to `block` s for some, or until a held-back key
        event is due), then the key events whose time has come (MAC-11)."""
        if (nxt := self.keys.next_at()) is not None:
            block = min(block, max(0.0, nxt - time.monotonic()))
        try:
            events = self.inputs.get(timeout=block) if block > 0 else self.inputs.get_nowait()
        except queue.Empty:
            events = None
        while events is not None:
            if page is not None and self.geom is not None:
                self.stats["inputs"] += len(events)
                self.do(page, events)
            try:
                events = self.inputs.get_nowait()
            except queue.Empty:
                events = None
        if page is not None:
            self.press_due(page)

    def press_due(self, page):
        for key, down in self.keys.due(time.monotonic()):
            if down or key in self.held:
                (page.keyboard.down if down else page.keyboard.up)(key)
                (self.held.add if down else self.held.discard)(key)

    def do(self, page, events):
        left, top, cw, ch, w, h = self.geom
        for ev in events:
            if ev[0] == "m":
                x = left + (min(max(ev[1], 0), w - 1) + 0.5) * cw / w
                y = top + (min(max(ev[2], 0), h - 1) + 0.5) * ch / h
                page.mouse.move(x, y)
            elif ev[0] == "d":
                page.mouse.down()
            elif ev[0] == "u":
                page.mouse.up()
            elif ev[0] == "t":
                self.keys.type(time.monotonic(), ev[1], ev[2])
            else:
                self.keys.add(time.monotonic(), ev[1], ev[2])
        self.press_due(page)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8093)
    ap.add_argument("--url", default=URL, help="the emulator page")
    ap.add_argument("--profile", default="/profile", help="browser profile directory (kept)")
    ap.add_argument("--poll-ms", type=int, default=25, help="how often the screen is read while watched")
    ap.add_argument("--min-hold-ms", type=int, default=120, help="MAC-11: shortest key press the emulator sees")
    args = ap.parse_args()
    mac = Mac(args.url, args.profile, args.poll_ms / 1000, args.min_hold_ms / 1000)

    class H(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *a):
            pass

        def reply(self, code: int, body: bytes, kind="text/plain; charset=utf-8"):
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
                    since = int(q.get("v", 0))
                    wait = min(max(int(q.get("wait", 8000)), 0), 20_000) / 1000
                    meta, bits = mac.frame(since, wait)
                    self.reply(200, json.dumps(meta).encode() + b"\n" + bits, "application/octet-stream")
                elif u.path == "/input":
                    mac.input(parse_events(q.get("e", "")))
                    self.reply(200, b"ok")
                elif u.path == "/":
                    self.reply(200, b"rm1-mac")
                else:
                    self.reply(404, b"not found")
            except ValueError as e:
                self.reply(400, str(e).encode())
            except (BrokenPipeError, ConnectionResetError):
                pass

    srv = ThreadingHTTPServer((args.host, args.port), H)
    srv.daemon_threads = True
    log(f"rm1-mac on {args.host}:{args.port}: {args.url}")
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    # Edited on the host (tools/mac/ is mounted read-only): exit, and systemd starts a fresh
    # container with the new code (as tools/web/ does).
    here = os.path.dirname(os.path.abspath(__file__))
    mine = [os.path.join(here, f) for f in ("mac.py", "keytime.py")]
    mtimes = [os.stat(f).st_mtime for f in mine]
    while True:
        time.sleep(1)
        try:
            if [os.stat(f).st_mtime for f in mine] != mtimes:
                log("mac.py or keytime.py changed: exiting for a fresh container")
                os._exit(3)
        except OSError:
            pass


if __name__ == "__main__":
    main()
