# Plan

Status key: `[ ]` todo, `[~]` in progress, `[x]` done.

## Prerequisites

- [x] Tablet reachable over SSH with key auth: `root@192.168.1.191` (Wi-Fi).
- [x] Spark at `192.168.1.5`: vLLM serves `nemotron-omni` (`nvidia/Nemotron-3-Nano-Omni-30B-A3B-Reasoning-NVFP4`, 32K context) on port 8000. Open WebUI on 8080 needs Function Calling = Default (or vLLM tool-call flags) to talk to it; the app doesn't use tools.
- [x] Build toolchain: cargo-zigbuild + Zig, user-level (`tools/setup-dev.sh`); Docker/`cross` dropped (needs sudo, adds nothing).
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

See `conversation.md`: C0 (spikes) **done** → C1 (page viewer, close only via X/home) **done 2026-12-06**: unit tests incl. replayed real touch recordings, device e2e 28/28 → C2 (multi-turn + handwriting sub-panel + highlights) → C3 (saved conversations per document/page). vLLM image limit raised to 8 in `tools/spark/run-vllm-omni.sh` (user restarts the Spark).

## Later (milestone 6)

PDF/EPUB page text alongside the image; handwritten follow-ups; "explain like I'm…" levels; per-book glossary notebook. Spec these when we get there.

## Size budget

Target was ~300–500 non-test lines. Actual on 2026-12-06: ~1,900 (http 259, device 205, main/CLI 352, app 282, touch 202, the rest under 140 each). Candidates to shrink, if wanted: drop the `show`/`capture --from-raw` CLI modes, simplify config, replace `http.rs` with `ureq` (losing exact cancel).
