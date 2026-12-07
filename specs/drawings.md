# Drawings in answers (C7)

The model may add one drawing to an answer: a diagram, a graph, a timeline, a figure. Models only
write text, so it writes SVG and the tablet renders it. Asked for by the user (2026-12-06), together
with a way to give the panel the whole screen (2026-12-07).

## Requirements

- **DRAW-1 [U]** `[drawing] enabled` (default on) adds `DEFAULT_DRAWING_PROMPT` to the system prompt
  of follow-ups, and raises their token cap to `[drawing] max_tokens` (default 8192) if that's
  higher than `max_tokens`. (`ask`, once added to the first question, is no longer sent.)
- **DRAW-12 [U]** Text first (user, 2026-12-09): a first question (a new page, or ↻) has no
  drawing prompt, the normal token cap, and `FIRST_TEXT_ONLY_PROMPT` in the system prompt: text
  only, a short `A → B → C` line if a structure helps. In follow-ups the model draws only when the
  question asks for a picture (diagram, graph, sketch, "draw", "show me"). Before this it drew for
  most pages with a figure, which made first answers slow.
- **DRAW-2 [U]** The prompt asks for at most one `<svg>…</svg>`, only when the reader asks for a
  picture, after the `Q:` line and before the text: viewBox 0 0 1300 800, black and greys,
  lines ≥ 3, text ≥ 30, arrowheads as SVG markers, graphs from computed points.
- **DRAW-3 [U]** `drawing::split` takes the SVG (and a markdown fence around it) out of the
  answer. Until `</svg>` arrives the text shows `[drawing…]` where it will be.
- **DRAW-4 [U]** As soon as an answer being streamed contains `<svg`, the panel is maximised (the
  whole screen), once per answer: if the reader restores it, it stays restored.
- **DRAW-5 [U]** Maximised, the drawing is rendered (resvg, the tablet's Noto Sans for all text,
  the maths font for ∫ ∞ ≤ …) across the text width, 45 % of the screen high, under the status
  line; the text pages below it. Not maximised, the text starts with
  `[A drawing: maximise the panel to see it.]`.
- **DRAW-6 [U]** Saved answers keep their SVG, so ← → and saved conversations show the drawing
  again (rendered when shown, cached for the last one).
- **DRAW-7 [U]** Earlier answers go back to the model with the SVG replaced by
  `[I drew a diagram here.]` (shorter; the model doesn't need it).
- **DRAW-8 [U]** An SVG that doesn't parse leaves a blank area and logs the error; the text is
  still shown.
- **DRAW-9 [D]** `rm1-llm svg IN.svg OUT.png [W H]` renders as the panel does and prints the time.

## Maximise (all answers)

- **DRAW-10 [U]** A maximise button (four corners pointing out) on the status line makes the panel
  cover the whole screen; the same button (corners pointing in) restores it, and the page view is
  drawn again in the top half. Maximised, there is no page view: touches above the text do
  nothing.
- **DRAW-11 [U]** ✎ restores first (the writing area and highlighting need the page view); hide
  restores first; dismiss always leaves the panel at its normal size for the next trigger.

## Measurements (2026-12-07)

- Rendering on the tablet: 1324 × 800 in 0.22–0.24 s. The binary grows from 1.2 to 3.1 MB.
- Super VL on the four fixture pages, with the app's prompts: drawings on the semaphore page (a
  flow of tasks → Semaphore(10) slots → API → gather, with arrowheads), the square-integrable page
  (a curve over [a, b]) and the unmarked page (a weak function plot, labels swapped); none for
  "who is Peterson?".
  - With only the system prompt (no `ask`): 1 drawing in 4.
  - At max_tokens 4096 the semaphore page ran out of tokens every time (thinking + SVG); at 8192
    it took 5,400–6,400 tokens and 100–125 s.
- Not done yet: prompt tuning for better graphs; rendering the drawing while the text streams
  (today: once `</svg>` has arrived).
