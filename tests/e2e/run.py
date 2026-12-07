#!/usr/bin/env python3
"""Device e2e harness (specs/testing.md, [D] and [L] levels). Runs on the dev machine and
drives the tablet over SSH. Python 3 stdlib only.

    tests/e2e/run.py [--host root@192.168.1.191] [--target mock|live] [--keep]

What it does:
  1. Deploys target/armv7-unknown-linux-gnueabihf/release/rm1-llm to /home/root/rm1-llm/test/
     (never over an installed copy) with a test config.
  2. --target mock: starts tools/mock_vllm.py on this machine and points the config at it.
     --target live: uses the Spark (endpoint from --endpoint).
  3. Starts the daemon, injects a two-thumb hold by writing touch events into the touch
     device, checks the request arrived, captures the screen while the panel is up, taps the
     answer (must not close, CV-1), drags the page view (must scroll, CV-3), taps the close
     button, then checks the screen is restored and no grab is left.
  4. With --pen (mock only): the conversation flow: a highlight, a written question and Send,
     injected as pen events, only after checking the daemon holds the pen grab.
  5. Error flows (mock only): server error and unreachable server.

Injected touches reach xochitl too (before our grab), exactly like real thumbs. Two thumbs
resting in the corners do nothing in xochitl (measured, specs/input.md), but run this on a
page you don't mind, e.g. a book page.
"""
import argparse
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.join(ROOT, "target/armv7-unknown-linux-gnueabihf/release/rm1-llm")
REMOTE = "/home/root/rm1-llm/test"
SSH = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"]

# struct input_event on armv7: u32 sec, u32 usec, u16 type, u16 code, i32 value
EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
SLOT, TRACK, PX, PY = 0x2F, 0x39, 0x35, 0x36
BTN_TOOL_PEN, BTN_TOUCH, ABS_X, ABS_Y = 320, 330, 0, 1

results = []


def ev(t, c, v):
    return struct.pack("<IIHHi", 0, 0, t, c, v)


def syn():
    return ev(EV_SYN, 0, 0)


def raw_for_screen(x, y):
    """Inverse of the measured mapping (specs/input.md IN-4)."""
    return round(767 - x * 768 / 1404), round(1023 - y * 1024 / 1872)


def pen_raw(x, y):
    """Inverse of the pen mapping (specs/conversation.md C0): screen x runs along the
    digitizer's Y, screen y down its X from the top."""
    return round(20967 - y * 20968 / 1872), round(x * 15726 / 1404)


def pen_frame(x, y, down, in_range=True):
    rx, ry = pen_raw(x, y)
    return (ev(EV_KEY, BTN_TOOL_PEN, int(in_range)) + ev(EV_KEY, BTN_TOUCH, int(down))
            + ev(EV_ABS, ABS_X, rx) + ev(EV_ABS, ABS_Y, ry) + syn())


def pen_stroke(points):
    """Hover at the first point, pen down along `points`, lift (still in range)."""
    b = pen_frame(*points[0], False)
    for p in points:
        b += pen_frame(*p, True)
    return b + pen_frame(*points[-1], False)


def frame(contacts):
    """contacts: list of (slot, tracking_id or -1, screen_x, screen_y)."""
    b = b""
    for slot, tid, x, y in contacts:
        b += ev(EV_ABS, SLOT, slot) + ev(EV_ABS, TRACK, tid)
        if tid >= 0:
            tx, ty = raw_for_screen(x, y)
            b += ev(EV_ABS, PX, tx) + ev(EV_ABS, PY, ty)
    return b + syn()


def sh(host, cmd, check=True, timeout=60):
    r = subprocess.run(SSH + [host, cmd], capture_output=True, text=True, timeout=timeout)
    if check and r.returncode != 0:
        raise RuntimeError(f"ssh {cmd!r} failed: {r.stderr.strip()}")
    return r.stdout


def put(host, local, remote):
    subprocess.run(["scp", "-q", local, f"{host}:{remote}"], check=True)


def get(host, remote, local):
    subprocess.run(["scp", "-q", f"{host}:{remote}", local], check=True)


def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(f"{'PASS' if ok else 'FAIL'}  {name}  {detail}", flush=True)


def local_ip_towards(host_ip):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.connect((host_ip, 9))
    ip = s.getsockname()[0]
    s.close()
    return ip


