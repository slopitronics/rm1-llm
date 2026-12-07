# Conversation mode, page viewer and saved conversations

Status: design agreed 2026-12-06. **C0 and C1 built** (page view, close only via X/home, power ignored, hide/show); C2, C3 not yet.
Requirement IDs are `CV-n`. Remaining open questions are at the end.

Goal: after the first answer, the reader can (a) look at the page they were reading, including the
half hidden under the panel, and zoom into it, (b) ask follow-up questions by handwriting them,
and (c) find the conversation again the next time they're on that page.

## 1. Screen layout while the panel is up

```
+------------------------------------------+
|                                          |
|   PAGE VIEW (top half)                   |   the snapshot taken at trigger time, drawn by us:
|   drag = pan, pinch = zoom,              |   xochitl is frozen underneath, we own the pixels
|   double-tap = back to 1x                |
|                                          |
+------------------------------------------+
| Q2 · page 1/2               [✎] [v]  (X) |   status; ✎ ask; v hide panel; X close
|                                          |
|   answer text                            |
|                                          |
+ - - - - - - - - - - - - - - - - - - - - -+   writing sub-panel: only while asking,
|   ___________________________________    |   lower half of the panel
|   ___________________________________    |
|                  [Clear] [Cancel] [Send] |
+------------------------------------------+
```

- **CV-1** Close only with (X), the home button, or the 10-minute idle timeout. A tap anywhere
  else doesn't close. **Power does nothing** while the panel is up (user, 2026-12-06).
- **CV-2** [v] hides the panel, so the page view fills the whole screen (the full page at 1×).
  [^] brings the panel back.

## 2. Page view: pan and zoom

Built together with [v] (user, 2026-12-06). We already hold the whole screen in memory (taken when
the thumbs land), including the half under the panel.

- **CV-3** One-finger drag pans. Two-finger pinch zooms between 1× and 4×. Double-tap goes back to
  1×. At 1×, dragging scrolls vertically, so the half of the page under the panel can be brought
  into view.
- **CV-4** Refresh: while a finger moves, redraw at most every ~250 ms with the fast black-and-white
  waveform. When the fingers lift, one clean greyscale refresh of the page view, in *full* update mode: a partial
  one only drives changed pixels and left visible A2 ghosting ("noise") on the tablet.
- **CV-5** Zooming enlarges the snapshot (bilinear); it doesn't re-render the PDF, so it gets
  bigger, not sharper.

## 3. Follow-up questions: handwriting, no keyboard

Decided (user, 2026-12-06): no keyboard. A pen button opens a writing sub-panel; what's written
there is sent as the next message in the conversation.

- **CV-6** [✎] in the status row opens the writing sub-panel over the lower half of the answer
  panel, with faint ruled lines and [Clear] [Cancel] [Send]. The answer stays readable in the
  upper half (it pages there while writing). Pen strokes are drawn by us as you write.
- **CV-7** [Send] crops the sub-panel to a PNG and sends it as the next user message, with the
  text "My follow-up question is handwritten in this image." The answer starts with one line
  showing what the model read (`Q: …`), so a misread is obvious; then the answer.
- **CV-8** Palm rejection: while the pen is near the screen (the Wacom reports pen-in-range), touch
  is ignored, so a resting palm doesn't pan the page or press buttons.
- **CV-9** Ink latency target: a stroke appears within ~150 ms (measured in the spike). xochitl is
  faster; ours will lag a little, which should be fine for a short question.
- **CV-10** The pen never reaches xochitl's page while the panel is up (it's grabbed). Inside the
  writing sub-panel it writes the question; on the page view it **highlights** (CV-10a); anywhere
  else it's ignored.
