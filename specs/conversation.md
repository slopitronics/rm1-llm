# Conversation mode, page viewer and saved conversations

Status: design agreed 2026-12-06. **C0–C3 built** (page view, close only via X/home, power ignored, hide/show; handwritten follow-ups with highlights, multi-turn requests, palm rejection; saved conversations per document page with a bin). C2 informally reviewed by the user ("looking great"); C3 waits for their trial.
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
  bigger, not sharper. At 1× the view is the page itself, to within one 4-bit grey level:
  xochitl's greys aren't exact RGB565 greys (e.g. R18 G33 B16), so the view's grey uses the
  capture's luma weights, not green alone, which had put some pixels a level off (e2e on a page
  with grey shading, 2026-12-06).

## 3. Follow-up questions: handwriting, no keyboard

Decided (user, 2026-12-06): no keyboard. A pen button opens a writing sub-panel; what's written
there is sent as the next message in the conversation.

- **CV-6** [✎] in the status row opens the writing sub-panel over the lower half of the answer
  panel, with dotted lines and [Clear] [Cancel] [Send]. [✎] appears once the answer is complete.
  The answer stays readable in the upper half (it pages there while writing). Pen strokes are
  drawn by us as you write: black, 4 px, refreshed with the fast black-and-white waveform at most
  every 40 ms. The dotted lines are pure black dots so that waveform keeps them. Closing the
  sub-panel redraws the panel with a full refresh (clears the fast frames' ghosts).
  **The pen presses buttons too** (down and up on the same button): touch is off while the pen is
  near (CV-8), so with the pen in hand, [Send] is tapped with the pen. [Clear] wipes the writing
  and the new marks; [Cancel] also closes the sub-panel; neither sends anything.
- **CV-7** [Send] crops the writing (its bounding box plus 24 px, black on white) to a PNG and
  sends it as the next user message, with the text "My follow-up question is handwritten in this
  image." The system prompt gets `follow_up_prompt` (config; default in `src/config.rs`, as
  tested for CV-10b) added from the first follow-up on. The answer starts with one line showing
  what the model read (`Q: …`), so a misread is obvious; then the answer.
- **CV-8** Palm rejection: while the pen is near the screen (the Wacom reports pen-in-range), touch
  is ignored, so a resting palm doesn't pan the page or press buttons. Built from the C0 data:
  when the pen comes in range, whatever touches the screen is cancelled (a drag the palm started
  stops; it's not acted on); touch stays ignored until 1 s after the pen leaves; contacts that
  landed meanwhile stay ignored until they lift; a contact with `ABS_MT_TOUCH_MAJOR` ≥ 20 is a
  palm at any time.
- **CV-9** Ink latency target: a stroke appears within ~150 ms (measured in the spike). xochitl is
  faster; ours will lag a little, which should be fine for a short question.
- **CV-10** The pen never reaches xochitl's page while the panel is up (it's grabbed). Inside the
  writing sub-panel it writes the question; on the page view it **highlights** (CV-10a); anywhere
  else it's ignored.
- **CV-10a Highlight on the page view** (user's idea, 2026-12-06): after panning and zooming, mark
  something new on the page view with the pen (circle, underline), then write a question and
  [Send]. The marks are drawn in grey (128, 7 px) over the view and stored in *page* coordinates,
  so they move with pan and zoom; [Clear] removes them along with the writing. While drawn they
  show black and white (fast refresh); on lift, a clean full refresh of the stroke's box shows
  the grey. Marking opens the writing sub-panel if it isn't open. Marks with no writing are sent
  too ("Explain what I marked."). Once sent, marks are drawn black (earlier ink) in later views. On [Send], if there are new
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
  **Checked 2026-12-06 on Super VL:** `page_who` (black circle around "Peterson's") as the first
  turn; follow-up with the top-half view plus a new grey (128) 7 px ellipse around "p_i executes
  AFTER_YOU ← i" and a question image "why is this set to i ?". 3/3 named the grey-marked text in
  the `Q:` line and answered about it; the black circle never confused it. 14–47 s, ~5,000 prompt
  tokens. Grey is enough; no special style needed. The follow-up system-prompt addition used:
  "A follow-up may come with an image of the part of the page they are looking at (possibly
  zoomed in), where their NEW marks are drawn in grey; black ink on that image is from earlier. It
  always comes with an image of their handwritten question. Start your answer with one line
  'Q: <their question as you read it, naming what the grey mark covers>', then answer."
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
  them: `[My handwritten follow-up question, with new marks on a view of the page. You read it
  as: …]`. So the image count never grows, and length is limited only by context (64k tokens on
  Super VL; a full page is ~2,600). The page is the same bytes every time (the trigger-time
  snapshot), so vLLM's prefix cache can reuse it.
  **Not built yet:** dropping the oldest turns when the history nears the context limit (only
  matters after dozens of follow-ups).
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
  `conversation.json` (questions, answers, times, model) and the images: `q<n>-page.png` for
  each visit's page, `q<n>-view.png` and `q<n>-question.png` for follow-ups (n = question number).
  Under `/home/root`, so it survives firmware updates. Written after each complete answer, off the
  UI thread, the JSON replaced atomically (a crash loses at most the answer in progress). Answers
  that ended in an error aren't saved. `n` in `page-<n>` is 1-based (xochitl's is 0-based).
  Config `[conversations] dir` (empty turns saving off) and `xochitl_dir`.
