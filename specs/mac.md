# A classic Mac (C12)

A game and toy for the tablet: a 1988 Macintosh (System 6, from Infinite Mac) on the e-ink
screen, with the pen as its mouse and touch keys as its keyboard. Asked for by the user,
2026-12-10, after an earlier hack of theirs (`~/review-old-hacks/pi/pythoneink`) that mirrored
Infinite Mac's canvas onto a Waveshare IT8951 e-paper panel from a Raspberry Pi, 1 bit a pixel,
every 300 ms, over a WebSocket.

Decided by the user, 2026-12-10:
- **Infinite Mac in a headless Chromium for now**, in its **own** service and container,
  separate from the web renderer (C5), "so code paths do not intermingle". A native emulator
  (Basilisk II / Mini vMac) may replace it later behind the same protocol.
- The Mac in the top half, the keys in the bottom half.
- The pen is the mouse (hovering moves the pointer); ← and → are arrow keys, home is ↓; touch
  keys for the rest, ↑ included.
- Real-time games (Prince of Persia) are the stretch goal: "keep hopes high, either way 3 fps
  will be cool".
- Later the same day: **a Mac Plus on the tablet too** (Mini vMac), "in addition, as the
  Infinite Mac over the network is on its own so great"; modular, reusable, reliable, the
  emulator isolated behind the same frames ("optimise later"). The user brings their own Mac
  Plus ROM.
- Then: a big software library stays on the NAS and is read over HTTP ("fits with kiwix, the
  LLM, the internet proxy"), rather than copied to the tablet (which can't mount NFS, SMB or
  FUSE: its kernel has none).

## Parts