- **CV-10a Highlight on the page view** (user's idea, 2026-12-06): after panning and zooming, mark
  something new on the page view with the pen (circle, underline), then write a question and
  [Send]. The marks are drawn in grey over the view and stored in *page* coordinates, so they move
  with pan and zoom; [Clear] removes them along with the writing. On [Send], if there are new
  marks, the request also carries an image of **the page view only**, exactly as shown: the upper
  half above the panel (1404×936), or the whole screen if the panel is hidden with [v]; never the
  panel or its text. Zoomed area plus marks,
  with the text "The first image is the part of the page I'm looking at, with new marks; the second
  is my handwritten question." Marks are never written into xochitl's document.
- **CV-10b** New marks must be told apart from ink already on the page (the earlier question's
  circle is real ink and shows in the view too). Highlights are drawn in mid-grey and thicker than
  pen ink, and the request says "my new marks are the grey ones". **To check with the live model
  before building C2:** a view with an old black circle and a new grey one: does it pick the grey
  one? If not, try a more distinct style (dashed, double line).
- Example (user, 2026-12-06): circle a barn door in a nursery-rhyme picture, ask why barn doors
  are red and X-braced; then zoom out, circle the cat in the view, ask why barns have cats. The
  second request carries the page, the view with the cat circled, the handwritten question, and
  the barn-door exchange as text.

### The conversation in memory

- **CV-11** Messages: `[system, user(page image + prompt), assistant(answer 1),
  user(question 2 …), assistant(answer 2), …]`. The model's thinking isn't sent back.
- **CV-11a Images in a long conversation:** every request carries at most three images: the
  original page, and the newest turn's page view (if it has new marks) and handwritten question.
  Earlier handwritten questions are sent as text, using the model's own `Q: …` transcription of
  them; earlier page views as a short note ("[an earlier zoomed view with marks]"). So the image
  count never grows, and length is limited only by context (32k tokens; a full page is ~2,600).
  If the text of the history would push a request past ~24k tokens, the oldest turns are dropped
  from the request (they stay saved on the tablet).
- **CV-12** Left/right buttons page through the latest answer; paging back past its first page goes
  to the previous question and answer. Status line: `Q2 · page 1/2`.
- **CV-13 Server:** `tools/spark/run-vllm-omni.sh` allows 8 images per request (was 1), done
  2026-12-06. Why there is a limit at all: vLLM reserves GPU memory at startup for the worst-case
  request, and this sets how many images that worst case holds. CV-11a needs 3; 8 leaves room. No
  cap on the number of follow-ups (the earlier proposal of 6 is dropped).

## 4. Saved conversations, per document and page

Decided (user, 2026-12-06): save each conversation, keyed by document + page, with a way to clear
a page's conversations. Saved **on the tablet**, not the Spark: a Spark store would need a second
service there, against core decision 3. Space is no problem: `/home` has 3.5 GB free, and a
conversation is ~250 KB (one page image, a few handwriting crops, the text), so that's room for
over 10,000 of them.

- **CV-14** Store: `/home/root/rm1-llm/conversations/<document-id>/page-<n>/` holding
  `conversation.json` (questions, answers, times, model) and the images (`page.png`,
  `q2.png`, …). Under `/home/root`, so it survives firmware updates. Written after each answer
  completes (a crash loses at most the answer in progress).
- **CV-15** Key: the open document's ID and page number, read from xochitl's own files
  (`*.metadata`: the most recently opened document and its `lastOpenedPage`). Read-only; we never
  write xochitl's files. **Verified 2026-12-06:** xochitl rewrites the document's `.metadata`
  (`lastOpenedPage`, 0-based) within a second of a page turn, and the open document's file is the
  most recently modified `.metadata`. (`.content` also lists page IDs, which could key notebook
  pages robustly if pages get inserted; PDFs and EPUBs use the index.) If the document can't be identified, the
  conversation works as usual but isn't saved, and the status line says `not saved`.
- **CV-16** Trigger on a page that has a saved conversation: the panel opens on it (status
  `3 earlier questions on this page`), and the new question (the fresh screen with your new marks)
  is added to it. The earlier turns go to the model as text only; their old images aren't
  re-sent, which keeps within the image limit and is faster.
- **CV-17** Clear: a [🗑] button deletes this page's conversation. It needs a second tap within
  3 s ("Tap again to delete"), so it can't happen by accident. Gone is gone; there's no undo.
- **CV-18** Private data: saved conversations contain page images. They stay on the tablet, are
  never committed, and `tools/pull-conversations.sh` (later) copies them to the dev machine for
  backup on request.
- Later: a tool to remove conversations whose document was deleted in xochitl.

## 5. Input routing

Each region has one job, which keeps the touch handling manageable:

| Where | Touch | Pen |
|---|---|---|
| Page view | drag = pan, pinch = zoom, double-tap = 1× | highlight (CV-10a) |
| Buttons ((X), [v], [✎], [🗑], Send…) | tap = press | ignored |
| Answer text | ignored | ignored |
| Writing sub-panel (only while asking) | ignored | ink (the question) |
| Anywhere, while the pen is in range | ignored (palm) | as above |

Hardware buttons: right/left = page, home = close (on release), power = nothing.

New pure modules, tested like the existing ones with recorded traces from the real tablet:

- `gesture.rs`: tap / double-tap / drag / pinch from touch contacts. It replaces `TapDetector`.
- `viewer.rs`: snapshot + zoom + offset → pixels for the page view.
- `ink.rs`: pen events → strokes → pixels; pen-to-screen mapping; pen-in-range.
- `store.rs`: find the open document and page; load, save and clear conversations.
- `llm.rs` gains a message list (multi-turn request body).

Rough size: 900–1,200 more lines plus tests.

## 6. Testing

- **[U]** Gesture recogniser against recorded traces: real pinch, pan, double-tap, and
  palm-while-writing, recorded on the tablet like the hot-corner tests were. Viewer maths (zoom
  limits, edges). Ink rendering. Multi-turn body. Store against a fake xochitl folder in a temp
  directory (copies of real `.metadata` files with names changed): picks the right document and
  page, saves, reloads, clears, and doesn't save when the document is unknown.
- **[U] app flows with FakeScreen:** close only via (X)/home; power ignored; hide/show; write →
  send → the second request carries the history and the crop; palm touches ignored; double-tap
  to clear.
- **[M]** The mock server checks multi-turn bodies (roles in order, number of images) and rejects
  more images than its limit, like vLLM.
- **[D]** e2e injects pen events into the Wacom device to write a question; checks the mock
  received it, and that a conversation file appeared and is cleared again.
- **[L]** Handwriting samples captured from the tablet → does the model read them right? Checked
  with `tools/ask.py` in the spike, before building the UI.
- **[H]** How dragging and ink feel on e-ink; palm rejection with a real hand; saved conversation
  found again after a reboot.

## C0 results (2026-12-06)

- **vLLM** restarted with `image: 8`; a two-image request works. A full 1404×1872 page costs
  ~2,600 prompt tokens.
- **Handwriting (CV-7):** three questions written on grid paper, including `∫f²dx < ∞` and a messy
  one. Transcription of question-sized crops: all right except "needs" for "needed". In a real
  follow-up (page image + first answer + handwritten crop, app system prompt + "start with `Q:`"),
  all three were read correctly and answered in **3.8–6.5 s** with thinking on. A whole page of
  handwriting took 62 s of thinking: send the writing area only, never the whole screen.
- **Document/page (CV-15):** `.metadata` is rewritten within a second of a page turn.
- **Pen (CV-8, CV-9):** `BTN_TOOL_PEN` = 1 while the pen is in range (hovering ~1 cm reported for
  the whole 7 s hold), 0 when it leaves; `BTN_TOUCH` = contact; pressure 0–4095. `ABS_DISTANCE`
  always read 0, so don't rely on it. Mapping `sx = y · 1404 / 15726`,
  `sy = (20967 − x) · 1872 / 20968` has the right orientation; exact scale to be confirmed when we
  draw ink ourselves (xochitl's 1.1× zoom on the test page shifted the comparison).
- **Palm (CV-8):** the palm lands **~0.4 s before** the pen comes in range and lifts **up to
  ~0.8 s after** it leaves, often as several short contacts with large `ABS_MT_TOUCH_MAJOR` (24–48;
  fingers are 4–14). So palm rejection must: ignore touch while the pen is in range; ignore it for
  ~1 s after; cancel (not act on) contacts that began < 0.5 s before the pen came in range; and
  treat `TOUCH_MAJOR ≥ 20` as a palm anywhere.
- **Gestures (CV-3):** drags and pinches recorded cleanly; a double-tap has ~0.13 s between the
  first lift and the second touch. Recordings: `tests/fixtures/input/`.
- **Page-view redraw (CV-4)**, `rm1-llm spike-pan` (top half, 1404×936, 8 frames of a drag),
  per frame: snapshot → grey once 108 ms; render (bilinear) 84–90 ms; copy to fb 66 ms; refresh,
  waited until done: **A2 155–208 ms**, DU 306–387 ms, GC16_FAST and GC16 622–809 ms. GL16 timed
  out (unsupported). So a drag redraws ~3×/s with A2 (~310–360 ms a frame in all), then one GC16
  (~0.6–0.8 s) when the finger lifts. (The "clean GC16 after" times of ~100 ms are an artefact:
  the pixels hadn't changed.) Render + copy (~150 ms) can shrink by writing RGB565 straight into
  the framebuffer instead of via a temporary grey buffer.

## 7. Phases

| Phase | What | Needs you for |
|---|---|---|
| C0 spikes | pen mapping + pen-in-range; pan redraw timing; ink latency; document/page detection from xochitl files; the model reading 2–3 handwriting samples | a few pen/touch recordings; vLLM restarted with the new script |
| C1 | close only via (X)/home, power ignored, [v] hide, pan/zoom | trying it |
| C2 | multi-turn + [✎] handwriting sub-panel | trying it |
| C3 | saved conversations per document/page, [🗑] clear | trying it |

Each phase is usable on its own.

## Decided (user, 2026-12-06)

- **No quick replies** for now: writing with the pen is more engaging. Revisit if the same
  question keeps being written.
- **A new trigger on a page with history continues that conversation** (CV-16); [🗑] is the way
  to start over.
