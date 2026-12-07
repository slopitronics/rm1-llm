#!/usr/bin/env python3
"""Web pages for the reMarkable (plan C5, specs/web.md): a headless Chromium on this machine
renders pages; the tablet gets them as greyscale PNG slices, one screen at a time, and sends
back taps and typed text. All the browser work happens here, none on the tablet.

Protocol (plain HTTP GET, LAN only). Every page answer is one line of JSON, a newline, then a
PNG (grey, 16 levels, at most w × h):
    /open?q=TEXT&w=W&h=H        a URL (if TEXT looks like one) or a web search; new session
    /page?sid=S&n=N             slice N (0 = top) of the current page
    /tap?sid=S&n=N&x=X&y=Y      click at (X, Y) in slice N (image pixels)
    /type?sid=S&text=TEXT       type into the focused field, then Enter
    /back?sid=S                 browser back; {"gone": true} (no PNG) when there's no history
JSON: {"sid", "title", "url", "page", "more", "editing"}. Errors: HTTP 4xx/5xx, plain text.

The browser may only reach public addresses: requests to this LAN, loopback, link-local and
other private ranges are refused (WEB-9), so a page can't use it to reach the homelab.
"""
import argparse, io, ipaddress, json, os, re, secrets, socket, struct, sys, time, urllib.parse, zlib
from http.server import BaseHTTPRequestHandler, HTTPServer

import numpy as np
from PIL import Image
from playwright.sync_api import Error as PwError, sync_playwright

SEARCH = "https://search.brave.com/search?q={}"  # the others tried block headless browsers (2026-12-07)
# WEB-3: a tablet. The viewport is the tablet's panel (portrait, 3:4) in CSS pixels at
# `--scale` device pixels each, so sites pick their narrow, touch layouts. No "Mobile" in the UA:
# phone layouts waste the width.
UA = ("Mozilla/5.0 (Linux; Android 14; Tablet) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/140.0.0.0 Safari/537.36")
# WEB-3: what e-ink can't show, or shows badly: motion, shadows behind text, blinking carets.
EINK_CSS = """*, *::before, *::after { animation: none !important; transition: none !important;
  text-shadow: none !important; scroll-behavior: auto !important; caret-color: transparent !important; }
html.rm1-scrolled [data-rm1-fixed] { visibility: hidden !important; }"""
EINK_JS = "(() => { const add = () => { const s = document.createElement('style'); s.textContent = %s;" \
          " (document.head || document.documentElement).appendChild(s); };" \
          " if (document.documentElement) add(); else document.addEventListener('DOMContentLoaded', add); })()" % json.dumps(EINK_CSS)
MAX_SESSIONS = 3
IDLE = 30 * 60
NAV_TIMEOUT = 15_000

# WEB-11: ad and tracker hosts (and their subdomains) are never loaded: news sites load in half
# the time, send fewer bytes and show less clutter.
BLOCKED_HOSTS = {
    "doubleclick.net", "googlesyndication.com", "googleadservices.com", "googletagservices.com",
    "googletagmanager.com", "google-analytics.com", "adservice.google.com", "adnxs.com",
    "amazon-adsystem.com", "criteo.com", "criteo.net", "taboola.com", "outbrain.com",
    "scorecardresearch.com", "quantserve.com", "moatads.com", "rubiconproject.com", "pubmatic.com",
    "openx.net", "casalemedia.com", "indexww.com", "smartadserver.com", "teads.tv", "adsrvr.org",
    "bidswitch.net", "3lift.com", "sharethrough.com", "yieldmo.com", "media.net", "adform.net",
    "permutive.com", "permutive.app", "chartbeat.com", "chartbeat.net", "hotjar.com",
    "segment.io", "segment.com", "mixpanel.com", "newrelic.com", "nr-data.net", "sentry.io",
    "branch.io", "facebook.net", "connect.facebook.net", "ads-twitter.com", "static.ads-twitter.com",
    "bat.bing.com", "clarity.ms", "krxd.net", "bluekai.com", "demdex.net", "omtrdc.net",
    "everesttech.net", "agkn.com", "crwdcntrl.net", "tapad.com", "liadm.com", "id5-sync.com",
    "pbstck.com", "confiant-integrations.net", "doubleverify.com", "adsafeprotected.com",
    "imrworldwide.com", "ophan.co.uk",
}