| Where | What |
|---|---|
| `tools/mac/mac.py` | The service: Infinite Mac in Playwright's Chromium; reads the emulator's canvas, keeps recent frames, answers `/frame` with what changed; `/input` for pointer, button and keys. Port 8093. |
| `tools/mac/Dockerfile`, `rm1-mac.service`, `firewall.sh`, `install-host.sh` | Its own image, gVisor container, Docker network (`rm1mac`, 172.30.93.0/24) and firewall chain, and a volume for the browser profile (`rm1-mac-profile`). `sudo tools/mac/install-host.sh` (needs Docker and gVisor from `tools/web/install-host.sh`). |
| `tools/mac/fake_mac.py` | The same protocol with a bouncing square, standard library only: for trying the tablet side without the emulator. |
| `tools/minivmac/` | MAC-12..15: the Mac Plus on the tablet. `OSGLURM1.c`, our windowless platform glue for Mini vMac 36.04 (GPL-2, so a separate program, never linked into the app); `build.sh host\|tablet` fetches the pinned source (sha256 checked), configures a Mac Plus without sound and builds `target/minivmac/{host,tablet}/rm1-minivmac` (the tablet's with zig, armv7, glibc 2.39); `test_rom.py`, a 128 KB "ROM" of our own (a few 68000 instructions) for tests without Apple's; `test_minivmac.py`. |
| `tools/macdisk/` | MAC-16: `macdisk.py`, the library disks, read-only over HTTP (stdlib; user unit `rm1-macdisk.service`, port 8094, folder `/mnt/model-cache/remarkable/mac/disks`); `test_macdisk.py`. |
| `src/mac/` | The tablet side: `proto.rs` (wire format, client), `screen.rs` (the 1-bit copy, scaling), `layout.rs` (where things go, the two key boards), `mod.rs` (`Session`, the whole mode as a pure state machine). |
| `src/app.rs`, `src/panel.rs`, `src/main.rs` | The Mac button, handing input and frames to `Session` and carrying out what it returns; the frame and input threads. |

## Protocol

Plain HTTP GET on the LAN, like the other services.

- `/frame?v=SEQ&wait=MS`: answered once the screen (or the service's state) differs from what
  the tablet has (`SEQ`, from the last answer; 0 = nothing), or after `MS`. One line of JSON
  `{"seq", "state", "msg", "w", "h", "x", "y", "rw", "rh"}`, a newline, then the bits of the
  `rw × rh` rectangle at (x, y) of the `w × h` Mac screen, row by row, rows padded to whole
  bytes, most significant bit first, 1 = black. `rw = 0`: no pixels (a state change, or nothing
  new). `state`: `starting` (`msg` is what the page says, e.g. `Loading data files… (3/4)`),
  `running`, `error`. If `SEQ` is too old for the service to diff against, the whole screen
  comes.
- `/input?e=EVENTS`: comma-separated `m:X:Y` (pointer to Mac pixel X, Y), `d` / `u` (button),
  `k:NAME:1` / `k:NAME:0` (a DOM key name such as `ArrowLeft`, `KeyQ`, `Shift`, `Meta`),
  `t:NAME:1` / `t:NAME:0` (MAC-19: type that key, with Shift or not, after the typed keys
  before it). At most 200 events a request.

The local emulator speaks the same over pipes (MAC-12): its stdout is a stream of `/frame`
answers back to back (at most one every 33 ms, changes merged, `x` a multiple of 8); its stdin
takes `EVENTS` lines (at most 200 events a line), and also `f`: send the whole screen next
(MAC-20).

## Requirements

- **MAC-1 [U]** With a Mac to run (`[mac] url` set, or the local emulator there, MAC-12), a
  finished answer shows a Mac button (a smiling computer
  in thin pixel art, whole screen pixels a dot, so its face stays open at button size (user,
  2026-12-10: the stroked version was too black); drawn for this app, not Apple's Happy Mac
  bitmap). Pressing it gives the whole screen to the
  Mac, painted with a full refresh: the Mac framed in the top half, a bar (status, Turn (a phone
  with a turning arrow), the zoom (`2×`), the other Mac's button (MAC-12), Clean, Keys/Pad, ✕) and the keys below (MAC-17 for landscape). ✕ lets go of every key and the button, and brings back the
  answer and page view as they were, redrawn cleanly. Dismissing (idle timeout, shutdown) while
  the Mac is up lets go of everything too. The service keeps the Mac running between visits
  (a game stays where it was) and closes it after 30 min without requests.
- **MAC-2 [U]** The Mac is drawn scaled by a whole number, so its dither patterns stay crisp:
  2× by default (a 512 × 342 Mac Plus is 1024 × 684, centred in the top half). Before the first
  frame the layout assumes 512 × 342; a frame of another size lays everything out again. MAC-18
  for 3× and 4×.
- **MAC-3 [U]/[H]** Frames come one long poll after another (`/frame` held 8 s at most). The tablet
  keeps its own 1-bit copy of the Mac screen and applies each rectangle as it arrives, so none is
  lost however slowly the e-ink keeps up. A failed request shows in the bar and is retried every
  2 s with `v=0` (the threads in `main.rs`: [H]).
- **MAC-4 [U]** What changed is painted with the fast black-and-white waveform (A2), at most every
  `[mac] fast_every_ms` (default 120: an A2 update of half the screen takes 155–208 ms, measured
  2026-12-06), changes in between merged into one rectangle. Once the Mac has been still for
  `[mac] clean_after_ms` (3000), one clean (GC16) refresh of the Mac clears A2's ghosts. Clean in
  the bar repaints the whole screen with a full refresh. The bar's text is repainted only when it
  changes.
- **MAC-5 [U]** The pen is the mouse: hovering over the Mac moves the pointer (at most one move
  every `[mac] move_every_ms`, 40; the last position is sent on a tick if held back), touching
  down is the button (the pointer goes there first), lifting releases it; dragging off the Mac
  keeps the button down at the nearest edge. A finger on the Mac is the mouse too (one at a time;
  the pen's hover doesn't move it meanwhile). Queued input goes out in order, pointer moves merged.
- **MAC-6 [U]** The hardware buttons are arrow keys while held: ← `ArrowLeft`, → `ArrowRight`,
  home `ArrowDown`; power does nothing. (So home doesn't close the Mac: ✕ does.)
- **MAC-7 [U]** The keys, under the bar, in two boards switched by Keys/Pad:
  - **Pad**: a 3 × 3 grid of arrows (↑ ↓ ← → and the diagonals, which hold two arrows), and
    Shift, Space, Return, Esc, Cmd, Option, Ctrl, Tab. Every key is held while touched: several
    fingers chord (Shift with an arrow), and a finger sliding from key to key moves the press.
  - **Keyboard**: digits, letters, `- ; , . /`, Del, Ret, Space, Esc, Tab, and Shift, Cmd,
    Option, Ctrl as sticky modifiers: tapped, they wait for the next key (`Next key with Cmd` in
    the bar), go down before it and up after it; tapped again, dropped.

  Every key is at least 90 px (about 1 cm) each way. Modifiers go down before other keys and up
  after them. CV-8 still holds: while the pen is near (and 1 s after), new touches are the hand
  holding it and are ignored, as are palm-sized contacts; the pen's tip presses keys and bar
  buttons like a finger. Bar buttons act when lifted over them.
- **MAC-8 [H]/[U]** Wi-Fi on demand (NET-1): opening the network Mac switches Wi-Fi on if needed
  (`Turning on Wi-Fi…` in the bar); it stays on while the Mac is up and goes off 2 min after it
  closes (if the app switched it on). The main loop ticks every 20 ms while the Mac is up (100 ms
  otherwise; [U]), so held-back paints and pointer moves go out promptly.
- **MAC-9 [H]** The service's browser can only show the configured site (other top-level
  navigations are refused) and its container can reach the public internet only: not the LAN,
  not the host (its own firewall chain `RM1MAC`, checked by `install-host.sh`). It runs under
  gVisor, read-only, without capabilities, 2 GB and 2 CPUs at most, with an init as its first process (`--init`) to reap the browser's exited helpers (zombies piled up under `mac.py`, 2026-12-11). The tablet can't make it open
  anything else: the URL is the service's, not the tablet's.
- **MAC-10 [U]/[H]** Rates are logged: the service logs screen reads and changes per second every
  10 s; the tablet logs frames received and paints per second every 10 s while the Mac is up.
  `rm1-llm mac [--local] [SECONDS] [OUT.png]` takes frames as the tablet does (from the service,
  or with `--local` the emulator) and prints each one's size and time (and saves the screen).

- **MAC-11 [U]** Every key press reaches the emulator held for at least 120 ms
  (`mac.py --min-hold-ms`), however short the tap on the tablet or however Wi-Fi bunched the
  down and up: games read the keyboard once a tick (Prince of Persia ~12 a second) and missed
  quick taps, so jumps failed (user, 2026-12-10, on its first screen). The next event for the
  same key waits 30 ms after a release, so a double tap stays two presses; other keys are not
  held up (a running jump: ↑ held back, → at once). The mouse button is not delayed (Mac
  double-clicks need short clicks). `tools/mac/keytime.py`, tested by
  `python3 -m unittest tools/mac/test_keytime.py`.

- **MAC-17 [U]** Turn on the bar turns the Mac's screen a quarter left: the tablet is held
  sideways, its buttons on the right (they stay ← → home, as pressed). In landscape the Mac
  fills the left of the screen at the top (1536 × 1026 at 3×), the whole keyboard under it, and a
  column on the right with the bar buttons (✕ top right; no Keys/Pad), the status (smaller), the
  pad's eight keys and the arrows (user, 2026-12-11: the status's line went to the keyboard). The
  keyboard is staggered like a typewriter's (1, q, a indented ½ and ¾ key, Shift at the left of
  z), its keys smaller than MAC-7's (~122 × 55 px, like a Kindle DX's), its bottom row (Cmd,
  Option, Ctrl, Space, Esc, Tab) 1½ times as tall; it adds `=` and `'`. Every key
  is held as in MAC-7. Turn again goes back to portrait. Turning lets go of every key and the
  button and repaints the whole screen with a full refresh. Pen and touches map to the turned
  view; the code for each way up is its own (`layout.rs` portrait, `landscape.rs`), drawn upright
  and turned by `rotate.rs`.
