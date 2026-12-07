# LLM client: request + streaming

Talks to any OpenAI-compatible `/v1/chat/completions` endpoint. Default target: vLLM on the Spark.

## Request

- **LLM-1 [U]** Body:
  ```json
  {
    "model": "<config.model>",
    "stream": true,
    "max_tokens": <config.max_tokens>,
    "temperature": <config.temperature>,
    "messages": [
      {"role": "system", "content": "<config.system_prompt>"},
      {"role": "user", "content": [
        {"type": "text", "text": "<config.user_prompt>"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,<...>"}}
      ]}
    ]
  }
  ```
  Optional fields left unset in config are omitted from the body, not sent as `null`.
- **LLM-1a [U]** `[request.extra]` in config is merged into the top level of the body as-is (e.g. `chat_template_kwargs = { enable_thinking = false }` for Nemotron). This keeps server-specific switches out of the code.
- **LLM-1b [U][M]** Follow-ups (`specs/conversation.md` CV-11): the same body with more turns:
  `system` (+ `follow_up_prompt`), `user` [text, page], `assistant` (answer, text only),
  earlier follow-ups as `user` text, … and last the new `user` turn [text, page view?,
  handwritten question?]. Every image is a 4-bit grey PNG; at most three per request.
- **LLM-1c [M]** Lookups (`specs/wikipedia.md`, C4): with `[wikipedia] url` set, the body also
  has `tools` and `tool_choice: auto`. A reply that ends in tool calls is answered by sending the
  request again, adding the assistant's `tool_calls` and a `tool` message for each.
- **LLM-2 [U]** URL is `<config.endpoint>` + `/chat/completions`, with no double slash if the endpoint ends in `/`.
- **LLM-3 [U]** If `config.api_key` is set, send `Authorization: Bearer <key>`; otherwise send no auth header.
- **LLM-4 [M]** The mock server receives a request whose image decodes to a 4-bit grey PNG of the expected size and whose prompts match config.

## Streaming (SSE)

- **LLM-5 [U]** Parser is fed arbitrary byte chunks (a line may be split across chunks, including inside a UTF-8 character) and yields events. Handles `\n` and `\r\n`, ignores comment lines (`:`) and blank keep-alives.
- **LLM-6 [U]** For each `data: {json}` line, emit `choices[0].delta.content` as text when present and non-empty. `data: [DONE]` ends the stream.
- **LLM-7 [U]** `delta.reasoning_content` (vLLM reasoning parser) is not shown as answer text. It emits a `Thinking` event so the UI can keep showing "thinking…".
- **LLM-8 [U]** A chunk with `finish_reason: "length"` emits a `Truncated` event (UI appends "…").
- **LLM-9 [U]** Malformed JSON in a `data:` line is a stream error, not a panic.
- **LLM-10 [M]** A non-2xx response produces an error event carrying the status code and the first ~200 bytes of the body (vLLM puts the reason there, e.g. context too long).

## Timeouts and cancellation

- **LLM-11 [M]** Connect timeout (default 3 s) → "Can't reach model server" error.
- **LLM-12 [M]** No first byte of the response within `first_token_timeout` (default 60 s) → timeout error.
- **LLM-13 [M]** Stream stalls (no bytes for `stall_timeout`, default 30 s) → error, keeping the text received so far.
- **LLM-13a [M]** With lookups offered, the stall timeout is `[wikipedia] stall_s` (default 120 s). vLLM's tool-call parser can hold back text it might parse as a call. On 2026-12-06 it held a follow-up's whole reply for 30+ s while the Spark kept generating (vLLM log: one request, ~50 tokens/s), and the tablet gave up with "Model server stopped responding".
- **LLM-13b [U][M]** A tool call that arrives as text in the Qwen3-coder format (`<tool_call>`/`<function=…>`) is never shown. It is run as a lookup if it can be read; otherwise the panel says the lookup couldn't be read.
- **LLM-13c** Each reply logs one line: how it ended, `finish_reason`, chunk count, time, longest pause, tool calls, held markup. Used to diagnose the next stall.
- **LLM-17** `max_tokens` (default 4096; was 2048) covers thinking and answer together. Super VL's thinking alone reached ~2,000 tokens on a fixture page, leaving an empty answer cut off with "…". It is the ceiling, not a target: normal answers stop much earlier. It also caps a runaway reply: at ~50 tokens/s, 4096 is ~80 s of the Spark (which runs one request at a time).
- **LLM-14 [M]** The request runs on its own thread; the caller can cancel it (user dismisses) and the thread stops within 1 s of the next read returning, without blocking the UI. Connection is dropped.

## Live quality

- **LLM-15 [L]** For each fixture page in `tests/fixtures/pages/`, the live model's answer contains at least one expected keyword. Report time to first token and total time. A fixture may also list `expect_none` words that must not appear.
- **LLM-16 [L]** System prompt (default in `src/config.rs`): handwriting is the reader's question about what it marks ("who?" by a circled name → who is this person?), answered from the model's own knowledge, not only the page; a mark alone → explain it; nothing → explain the page; ignore xochitl's UI. The answer starts with `Marked: "…". Asked: …` so the reader can see how their marks were read. Plain text, Unicode maths. History (2026-12-06): v1 assumed there was always a mark (explained the UI button on unmarked pages); v2 explained the mark but treated handwriting as nearby text (`page_who`: answered about the diagram); v3 is current. Known limit on Nemotron 3 Nano Omni: it gets the question right but sometimes the facts wrong (`page_who`: Gary 4/6) and often misnames the circled words; on Nemotron 3.5 Super VL (now the default, 2026-12-06) the same page was read right 3/3 (circle, question and facts) in 9.6 s median.
- **LLM-17 [L]** Model comparison (`tools/eval_pages.py --runs 3`, 2026-12-06), pass / median total time:

  | page | Omni (30B-A3B) | Super VL (120B-A12B) |
  |---|---|---|
  | page_circle | 3/3, 7.8 s | 3/3, 24.4 s |
  | page_math_circle | 3/3, 7.8 s | 3/3, 11.9 s |
  | page_plain | 3/3, 7.2 s | 3/3, 16.4 s |
  | page_who | 2/3, 25.0 s (circle misread 2/3) | 3/3, 9.6 s (circle read right 3/3) |

  Super VL: better reading of marks and better facts, 2–3× slower on easy pages. Chosen for "careful beats fast"; Omni stays a `run-vllm-omni.sh` + `model = "nemotron-omni"` away.
