# rm1-llm

Ask a local vision LLM about whatever is on the reMarkable 1 screen, and read the answer on the tablet.

Use case: while reading a book or PDF on the rM1, circle or underline something confusing, trigger the app, and an explanation appears on the e-ink screen. Inference runs on the user's own DGX Spark on the LAN. No cloud, no middle service.

## Specs

Plan, requirements (with IDs like `CAP-3`) and test strategy live in `specs/` — start at `specs/README.md`. Keep specs and tests in step: change both in the same commit.

## Core decisions (don't change without asking)

1. **Image first.** The main input is a 4-bit greyscale PNG of the current screen, sent to a VLM through an OpenAI-compatible `/v1/chat/completions` API (base64 PNG as a `data:image/png;base64,...` `image_url` content part). It captures handwritten marks, figures, equations and layout, in any app. Extracted PDF/EPUB text may later be sent *alongside* the image; it never replaces it.
2. **Local inference only.** Endpoint is vLLM on the DGX Spark (`http://<SPARK_IP>:8000/v1`). Endpoint, model name, prompts and timeouts live in a TOML config at `/home/root/rm1-llm/config.toml`. Any OpenAI-compatible VLM endpoint must work.
   **Exception (user, 2026-12-09):** the Claude button (C11, `specs/claude.md`) sends that question's page capture and handwriting to Anthropic through the user's own Claude account, via a shim on the dev box. Nothing else leaves the LAN. The same shim may later front another cloud model.
3. **Direct connection.** The rM1 talks straight to vLLM. Nothing on the Spark beyond `vllm serve`: the Spark is for model inference only. Secondary data services (local Wikipedia, a browsing service; plan C4/C5) may run elsewhere in the homelab, never on the Spark and never on the tablet (user, 2026-12-06).
4. **Thin client.** rM1 = 1 GHz Cortex-A9, 512 MB RAM. It only captures, encodes, sends and draws. All intelligence lives in the model.

## Models (vLLM on DGX Spark, 128 GB unified memory)

