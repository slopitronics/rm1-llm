# rm1-llm
<a href="https://slopitronics.github.io/rm1-llm/">
  <img src="docs/gallery/rm1-llm_02.png" alt="rm1-llm walkthrough: click to open the slides">
</a>


Ask a local vision LLM about whatever is on the reMarkable 1 screen, and read the answer on the
tablet. Circle something on a page, hold both thumbs in the top-left and bottom-right corners for
3 seconds, and an explanation streams into a panel over the bottom half of the screen. Inference
runs on your own server (vLLM on a DGX Spark); the tablet talks to it directly.

Project rules and decisions: [CLAUDE.md](CLAUDE.md). Plan, requirements and test strategy:
[specs/](specs/README.md).

## Using it

| Do | What happens |
|---|---|
| Hold both thumbs in the top-left and bottom-right corners (340×340 px) for 3 s | Black squares appear under your thumbs; lift them. The panel shows `thinking…`, then the answer streams in. |
| Right / left button | Next / previous page of a long answer |
| Tap anywhere, or press home or power | Close the panel; the page underneath is restored |
| Leave it | The panel closes itself after 10 minutes |

While the panel is up, the pen, touch and buttons go to rm1-llm only, so nothing you do reaches
the page underneath.

## Set up a build machine (Ubuntu x86_64)

```sh
tools/setup-dev.sh      # rustup + armv7 target, Zig, cargo-zigbuild. No sudo, no Docker.
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
```

Cross-compiling uses [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild): Zig acts
as the C linker for ARM and lets us pin the glibc version to the tablet's (2.39).

## Build, test, deploy

```sh
cargo test                       # [U] unit + [M] mock-server tests, on the dev machine (~3 s)
tools/build.sh                   # cross-build: target/armv7-unknown-linux-gnueabihf/release/rm1-llm
tools/deploy.sh                  # build + copy to /home/root/rm1-llm/ on the tablet
tests/e2e/run.py --target mock   # [D] drive the tablet with fake touches against a mock server
tests/e2e/run.py --target live   # [L] same, against the real vLLM server
```

First install on the tablet (and again after every firmware update, which wipes `/etc`):

```sh
ssh root@192.168.1.191 sh /home/root/rm1-llm/install.sh      # --uninstall to remove
ssh root@192.168.1.191 journalctl -u rm1-llm -f              # logs
```

Configuration: `/home/root/rm1-llm/config.toml` on the tablet. Every key is optional; see
[config.example.toml](config.example.toml). Server side: [tools/spark/run-vllm-omni.sh](tools/spark/run-vllm-omni.sh).

## Tools for trying things by hand

On the tablet (`cd /home/root/rm1-llm`):

```sh
./rm1-llm capture /tmp/page.png          # screen → 4-bit grey PNG
./rm1-llm ask /tmp/page.png              # send it to the model, stream the answer to stdout
./rm1-llm show "some text" --seconds 5   # draw the panel, then restore the screen
./rm1-llm devices --check-grab           # which input device is which, and whether it's free
```

On the dev machine: `tools/ask.py page.png` (same request as the app, with timings),
`tools/mock_vllm.py --scenario stall` (a fake server that misbehaves on purpose),
`tools/fb2png.py dump.raw out.png` (reference converter for raw framebuffer dumps).

## How the code is laid out

Everything that can be tested without a tablet is a plain library module; only `device.rs` and
`main.rs` touch hardware.

| File | What it does | Tested by |
|---|---|---|
| `capture.rs` | framebuffer bytes → 4-bit grey PNG | unit tests + a real dump from the tablet |
| `sse.rs` | parses the server's streamed answer | unit tests (every possible split point) |
| `http.rs` | tiny HTTP client with three timeouts and cancel | mock-server tests |
| `llm.rs` | builds the request, runs it on a thread | unit + mock-server tests |
| `text.rs` | markdown cleanup, word wrap, pages | unit tests (fake fixed-width font) |
| `panel.rs` | draws the panel into memory with the tablet's font | unit tests (pixel checks) |
| `touch.rs` | multitouch tracking, hot corners, taps | unit tests (replayed touch sequences) |
| `drawing.rs` | finds the model's SVG and renders it (resvg) | unit tests |
| `wiki.rs` | kiwix-serve client: search, suggestions, article text and pictures | unit + mock-server tests |
| `reader.rs` | lays out Wikipedia results and articles for the panel | unit tests |
| `web.rs` | client for the web renderer (`tools/web/`, in a gVisor sandbox) | unit tests |
| `app.rs` | the state machine tying it all together | unit tests with a fake screen |
| `device.rs` | `/dev/fb0` and `/dev/input` | device e2e only |
| `main.rs` | command line and the daemon loop | device e2e only |

### If you're new to Rust: how the tests work

- **Unit tests live next to the code.** At the bottom of most files there's
  `#[cfg(test)] mod tests { ... }`. `cfg(test)` means "only compile this for `cargo test`", so
  tests can't bloat the tablet binary. Each `#[test] fn` is one test; `assert_eq!(a, b)` fails it
  if `a != b`. Test names start with the spec ID they cover, e.g. `cap3_white_black_and_monotonic`
  for `CAP-3` in `specs/capture.md`.
- **Hardware is behind traits.** A `trait` is an interface. `app.rs` defines `trait Screen` (read,
  write and refresh pixels) and `trait Platform` (grab input, start a request). On the tablet,
  `device::Fb` implements `Screen` with the real framebuffer; in tests, `FakeScreen` implements
  it with a `Vec<u8>` and records every refresh. `App<S: Screen, P: Platform>` is *generic*: the
  same code runs with either. That's how `app1_full_flow_and_ui12_restore` can check that
  dismissing restores the screen pixel for pixel without a tablet.
- **Time is passed in, not read.** Functions like `HotCorners::update(now, contacts)` take an
  `Instant` argument, so a test can say "3 seconds later" without sleeping.
- **Integration tests** in `tests/mock_llm.rs` see the crate from outside (only `pub` items),
  start `tools/mock_vllm.py` on a free port and run the real client against it: slow server,
  stalled stream, broken JSON, dropped connection, cancel mid-read.
- **The device e2e** (`tests/e2e/run.py`) is Python on the dev machine. It drives the tablet over
  SSH and writes fake touch events straight into the touch device (the same bytes your thumbs
  produce), then compares screen captures before, during and after.

## Licence

MIT. `tests/fixtures/fonts/NotoSans.ttf` is Noto Sans (SIL Open Font License 1.1), used only by
tests. `deploy/fonts/NotoSansMath-Regular.ttf` is Noto Sans Math (OFL 1.1), installed on the tablet as a fallback for maths symbols. The mxcfb refresh struct follows [libremarkable](https://github.com/canselcik/libremarkable) (MIT).
