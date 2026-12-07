# Local Wikipedia lookups (C4)

The model may look things up in an offline Wikipedia "whenever it thinks it helps" (user,
2026-12-06), through tool calls. Wikipedia is a `kiwix-serve` on the homelab (dev machine
192.168.1.25, port 8090; setup in `tools/kiwix/`), never on the Spark (inference only) and never on
the tablet. The tablet runs the tool loop itself over plain HTTP on the LAN, so it still talks
straight to vLLM and nothing sits in between (CLAUDE.md decision 3).

## Spike (2026-12-06)

`tools/spike_tools.py` sent the four fixture pages to Super VL with the two tools, the page image,
thinking on, and streaming. vLLM (`--enable-auto-tool-choice --tool-call-parser qwen3_coder`)
streamed proper `tool_calls` deltas. Results:
- It looked something up only on `page_who` ("who?" next to a circled "Peterson's"): one search,
  then a correct answer using the result. The other three pages (code, maths, unmarked) were
  answered without lookups.
- Offering the tools doesn't by itself slow answers down. Super VL's thinking length varies a lot
  on the same page (1,100–8,600 characters, 7–47 s before the first answer token), with or
  without tools.
- Full loop from the dev machine (`rm1-llm ask` against a sample ZIM): two searches, then the
  answer at 22 s.

## Requirements

- **WIKI-1** [U] Two tools, OpenAI format: `search_wikipedia(query)` and `open_article(title)`.
  Offered (with `tool_choice: auto`) only when `[wikipedia] url` is set. Off by default.
- **WIKI-2** [M] When on, `[wikipedia] prompt` is added to the system prompt. It says when to look
  things up (facts the page doesn't give and the model isn't sure of) and when not to.
- **WIKI-3** [U][M] The tablet runs each call against kiwix-serve and sends the request again with
  the assistant's `tool_calls` and one `tool` message per call, until the model answers.
  - Search: `/search?format=xml&pageLength=5&pattern=…` (plus `books.name` if `book` is set).
    Result: numbered `Title: snippet` lines, snippets at most 300 characters.
  - Open: the path from an earlier search hit with that title, else
    `/content/<book>/<Title_with_underscores>`. `book` comes from the config or the server's
    catalog. Redirects are followed. A 404 tells the model to search first.
  - Failures (unreachable, timeout, bad answer) go back to the model as the tool's result
    ("Lookup failed: … Answer without it."). They are never a panel error.
- **WIKI-4** [M] At most `max_lookups` (default 2) calls per answer. Later calls get "No more
  lookups: answer now with what you have." A model that still won't answer after
  `max_lookups + 2` replies gets a panel error, not a hang.
- **WIKI-5** [U] An article goes to the model as plain text, at most `article_chars` (default
  4,000):
  - Only the article body (`mw-content-text`) is kept.
  - Dropped: styles, scripts, tables (infoboxes, navigation), reference marks, figures, and the
    sections from References / See also on.
  - Maths is kept as its TeX annotation.
  - At most 2 MB of HTML is read.
- **WIKI-6** [U] While lookups run and before the answer starts, the panel status shows
  `Wikipedia: <query or title>…`.
- **WIKI-7** [M] An answer that used Wikipedia says so on a last line, saved with it (C3):
  `Wikipedia: <titles of articles read>`, or, when it only searched, `Wikipedia search: "<query>"`
  (searches that found something). No line when Wikipedia wasn't used or couldn't be reached
  (user, 2026-12-06).
- **WIKI-8** [H] On the tablet, a "who?" mark next to a name answers with facts from the looked-up
  article. Nothing is looked up for an ordinary page.

## Tools

- `rm1-llm wiki search TEXT` / `rm1-llm wiki open TITLE` run one lookup and print what the model
  would read. Use it on the tablet to check it can reach kiwix-serve.
- `tools/spike_tools.py [--kiwix URL]` runs fixture pages through the tool loop from the dev
  machine.
- The mock server (`tools/mock_vllm.py`) also plays kiwix-serve. Scenarios `lookup` and
  `lookup_forever` exercise the loop.

## Not yet

- Answers that come only from a lookup aren't saved any differently, and the lookups themselves
  aren't kept.
- Searching a topic subset or another language (another `.zim`, via `book`).