- **MAC-18 [U]** The zoom button cycles 2× → 3× → 4× → 2×, its label bigger as the zoom is (user, 2026-12-11: "why not 4x
  … keep the top menu always visible on top left, and compromise/truncate on the bottom"). A Mac
  that doesn't fit whole is shown through a window that starts at its top-left (the menu bar
  shows); where it fits along an axis it is centred. The window follows the pen: when the
  hovering or dragging pen comes within 10% of an edge with more Mac beyond, the window moves to
  centre it there (clamped to the Mac), and that area is repainted fast. The way up and the zoom
  are kept for the next time the Mac opens (and across a switch between the two Macs); `[mac] landscape` and
  `[mac] zoom` are the first visit's.

- **MAC-19 [U]/[H]** Write instead of type (user, 2026-12-11): ✎ on the bar (inverted while on)
  turns the keys' place (portrait: the keys under the bar; landscape: the keyboard, the column's
  keys stay) into a writing area, with Clear at the left, a note, and Del, Space, Return (keys,
  held as usual) and Type at the right. The pen writes there (fingers don't; it doesn't move the
  Mac's pointer), painted fast at most every 50 ms. Type sends the writing (black on white, a
  margin round it) to the Spark to be read (`READ_MAC_PROMPT`: the text exactly as written,
  capitals, punctuation and line breaks kept; no thinking; up to 512 tokens), wipes it and shows
  `Reading your writing…`; the text then goes to the Mac as typed keys (`t:`, `typing.rs`: a US
  keyboard, Shift for capitals and symbols, Return for line breaks, curly quotes and dashes as
  plain ones; characters no key types are left out and named) and the note says
  `Typed: …`. A `?` reply: `Couldn't read that: write again`; a failure: its message. The area
  stays for the next line; ✎ again brings the keys back. Typed keys go one after another,
  quickly, on both Macs: the emulator holds each 2 ticks with 1 between ([H], `TypeDoDue`), the
  service 50 ms with 30 between (`KeyTimer.type`), not MAC-11's game-proof 120 ms.

