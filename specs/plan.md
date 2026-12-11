# Plan

Status key: `[ ]` todo, `[~]` in progress, `[x]` done.

## Prerequisites

- [x] Tablet reachable over SSH with key auth: `root@192.168.1.191` (Wi-Fi).
- [x] Spark at `192.168.1.5`: vLLM serves `nemotron-omni` (`nvidia/Nemotron-3-Nano-Omni-30B-A3B-Reasoning-NVFP4`, 32K context) on port 8000. Open WebUI on 8080 needs Function Calling = Default (or vLLM tool-call flags) to talk to it; the app doesn't use tools.
- [x] Build toolchain: cargo-zigbuild + Zig, user-level (`tools/setup-dev.sh`); Docker/`cross` dropped (needs sudo, adds nothing).
- [x] **Bug CV-15 (2026-12-07), fixed (CV-15b); page turns checked on the tablet 2026-12-07 (8-page notebook, injected button turns 1→2→3→4→3, the app followed each):** the open document is misidentified after opening a document without turning a page, so questions are saved to the wrong page. See `conversation.md` CV-15. Fix proposed (xochitl's journal); data repaired by hand.
- [x] Auto-update disabled on the tablet (user, 2026-12-06) (no `AutomaticUpdate` key in `xochitl.conf`; `update-engine` and `swupdate` enabled; use Settings → General → Software to turn it off).

## Phase 0: settle unknowns (read-only on the tablet)

- [x] Record fb geometry: `xres`, `yres`, `xres_virtual`, `line_length`, `bits_per_pixel`, RGB offsets (`fbset -i` or `cat /sys/class/graphics/fb0/*`). Update *expected* values in `capture.md`.
- [x] Dump raw fb (`dd if=/dev/fb0 ...`), copy back, convert on host with `tools/fb2png.py`. Keep dumps in `tests/fixtures/fb/` as real-device fixtures. Conversion verified; **fixture not kept** because the screen showed the root password. Take fixtures from a harmless page (book/notebook), and check every capture for secrets before committing.
- [x] Record input devices (names, nodes, axes, key codes, touch→screen mapping) (`cat /proc/bus/input/devices`), and key codes for each button (`evtest` or a hex dump of the event node). Update `input.md`.
- [x] **Trigger experiment** (results in `input.md`; decided: two-thumb hot corners, IN-5): for each button, does xochitl act on key-down, on key-up, or not at all? Does a long-press do anything? Decide the trigger (see `IN-5`).
- [x] Tablet: firmware 3.28.0.172 (Yocto scarthgap), kernel 5.4.70, **glibc 2.39**, 466 MB RAM (~190 MB available with xochitl running), `/home` 3.5 GB free, root fs full. BusyBox userland (`head -n N`, no `timeout`); `evtest` present.

## Phase 1: prompt + API (dev host only)  — milestone 2

- [x] `tools/ask.py`: POST a PNG to vLLM with streaming, print tokens and timings (time to first token, total). `--extra` merges JSON into the request.
  - First results (page_circle, 2026-12-06): thinking on: first token 2.0 s, first answer token 6.5 s, total 8.3 s, correct and precise. Thinking off (`chat_template_kwargs.enable_thinking=false`): total 1.2 s with the image already cached by vLLM (expect ~3 s for a new page), slightly looser, used markdown backticks.
- [x] `tools/mock_vllm.py`: mock server with scenarios (see `testing.md`).
- [ ] Fixture pages with marks in `tests/fixtures/pages/` + expected keywords; `tools/eval_prompt.py` runs them all and reports pass rate and latency.
- [x] Tune system prompt; default in `src/config.rs`. 2026-12-06: the first prompt assumed a mark, so on an unmarked page the model "explained" xochitl's top-left button or zoom label. New prompt: explain the mark if any, else explain the page as a tutor; ignore UI; Unicode maths, no LaTeX. Checked with `tools/ask.py` on a real page, unmarked and with a drawn circle. Conclusion: Omni reads the page well; no separate OCR stage needed.

## Phase 2: build pipeline

- [x] Cargo crate, `tools/build.sh` (zigbuild, glibc 2.39).
- [x] Hello-world binary ran on the tablet.
- [x] `tools/deploy.sh` (build + copy to `/home/root/rm1-llm/`, never `/etc`); `deploy/install.sh` + `deploy/rm1-llm.service` for the tablet.

## Phase 3: Rust app (milestones 1, 3, 4, 5)

- [x] `capture` + `rm1-llm capture` (CAP-*): matches the Python reference pixel for pixel on a real dump; 210 ms on the tablet.
- [x] `config` (APP-3..5).
- [x] `sse`, `http`, `llm` + `rm1-llm ask` (LLM-*): all mock scenarios pass; live from the tablet: 4.0 s total with thinking on.
- [x] `text`, `panel` + `rm1-llm show` (UI-*).
- [x] `touch` (MT tracking, hot corners, taps) + `rm1-llm devices` (IN-*).
- [x] `app` state machine + daemon loop (APP-1).
- [x] systemd service: installed with `install.sh` on 2026-12-06 (user approved); enabled, running, input devices free while idle.

## Phase 4: e2e

- [x] `tests/e2e/run.py --target mock`: 22/22 on the tablet (2026-12-06).
- [x] `tests/e2e/run.py --target live`: 7/7 against the Spark; trigger → finished answer 3.7 s.
- [ ] Manual checklist (`tests/manual-checklist.md`) — needs the user and the tablet in hand.

## Phase 5: publish and reproduce (user's request, 2026-12-06)

- [ ] Push to a remote GitHub repo (private unless decided otherwise). Check nothing secret is committed first: no `config.toml`, no captures of private pages, no passwords (`git log -p | grep -i -E 'passw|token|secret'`).
- [ ] On a second Ubuntu machine: clone, `tools/setup-dev.sh`, `cargo test`, `tools/build.sh`; the binary's checksum need not match, but it must run on the tablet (`rm1-llm devices`).
- [ ] Record anything the second machine needed that the scripts didn't do, and fix the scripts.

## Phase 6: conversation mode (design agreed 2026-12-06)

See `conversation.md`: C0 (spikes) **done** → C1 (page viewer, close only via X/home) **done 2026-12-06**: unit tests incl. replayed real touch recordings, device e2e 28/28 → C2 (multi-turn + handwriting sub-panel + highlights) **built 2026-12-06**: unit, mock and device touch tests pass, deployed; waiting for the user's trial with the real pen → C3 (saved conversations per document/page) **built 2026-12-06**, e2e 29/29, deployed; waiting for the user's trial. vLLM image limit raised to 8 in `tools/spark/run-vllm-omni.sh` (user restarts the Spark).

## Later (milestone 6)

PDF/EPUB page text alongside the image; "explain like I'm…" levels; per-book glossary notebook. Spec these when we get there.

Ideas raised 2026-12-06, not decided:
- **C6: Wikipedia on demand, by handwriting** (user, 2026-12-06). **Built 2026-12-07** (`wikipedia.md` WIKI-10..13: the *read* option, with pictures inline at the user's request), deployed; waiting for the user's trial (checklist 41–43). Original idea: A Wikipedia button on the panel opens the writing area. The handwritten words go to the model on the Spark, which reads them (no keyboard, no OCR on the tablet). Then either:
  - *ask:* the model answers using a forced lookup (`tool_choice` naming `search_wikipedia`), or
  - *read:* the matching articles are listed, and a tap shows one as plain text, paged in the panel.
  The same scribble → query flow could later drive the C5 browser utility.
- **C7: drawings in answers** (user, 2026-12-06). **Built 2026-12-07** (`drawings.md`): the model's SVG is rendered on the tablet; the panel maximises for it (and has a maximise button for any answer); deployed, waiting for the user's trial (checklist 38–40). **Spike 2026-12-06** (`tools/spike_svg.py`, rendered with resvg; now `rm1-llm svg IN.svg OUT.png`):
  - With a prompt offering one SVG drawing, Super VL drew on 2 of 4 fixture pages: the semaphore code (a three-box flow) and square-integrable (a curve with the area under it shaded, a, b and the integral labelled). It chose not to draw for "who is Peterson?" or the unmarked page.
  - The drawings are correct and readable in 16 greys. They are also plain: they use the top half of the canvas only, have connecting lines without arrowheads, and one label runs over a box edge.
  - Cost: 42–66 s instead of 15–45 s (about 1,000 more tokens).
  - resvg renders a drawing in 70–80 ms on the dev machine. Generic font names must be mapped to Noto Sans, or text is silently dropped.
  - Not yet: prompt tuning (fill the canvas, arrows, labels fit their boxes); where the drawing shows on the tablet; resvg's size and speed on the tablet. When asked to draw, Super VL replied that it can't embed an SVG and offered to explain how to write one. That's the system prompt talking ("Plain text only"), not a limit of the model, which writes SVG text well. C7 = tell the model the panel can show a drawing, then render it (next item).
- **C12: a classic Mac** (user, 2026-12-10). `mac.md`: Infinite Mac (System 6) in its own sandboxed browser service on the dev box (`tools/mac/`, port 8093), shown in the top half at 2×, 1 bit a pixel, changed rectangles painted with A2; the pen is the mouse, touch keys and the page buttons are the keyboard. Built 2026-12-10 with a fake service for tablet trials; the real one waits for `sudo tools/mac/install-host.sh`. A native emulator may replace the browser later. Also on the tablet (2026-12-10, MAC-12..15): Mini vMac as a Mac Plus, `rm1-minivmac` (`tools/minivmac/`, our own windowless glue, a separate GPL program), same frames over pipes, a Plus/Net switch on the bar; the ROM is the user's. Its software library stays on the NAS, read-only over HTTP (`tools/macdisk/`, MAC-16).
- **C11: Ask Claude** (user, 2026-12-09). `claude.md`: a sparkle button sends a follow-up to Claude through a shim on the dev box (`tools/claude/`), which runs a fresh `claude -p` per question; files in `/mnt/model-cache/claude/`. An agreed exception to local-only inference.
- **C10: the reMarkable 2** (user, 2026-12-07; device still boxed). `rm2.md`: no usable framebuffer (xochitl draws in software), capture from xochitl's memory, draw through xovi/AppLoad or rm2fb, no page buttons. Test plan for the first session; nothing tried yet.
- **CV-19: open on the saved answers when the page hasn't changed** (user, 2026-12-07): built 2026-12-07. Changed 2026-12-09 (user): opens on them even when the page changed; ✎ or ↻ ask.
- **DRAW-12: first answers text only** (user, 2026-12-09): drawings only when a follow-up asks for one.
- **C8: see the questions you asked** (user, 2026-12-07). **Built 2026-12-07 as CV-20** (`conversation.md`), deployed; waiting for the user's trial (checklist 35). Original proposal: Paging back (←) through a page's conversation shows only the answers; the handwritten questions aren't visible, and several answers didn't start with a `Q:` line, so even the text version is missing. Proposal: a (?) button on each answer page toggles between the answer and that question's images, already saved as `q<n>-question.png` and `q<n>-view.png`: the handwriting in the panel, the marked view in the top half. For a first question it shows the page as sent (`q<n>-page.png`), with your marks.
- **Drawings in answers (how):** the model writes a small SVG (or a plot spec such as `PLOT y = sin(x), x = 0..2π`) and the app renders it in the panel (`resvg`, ~1–2 MB). Models only write text, so a base64 image from the model isn't possible. First step: ask Super VL for SVG on fixture pages and judge the drawings before building anything.
- **Looking things up:** decided in principle (user, 2026-12-06): secondary data services run in the homelab, not on the Spark (inference only) and not on the tablet (stays thin). Phases:
  - **C4: local Wikipedia.** `kiwix-serve` with a Kiwix `.zim` (~100 GB with images) on the homelab (3.7 TB ZFS attached to the dev machine). Nothing leaves the network.
  - **C4 status 2026-12-06:** `tools/kiwix/` (setup script, service, guide); `wikipedia_en_all_maxi_2026-08` (119 GB) downloading to `/mnt/model-cache/wikipedia-kiwix/`; kiwix-serve 3.8.2 installed and tried on a sample. The model will look things up "whenever it thinks it helps" (user) via tool calls: a `search` tool (Kiwix full-text search) and an `open` tool (article text).
  - **C5 built 2026-12-07** (`web.md` WEB-1..10): the renderer runs in Docker + gVisor on 192.168.1.25:8091, its isolation checked; the 🌐 button, handwriting → address or search, screens as 4-bit PNGs, taps, typing into boxes, Back. Deployed; waiting for the user's trial (checklist 44–48). Search engines block the sandboxed browser (see `web.md`, Open): addresses only for now (user, 2026-12-07); SearXNG or the Brave Search API later, maybe.
  - **C5: general web, as a utility for the reader** (user, 2026-12-06): not connected to the model's tool calls, for now. A sandboxed browser service (headless Chromium in a gVisor container, no access to the LAN) plus search (e.g. self-hosted SearXNG), sending pages to the tablet as greyscale images to read in the page view. Search terms leave the network only when the reader uses it.
  - **C4 built 2026-12-06** (`wikipedia.md`):
    - Spike passed: Super VL makes sensible tool calls with an image and streaming, and only looked something up on the "who?" page.
    - The tablet runs the tool loop. Unit and mock tests pass, and the full loop ran against the real model and a sample ZIM.
    - Waiting for the full ZIM download (about 6 h left) and `tools/kiwix/setup.sh --service`. Then set `[wikipedia] url` in the tablet's config, deploy, and the user tries it.

## Size budget

Target was ~300–500 non-test lines. Actual on 2026-12-06: ~1,900 (http 259, device 205, main/CLI 352, app 282, touch 202, the rest under 140 each). Candidates to shrink, if wanted: drop the `show`/`capture --from-raw` CLI modes, simplify config, replace `http.rs` with `ureq` (losing exact cancel).
