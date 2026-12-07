# Testing

## Levels

| Level | Runs where | Needs | Command (planned) |
|---|---|---|---|
| [U] unit | dev host | nothing | `cargo test` |
| [M] mock integration | dev host | Python 3 | `cargo test` (`tests/mock_llm.rs` spawns `tools/mock_vllm.py`; skips with a message if python3 is missing) |
| [D] device e2e | dev host drives tablet over SSH | tablet, mock server on dev host | `tests/e2e/run.py --target mock` |
| [L] live e2e | dev host drives tablet over SSH | tablet + vLLM on Spark | `tests/e2e/run.py --target live` |
| [H] manual | human with tablet | tablet + Spark | `tests/manual-checklist.md` |

[U] and [M] run on every change. [D] and [L] run before a deploy you care about, and whenever the tablet and Spark are up.

## Design for testability

- Hardware sits behind small traits so the core logic runs on the host:
  - `FrameSource` → raw bytes + geometry (real: `/dev/fb0`; test: a file or generated buffer).
  - `Display` → draw text/rect, refresh region (real: libremarkable; test: records calls into an in-memory image + a refresh log).
  - `InputSource` → `(time, event)` stream (real: evdev; test: scripted list).
  - `Clock` → now (real: monotonic; test: manual).
- The daemon loop is a state machine (`Idle → Capturing → Waiting → Streaming → Shown → Idle`) driven by events from those traits, so whole flows (trigger → stream → page → dismiss, error paths, dismiss during stream) are tested on the host with fakes. Assertions use the fake `Display`'s refresh log (e.g. "exactly one full refresh on dismiss", "no more than one partial refresh per 300 ms").
- No libremarkable (see CLAUDE.md). `src/device.rs` uses only `libc`, so it compiles (and its parsing is unit-tested) on the dev machine; it only *runs* on the tablet.

## Mock vLLM server (`tools/mock_vllm.py`)

Python 3 stdlib only, so it runs on the dev host without installs. Serves `/v1/models` and `/v1/chat/completions` on a chosen port (default `0.0.0.0:8001`, so the tablet can reach it on the LAN).

- Validates each request: JSON shape (LLM-1), image is a PNG, greyscale bit depth 4, expected size. Invalid → HTTP 400 with the reason.
- Saves each request (JSON + decoded PNG) to a directory for test assertions.
- Scenario chosen per request by `--scenario` or an `X-Mock-Scenario` header, or by a control endpoint `POST /mock/scenario` (used by the device e2e, since the app doesn't send that header):

| Scenario | Behaviour | Covers |
|---|---|---|
| `ok` | Streams a fixed multi-paragraph answer in small chunks with short delays | LLM-5,6, UI-5,6 |
| `long` | Answer long enough to need 3+ pages | UI-5, IN-8 |
| `reasoning` | `reasoning_content` deltas, then content | LLM-7 |
| `split` | Chunks split mid-line and mid-UTF-8 character, `\r\n` line ends, `:` comments | LLM-5 |
| `truncated` | Ends with `finish_reason: "length"` | LLM-8 |
| `slow_first` | Waits longer than `first_token_s` before any byte | LLM-12 |
| `stall` | Sends some content, then stops without closing | LLM-13 |
| `http_500`, `http_400` | Error status with a vLLM-style JSON error body | LLM-10 |
| `garbage` | Malformed JSON in a `data:` line | LLM-9 |
| `drop` | Closes the connection mid-stream | APP-6 |
| `lookup` | Tool calls: search, open, then an answer quoting the tool result. The same server answers kiwix-serve's `/search`, `/content/…` and `/catalog/v2/entries` | WIKI-3, 7 |
| `lookup_forever` | A tool call on every request | WIKI-4 |

Connection refused and connect timeout are tested by pointing the client at a closed port and at a non-routable address (e.g. `10.255.255.1`).

## Device e2e harness (`tests/e2e/run.py`)

Status 2026-12-06: implemented; mock 22/22, live 7/7. Each run deploys to `/home/root/rm1-llm/test/` with its own config (`e2e.toml`, hold shortened to 2 s) and keeps before/during/after captures and daemon logs in a temp directory it prints.

Python 3 on the dev host. Talks to the tablet with `ssh`/`scp` only (key auth, `BatchMode=yes`). It must leave the tablet as it found it: it stops the `rm1-llm` service before and restarts it after, and never touches xochitl.

Steps it can automate:
- **Deploy** the freshly built binary to a test path (`/home/root/rm1-llm/test/`), not over the installed one.
- **Capture check** (CAP-6, CAP-7): run `capture`, dump `/dev/fb0` raw, convert both on host, compare; time it.
- **Devices** (IN-2): run `devices`, check roles.
- **Panel check** (UI-8): run `show "test text"`, then `capture`, check the bottom-half pixels on host (border present, dark pixels inside, top half unchanged vs. before). Dismiss by injecting an event.
- **Input injection:** writing `struct input_event` records to a `/dev/input/eventN` node (or creating a `uinput` device, if the kernel has it) injects events that readers see. Used to trigger the daemon and to page and dismiss.
  - Caveat: injected events before the grab also reach xochitl, exactly like a real press. Run trigger tests on a dedicated test notebook (a precondition the harness checks for by asking the human, or by reading the open document from xochitl's files).
- **Full flow** (APP-1, APP-6): start the daemon with a test config pointing at the mock server on the dev host; inject trigger; check the mock received a valid request; capture the screen during streaming and after the stream ends; inject dismiss; then check:
  - the framebuffer is pixel-identical to the pre-trigger capture (UI-12; the fb holds pixel values, so this is exact even though the e-ink panel itself may ghost);
  - grabs are released: `rm1-llm devices --check-grab` tries `EVIOCGRAB` on each device and releases it at once; success means nobody else holds it.
- **Conversation flow** (`--pen`, CV-6..11): inject a highlight, a written question and a pen
  tap on [Send] into the Wacom node; check the mock got a valid follow-up (page, view with the
  grey mark, the question cropped) and the screen is restored exactly. Pen events are injected
  only while `devices --check-grab` shows the pen held by our daemon, so none reach xochitl.
- **Error flows:** same, with mock scenarios `http_500`, `stall`, `drop`, and with the mock stopped (unreachable).
- **Live mode** ([L]): same full flow against the Spark, plus the fixture-page quality check (LLM-15) and latency report.

What can't be automated, and goes in `tests/manual-checklist.md`: how the screen looks (ghosting, font, flashing: UI-9..11), whether a real button press or real pen mark triggers anything unwanted in xochitl (IN-10), reboot and firmware-update survival (APP-10), and Wi-Fi sleep behaviour.

## Fixtures (`tests/fixtures/`)

- `fb/`: raw fb dumps from the real tablet + their geometry (`.json`), from Phase 0. Synthetic buffers (gradients, padding patterns) are generated in test code instead of stored.
- `pages/`: PNGs of real pages, each with a `.json` of expected (`expect_any`) and forbidden (`expect_none`) answer words. Used by `tools/eval_pages.py` (LLM-15, LLM-16): `page_circle` (circled code), `page_who` (circle + handwritten "who ?"), `page_plain` (nothing marked), `page_math_circle` (circle, no writing).
- `proc_bus_input_devices.txt`: copy from the tablet, for IN-1.
