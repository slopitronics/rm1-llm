# Input: devices, trigger, grab, dismiss

## Device facts (*expected*, verify in Phase 0)

| Role | Expected device name | Measured node / name |
|---|---|---|
| Pen | `Wacom I2C Digitizer` | `event0`; X 0–20967, Y 0–15725 (landscape axes, needs rotating), pressure 0–4095 |
| Touch | `cyttsp5_mt` | `event2`; multitouch, X 0–767, Y 0–1023 (low-res, mapping to screen still to measure) |
| Buttons | `gpio-keys` | `event1`; `KEY_HOME` 102, `KEY_LEFT` 105, `KEY_RIGHT` 106, `KEY_POWER` 116, `KEY_WAKEUP` 143 |

Measured 2026-12-06, fw 3.28.0.172. Node numbers are for reference only; the code still finds devices by name (IN-1).

## Button experiment (2026-12-06, fw 3.28)

Button events (`evtest`) and screen changes (framebuffer checksum every ~0.1 s) recorded together, on a book page.

| Action | Key down → screen change | Key held | xochitl did |
|---|---|---|---|
| tap left | +0.54 s | 0.39 s | previous page |
| tap right | +0.44 s (before key-up) | 0.78 s | next page |
| tap home | +0.67 s | 0.46 s | home screen |
| hold left | +0.61 s | 3.4 s | previous page; nothing more while held |
| hold right | +0.51 s | 4.6 s | next page; nothing more while held |
| hold home | +0.51 s | 4.4 s | home screen; nothing more while held |
| left + right (30 ms apart) | +0.59 s, back at +0.86 s | 4.4 s | next page then previous page; ends on the same page |

Findings:
- xochitl acts on **key-down** for left, right and home, about 0.45–0.6 s later. Long-press of a single button is therefore not usable as a trigger.
- Left + right together ends on the original page after two flips (~1.5 s).
- There's a window of at least ~0.4 s between key-down and xochitl's redraw.

## Two-thumb hot-corner experiment (2026-12-06, fw 3.28)

User's proposal: thumbs on the top-left and bottom-right 200×200 px corners at the same time, held, as the trigger. Touch events (`cyttsp5_mt`, MT protocol B) recorded together with full-screen checksums.

| Action | Touch (raw) | Screen |
|---|---|---|
| both thumbs held 5.6 s | (661,941) + (82,50) | no change |
| both thumbs, quick 0.18 s (twice, once staggered) | same corners | no change |
| both thumbs held 5.2 s, wiggling ~20 touch units (~35 px) | same corners | no change (no zoom) |
| top-left alone, holds of 1.7 s and 4 s | ~(655,965) | no change |
| top-left alone, quick tap at ~200×110 px from the corner | (671,974) | no change |
| top-left alone, quick tap within ~80 px of the corner | (729,986), (755,979) | **toolbar toggled** (on release) |

Findings:
- Two thumbs held in opposite corners: xochitl does nothing, even with slight movement.
- **Touch → screen mapping: both axes reversed.** `screen_x = (767 − tx) · 1404/768`, `screen_y = (1023 − ty) · 1872/1024` (~1.83 px per touch unit).
- xochitl's toolbar toggle is in the far top-left corner (~80 px) and acts on a quick tap's release; holds don't trigger it.
- Undo on a quick two-finger tap: not observed, but **inconclusive** (undo history was probably empty after leaving and reopening the document). Retested below.

### Follow-up (same day)

- **Undo:** 8 quick two-thumb taps (0.04–0.49 s), each pair right after a fresh pen stroke: no screen change, strokes kept. No undo gesture to worry about.
- **Toolbar open:** two-thumb holds of 2.7, 3.3 and 4.7 s with the toolbar open: no reaction.
- **Where thumbs actually land** (screen px): top-left x 199–313, y 66–260; bottom-right 140–235 px from the right edge, 55–130 px from the bottom. A 200×200 box misses about half; 300×300 still misses one (x = 313), so the default is **340×340** (~38 mm), which covers all of them.

## Discovery

- **IN-1 [U]** Devices are found by parsing `/proc/bus/input/devices` (name → `eventN` handler) or by `EVIOCGNAME` on each `/dev/input/event*`. Matching is by name substring from config, with the defaults above. Parser is tested on a captured copy of the tablet's `/proc/bus/input/devices`.
- **IN-2 [D]** `rm1-llm devices` prints role → node → name for pen, touch and buttons, and exits non-zero if buttons or touch are missing.