def blocked(host: str) -> bool:
    parts = host.split(".")
    return any(".".join(parts[i:]) in BLOCKED_HOSTS for i in range(len(parts) - 1))


_dns: dict[str, tuple[float, bool]] = {}
_phases: list[str] = []  # where the current request's time went, for the log


class phase:
    def __init__(self, name):
        self.name = name

    def __enter__(self):
        self.t = time.monotonic()

    def __exit__(self, *a):
        _phases.append(f"{self.name} {time.monotonic() - self.t:.2f}")


def public_host(host: str) -> bool:
    """WEB-9: every address the host resolves to is a public one."""
    now = time.monotonic()
    hit = _dns.get(host)
    if hit and now - hit[0] < 300:
        return hit[1]
    try:
        addrs = {ai[4][0] for ai in socket.getaddrinfo(host, None)}
        ok = bool(addrs) and all(ipaddress.ip_address(a.split("%")[0]).is_global for a in addrs)
    except (OSError, ValueError):
        ok = False
    _dns[host] = (now, ok)
    return ok


def allowed(url: str) -> bool:
    u = urllib.parse.urlsplit(url)
    if u.scheme in ("data", "blob", "about"):
        return True
    return u.scheme in ("http", "https") and bool(u.hostname) and public_host(u.hostname)


def target(q: str) -> str:
    """WEB-2: a URL as written, else a search."""
    t = q.strip()
    if re.match(r"^https?://", t, re.I):
        return t
    if " " not in t and re.match(r"^[\w-]+(\.[\w-]+)+(/\S*)?$", t):
        return "https://" + t
    return SEARCH.format(urllib.parse.quote_plus(t))


# WEB-4: luminance → the screen's 16 levels. Near-white goes white (clean backgrounds, smaller
# files); the rest is darkened a little (gamma 1.4), because modern sites set body text in mid
# greys that wash out on e-ink. Black and white stay as they are; anti-aliased edges keep their
# levels, so text stays smooth.
_v = np.arange(256) / 255.0
LEVELS = np.where(np.arange(256) >= 236, 15, np.rint((_v ** 1.4) * 15)).astype(np.uint8)


def grey16(raw: bytes) -> np.ndarray:
    """A screenshot → one byte per pixel, 0..15."""
    return LEVELS[np.asarray(Image.open(io.BytesIO(raw)).convert("L"))]


def png4(g: np.ndarray) -> bytes:
    """WEB-4: a 4-bit greyscale PNG (two pixels a byte), the format the tablet's own captures
    use. Each row is filtered "Up" or not, whichever is smaller here (text compresses better
    unfiltered, photos with Up). About a third the size of 8-bit grey."""
    h, w = g.shape
    if w % 2:
        g = np.pad(g, ((0, 0), (0, 1)), constant_values=15)
    packed = (g[:, 0::2] << 4) | g[:, 1::2]
    up = packed.copy()
    up[1:] = packed[1:] - packed[:-1]  # uint8 wraps, as PNG wants
    best = None
    for kind, rows in ((0, packed), (2, up)):
        data = np.hstack([np.full((h, 1), kind, np.uint8), rows]).tobytes()
        z = zlib.compress(data, 6)
        if best is None or len(z) < len(best):
            best = z

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 4, 0, 0, 0, 0))
            + chunk(b"IDAT", best) + chunk(b"IEND", b""))


def quiet_row(g: np.ndarray, lo: int) -> int | None:
    """WEB-4: the lowest row at or below `lo` that is one colour (a gap between lines of text),
    to end a screen at, so no line is cut in half."""
    flat = (g == g[:, :1]).all(axis=1)
    rows = np.nonzero(flat[lo:])[0]
    return int(lo + rows[-1] + 1) if len(rows) else None


