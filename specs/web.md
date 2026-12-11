# The web (C5)

Read web pages on the tablet without the tablet doing any browser work. A headless Chromium on the
homelab (192.168.1.25) renders each page in a gVisor sandbox that can't reach the LAN. The tablet
gets the page as greyscale pictures, one screen at a time, and sends back taps and handwriting.

Decided by the user, 2026-12-07:
- Rendering on the homelab (Playwright), for the tablet's battery and CPU.
- The browser isolated: Docker with gVisor.
- It opens straight into the maximised panel.
- The window has the tablet's shape and pages look sharp in 16 greys. Few bytes over Wi-Fi.

## Parts

| Where | What |
|---|---|
| `tools/web/browse.py` | The renderer: Playwright, sessions, screens as 4-bit PNGs, taps, typing, back. |
| `tools/web/Dockerfile`, `rm1-web.service`, `firewall.sh`, `install-host.sh` | The sandbox: gVisor (`runsc`), a bridge (`br-rm1web`) whose traffic to private ranges and to the host is dropped, read-only root, no capabilities, 2 GB, 512 processes, an init (`--init`) reaping exited browser helpers. `sudo tools/web/install-host.sh` installs or updates it and checks the isolation. |
| `src/web.rs` | The tablet's client: jobs, the protocol, decoding. |
| `src/app.rs` | The 🌐 button and the flow (`WebState`). |

`browse.py` is mounted read-only from `tools/web/`, and restarts itself when the file changes:
editing it needs no sudo. The Dockerfile, firewall and unit need `install-host.sh` again.

## Protocol

Plain HTTP GET on port 8091. A page answer is one line of JSON, a newline, then the screen as a
4-bit greyscale PNG.

| Request | Does |
|---|---|
| `/open?q=TEXT&w=W&h=H` | New session. TEXT is opened if it looks like an address, else searched. |
| `/page?sid=S&n=N` | Screen N of the page (0 = the top). |
| `/tap?sid=S&n=N&x=X&y=Y` | Click at (X, Y) on screen N, in picture pixels. |
| `/type?sid=S&text=TEXT` | Type into the focused box, then Enter. |
| `/back?sid=S` | The browser's Back. `{"gone": true}` (no PNG) when there's nothing to go back to. |

The JSON line has `sid`, `title`, `url`, `page`, `more` and `editing`. Errors come back as HTTP
4xx/5xx with a plain-text message, which the tablet shows in the status line.

## Requirements

- **WEB-1** [U] With `[web] url` set, a finished answer shows a 🌐 button. It maximises the panel
  at once and opens the writing area (status `Web: write an address or what to search for`). Send
  sends only the handwriting to the model, with its own short prompt (`READ_WEB_PROMPT`: thinking
  off, 64 tokens). Cancel before anything is open goes back to the answer, at its earlier size.
- **WEB-2** [U] Addresses only (user, 2026-12-07): an address (`rust-lang.org`, `https://…`, also
  with stray spaces round the dots) is opened. Anything else isn't sent: the status says
  `Web: “…” isn't a web address. For a search, use W (Wikipedia)`, because search engines block the
  sandboxed browser (Open, below). The renderer can still search (`--search`), for when that's
  solved. Unreadable → `Couldn't read that: …`.
- **WEB-3** [M] The browser window is the panel's page area, portrait, at 2 device pixels per CSS
  pixel (696 CSS px wide). It presents as an Android tablet with touch, so sites choose
  their narrow touch layouts. Animations, transitions, text shadows and carets are switched off.
- **WEB-4** [U][M] A screen is the page area's size, cut at a gap between lines so no line is
  split. It's grey in 16 levels: near-white (≥ 236) goes white, and the rest is darkened a little
  (gamma 1.4), since modern sites set body text in mid-greys. It's sent as a 4-bit PNG. Measured:
  a text screen is 50–100 KB, and fetching plus decoding on the tablet takes 2.4 s for a new page.
  → and ← ask for the next and previous screen; the status shows `title · n ›` (› = more below).
  Fixed and sticky bars show on the first screen only.
