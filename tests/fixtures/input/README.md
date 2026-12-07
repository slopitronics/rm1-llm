# Recorded input (evtest text output, gzipped)

Recorded on the rM1 (firmware 3.28) on 2026-12-06 with `evtest /dev/input/eventN`, both devices
at the same time, while the user did the steps of `specs/conversation.md` C0. Times are absolute;
both files share the clock.

- `pen_write_hover_palm.evtest.gz` (Wacom, event0): write a word (~75–84 s from the start of the
  touch file), hover ~1 cm for 7 s (~84–92 s), palm resting + write a word (~93–102 s).
- `touch_palm_drag_pinch_doubletap.evtest.gz` (cyttsp5_mt, event2): stray taps (0–20 s), palm
  contacts around both writing steps, two one-finger drags (~111–118 s), many pinches
  (~124–162 s), a double-tap (~167.3 s).

Content: two nonsense words in the user's handwriting. Nothing private.