- Default: Nemotron 3 Nano Omni (30B-A3B MoE).
- Alternatives: Nemotron Nano 12B v2 VL (dense, strong OCR; reasoning off by default, toggled via the system prompt); Nemotron 3.5 Super VL 120B-A12B at NVFP4 (deeper, slower).
- Default HF ID: `nvidia/Nemotron-3-Nano-Omni-30B-A3B-Reasoning-NVFP4`, served as `nemotron-omni` by `tools/spark/run-vllm-omni.sh` (Docker on the Spark).
- Super VL HF ID: `nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4`, served as `nemotron-super-vl` by `tools/spark/run-vllm-super.sh` (model card's DGX Spark profile; user chose to move to it on 2026-12-06 for better knowledge and mark reading; Omni stays available). Only one fits on the Spark at a time. Nano 12B v2 VL ID: not yet confirmed.
- Compare models/prompts with `tools/eval_pages.py` (fixture pages, expected words, timings).
- **Not usable:** `Nemotron-3.5-Lightning-30B-A3B` is text-only (the Spark's earlier `run-vllm.sh` serves it).
- Serve: `vllm serve <model> --host 0.0.0.0 --port 8000` (Nemotron VL models typically also need `--trust-remote-code`; check the model card for required flags such as `--max-model-len` and `--limit-mm-per-prompt`).
- Send the full-resolution page, upright, not downscaled; the server tiles it (Nano V2 VL: 512×512 tiles, with a max tile count — the server may downscale beyond that).

## Device: reMarkable 1

- SSH: `ssh root@10.11.99.1` (USB) or the tablet's Wi-Fi IP. Password: Settings → Help → Copyrights and licenses. User's key goes in `/home/root/.ssh/authorized_keys`.
- Screen 1404×1872. Direct framebuffer at `/dev/fb0` (no rm2fb needed), 16-bit RGB565. **Use `line_length`/`xres_virtual` from `FBIOGET_FSCREENINFO`/`VSCREENINFO`, not 1404** — the row stride is expected to be wider (likely 1408 px). Crop to 1404, convert to 4-bit grey, encode PNG.
- Refresh: `MXCFB_SEND_UPDATE` ioctl after drawing. Partial updates for the answer panel, full refresh on dismiss.
- Input: separate evdev nodes under `/dev/input/` for Wacom pen, touch and the physical buttons. **Identify them by name (`EVIOCGNAME` / `/proc/bus/input/devices`), never by hard-coded `eventN`.**
- xochitl owns screen and input. Draw over it; on dismiss, write back the saved pixels under the panel (xochitl won't redraw them) and full-refresh. `EVIOCGRAB` touch and buttons only while the panel is up (consider the pen too, or pen strokes go to the page under the panel). While grabbed, xochitl sees no input and would sleep after 5 min: the app nudges it once a minute with a pen in/out-of-range pair while the reader is active (IN-11).
- Firmware updates replace the root partition. Everything lives under `/home/root/rm1-llm/` (binary, config, systemd unit source, `install.sh` one-line reinstall that copies the unit into `/etc/systemd/system/`). **Copy, never symlink:** systemd loads units before `/home` is mounted, so a link into `/home` silently fails at boot (learned 2026-12-06).
- Auto-update must be disabled during development (via Settings UI, or `AutomaticUpdate=false` in `/home/root/.config/remarkable/xochitl.conf` — ask before editing that file).

## Interaction (v1)

1. **Trigger:** both thumbs held for 3 s in the top-left and bottom-right 340×340 px corners (`specs/input.md` IN-5). Hardware buttons were rejected: xochitl acts on key-down for every button, so a long-press always turns the page or goes home first. The screen is copied to memory as soon as both thumbs land.
2. **Capture:** framebuffer → 4-bit grey PNG in memory. Optionally keep last N in `/home/root/rm1-llm/captures/` for debugging.
3. **Request:** system prompt + user text "Help me understand this. Be concise." The system prompt says: explain the pen-marked part if there is one, otherwise explain the page like a tutor; ignore xochitl UI (top-left button, zoom label); plain text, Unicode maths, no LaTeX Streaming (`"stream": true`, SSE). Thinking **on** by default (user's choice: careful beats fast; ~4–9 s vs ~3 s), set via `[request.extra]` in config.
4. **Display:** panel over the bottom half, word-wrapped, updated as tokens stream. Show "thinking…" first. Throttle refreshes (e-ink is slow; batch tokens, e.g. every few hundred ms or per line).
5. **Dismiss:** tap, home or power (on release), or 10 min idle → write back the saved pixels under the panel → full refresh → release grabs. Right/left buttons page through long answers.
6. **Errors:** unreachable endpoint / timeout → one-line message in the panel. Never hang the UI: separate connect timeout (short) from read/stream timeout (longer, reasoning models are slow).
7. **Follow-ups** (`specs/conversation.md`): pan/zoom the page view in the top half, highlight with the pen, ✎ opens a writing area, the handwriting (and the view, if marked) is sent as the next turn. Touch is ignored while the pen is near; the pen presses buttons.
8. **Lookups** (`specs/wikipedia.md`, C4): with `[wikipedia] url` set, the model may call `search_wikipedia`/`open_article`. The tablet runs them against kiwix-serve on 192.168.1.25:8090 and re-sends the request; the answer ends with a `Wikipedia: …` sources line. On demand (C6): the W button opens the writing area; the model reads the handwritten words, and the results and articles (pictures inline) are read in the maximised panel.
9. **Wi-Fi on demand** (`specs/wifi.md`): a request that finds Wi-Fi off switches it on (`nmcli radio wifi on`, "Turning on Wi-Fi…", waits ≤ 30 s for the server) and switches it off after 2 quiet minutes, only if the app switched it on. While it's off, SSH only works over USB.
10. **Ask Claude** (`specs/claude.md`, C11): a sparkle button sends a ✎-style follow-up to the shim on 192.168.1.25:8092 (`tools/claude/`), which writes it to `/mnt/model-cache/claude/`, runs a fresh `claude -p` (Read tool only) and streams the answer back; no answer in 300 s → error, request files removed.
11. **Web** (`specs/web.md`, C5): with `[web] url` set, the 🌐 button opens the maximised panel and the writing area; the model reads the address or search words. A headless Chromium in a gVisor container on 192.168.1.25:8091 (`tools/web/`, no route to the LAN) renders pages; the tablet gets 4-bit PNG screens and sends taps, typed text and Back. `browse.py` is mounted read-only and restarts itself on edit; the container, firewall and unit change only via `sudo tools/web/install-host.sh` (ask the user).
12. **Mac** (`specs/mac.md`, C12): with `[mac] url` set, a smiling-computer button gives the whole screen to a classic Mac (Infinite Mac, System 6) running in a headless Chromium in its own gVisor container on 192.168.1.25:8093 (`tools/mac/`, separate from the web renderer; a native emulator may replace it). The tablet long-polls changed 1-bit rectangles and paints them with A2; the pen is the mouse (hover moves the pointer), touch keys and ← → home are the keyboard, ✕ goes back; Turn (phone icon) on the bar switches to landscape (own layout, `src/mac/landscape.rs`, turned by `rotate.rs`) and the zoom button cycles 2×/3×/4× with a window that follows the pen. `tools/mac/fake_mac.py` stands in for trials. The container changes only via `sudo tools/mac/install-host.sh` (ask the user). A Mac Plus also runs on the tablet itself: `rm1-minivmac` (Mini vMac with our windowless glue, `tools/minivmac/`, a separate GPL-2 program fed over pipes, same frames), switched with the other Mac's button on the bar (∞ on its screen for Infinite Mac); it is frozen (SIGSTOP), not stopped, between visits, and thawed where it was; ✎ on the bar turns the keys into a writing area whose handwriting the Spark reads and the app types into either Mac; the ROM is the user's own, `/home/root/rm1-llm/mac/vMac.ROM`, never in the repo. Its library disks are read-only over HTTP from `/mnt/model-cache/remarkable/mac/disks` (`tools/macdisk/`, user unit `rm1-macdisk`, port 8094, `[mac] disks_url`).

## Stack

- Rust (edition 2024), target `armv7-unknown-linux-gnueabihf`, glibc pinned to 2.39 (the tablet's). Build machine setup: `tools/setup-dev.sh` (user-level, no sudo/Docker); build: `tools/build.sh` (cargo-zigbuild). See README.md.
- Crates: `png`, `base64`, `serde`/`serde_json`/`toml`, `libc`, `ab_glyph` (text, using the tablet's own Noto Sans at runtime). Dev: `flate2`.
- **No libremarkable** (decided 2026-12-06): its `Framebuffer` constructor calls `FBIOPUT_VSCREENINFO`, rewriting display settings under xochitl. `src/device.rs` instead only reads screen info, mmaps `/dev/fb0` and sends `MXCFB_SEND_UPDATE` (struct layout as in libremarkable).
- **No HTTP crate**: `src/http.rs` is a small std-only HTTP/1.1 client, for exact connect/first-byte/stall timeouts and cancelling a blocked read (plain HTTP on the LAN only).
- Deploy: `tools/deploy.sh` copies binary, unit and `install.sh` to `/home/root/rm1-llm/` (never touches `/etc`). One-time / after each firmware update, on the tablet: `sh /home/root/rm1-llm/install.sh` (copies the unit into `/etc/systemd/system/`, enables, starts; re-run if the unit file changes, `deploy.sh` warns).
- Size: aim to keep the core small. Actual (2026-12-06, after C2): ~3,800 non-test lines, over the original 300–500 budget; the own HTTP client, own fb layer and CLI test modes account for most of it.

## Milestones

1. Read framebuffer, write grey PNG, scp it back, check it looks right.
2. POST that PNG from the dev machine to vLLM (curl/small script); tune the prompt here.
3. On-device: trigger → capture → request → print to stdout over SSH.
4. On-device: draw streamed answer panel + refresh.
5. Input grab, dismiss, error handling, systemd service.
6. Later: PDF/EPUB page text alongside the image (current doc/page from `/home/root/.local/share/remarkable/xochitl/*.content` / `.metadata`); handwritten follow-up questions; "explain like I'm…" levels; per-book Q&A glossary notebook.

## Environment

- reMarkable 1: `192.168.1.191` (Wi-Fi), SSH key auth from the dev machine. Firmware 3.29.1 (updated 2026-12-07), glibc 2.43; the binary still targets 2.39, which runs on newer glibc. A firmware update also changes the tablet's SSH host key: confirm with the user (or over USB) before replacing it in `known_hosts`.
- Dev/build machine: Ubuntu x86_64 at 192.168.1.25 (`/home/syd/rm1-llm`). Claude Code runs here via `claude remote-control`, from a systemd user service in tmux session `rm1`.
- DGX Spark: `192.168.1.5`, vLLM on port 8000 (port 8080 is Open WebUI, not used here).
- Tailscale on the network; may be added to the rM1 later for off-LAN use.

## Working rules

- Ask before anything destructive on the tablet. Never modify xochitl, the bootloader, or anything outside `/home/root/` without asking.
- Keep SSH access working at all times — it's the recovery path. Don't touch network/SSH config on the tablet.
- Test on the dev machine whatever can be tested there (image conversion, API calls) before deploying.
- Screen captures can contain secrets (the Copyrights page shows the root password; notebooks are personal). Look at every capture before committing it as a fixture; never commit `xochitl.conf` contents.
- Don't stop/restart xochitl without saying so first; if the app crashes mid-draw, `systemctl restart xochitl` restores the UI.