class Session:
    def __init__(self, ctx, w: int, h: int, scale: float):
        self.ctx, self.w, self.h, self.scale = ctx, w, h, scale
        self.page = ctx.new_page()
        self.page.set_viewport_size({"width": int(w / scale), "height": int(h / scale)})
        self.page.on("popup", self._popup)
        self.tops = [0]  # device-pixel top of each slice
        self.cache: dict[int, tuple[bytes, bool]] = {}  # slice → (PNG, more), for this layout
        self.layout = (0, 0)  # (navigations, page height) the cached screens were made for
        self.used = time.monotonic()
        self.navs = 0
        self.page.on("framenavigated", lambda f: f == self.page.main_frame and self._nav())

    def _nav(self):
        self.navs += 1

    def _popup(self, p):
        # Links opening a new tab open here instead.
        url = p.url
        p.close()
        if url and url != "about:blank":
            self.goto(url)

    def settle(self):
        """After a navigation: wait for the page (not for every tracker to go quiet), refuse a
        cookie banner, mark what stays fixed on screen."""
        try:
            with phase("load"):
                # Ads and trackers can hold `load` back for many seconds; each screen waits for
                # its own images anyway (WEB-5).
                self.page.wait_for_load_state("load", timeout=2500)
        except PwError:
            pass
        with phase("banner"):
            self.unclutter()
        try:
            self.page.evaluate("document.fonts.ready.then(() => true)")
            # Fixed and sticky things (headers, "subscribe" bars) would repeat on every screen:
            # marked here, hidden on all but the first (EINK_CSS).
            self.page.evaluate("""() => {
                for (const e of document.querySelectorAll('body *')) {
                    const p = getComputedStyle(e).position;
                    if (p === 'fixed' || p === 'sticky') e.setAttribute('data-rm1-fixed', '');
                }
            }""")
        except PwError:
            pass
        self.reset()

    def reset(self, keep: int = 0):
        """The layout changed: forget slice tops after `keep`, and every cached slice."""
        del self.tops[keep + 1:]
        self.cache.clear()

    def goto(self, url: str):
        try:
            with phase("goto"):
                self.page.goto(url, wait_until="domcontentloaded", timeout=NAV_TIMEOUT)
        except PwError as e:
            if "ERR_BLOCKED_BY_CLIENT" in str(e):
                raise ValueError("that address isn't on the public internet") from e
            if "Timeout" not in str(e):
                raise
        self.settle()

    def height(self) -> int:
        css = self.page.evaluate("Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0)")
        return int(css * self.scale)

    def shot(self, top: int, total: int) -> np.ndarray:
        """Screen pixels from document row `top` (device pixels) down, at most `h` rows. Scrolls
        and grabs the viewport: a full-page screenshot re-lays out the whole page each time
        (1.3–2.5 s under gVisor)."""
        y = top / self.scale
        with phase("scroll"):
            sy = self.page.evaluate("""async ([y, later]) => {
                document.documentElement.classList.toggle('rm1-scrolled', later);
                scrollTo(0, y);
                await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
                // WEB-5: images on this screen (lazy ones start loading now), at most 1 s.
                const vis = [...document.images].filter(i => {
                    if (i.complete) return false;
                    const r = i.getBoundingClientRect();
                    return r.width > 0 && r.bottom > 0 && r.top < innerHeight;
                });
                if (vis.length) await Promise.race([
                    Promise.all(vis.map(i => new Promise(r => {
                        i.addEventListener('load', r, {once: true});
                        i.addEventListener('error', r, {once: true});
                    }))),
                    new Promise(r => setTimeout(r, 1000))]);
                return scrollY;
            }""", [y, top > 0])
        with phase("shot"):
            raw = self.page.screenshot(animations="disabled", caret="hide", timeout=NAV_TIMEOUT)
        g = grey16(raw)
        # Near the end the page can't scroll as far as asked: skip what's above `top`.
        skip = max(0, int(round(top - sy * self.scale)))
        return g[skip: skip + max(1, min(self.h, total - top))]

    def screen(self, k: int, total: int) -> tuple[bytes, bool]:
        """Render screen k (its top known), ending at a gap between lines (WEB-4)."""
        if k in self.cache:
            return self.cache[k]
        top = self.tops[k]
        g = self.shot(top, total)
        for _ in range(3):
            if k > 0 or g.min() < 15:
                break
            # A blank first screen: a page still drawing itself with scripts. Give it a moment.
            with phase("blank"):
                self.page.wait_for_timeout(1000)
            total = self.height()
            g = self.shot(top, total)
        if k + 1 < len(self.tops):
            g = g[: self.tops[k + 1] - top]  # end where the next screen starts
        elif top + g.shape[0] < total:
            cut = quiet_row(g, int(g.shape[0] * 0.8)) or g.shape[0]
            g = g[:cut]
            self.tops.append(top + cut)
        with phase("png"):
            out = (png4(g), top + g.shape[0] < total)
        self.cache[k] = out
        return out

    def slice(self, n: int) -> tuple[bytes, bool, int]:
        """Screen n (or the last one, if the page is shorter): PNG, more to come, its number."""
        total = self.height()
        if self.layout != (self.navs, total):
            # The page moved on by itself (a redirect, a bot check finishing, content loading
            # in): what was cached is stale.
            if self.navs != self.layout[0] and self.layout != (0, 0):
                self.settle()
                total = self.height()
            self.reset()
            self.layout = (self.navs, total)
        k = 0
        while k < n:
            if k + 1 >= len(self.tops):
                self.screen(k, total)  # renders it, which finds where the next one starts
            if k + 1 >= len(self.tops):
                break  # the page ends on screen k
            k += 1
        return (*self.screen(k, total), k)

    def prefetch(self, n: int):
        """WEB-5: render the next screen while the reader reads this one."""
        try:
            if n not in self.cache:
                self.slice(n)
        except PwError:
            pass

    def unclutter(self):
        """WEB-6: refuse cookie banners where there's a plain "reject" button. Never accepts."""
        try:
            # The page, and frames from consent managers (not the many ad frames: slow).
            cmp = re.compile(r"consent|cmp|privacy|cookie|sourcepoint|onetrust|didomi|trustarc|quantcast|usercentrics", re.I)
            for f in [self.page.main_frame] + [f for f in self.page.frames[1:] if cmp.search(f.url)][:4]:
                f.evaluate(r"""() => {
                    const re = /^\s*(reject all|reject|decline|decline all|refuse all|deny|only necessary|necessary only|use necessary cookies only|reject optional cookies)\s*$/i;
                    // Buttons only, by their plain text (innerText on every link forces layouts).
                    for (const b of document.querySelectorAll('button, [role=button]')) {
                        const t = b.textContent || '';
                        if (t.length < 40 && re.test(t) && b.offsetParent !== null) { b.click(); return true; }
                    }
                    return false;
                }""")
        except PwError:
            pass

    def editing(self) -> bool:
        return self.page.evaluate("""() => {
            const e = document.activeElement; if (!e) return false;
            if (e.isContentEditable) return true;
            if (e.tagName === 'TEXTAREA') return true;
            return e.tagName === 'INPUT' && !/^(button|submit|checkbox|radio|range|color|file|image|reset|hidden)$/i.test(e.type);
        }""")

    def wait_after_action(self, before: int):
        self.page.wait_for_timeout(400)
        if self.navs != before:
            self.settle()
            return True
        try:
            self.page.wait_for_load_state("networkidle", timeout=1500)
        except PwError:
            pass
        return self.navs != before


