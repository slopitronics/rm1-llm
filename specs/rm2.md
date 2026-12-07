# C10: the reMarkable 2

Can rm1-llm run on a reMarkable 2? The user has one, still in its box (2026-12-07). This page holds
what's known from public sources, what differs from the rM1, the options, and a test plan for the
first session with the device. Nothing here has been tried on an rM2 yet.

## What carries over

Everything except the device layer:
- requests to the Spark, prompts, streaming (`llm.rs`, `http.rs`, `sse.rs`);
- the app state machine, panel, text, drawings, Wikipedia, web, conversations (`app.rs`,
  `panel.rs`, `drawing.rs`, `wiki.rs`, `reader.rs`, `web.rs`, `store.rs`);
- the build: the rM2 is also 32-bit ARM (armv7, Cortex-A7), so the same cargo-zigbuild target,
  with the glibc pin set to whatever its firmware has.

## What differs

| | rM1 | rM2 (from public sources, to check) |
|---|---|---|
| Screen | Real framebuffer `/dev/fb0`, RGB565; we read it, draw into it, send `MXCFB_SEND_UPDATE`. | No usable framebuffer: xochitl drives the e-ink panel in software. Its picture lives in xochitl's own memory. |
| Capture | Read `/dev/fb0`. | Read xochitl's memory: find its `/dev/fb0` mapping in `/proc/<pid>/maps` and read it through `/proc/<pid>/mem` (reDump and reSnap do this). Firmware 3.24 changed that buffer from 16-bit grey to 32-bit ABGR (reSnap, Jan 2026). |
| Drawing over xochitl | Write pixels, send an update. | Needs a shim. **rm2fb** hooks xochitl at addresses hard-coded per firmware release, and lags behind releases. **xovi + AppLoad (qtfb)**, firmware 3.20 and later: apps get their own full-screen window through a socket; said to survive firmware updates better. |
| Buttons | Left, right, home, power. | Power only. Paging (← →) and dismiss need on-screen buttons. |
| Input devices | Wacom pen, `cyttsp5_mt` touch, `gpio-keys`. | Different names, ranges and orientation. Our name-based detection (`devices` command) needs the new names; the code already never relies on `eventN`. |
| Root access | SSH with the password from Settings. | The same (Settings → Help → Copyrights and licenses), no developer mode. |

## Options for the screen

1. **AppLoad window (preferred to try first).** While the panel is up, our app owns the whole
   screen anyway: the top half already shows the page as a picture we drew (the page view,
   `viewer.rs`), not xochitl's live screen. On the rM2 the app would capture the page from
   xochitl's memory, then show page view + panel in its own AppLoad window, and hand the screen back
   to xochitl on dismiss. Needs xovi/AppLoad installed, which hooks into how xochitl starts: ask
   the user first (same rule as the rM1: never change xochitl without asking).
2. **rm2fb.** Closest to the rM1 design (draw over xochitl). Tied to exact firmware versions; the
   user would have to keep the tablet on a supported release.
3. **Capture-only.** No drawing on the tablet: capture, ask, and show the answer elsewhere (phone,
   desktop). A fallback if neither shim works on the firmware the device ends up on.

## Test plan (first session with the device)

1. **Before Wi-Fi setup finishes**, decide about updates: a new rM2 updates itself to the latest
   firmware. Check which firmware xovi/AppLoad (and rm2fb) support at that point, and turn off
   automatic updates once set up.
2. SSH key in `/home/root/.ssh/authorized_keys`; record firmware (`/etc/os-release`) and glibc
   (`/lib/libc.so.6`) in CLAUDE.md.
3. Input: `cat /proc/bus/input/devices`, then our `rm1-llm devices` (built for the rM2's glibc):
   names, coordinate ranges, orientation. Check the two-thumb corner trigger's corner positions.
4. Capture: find xochitl's `/dev/fb0` mapping, read one frame, work out size, stride and format
   (grey16 or ABGR32), convert on the dev machine and look at it. Time it.
5. Screen: with the user's go-ahead, install xovi + AppLoad, run a hello-world window, then our
   panel in it; measure refresh behaviour and the hand-back to xochitl.
6. If 4 and 5 work: a `device` module per model (`device_rm1.rs`, `device_rm2.rs`) behind the same
   `Screen`/`Platform` traits, chosen at start from `/sys/devices/soc0/machine` or the input
   names, plus on-screen ← → and a close that replaces the home button.

## Sources

- AppLoad/qtfb app template (rM2, Rust): https://github.com/rslay/Remarkable2-Custom-App-Template
- rm2fb (per-release hooks): https://github.com/ddvk/remarkable2-framebuffer
- Upgrading a modified rM2 to 3.27 (xovi, AppLoad, updater changes): https://zhengnanli.gitlab.io/blog/remarkable/
- KOReader on reMarkable (xovi/AppLoad for 3.20+, rm2fb before): https://github-wiki-see.page/m/koreader/koreader/wiki/Installation-on-ReMarkable
- reSnap: firmware 3.24 framebuffer now ABGR32: https://github.com/cloudsftp/reSnap/pull/27
- reDump: reading the framebuffer from xochitl's memory: https://github.com/Foxei/reDump