- **WEB-5** [M] Speed: the next screen is rendered while the current one is read (0.03 s when it's
  asked for). Each screen waits for its own images (at most 1 s), not for the network to go quiet;
  the page's `load` event is waited for at most 2.5 s (ads hold it back).
  A blank first screen is shot again, up to 3 times a second apart. Cached screens are dropped
  when the page navigates or changes height. Measured in the sandbox: a new page 2–4.6 s
  (rust-lang.org 2.1 s), a followed link 5.5 s, Back 5.2 s; theguardian.com 8.3 s (12.1 s on the
  user's first try, before WEB-11 and the shorter `load` wait).
- **WEB-6** [U] A tap on the picture (finger or pen) is a click there. A cookie banner with a
  plain "reject" / "only necessary" button (a button in the page or in a consent manager's frame)
  is refused; nothing is ever accepted for the reader.
  Links that open a new tab open in the same one.
- **WEB-7** [U] When a tap leaves a text box focused, the writing area opens (`Web: write what to
  type`). The handwriting is read with `READ_TYPING_PROMPT`, typed into the box, and Enter pressed.
- **WEB-8** [U] Back: out of the writing area; else the browser's Back; when the renderer has
  nothing left, out of the web, the panel as it was. Close ends it like any answer.
- **WEB-9** [M] Isolation: the browser runs under gVisor, on a bridge that can reach only the
  public internet. Its traffic to 10/8, 172.16/12, 192.168/16, 100.64/10 (Tailscale), link-local,
  loopback and multicast is dropped by the firewall, and so are connections it starts to the host
  itself. `browse.py` also refuses requests to non-public addresses (second layer). DNS goes to
  public resolvers (Docker's own resolver doesn't work under gVisor's network stack). Checked by
  `install-host.sh` on 2026-12-07: internet reachable; the router, the host's SSH and kiwix, and
  vLLM on the Spark blocked; runtime `runsc`.
- **WEB-10** [M] One browser profile is shared by all pages, in memory only: cookies (a site's
  cookie choice, a search engine's check) carry over between pages until the renderer restarts.
  At most 3 pages are open; a page unused for 30 min is closed.

- **WEB-11** [M] Ad and tracker hosts (`BLOCKED_HOSTS` in `browse.py`: ad exchanges, analytics,
  tag managers) and their subdomains are never loaded: pages come faster, with fewer bytes and
  less clutter. Ordinary ad blocking; the browser isn't disguised.

- **WEB-12** [U] Address history (user, 2026-12-07): each address that opens from the writing page
  is counted, in `[web] history` (`/home/root/rm1-llm/web-history.txt`, one `count<TAB>address`
  line each, at most 50, most recent first). The writing page lists up to 8 as shortcuts above the
  writing area, most opened first (ties: most recent), a blank line between for a finger. A tap
  (pen or finger) on one opens it, with nothing for the model to read. An address that fails to
  open isn't counted. The status says `Web: write an address, or tap one`.

- **WEB-13** [M] HTTP cache (measured 2026-12-07, not adopted): request interception (WEB-9's
  second layer, WEB-11) turns Chromium's HTTP cache off. With the cache back (ad hosts refused by
  resolver rules, video stopped by a script, the private-address check on opened addresses only),
  theguardian.com took 7.3–7.9 s against 7.2–8.0 s, and a same-site link 6.0–6.5 s against 6.7 s:
  within the noise. The time is Chromium rendering inside gVisor and the page's scripts, not
  downloads, so the per-request check stays. (Pausing only documents through Chromium's Fetch
  domain stalled pages: Playwright's sync API handles those events only during its own calls.)
- **WEB-14** [M] Editing `browse.py` makes it exit, and systemd starts a fresh container. Restarting
  in place left earlier Chromiums running as orphans; after a day of edits they kept a core busy and
  pages took 80–150 s (2026-12-07).

## Tools

- `rm1-llm web TEXT [OUT.png]` on the tablet: open TEXT as the panel would, time it, save the
  screen.
- `journalctl -u rm1-web` on the homelab: one line per request with where the time went
  (`goto`, `idle`, `shot`, `png`, ...).

## Open

- **Search engines block the sandboxed browser.** DuckDuckGo, Mojeek and Startpage refuse it;
  Bing shows no results. Brave Search worked at first, but after about ten test searches on
  2026-12-07 it asks every time for a "not a bot" check that never completes (the full Chromium
  build behaves the same). Addresses work. Options, for the user to choose:
  - SearXNG, self-hosted in its own sandboxed container: a meta-search with a plain results page
    (plan C5's original idea). Needs a container, and the browser allowed to reach it.
  - The Brave Search API, free tier, with the user's own key: results rendered as a plain page.
  - Leave search to Wikipedia (C6) and open known addresses only.
  The browser isn't disguised to get past bot checks. Chosen for now (user, 2026-12-07): addresses
  only (WEB-2).
- Video and audio are never loaded. Downloads are off.
- Pages that need a login: cookies only last until the renderer restarts, and nothing is saved.
