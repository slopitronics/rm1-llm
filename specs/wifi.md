# Wi-Fi on demand

The reader keeps the tablet's Wi-Fi off to save battery (user, 2026-12-09). The app switches it on
when it needs the network and off again when it's done.

Wi-Fi is switched with NetworkManager (`nmcli radio wifi on|off`). Checked on the tablet
(firmware 3.29.1, 2026-12-09): xochitl's Wi-Fi switch in Settings follows the change both ways.
While Wi-Fi is off, SSH works over USB only (10.11.99.1).

## Requirements

- **NET-1 [U][D]** A request (a question, a Wikipedia lookup or reading, a web page) that finds the
  radio off switches it on. `[wifi] on_demand = false` turns this off.
- **NET-2 [D]** After switching it on, the request waits until the server it needs (vLLM, kiwix,
  the web renderer) takes a connection, at most `[wifi] wait_s` (30 s; the first trial took 14.5 s, 2026-12-09); the panel says
  `Turning on Wi-Fi…` meanwhile. If it can't be reached in time: `Wi-Fi: couldn't reach HOST in
  30 s` in the panel.
- **NET-3 [U]** With nothing in flight for `[wifi] off_after_s` (120 s), the radio is switched off
  again. Any request restarts the time; a request never has the radio switched off under it. The
  panel can stay open: the next request switches it on again.
- **NET-4 [U]** Only Wi-Fi that the app switched on is switched off. If the reader had it on, it
  stays on.

## Tests

- `wifi.rs`: the policy (on, quiet time, overlapping jobs, the reader's own Wi-Fi).
- Manual checklist 51–52.
