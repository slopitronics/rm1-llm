# UI: answer panel

## Layout

- **UI-1 [U]** Panel covers the bottom half of the screen (`y` from `height/2` to `height`), full width, with a 2 px black border and a margin (default 40 px) inside it. Panel geometry is computed from screen size, not hard-coded.
- **UI-2 [U]** Status line at the top of the panel: `thinking…` before the first answer token, nothing while streaming, error text on error, `page n/m` when there's more than one page.

## Text

- **UI-3 [U]** Word wrap is greedy, by measured text width, with a width function passed in (tests use a fixed-width stub). Paragraph breaks (`\n`) are kept. A word wider than the line is hard-broken.
- **UI-4 [U]** Basic markdown cleanup so model output reads well as plain text: strip `**`/`__` emphasis markers, backticks and leading `#`, turn `- `/`* ` list markers into `• `. No other markdown rendering in v1.
- **UI-5 [U]** Text that doesn't fit is split into pages of `lines_per_page` lines; the status shows `page n/m`. Right/left move a page, snapping to page boundaries (see `IN-8`).
- **UI-15 [U]** No jumping while streaming: the panel stays at the start of the answer. Once the first page is full, the text auto-scrolls up `scroll_lines` lines (default 3) at a time, at reading pace (`auto_scroll_wpm`, default 220): it first waits as long as the first page takes to read, then as long as each step's new lines take (at least 1.5 s). A right/left press stops auto-scroll for good. `auto_scroll_wpm = 0` turns it off. (User's request, 2026-12-06: avoid the sudden switch to the next page.)

## Refresh

- **UI-6 [U]** Partial refreshes are throttled: at most one per `refresh_interval_ms` (default 300), and only the changed region (the lines that changed) is refreshed. A final refresh always happens when the stream ends.
- **UI-7 [D]** Panel draws use partial refresh (fast waveform); dismiss uses one full refresh (GC16-type) of the whole screen.
- **UI-12 [U][D]** xochitl doesn't know we drew over its pixels and won't redraw them. Before drawing the panel, save the panel region of the framebuffer (the capture already holds the whole screen); on dismiss, write it back, then do the full refresh. After dismiss the fb is pixel-identical to before the trigger.
- **UI-8 [D]** After `rm1-llm show "<text>"`, a framebuffer capture shows a white panel with a black border in the bottom half and dark pixels (text) inside it; the top half is unchanged.

## Look and feel

- **UI-9 [H]** Text is readable at arm's length; font size feels right (default 48 px: 32 was too small, 64 too big, per the manual checks on 2026-12-06; configurable).
- **UI-10 [H]** No bad ghosting while streaming; screen is clean after dismiss.
- **UI-11 [H]** Streaming doesn't flash the whole screen.
- **UI-14 [U]** Characters the main font lacks are drawn with a fallback font (default: Noto Sans Math, shipped in `deploy/fonts/`, copied by `deploy.sh`), so maths symbols such as ∫ ∞ ≤ don't show as boxes. A missing fallback file is a warning, not an error.
- **UI-19 [U]** While waiting for the answer to start (thinking, or a `Wikipedia: …` lookup), one more dot is added to the status every 5 s, up to 24, so a long think visibly isn't stuck (user's request, 2026-12-06).
- **UI-13 [U]** A close button (circled X) is drawn at the panel's top right, so it's obvious how to close it. Since C1 (2026-12-06) only it, the home button or the idle timeout close the panel (`conversation.md` CV-1); a [v] hide button sits to its left (CV-2). Status-bar buttons: ? (show the question asked, CV-20) at the left before the status text; at the right, from the right edge: Close, Hide, maximise/restore (`drawings.md` DRAW-10), ✎ (follow-up), ↻ (ask about the page again, only in a visit that opened on saved answers, CV-19), 🗑 (CV-17).