class Browser:
    def __init__(self, scale: float):
        self.pw = sync_playwright().start()
        self.browser = self.pw.chromium.launch(channel="chromium", args=["--disable-dev-shm-usage"])  # the full browser (new headless mode), not the headless shell
        self.scale = scale
        self.sessions: dict[str, Session] = {}
        self.ctx = None

    def context(self):
        """WEB-10: one browser profile for every page, so cookies (a search engine's "you're
        not a bot", a site's cookie choice) carry over. In memory only: gone on restart."""
        if self.ctx is None:
            self.ctx = self.browser.new_context(
                device_scale_factor=self.scale, user_agent=UA, color_scheme="light",
                is_mobile=True, has_touch=True, locale="en-US",
                reduced_motion="reduce", accept_downloads=False, java_script_enabled=True,
                service_workers="block")
            self.ctx.add_init_script(EINK_JS)

            def route(r):
                if not allowed(r.request.url):
                    return r.abort("blockedbyclient")  # WEB-9
                if r.request.resource_type == "media":
                    return r.abort()  # video and audio: never shown
                if blocked(urllib.parse.urlsplit(r.request.url).hostname or ""):
                    return r.abort()  # WEB-11
                return r.continue_()
            self.ctx.route("**/*", route)
        return self.ctx

    def new(self, w: int, h: int) -> tuple[str, Session]:
        now = time.monotonic()
        for k, s in list(self.sessions.items()):
            if now - s.used > IDLE:
                self.close(k)
        while len(self.sessions) >= MAX_SESSIONS:
            self.close(min(self.sessions, key=lambda k: self.sessions[k].used))
        sid = secrets.token_hex(8)
        self.sessions[sid] = Session(self.context(), w, h, self.scale)
        return sid, self.sessions[sid]

    def close(self, sid: str):
        s = self.sessions.pop(sid, None)
        if s:
            try:
                s.page.close()
            except PwError:
                pass


