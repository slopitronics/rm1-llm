# Ask Claude (C11)

A second model for the same page: a switch sends the questions to Claude instead of the model on
the Spark. Asked for by the user, 2026-12-09.

Decided by the user, 2026-12-09:
- **An exception to "local inference only"** (CLAUDE.md core decision 2): page captures and
  handwriting sent with the Claude button go to Anthropic, through the user's own Claude account.
  Nothing else leaves the LAN. The same shim could later front another cloud model.
- The shim runs on the dev box (192.168.1.25), never on the Spark or the tablet.
- Each question runs a fresh headless `claude -p`; it doesn't come back to the building session.
- No answer in time → an error on the tablet, and the request file is removed (nothing queues up
  for nobody).
- Answered questions and replies stay in the mailbox for good: no clean-up (user: "this is a
  goldmine for me, it is my NAS").

## Parts

| Where | What |
|---|---|
| `tools/claude/shim.py` | The shim: an OpenAI-compatible streaming `/v1/chat/completions` on port 8092. Writes the request to the mailbox, runs `claude -p`, streams the answer back. Python standard library only. |
| `tools/claude/rm1-claude.service` | A systemd user service (like kiwix-serve). |
| `/mnt/model-cache/claude/` | The mailbox (NFS share on the NAS). |
| `src/llm.rs`, `src/config.rs` | `[claude]` config; a request marked for Claude goes to its endpoint. |
| `src/app.rs`, `src/panel.rs` | The Claude switch (a four-point sparkle, not Anthropic's logo). |

## Requirements

- **CL-1 [U]** With `[claude] url` set, a finished answer shows a sparkle switch beside ✎
  (user, 2026-12-09: a toggle, not a second writing button). Off (an outline sparkle): questions
  go to the Spark, as before. On (a white sparkle in a black disc): ✎ follow-ups and ↻ go to
  `[claude] url` with model `[claude] model`, and the writing area says
  `Claude: write your question`. The request is exactly what the Spark would get (the page's
  earlier turns, the view with any highlight, the handwriting; the tablet's system and follow-up
  prompts as-is). The switch is shown in the writing area too, and is off again at the next
  trigger (each visit starts local). The first answer of a trigger always comes from the Spark.
- **CL-2 [U]** A Claude request has no Wikipedia tools (the shim doesn't run a tool loop) and no
  `[request.extra]` (vLLM-only options). The body's `user` field carries the page key
  (`<document id>/<page>`), so the mailbox can tell which page a question belongs to.
- **CL-3 [U]** The answer is saved in the page's conversation like any other, with the model
  `claude`, and is shown, paged and continued in the same way. With the switch off, ✎ follow-ups go to
  the Spark again, with the Claude answer in the history.
- **CL-4 [M]** The shim writes `EPOCH.json` (the messages with images replaced by file names, the
  page key, the time) and each image as `EPOCH-N.png` in the mailbox, then runs `claude -p`
  with the Read tool only: it looks at the PNGs and answers. No shell, no edits, no web; its
  working folder is the mailbox. Text in the page or the handwriting is a question to answer,
  never an instruction to act on.
- **CL-5 [M]** While Claude works, the shim streams an SSE comment (`: waiting`) every 5 s; the
  tablet's stream parser ignores comments, so its no-data timeouts don't fire. The answer is
  streamed as OpenAI chunks when it's ready, then `[DONE]`. It's written to
  `reply-EPOCH.json` (the text, the model, how long it took).
- **CL-6 [M]** No answer within `--timeout` (default 300 s; the tablet waits `[claude] timeout_s`,
  default 330 s): the `claude` process is stopped, `EPOCH.json` and its PNGs are removed, and the
  tablet shows `Claude didn't answer in time`. A failing `claude` (not signed in, no network):
  its first error line, and the request files are removed too.
- **CL-7 [M]** One question at a time; a second waits for the first (the shim is for one reader).
- **CL-9 [M][U]** Every Claude answer starts with `From Claude: ` (user, 2026-12-09), put there by
  the shim (not left to the prompt), on the same line as the answer's first line
  (`From Claude: Q: …`). The tablet skips it where it reads that line (the `Q:`/`Marked:` line).
  It stays in the saved answer and in the history sent later, so the Spark's model sees which
  answers were Claude's.
- **CL-8 [U]** Wi-Fi on demand (NET-1..4) covers Claude requests: the radio is switched on for
  the shim's address.

## Answer format

The tablet's prompts ask for plain text, Unicode maths and no LaTeX, and allow one SVG drawing in
follow-ups (DRAW-2): the panel renders Claude's drawings as it does the Spark model's.

## Tools

- `curl` the shim with a saved request (`tools/claude/README.md`).
- `journalctl --user -u rm1-claude` on the dev box: one line per question with its time.