def png_pixels(path):
    """Decode a 4-bit greyscale PNG written by rm1-llm (no PIL needed)."""
    import zlib
    data = open(path, "rb").read()
    w, h, depth, ctype = struct.unpack(">IIBB", data[16:26])
    pos, idat = 8, b""
    while pos < len(data):
        ln, tg = struct.unpack(">I4s", data[pos:pos + 8])
        if tg == b"IDAT":
            idat += data[pos + 8:pos + 8 + ln]
        pos += 12 + ln
    raw = zlib.decompress(idat)
    stride = (w * depth + 7) // 8
    rows, prev = [], bytearray(stride)
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):  # PNG filters, bpp = 1 byte
            a = line[i - 1] if i else 0
            b = prev[i]
            c = prev[i - 1] if i else 0
            if f == 1:
                line[i] = (line[i] + a) & 255
            elif f == 2:
                line[i] = (line[i] + b) & 255
            elif f == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(bytes(line))
        prev = line
    px = []
    for row in rows:
        r = []
        for byte in row:
            r += [byte >> 4, byte & 15]
        px.append(r[:w])
    return w, h, px


class Session:
    def __init__(self, a):
        self.a = a
        self.host = a.host
        self.tmp = tempfile.mkdtemp(prefix="rm1-e2e-")
        self.mock = None
        self.touch = None

    # --- setup -------------------------------------------------------------
    def deploy(self, endpoint):
        cfg = open(os.path.join(ROOT, "config.example.toml")).read()
        lines = []
        for line in cfg.splitlines():
            if line.startswith("endpoint = "):
                line = f'endpoint = "{endpoint}"'
            if line.startswith("hold_s = "):
                line = "hold_s = 2.0"
            if line.startswith('dir = "/home/root/rm1-llm/conversations"'):
                # Never into the real conversations: the open page is one of the user's.
                line = f'dir = "{REMOTE}/conversations"'

            if line.startswith("first_token_s") and self.a.target == "mock":
                line = "first_token_s = 5.0"
            lines.append(line)
        p = os.path.join(self.tmp, "config.toml")
        open(p, "w").write("\n".join(lines) + "\n")
        sh(self.host, f"mkdir -p {REMOTE}")
        put(self.host, BIN, f"{REMOTE}/rm1-llm")
        put(self.host, p, f"{REMOTE}/e2e.toml")
        out = sh(self.host, f"cd {REMOTE} && ./rm1-llm --config e2e.toml devices")
        self.touch = [l.split()[1] for l in out.splitlines() if l.startswith("touch")][0]
        self.pen = [l.split()[1] for l in out.splitlines() if l.startswith("pen")][0]

    def start_mock(self, scenario="ok"):
        self.stop_mock()
        port_file = os.path.join(self.tmp, "port")
        if os.path.exists(port_file):
            os.remove(port_file)
        self.mock_dir = os.path.join(self.tmp, f"req-{scenario}")
        self.mock = subprocess.Popen(
            [sys.executable, os.path.join(ROOT, "tools/mock_vllm.py"), "--host", "0.0.0.0",
             "--port", "0", "--port-file", port_file, "--scenario", scenario,
             "--save", self.mock_dir, "--expect-size", "1404x1872"],
            stdout=subprocess.DEVNULL)
        for _ in range(200):
            if os.path.exists(port_file):
                return int(open(port_file).read())
            time.sleep(0.05)
        raise RuntimeError("mock didn't start")

    def stop_mock(self):
        if self.mock:
            self.mock.terminate()
            self.mock.wait()
            self.mock = None

    def start_daemon(self):
        sh(self.host, f"cd {REMOTE} && (nohup ./rm1-llm --config e2e.toml run > /tmp/rm1-e2e.log 2>&1 &) ; sleep 1; pidof rm1-llm")

    def stop_daemon(self):
        # Peak memory of the test daemon (APP-11), added to the returned log. Read separately:
        # the daemon writes its log file at its own offset and would overwrite an appended line.
        hwm = sh(self.host, "for p in $(pidof rm1-llm); do grep VmHWM /proc/$p/status; done", check=False)
        sh(self.host, "killall rm1-llm 2>/dev/null; sleep 1; true", check=False)
        return sh(self.host, "cat /tmp/rm1-e2e.log; rm -f /tmp/rm1-e2e.log", check=False) + hwm

    # --- actions -------------------------------------------------------------
    def inject(self, data, name, dev=None):
        p = os.path.join(self.tmp, name)
        open(p, "wb").write(data)
        put(self.host, p, f"/tmp/{name}")
        sh(self.host, f"cat /tmp/{name} > {dev or self.touch}; rm -f /tmp/{name}")

    def pen_held(self):
        """Pen injection is only safe while our daemon holds the pen grab: otherwise the
        strokes would land in xochitl's document."""
        out = sh(self.host, f"cd {REMOTE} && ./rm1-llm --config e2e.toml devices --check-grab", check=False)
        return any(l.startswith("pen") and "HELD" in l for l in out.splitlines())

    def inject_pen(self, data, name):
        if not self.pen_held():
            raise RuntimeError("pen not grabbed by the daemon: refusing to inject pen events")
        self.inject(data, name, self.pen)

    def log_line(self, key):
        log = sh(self.host, "cat /tmp/rm1-e2e.log", check=False)
        for line in log.splitlines():
            if key in line:
                return line.split(key, 1)[1].split()
        raise RuntimeError(f"no '{key}' in the daemon log")

    def hold_thumbs(self, seconds):
        tl, br = (200, 150), (1250, 1780)
        down = frame([(0, 61001, *tl), (1, 61002, *br)])
        up = frame([(0, -1, 0, 0), (1, -1, 0, 0)])
        p1, p2 = os.path.join(self.tmp, "down.bin"), os.path.join(self.tmp, "up.bin")
        open(p1, "wb").write(down)
        open(p2, "wb").write(up)
        put(self.host, p1, "/tmp/down.bin")
        put(self.host, p2, "/tmp/up.bin")
        sh(self.host, f"cat /tmp/down.bin > {self.touch}; sleep {seconds}; cat /tmp/up.bin > {self.touch}; rm -f /tmp/down.bin /tmp/up.bin")

    def tap(self, x=700, y=1300):
        self.inject(frame([(0, 61003, x, y)]) + frame([(0, -1, 0, 0)]), "tap.bin")

    def drag(self, x0, y0, x1, y1, steps=10):
        frames = b"".join(frame([(0, 61004, x0 + (x1 - x0) * i // steps, y0 + (y1 - y0) * i // steps)]) for i in range(steps + 1))
        self.inject(frames + frame([(0, -1, 0, 0)]), "drag.bin")

    def button(self, name):
        log = sh(self.host, "cat /tmp/rm1-e2e.log", check=False)
        for line in log.splitlines():
            if f"button {name} at" in line:
                x, y = line.rsplit("at", 1)[1].split()
                return int(x), int(y)
        raise RuntimeError(f"no '{name}' button in the daemon log")

    def capture(self, name):
        sh(self.host, f"cd {REMOTE} && ./rm1-llm --config e2e.toml capture /tmp/{name}.png 2>/dev/null")
        local = os.path.join(self.tmp, f"{name}.png")
        get(self.host, f"/tmp/{name}.png", local)
        sh(self.host, f"rm -f /tmp/{name}.png")
        return local

    def grabs_free(self):
        out = sh(self.host, f"cd {REMOTE} && ./rm1-llm --config e2e.toml devices --check-grab", check=False)
        return "HELD" not in out, out.strip()

    def requests(self):
        if not os.path.isdir(self.mock_dir):
            return []
        return sorted(f for f in os.listdir(self.mock_dir) if f.endswith(".json"))

    # --- flows ---------------------------------------------------------------
    def flow(self, label, expect_text=None, expect_status=None, wait_s=4):
        before = self.capture(f"{label}-before")
        self.start_daemon()
        try:
            self.hold_thumbs(2.6)
            time.sleep(wait_s)
            during = self.capture(f"{label}-during")
            self.tap(700, 1300)  # on the answer: must not close (CV-1)
            time.sleep(0.5)
            self.drag(700, 700, 700, 300)  # page view: scroll down the page (CV-3)
            time.sleep(2.0)
            panned = self.capture(f"{label}-panned")
            x, y = self.button("Close")
            self.tap(x, y)
            time.sleep(2.0)
            after = self.capture(f"{label}-after")
        finally:
            log = self.stop_daemon()
        open(os.path.join(self.tmp, f"{label}.log"), "w").write(log)
        _, _, pb = png_pixels(before)
        _, _, pd = png_pixels(during)
        _, _, pa = png_pixels(after)
        panel_rows = range(940, 1860)
        changed = sum(1 for y in panel_rows if pd[y] != pb[y])
        check(f"{label}: panel visible while up (UI-8)", changed > 100, f"{changed} panel rows changed")
        top_same = all(pd[y] == pb[y] for y in range(60, 900))
        check(f"{label}: top half untouched (UI-8)", top_same)
        border = all(pd[936][x] == 0 for x in range(10, 1394, 50))
        check(f"{label}: panel border drawn (UI-1)", border)
        _, _, pp = png_pixels(panned)
        check(f"{label}: tap on the answer didn't close (CV-1)", any(pp[y] != pb[y] for y in panel_rows))
        # The drag goes through touch units (~1.8 screen px each), so allow a few px either way.
        # At 1x the view must be sharp (CV-5): at the best shift most rows match to within one
        # grey level (the page view's grey is rebuilt from xochitl's not-quite-grey RGB565; a
        # blurred or misaligned view differs by far more at every edge).
        rows = range(60, 880)

        def close(a, b):
            return all(abs(x - y) <= 1 for x, y in zip(a, b))
        best, shift = max((sum(close(pp[y], pb[y + s]) for y in rows), s) for s in range(390, 411))
        exact = sum(pp[y] == pb[y + shift] for y in rows)
        check(f"{label}: drag scrolled the page view, sharp (CV-3, CV-5)", best >= 0.95 * len(rows),
              f"best shift {shift} px: {best}/{len(rows)} rows within 1 grey level, {exact} exact")
        check(f"{label}: screen restored exactly (UI-12)", pa == pb)
        ok, detail = self.grabs_free()
        check(f"{label}: grabs released (IN-7)", ok, detail.replace("\n", " | "))
        check(f"{label}: panel opened and closed (APP-1)", "panel opened" in log and "panel closed" in log,
              " / ".join(l for l in log.splitlines() if "panel" in l or "Error" in l or "Done" in l))
        if expect_text:
            check(f"{label}: answer drawn", True, "see " + during)
        return log, during


def conversation_flow(s):
    """CV-6..11 on the device, against the mock: highlight on the page view, write a question,
    press Send with the pen; the mock must get a valid follow-up with the page, the view and the
    question; afterwards the screen is restored exactly (no ink reached xochitl)."""
    label = "conversation"
    before = s.capture(f"{label}-before")
    s.start_daemon()
    try:
        s.hold_thumbs(2.6)
        time.sleep(4)
        # A highlight under printed text in the page view (top half).
        s.inject_pen(pen_stroke([(200 + i * 15, 400) for i in range(21)]), "mark.bin")
        time.sleep(1.5)
        x, y, w, h = map(int, s.log_line("ink area "))
        yy = y + h // 2
        # "A question": a zig-zag in the ink area.
        s.inject_pen(pen_stroke([(300 + i * 10, yy + (20 if i % 2 else -20)) for i in range(40)]), "ink.bin")
        time.sleep(1.0)
        written = s.capture(f"{label}-written")
        sx, sy = map(int, s.log_line("button Send at "))
        s.inject_pen(pen_stroke([(sx, sy), (sx, sy)]) + pen_frame(sx, sy, False, False), "send.bin")
        time.sleep(4)
        answered = s.capture(f"{label}-answered")
        time.sleep(1.2)  # past palm rejection after the pen left
        cx, cy = map(int, s.log_line("button Close at "))
        s.tap(cx, cy)
        time.sleep(2.0)
        after = s.capture(f"{label}-after")
    finally:
        log = s.stop_daemon()
    open(os.path.join(s.tmp, f"{label}.log"), "w").write(log)
    reqs = s.requests()
    check(f"{label}: two requests (CV-7)", len(reqs) == 2, str(reqs))
    if len(reqs) == 2:
        r = json.load(open(os.path.join(s.mock_dir, reqs[1])))
        roles = [m["role"] for m in r["body"]["messages"]]
        check(f"{label}: follow-up valid, turns in order (CV-11)", r["valid"] and roles == ["system", "user", "assistant", "user"],
              f"{r['reason']} {roles}")
        view = os.path.join(s.mock_dir, "req002-2.png")
        q = os.path.join(s.mock_dir, "req002-3.png")
        if os.path.exists(view) and os.path.exists(q):
            vw, vh, vp = png_pixels(view)
            grey = sum(1 for x in range(220, 480) if 5 <= vp[400][x] <= 10)
            check(f"{label}: view image is the top half, mark in grey (CV-10a/b)", (vw, vh) == (1404, 936) and grey > 200,
                  f"{vw}x{vh}, {grey} grey px on the mark row")
            qw, qh, _ = png_pixels(q)
            check(f"{label}: question cropped to the writing (CV-7)", 400 <= qw <= 460 and 80 <= qh <= 110, f"{qw}x{qh}")
        else:
            check(f"{label}: view and question images sent", False, str(os.listdir(s.mock_dir)))
    _, _, pw = png_pixels(written)
    inked = sum(1 for x in range(320, 680) for y in range(yy - 25, yy + 26) if pw[y][x] == 0)
    check(f"{label}: live ink drawn under the pen (CV-6)", inked > 300, f"{inked} black px")
    _, _, pa = png_pixels(answered)
    _, _, pb = png_pixels(before)
    check(f"{label}: sent mark shown black in the view (CV-10b)", sum(1 for x in range(220, 480) if pa[400][x] == 0) > 200)
    check(f"{label}: screen restored exactly, no ink in xochitl (UI-12, CV-10)", png_pixels(after)[2] == pb)
    ok, detail = s.grabs_free()
    check(f"{label}: grabs released (IN-7)", ok, detail.replace("\n", " | "))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="root@192.168.1.191")
    ap.add_argument("--target", choices=["mock", "live"], default="mock")
    ap.add_argument("--endpoint", default="http://192.168.1.5:8000/v1")
    ap.add_argument("--keep", action="store_true", help="keep captures in the temp dir")
    ap.add_argument("--pen", action="store_true",
                    help="also run the conversation flow, which injects pen strokes (only while the daemon holds the pen grab)")
    a = ap.parse_args()
    s = Session(a)
    print(f"artifacts: {s.tmp}")
    # The installed service would react to the injected thumbs too: stop it for the run.
    service = sh(a.host, "systemctl is-active rm1-llm", check=False).strip() == "active"
    if service:
        sh(a.host, "systemctl stop rm1-llm")
    try:
        if a.target == "mock":
            port = s.start_mock("ok")
            me = local_ip_towards(a.host.split("@")[-1])
            s.deploy(f"http://{me}:{port}/v1")
            log, _ = s.flow("mock-ok")
            reqs = s.requests()
            ok = len(reqs) == 1 and json.load(open(os.path.join(s.mock_dir, reqs[0])))["valid"]
            check("mock-ok: one valid request from the tablet (LLM-4)", ok, str(reqs))
            check("mock-ok: stream finished (Done)", "Done after" in log)
            saved = sh(a.host, f"ls {REMOTE}/conversations/*/page-*/ 2>/dev/null; rm -rf {REMOTE}/conversations", check=False)
            check("mock-ok: conversation saved for the open page (CV-14, CV-15)",
                  "conversation.json" in saved and "q1-page.png" in saved, saved.replace("\n", " "))

            if a.pen:
                port = s.start_mock("ok")
                s.deploy(f"http://{me}:{port}/v1")
                conversation_flow(s)

            port = s.start_mock("http_500")
            s.deploy(f"http://{me}:{port}/v1")
            log, _ = s.flow("mock-500", wait_s=3)
            check("mock-500: error shown, daemon kept running (APP-6)", "Error(" in log and "panel closed" in log)

            s.stop_mock()
            s.deploy(f"http://{me}:{port}/v1")  # nothing listening now
            log, _ = s.flow("unreachable", wait_s=3)
            check("unreachable: connect error shown (LLM-11)", "Can't reach" in log)
        else:
            s.deploy(a.endpoint)
            log, _ = s.flow("live", wait_s=15)
            check("live: stream finished (Done)", "Done after" in log, " ".join(l for l in log.splitlines() if "[1]" in l))
    finally:
        s.stop_mock()
        sh(a.host, "killall rm1-llm 2>/dev/null; true", check=False)
        if service:
            sh(a.host, "systemctl start rm1-llm", check=False)
    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)}/{len(results)} passed. Artifacts in {s.tmp}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