### The Mac Plus on the tablet

- **MAC-12 [U]/[H]** Where the Mac runs: `Local` (Mini vMac as `[mac] emulator`, default
  `/home/root/rm1-llm/rm1-minivmac`, a child process of the app) and `Network` (`[mac] url`).
  Each has its own button after an answer (user, 2026-12-11): the Mac for the tablet's, the
  same Mac with ∞ on its screen for the network's, Infinite Mac (user, 2026-12-11; both pixel
  art, one dot size); the status
  row's buttons close up when there are many, so they never reach [?]. When both are there, the
  bar also has the other's button (the same icons): it lets go of every key and the
  button, stops this Mac and opens that one, painted afresh ([U]). The app starts the emulator with `--dir [mac] dir --speed [mac] speed`
  (0 = a real Mac Plus, the default; 1 = 2×, …; 6 = all out) and gives it the same input as the
  service; closing the Mac closes the emulator's stdin and it turns off, writing its disks as
  it goes (killed if it hasn't stopped 3 s later). Its stderr goes to the app's log. It needs
  neither Wi-Fi nor the homelab. If it stops on its own, the bar says so (`The Mac Plus
  stopped`). [H]: `test_minivmac.py` (frames stream, ≤ ~30 a second, `x` on a byte; the mouse
  lands where sent; end of input stops it; bad input is logged and skipped).
- **MAC-13 [H]** Without a usable ROM the emulator sends one `error` frame saying what's wrong
  (`No ROM: put a Mac Plus ROM in the Mac folder as vMac.ROM`, too short, or not a Mac Plus ROM
  Mini vMac knows: checksum 4D1EEEE1, 4D1EEAE1 or 4D1F8172) and exits; the bar shows it. No ROM
  comes with this repository or the tablet: Apple's ROM is the user's own to provide.
- **MAC-14 [H]** Disks are the files `disk1.dsk`, `disk2.dsk`, … in `[mac] dir` (default
  `/home/root/rm1-llm/mac`, beside `vMac.ROM`), inserted at start in order up to the first one
  missing; read-only if the file is. A Mac asking for a new disk gets a file in that folder.
- **MAC-16 [H]** Library disks: with `[mac] disks_url` (e.g. `http://192.168.1.25:8094`), the
  app brings Wi-Fi up (NET-1, held while the Mac Plus runs) and starts the emulator with
  `--disks-url`; it lists the server's `*.dsk` (whole 512-byte blocks, by name) and inserts them
  after the local disks, locked, up to 16 drives in all. Reads go over one kept-alive HTTP
  connection in 64 KB pieces through a 4 MB cache; a failed request is retried once on a new
  connection (5 s timeouts), then is a disk error on the Mac. Without the server (or Wi-Fi) the
  Mac starts with its local disks only (logged). The service (`tools/macdisk/macdisk.py`)
  answers `GET /disks` (`SIZE NAME` lines), `GET /read?d=NAME&o=OFFSET&n=LEN` (exactly LEN ≤
  1 MiB bytes, else 400/404/416) and `/health`; it serves only plain `*.dsk` files directly in
  its folder (no paths, no symlinks out), never writes, and refuses to start unless the NAS is
  mounted. Writable work (saves, game progress) goes on the local `disk1.dsk`. Tested by
  `test_macdisk.py`: listing and ranges, nothing outside the folder, nothing but GET; the
  emulator lists the library after its local disks and runs without the server; and, with the
  user's ROM present, boots the Finder from a library disk with no local disk.
- **MAC-20 [U]/[H]** The Mac Plus is kept between visits (user, 2026-12-11), as Infinite Mac
  keeps its own on the service: when ✕, dismissing, or switching to the network's Mac ends a
  visit, the emulator is frozen (SIGSTOP: no CPU; its memory, ~15 MB, kept) and lets go of
  Wi-Fi; the next visit thaws it (Wi-Fi first, for the library disks), asks for the whole screen
  (`f`) and it carries on where it was: an open document stays open. The time it was frozen is
  skipped, not caught up (the glue's "emulation interrupted" rule); the Mac's clock is set from
  the tablet's. It survives the tablet's sleep, not a restart of the app (a deploy, a reboot):
  then the next visit boots afresh, and only what was saved to its disks is kept. Mini vMac has
  no save states; a true one (memory, 68000 and chip state to a file) would be our own work.
  If it has stopped (an error, no ROM), the next visit starts a new one.
- **MAC-15 [H]** Key presses are held at least 7 Mac ticks (~117 ms, `--min-hold-ticks`), with 2
  ticks between a release and the same key's next event: MAC-11's rule, kept by the emulator in
  its own time. On the tablet the emulator at 1× takes ~10% of the CPU, ~27 frames a second
  (test ROM, 2026-12-10).

## Open

- **Prince of Persia** runs (user, 2026-12-10: "jaw dropped perfect"). Measured on the tablet:
  up to 24 frames/s in, 7.8 paints/s with `fast_every_ms` 120 (the cap was the setting); the
  tablet now has 70 (`[mac]` in its config) to see what the e-ink manages. Quick jumps failed
  until MAC-11. If timing is still too tight: slow the emulator down, or run it only while a key
  is held.
- **The canvas.** Infinite Mac draws with a 2-D context (`how` = `2d` in the service's log,
  2026-12-10): read directly, 13–20 ms a read under gVisor, 20–35 reads a second.
- **Speed.** The service reads the screen every 25 ms while watched; under gVisor that may be
  slower. Fine-tune `--poll-ms`, `fast_every_ms` and the A2/DU choice on the tablet.
- **Bigger Macs** (640 × 480 and up) are cropped at 2× and need the window to follow the pen
  (MAC-18); a 1× or non-integer scale may be better for them.
- **Sound** is not passed on.
- **TODO: speed while running** (user, 2026-12-11: "hold, add it to todo"). A bar button for
  the Mac Plus cycling 1× → 2× → 4×: an `s:N` input token sets Mini vMac's `SpeedValue` at once,
  no reboot; `[mac] speed` becomes the starting speed. Today the tablet runs at 2× (`speed = 1`,
  System 7 felt slow), which also speeds games up.
- **The Mac Plus** boots the user's ROM (Mac Plus v3, 4D1F8172) and a 400K system floppy to the
  Finder on the tablet in ~10 s, ~13% CPU at 1× while idle (2026-12-10). The first tablet build
  crashed in early boot: a 32-bit-only fault, clang dropping a pointer-overflow check in the
  68000 core; fixed with `-fno-strict-overflow` (see `build.sh`). A library disk from the NAS
  mounts beside it on the tablet (2026-12-10). Still to check by hand: the
  pointer follows the pen, keys type, a busy game's CPU.
