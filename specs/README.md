# specs/

Plan and specifications for rm1-llm. `CLAUDE.md` holds the core decisions; these files turn them into testable requirements.

| File | Contents |
|---|---|
| [plan.md](plan.md) | Phases, prerequisites, status |
| [capture.md](capture.md) | Framebuffer → 4-bit grey PNG (`CAP-*`) |
| [llm-client.md](llm-client.md) | Request building, SSE streaming, timeouts (`LLM-*`) |
| [ui.md](ui.md) | Answer panel, word wrap, paging, refresh (`UI-*`) |
| [input.md](input.md) | Device discovery, trigger, grab, dismiss (`IN-*`) |
| [app.md](app.md) | CLI modes, config, lifecycle, errors, service (`APP-*`) |
| [testing.md](testing.md) | Test levels, mock vLLM, e2e harness, manual checklist |
| [conversation.md](conversation.md) | Page viewer (pan/zoom), handwritten follow-up questions, saved conversations (`CV-*`) |
| [wikipedia.md](wikipedia.md) | C4: the model looks things up in a local Wikipedia via tool calls (`WIKI-*`) |
| [drawings.md](drawings.md) | C7: SVG drawings in answers, and the maximised panel (`DRAW-*`) |
| [rm2.md](rm2.md) | C10: running on a reMarkable 2: differences, options, test plan (not started) |
| [web.md](web.md) | C5: web pages rendered in a gVisor sandbox on the homelab, read as pictures (`WEB-*`) |
| [wifi.md](wifi.md) | Wi-Fi switched on for a request and off when quiet (`NET-*`) |
| [claude.md](claude.md) | C11: Ask Claude: a second model through a shim on the homelab (`CL-*`) |
| [mac.md](mac.md) | C12: a classic Mac (Infinite Mac in a sandboxed browser on the homelab, or a Mac Plus emulated on the tablet) on the e-ink, pen as mouse, touch keys (`MAC-*`) |

## Conventions

- Every requirement has an ID (`CAP-3`). Tests name the IDs they cover, e.g. `#[test] fn cap3_stride_crop()` or a `covers: CAP-3` line in the test's doc comment.
- Each requirement is tagged with the lowest test level that can verify it:
  - **[U]** unit test on the dev host
  - **[M]** integration test on the dev host against the mock vLLM server
  - **[D]** automated on the tablet (e2e harness)
  - **[L]** automated on tablet + live vLLM on the Spark
  - **[H]** manual (human looks or presses)
- Values marked *expected* are from documentation or memory, not yet measured on this tablet. Replace them with measured values once checked, and note the date.
- When a spec changes, update the spec and its tests in the same commit.