## Trigger

- **IN-3 [U]** The trigger detector is a pure state machine fed `(time, event)` and returns actions; time is injected, not read from the clock. Tested with scripted event sequences.
- **IN-4 [U]** Touch coordinates are mapped to screen coordinates with the measured mapping (both axes reversed): `sx = (x_max − tx) · width / (x_max + 1)`, `sy = (y_max − ty) · height / (y_max + 1)`, with `x_max`/`y_max` read from the device's ABS ranges, not hard-coded. MT protocol B (slots + tracking IDs) is tracked per slot.
- **IN-5 [U]** **Trigger (decided 2026-12-06): two-thumb hot corners.** One contact in the top-left box and one in the bottom-right box (default 340 × 340 px each, `input.corner_px`), landing in either order and any time apart, both held for `input.hold_s` (default 3 s) counted from when the second lands. (Until 2026-12-07 the second had to land within 500 ms of the first; the user found thumbs placed a second apart did nothing.) Each contact may drift up to 60 px from where it landed; leaving its box, lifting, or a third contact resets. The pen is ignored. Why: xochitl acts on key-down for every hardware button (see the button experiment), while two thumbs resting in opposite corners do nothing in xochitl — no zoom, no undo, no toolbar toggle.
- **IN-5a [U]** When both contacts are down (start of the hold), copy the raw framebuffer into memory. If the hold completes, that copy is what's captured, so anything xochitl draws during the hold can't affect it. If the hold is abandoned, drop it.
- **IN-5b [D]** When the trigger fires, draw a small feedback mark at once (e.g. a filled square in each corner) so the user knows they can let go; the panel with `thinking…` follows. The mark outside the panel is erased (page pixels written back) as soon as every finger has lifted.
- **IN-5c [U]** Palm guard (replaces the 500 ms landing window): while the pen is near and in use (it sent an event in the last 2 s) or left less than 1 s ago, no hold starts, a hold in progress is cancelled, and every contact down then must lift before it can start one. So a palm resting in a corner while writing never triggers. A pen lying still in range sends nothing, so it doesn't block the trigger.
- **IN-6 [U]** While a request is in flight or the panel is up, further triggers are ignored.

## Grab and dismiss

- **IN-7 [D]** When the trigger fires, `EVIOCGRAB` buttons and pen (`grab_pen = true` default). Touch is grabbed only once every finger has lifted, so xochitl sees the thumbs go up and isn't left with stuck contacts. Grabs are released on dismiss, on error-dismiss, and on exit (SIGTERM/SIGINT dismiss first; on a crash the kernel releases them). `rm1-llm devices --check-grab` verifies nothing is left grabbed.
- **IN-8 [U]** While the panel is up: right button → next page, left button → previous page (on key-down); home → dismiss (on key-up, so xochitl sees neither half); power → nothing; a tap on the close button → dismiss. Taps elsewhere, drags and pinches go to the page view (`conversation.md` CV-1..3); the trigger thumbs lifting are ignored. Dismiss cancels an in-flight request (`LLM-14`).
- **IN-9 [U]** Auto-dismiss after `panel_timeout` (default 10 min) of no input, so the grab never sticks.
- **IN-10 [H]** Triggering never causes xochitl to turn the page, change tool, toggle the toolbar, zoom, undo, or draw a stray mark.

- **IN-11 [U][H]** Keep xochitl awake while the panel is in use (user, 2026-12-09). With pen,
  touch and buttons grabbed, xochitl sees no input and sleeps after its `IdleSuspendDelay`
  (5 min by default) under a reader who is busy with the panel. Once a minute, while the reader
  used the panel in the last 4 minutes or an answer is still coming, the app lets go of the pen
  for a moment and writes "pen in range, pen out of range" (`BTN_TOOL_PEN` 1 then 0, no position)
  to the pen device, then grabs it again; the pen reader skips those events (300 ms). Never while
  the pen is near. A reader who leaves the panel alone for 5 minutes still sees the tablet sleep,
  as it would on a book page.
  Measured 2026-12-09: with this nudge every 60 s the tablet stayed awake 10 min against a 5 min
  delay; a lone `ABS_DISTANCE` change didn't reset xochitl's timer (it slept 21 s after one).