- **CV-15** Key: the open document's ID and page number, read from xochitl's own files
  (`*.metadata`: the document with the latest `lastOpened` among the 20 newest files, and its
  `lastOpenedPage`; newest-file alone can be wrong when cloud sync rewrites other documents'
  metadata; scanning all ~2,500 files took 220 ms on the tablet, the newest 20 take 20 ms). Read-only; we never
  write xochitl's files. **Verified 2026-12-06:** xochitl rewrites the document's `.metadata`
  (`lastOpenedPage`, 0-based) within a second of a page turn, and the open document's file is the
  most recently modified `.metadata`. (`.content` also lists page IDs, which could key notebook
  pages robustly if pages get inserted; PDFs and EPUBs use the index.) If the document can't be identified, the
  conversation works as usual but isn't saved, and the status line says `not saved`.
  - **Bug found 2026-12-07:** opening a document does *not* rewrite its `.metadata`; closing does.
    So after closing document A and opening B without turning a page, A's file is the newest, and
    the app keyed B's questions to A. Seen on the tablet: 8 questions on "Concurrent Programming"
    p.49 were saved as page 1 of a paper closed just before. After a close and reopen, B's file was
    written and the app correctly saw p.49, with nothing saved there: "the conversation went away".
    The saved data was moved to the right page by hand; backups are in
    `/home/root/rm1-llm/conversations-backup-2026-12-07/`.
  - **Fix (CV-15b, built 2026-12-07; `rm1-llm page` shows what the app sees):**
    - Which document is open: xochitl's journal (`journalctl -b -u xochitl -o cat`, 0.1 s on the
      tablet). It is the last `EntityOpen::open: EntityId{X}` not followed by
      `worker on X now exiting`; if it was followed by one, no document is open.
    - The page: X's `lastOpenedPage`. xochitl opens a document on that page and rewrites it on page
      turns (to re-check on the device, with injected turns).
    - Cross-check: the first `loaded pageId` after the open is the page it opened on (its index in
      X's `.content` `cPages.pages`).
    - Page loads alone can't track turns: each turn logs the page that became a neighbour, nothing
      at the first or last page, and nothing for pages already loaded.
    - Fall back to the `.metadata` method if the journal can't be read.
  - **Device check (2026-12-07):** in an 8-page notebook (older `.content` format, a `pages`
    list), injected right/left button turns rewrote `.metadata` (`lastOpenedPage`) within 3 s
    each time, and `rm1-llm page` followed: 1 → 2 → 3 → 4 → 3. Opening that notebook logged no
    `loaded pageId` line (xochitl logs some pages only), so the first page came from
    `lastOpenedPage`, written when it was last closed: the page it reopens on.
- **CV-16** Trigger on a page that has a saved conversation: the new question (the fresh screen
  with your new marks) is added to it, status `Q3 · 2 earlier · thinking…`; ← pages back through
  the earlier answers. The earlier turns go to the model as text only (a first question as "You
  read my marks as: <its Marked: line>", follow-ups as their `Q:` reading); their old images
  aren't re-sent, which keeps within the image limit and is faster. The first prompt gets a note
  that we talked about this page before and to focus on new marks or writing.
- **CV-17** Clear: a [🗑] button (shown when the page has a saved conversation) deletes it. It
  needs a second tap within 3 s ("Tap the bin again to delete"), so it can't happen by accident.
  Gone is gone; there's no undo. The earlier visits' questions disappear at once; this visit's
  stay on screen and are saved afresh if the conversation goes on.
- **CV-18** Private data: saved conversations contain page images. They stay on the tablet, are
  never committed, and `tools/pull-conversations.sh` (later) copies them to the dev machine for
  backup on request.
- **CV-19** Open, don't ask, when nothing changed (user, 2026-12-07). Triggering on a page that
  has a saved conversation first compares the fresh screen with the newest saved `q<n>-page.png`:
  - **Unchanged** (the usual redraw noise only; `capture::page_changed`: fewer than 4 cells of
    8×8 px with 6+ pixels at least 4 grey levels apart): nothing is sent. The panel opens on the
    last saved answer, status `Q<n> · saved`; ← → page through the saved answers (→ stops at the
    last). Buttons: ✎ (a follow-up), ↻ (ask about the page again, as a first question with the
    usual "we talked about this page before" note) and 🗑.
  - The first follow-up of such a visit sends the page too: the earlier turns as text (CV-16),
    then one user message with "This is the page we talked about (that conversation is above), as
    it is now.", the page image, the follow-up text and its handwriting. Later follow-ups of the
    visit keep that message.
  - xochitl's "Page 14 of 87" label (bottom centre, shown for a while after opening a document
    or turning a page) is ignored: the bottom 84 px within 200 px of the middle. Found 2026-12-07:
    after a fresh document load the label was on one copy and not the other, so the page was
    asked about again. A mark only inside that small area isn't seen as a change (use ↻).
  - **Changed** (new marks), or no saved page image to compare with: asked at once, as in CV-16.
  - 🗑 in a reviewing visit with nothing of this visit left asks about the page afresh.
  - Calibration (real saved pages, 2026-12-07): unchanged pairs were identical or had ~80
    isolated differing pixels (0 dense cells); a tick gives 7 dense cells, an underline 13, a
    circle 27, a dot 2 (a lone dot doesn't count as a change).
- **CV-20** See the question (C8, user 2026-12-07). A [?] button at the left of the status line,
  before `Q<n> · …` (user, 2026-12-07), shown when the answer on screen
  has saved question images (not while writing), replaces the page view in the top half with the
  question as it was sent; the answer stays in the panel, status `Q<n> · your question`:
  - a first question: the page as sent, with your marks, fitted to the view;
  - a follow-up: the marked view (if any) above, the handwriting below it (full size, at most
    40 % of the height; alone, it's centred); each in a thin grey frame.
  - ← → keep showing the question of whichever answer is shown; an answer without images (none
    saved) shows the page again.
  - [?] again, a tap or the pen on the picture (which doesn't mark), ✎, a new question or 🗑
    bring the page view back.
  - Images come from memory for a question not yet saved, else from the page's folder.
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

## C2 results (2026-12-06)

- Built: `ink.rs` (pen tracker, mapping, strokes), palm rejection in `app.rs`, the [✎]
  sub-panel, highlights, multi-turn `llm::Request`, `follow_up_prompt`, a pen reader thread.
- [U] app flows with fakes: write and send (and a third question carrying the second as text),
  highlight sent grey then shown black, marks follow pan, palm ignored while the pen is near
  and after, a big contact is a palm, the pen arriving cancels a palm's drag, paging back to the
  previous exchange, Clear/Cancel, the pen pressing Close. Pen tracker on the real recording.
- [M] the mock checks roles alternate, every image is a 4-bit grey PNG and the count is ≤ 8
  (like vLLM); a three-turn request is accepted, nine images are rejected.
- [D] e2e touch flows 28/28 after C2. The pen flow (`run.py --pen`: highlight, write, Send
  with the pen, check the mock got page + view + question) injects pen events only after
  checking our daemon holds the pen grab, so no stroke can reach xochitl's page. Not run yet:
  waiting for the user's OK, since the tablet shows one of their own documents.

## C3 results (2026-12-06)

- `store.rs`: find the open page, load, save, clear; tested on copies of real `.metadata` files
  (a sync-rewritten file, folders, deleted documents and odd names don't fool it; image names
  can't leave the page folder). App flows with fakes: saved after each answer with each image
  once, a new trigger continues (requests and paging), another page starts fresh, the bin's two
  taps, an unknown page says `not saved`, errors aren't saved.
- [D] e2e 29/29; the e2e saves into its own test folder (never the real one) and checks a
  conversation appeared for the open page.

## 7. Phases

| Phase | What | Needs you for |
|---|---|---|
| C0 spikes | pen mapping + pen-in-range; pan redraw timing; ink latency; document/page detection from xochitl files; the model reading 2–3 handwriting samples | a few pen/touch recordings; vLLM restarted with the new script |
| C1 | close only via (X)/home, power ignored, [v] hide, pan/zoom | trying it |
| C2 | multi-turn + [✎] handwriting sub-panel (**built**) | trying it |
| C3 | saved conversations per document/page, [🗑] clear (**built**) | trying it |

Each phase is usable on its own.

## Decided (user, 2026-12-06)

- **No quick replies** for now: writing with the pen is more engaging. Revisit if the same
  question keeps being written.
- **A new trigger on a page with history continues that conversation** (CV-16); [🗑] is the way
  to start over.
