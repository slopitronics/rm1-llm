# App: CLI modes, config, lifecycle, service

## CLI modes

One binary, several modes, so each part can be run and tested alone over SSH.

| Command | Does | Spec |
|---|---|---|
| `rm1-llm` / `rm1-llm run` | Daemon: wait for trigger → capture → ask → show → dismiss | APP-1 |
| `rm1-llm capture <out.png>` | Capture screen to PNG and exit | CAP-6 |
| `rm1-llm capture --from-raw <dump> --width W --height H --stride S <out.png>` | Convert a raw fb dump (works on host) | CAP-5 |
| `rm1-llm ask <in.png>` | Send PNG, stream answer to stdout, exit (works on host) | LLM-* |
| `rm1-llm show "<text>"` / `show -` `[--seconds N]` | Draw the panel with text (stdin with `-`), restore after N s (default 10). No input handling, so it's safe over SSH. | UI-8 |
| `rm1-llm devices [--check-grab]` | Print discovered input devices; optionally check no one holds a grab | IN-2, IN-7 |

Global: `--config <path>` (default `/home/root/rm1-llm/config.toml`), `-v` for debug logs to stderr.

- **APP-1 [D]** Daemon flow: both thumbs land → screen copied (IN-5a) → hold completes → corner marks + grab buttons/pen → panel with `thinking…` → request (PNG encoded on the worker thread) → thumbs lift → grab touch → stream into panel → dismiss → restore saved regions → full refresh → release grabs → wait for next trigger. Verified on the tablet by `tests/e2e/run.py`.
- **APP-2 [D]** Exit codes: 0 ok, 1 runtime error, 2 bad config/usage.

## Config

- **APP-3 [U]** TOML, all keys optional with defaults; unknown keys are an error (catches typos). Example:
  See `config.example.toml` (kept in sync by test `app5_example_config_parses`). Sections: top level (endpoint, model, api_key, prompts, max_tokens, temperature), `[timeouts]`, `[request.extra]`, `[ui]`, `[input]`, `[captures]`.
- **APP-4 [U]** Missing config file → run with defaults but show `no config: set endpoint` in the panel on trigger. Invalid config → exit 2 with the line number in the message.
- **APP-5 [U]** A config file is shipped as `config.example.toml`; the real `config.toml` (with the Spark IP) is not committed.

## Errors

- **APP-6 [M][D]** Every failure (unreachable, timeout, HTTP error, bad stream, capture failure) ends in a one-line message in the panel that the user can dismiss. The daemon never exits on a request error.
- **APP-7 [D]** If the daemon panics, systemd restarts it, and grabs are released (kernel releases `EVIOCGRAB` when the fd closes).

## Service and install

- **APP-8 [D]** `rm1-llm.service` (source in `/home/root/rm1-llm/`), `After=xochitl.service`, `Restart=on-failure`, `RestartSec=2`, logs to journal.
- **APP-9 [D]** `/home/root/rm1-llm/install.sh` is idempotent: copies the unit into `/etc/systemd/system/` (a symlink into `/home` dangles at boot, before `/home` is mounted), `daemon-reload`, enable, start. Re-running it after a firmware update restores the service.
- **APP-10 [H]** After a reboot the service is running and the trigger works; SSH still works.
- **APP-11 [U][D]** Memory (2026-12-06: the tablet ran out with xochitl at 360 MB of 477 MB after hours of opening books; rm1-llm was at 6 MB). The daemon keeps one full-screen copy per trigger (the snapshot taken when the thumbs land is also what's restored on close), so a trigger peaks at ~20 MB (e2e reports `VmHWM`; was 32 MB). If `MemAvailable` is under 40 MB at trigger time, the panel says `Low memory (N MB free): restart the reader app` and sends nothing. Rust frees memory as soon as it's unused: idle, the daemon is back to ~6 MB. When xochitl itself fills memory ("Memory full, not loading" in its log, "unable to view page" on screen), `systemctl restart xochitl` or a reboot frees it.