def main():
    global SEARCH
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8091)
    ap.add_argument("--scale", type=float, default=2.0, help="device pixels per CSS pixel")
    ap.add_argument("--search", default=SEARCH, help="search URL, {} = the words")
    args = ap.parse_args()
    SEARCH = args.search
    br = Browser(args.scale)

    class H(BaseHTTPRequestHandler):
        def log_message(self, fmt, *a):
            pass

        def reply(self, code: int, body: bytes, kind="text/plain; charset=utf-8"):
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def page_reply(self, sid: str, s: Session, n: int):
            png, more, n = s.slice(n)
            meta = {"sid": sid, "title": s.page.title()[:200], "url": s.page.url, "page": n,
                    "more": more, "editing": s.editing()}
            self.reply(200, json.dumps(meta).encode() + b"\n" + png, "application/octet-stream")
            self.wfile.flush()
            if more:
                s.prefetch(n + 1)

        def do_GET(self):
            t0 = time.monotonic()
            _phases.clear()
            u = urllib.parse.urlsplit(self.path)
            q = {k: v[0] for k, v in urllib.parse.parse_qs(u.query).items()}
            try:
                if u.path == "/open":
                    w = max(200, min(2000, int(q.get("w", 1340))))
                    h = max(200, min(3000, int(q.get("h", 1780))))
                    sid, s = br.new(w, h)
                    s.goto(target(q["q"]))
                    self.page_reply(sid, s, 0)
                elif u.path in ("/page", "/tap", "/type", "/back"):
                    sid = q.get("sid", "")
                    s = br.sessions.get(sid)
                    if not s:
                        return self.reply(410, b"that page was closed: open it again")
                    s.used = time.monotonic()
                    n = int(q.get("n", 0))
                    if u.path == "/tap":
                        top = s.tops[min(n, len(s.tops) - 1)]
                        x, y = float(q["x"]) / s.scale, (top + float(q["y"])) / s.scale
                        sy = s.page.evaluate(f"(() => {{ scrollTo(0, {y} - innerHeight / 2); return scrollY; }})()")
                        before = s.navs
                        s.page.mouse.click(x, y - sy)
                        if s.wait_after_action(before):
                            n = 0
                        else:
                            s.reset(n)  # the layout may have changed below here
                    elif u.path == "/type":
                        before = s.navs
                        s.page.keyboard.type(q.get("text", ""), delay=10)
                        s.page.keyboard.press("Enter")
                        n = 0 if s.wait_after_action(before) else n
                    elif u.path == "/back":
                        before = s.navs
                        try:
                            r = s.page.go_back(wait_until="domcontentloaded", timeout=NAV_TIMEOUT)
                        except PwError:
                            r = None
                        if r is None and s.navs == before:
                            br.close(sid)
                            return self.reply(200, b'{"gone": true}\n', "application/octet-stream")
                        s.settle()
                        n = 0
                    self.page_reply(sid, s, n)
                else:
                    self.reply(404, b"not found")
            except ValueError as e:
                self.reply(400, str(e).encode())
            except (PwError, KeyError) as e:
                msg = str(e).split("\n")[0][:200]
                self.reply(502, f"couldn't load that page: {msg}".encode())
            finally:
                print(f"{u.path} {q.get('q', q.get('n', ''))!r} {time.monotonic() - t0:.2f}s [{', '.join(_phases)}]", file=sys.stderr, flush=True)

    print(f"rm1-web on {args.host}:{args.port}", file=sys.stderr, flush=True)
    srv = HTTPServer((args.host, args.port), H)
    srv.timeout = 1.0
    me = os.path.abspath(__file__)
    mtime = os.stat(me).st_mtime
    while True:
        srv.handle_request()
        try:
            changed = os.stat(me).st_mtime != mtime
        except OSError:
            changed = False
        if changed:
            # Edited on the host (tools/web/ is mounted read-only). Exit, and systemd starts a
            # fresh container with the new code (Restart=on-failure): restarting in place left
            # earlier Chromiums running as orphans, which piled up and starved the CPU
            # (2026-12-07).
            print("browse.py changed: exiting for a fresh container", file=sys.stderr, flush=True)
            os._exit(3)


if __name__ == "__main__":
    main()
