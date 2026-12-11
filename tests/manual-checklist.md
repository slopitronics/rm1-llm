# Manual checklist ([H] in specs)

Things the automated tests can't see. Run after any change to drawing, input or the service.
Record the date, firmware and result.

Run 1: 2026-12-06, firmware 3.28, by the user. Run 2 (same day, after C1): 1–9 pass.

| # | Check | Spec | Result |
|---|---|---|---|
| 1 | Hold both thumbs in the corners for 3 s on a book page with a pen circle. Black squares appear quickly; `thinking…` follows. | IN-5, IN-5b | pass |
| 2 | While holding, nothing happens in xochitl: no page turn, zoom, toolbar or undo. | IN-10 | pass |
| 3 | Lifting the thumbs doesn't close the panel. | IN-8 | pass |
| 4 | Answer text is readable at arm's length; font size feels right. | UI-9 | pass at 48 px (run 2) |
| 5 | Streaming doesn't flash the whole screen; ghosting is acceptable. | UI-10, UI-11 | pass |
| 6 | A long answer pages with the right/left buttons; status shows `page n/m`. | UI-5, IN-8 | pass (run 2) |
| 7 | The ⊗ button closes the panel; the page underneath looks exactly as before (no leftovers). | UI-12 | pass (then: tap anywhere) |
| 8 | After closing: pen writes, touch scrolls/turns, buttons turn pages as normal. | IN-7 | pass (run 2) |
| 9 | Pen strokes while the panel is up don't appear on the page afterwards. | IN-7 | pass (run 2) |
| 10 | With the Spark off: the panel shows `Can't reach model server` and closes on tap. | APP-6 | |
| 11 | Reboot: service starts by itself; trigger works; SSH still works. | APP-10 | |
| 12 | After a firmware update: `sh /home/root/rm1-llm/install.sh` brings it back. | APP-9 | |
| 13 | Tablet asleep and woken: trigger still works (Wi-Fi reconnects). | — | |
| 14 | Taps on the answer or the page don't close the panel; power does nothing; ⊗ and home do. | CV-1 | |
| 15 | Drag in the top half scrolls the page (including the half under the panel); it looks rough while moving and sharp after lifting. | CV-3, CV-4 | |
| 16 | Pinch zooms in and out smoothly enough; double-tap goes back to normal. | CV-3 | |
| 17 | [v] hides the panel (whole page visible), [^] brings it back with the answer intact. | CV-2 | |
| 18 | A long answer stays at its start while streaming, then scrolls up a few lines at a time at a comfortable reading pace; right/left stop it and page. | UI-15 | |
| 19 | Pen alignment: in the writing area, ink appears right under the pen tip, at the edges too. | CV-9 | |
| 20 | Writing feels responsive enough (ink follows within ~150 ms); the dotted lines stay. | CV-6, CV-9 | |
| 21 | Resting the hand while writing never pans the page or presses a button. | CV-8 | |
| 22 | ✎ → write a question → Send (with the pen): a `Q: …` line shows what was read, then the answer. Status reads `Q2`. | CV-6, CV-7 | |
| 23 | Zoom into something, circle it with the pen (grey after lifting), write a question, Send: the answer is about the circled thing. | CV-10a | |
| 24 | Left on the first page of an answer shows the previous question's answer; right at its end comes back. | CV-12 | |
| 25 | Clear wipes the writing and new marks; Cancel closes the writing area; nothing is sent. | CV-6 | |
| 26 | Ask on a page, close (⊗), leave the document, come back, trigger again: status `Q… · N earlier`, ← shows the earlier answers, and the new answer knows the earlier conversation. | CV-16 | |
| 27 | Another page of the same book starts a fresh conversation (no bin, no earlier answers). | CV-14 | |
| 28 | Bin: one tap only asks "Tap the bin again"; two taps delete; triggering on that page again starts fresh. | CV-17 | |
| 29 | After a reboot, the saved conversation is still there. | CV-14 | |
| 30 | Circle a person's name in a book and write "who?": the status shows `Wikipedia: …` for a moment, the answer has facts about them, and it ends with a `Wikipedia: <article>` line. | WIKI-6..8 | |
| 31 | An ordinary page with nothing unusual marked: no `Wikipedia:` status or line (no lookup). | WIKI-2, WIKI-8 | |
| 32 | Stop kiwix-serve (`systemctl --user stop kiwix-serve` on 192.168.1.25) and ask "who?" again: still an answer, no error, no `Wikipedia:` line. Start it again. | WIKI-3 | |
| 33 | Ask on a page, close, trigger again without touching the page: no "thinking", the last answer shows at once (`Q… · saved`); ← → page through; ✎ follow-up is answered about the page. | CV-19 | |
| 34 | On that page, tap ↻: the page is asked about again. Add a new circle, close, trigger: still opens on the saved answers (`saved`); ✎ asks, and the answer sees the new circle. | CV-19 | |
| 35 | On a page with several saved questions: ? shows the question (the marked page for the first, your handwriting for follow-ups) in the top half, `your question` in the status; ← → follow along; ? again or a tap on the picture shows the page. | CV-20 | |
| 36 | Put one thumb in a corner, wait a second or two, then the other: the trigger fires 3 s after the second lands (either order). | IN-5 | |
| 37 | Write on the page with the pen, palm resting in the bottom-right corner, and touch the top-left corner: no trigger. | IN-5c | |
| 38 | Circle a diagram-worthy passage (an algorithm, a process, a formula with an area): after thinking, the panel takes the whole screen, `[drawing…]` shows, then the drawing above the text. | DRAW-4, DRAW-5 | |
| 39 | Restore (corners in): the page view comes back in the top half; the text starts with `[A drawing: …]`. Maximise again: the drawing is back. ← to an earlier answer and → back. | DRAW-6, DRAW-10 | |
| 40 | On an ordinary answer, maximise: more lines per page; ✎ restores and opens the writing area; close and trigger again: normal size. | DRAW-10, DRAW-11 | |
| 41 | After an answer, tap W, write "Einstein", Send: `reading your writing…`, then the panel maximises with a list; Albert Einstein is first. | WIKI-10, WIKI-11 | |
| 42 | Tap a result: the article opens with underlined headings and its pictures inline, captions grey; formulas readable (try "Pythagorean theorem"). → ← page. | WIKI-12, WIKI-13 | |
| 43 | Back: to the list; Back again: to the answer, at its earlier size. Scribble something unreadable after W: the `Couldn't read that` message. | WIKI-10, WIKI-13 | |
| 44 | After an answer, tap 🌐: the panel fills the screen at once with the writing area. Write `rust-lang.org`, Send: `reading your writing…`, then the Rust home page, sharp, with `· 1 ›` in the status. | WEB-1..4 | |
| 45 | → and ←: the next screen comes quickly (it was rendered while you read); no line is cut in half; the site's top bar shows on the first screen only. | WEB-4, WEB-5 | |
| 46 | Tap a link (finger or pen): the linked page opens. Back: the page before. Back until the answer comes back, at its earlier size. | WEB-6, WEB-8 | |
| 47 | Open a page with a search box (e.g. `en.wikipedia.org`), tap the box: the writing area opens (`write what to type`); write a word, Send: it's typed and searched. | WEB-7 | |
| 48 | Write search words instead of an address after 🌐: the status says it isn't a web address and points to W; nothing is searched. | WEB-2 | |
| 49 | Tap 🌐: `Opened before:` lists addresses opened earlier (most used first). Tap one: it opens without writing. Open a new address, close, tap 🌐 again: it's in the list. | WEB-12 | |
| 50 | First trigger on a page with a diagram: the answer is text only (no `[drawing…]`), faster. ✎ "draw it": a drawing comes. | DRAW-12 | |
| 51 | Wi-Fi off in Settings, trigger: `Turning on Wi-Fi…`, then the answer. Settings shows Wi-Fi on. | NET-1, NET-2 | |
| 52 | Leave it 2 min after the answer (panel open or closed): Wi-Fi goes off (Settings switch off). With Wi-Fi switched on by hand before the trigger: it stays on. | NET-3, NET-4 | |
| 53 | After an answer, tap the sparkle: it turns into a white sparkle in a black disc. ✎, write a question, Send: `Claude: thinking…`, then an answer starting `From Claude:`. `/mnt/model-cache/claude/` has `EPOCH.json`, its PNGs and `reply-EPOCH.json`. | CL-1, CL-4, CL-5, CL-9 | |
| 54 | Tap the sparkle off, ✎ again: the Spark answers (no `From Claude:`), and ← shows the Claude answer kept in the conversation. Trigger again on another page: the sparkle starts off. | CL-1, CL-3 | |
| 55 | Stop the shim (`systemctl --user stop rm1-claude`), ask with the sparkle on: a one-line error, nothing hangs. Start it again. | CL-6 | |
| 56 | Open the panel and use it (a key press or tap every 2–3 min) for 7 min: the tablet doesn't sleep; `journalctl -u rm1-llm` shows a keep-awake nudge a minute. Then leave it alone: it sleeps about 5 min later. | IN-11 | |
| 57 | With `tools/mac/fake_mac.py` running and `[mac] url` set: after an answer, tap the Mac button: the whole screen redraws with a frame in the top half, the bar and the keys; a square bounces. `journalctl -u rm1-llm` logs frames/s and paints/s every 10 s. | MAC-1, MAC-4, MAC-10 | |
| 58 | Hold → on the pad (or the → button), then ↗, then Shift with the other thumb: the fake's second square moves right, then up-right (Shift shows in the service log). Hover the pen over the Mac and touch down and drag: it draws. | MAC-5..7 | |
| 59 | Leave the Mac still 3 s: one clean refresh clears the ghosts. Tap Clean: the whole screen flashes clean. Tap Keys: the keyboard; Cmd then q: `Next key with Cmd`, then Meta and KeyQ in the service log. ✕: the answer and page come back as they were. | MAC-1, MAC-4, MAC-7 | |
| 60 | After `sudo tools/mac/install-host.sh` (its checks all ok) and `[mac] url` pointing at it: the Mac button shows `Loading data files…`, then the System 6 desktop. Open Infinite HD with the pen (double-tap), find a game, play. ✕ and the Mac button again: it is where you left it. | MAC-1..3, MAC-9 | |
| 61 | With `rm1-minivmac` deployed and no `vMac.ROM` in `/home/root/rm1-llm/mac`: the Mac button (or the plain Mac on the bar) shows `No ROM: put a Mac Plus ROM in the Mac folder as vMac.ROM`. Wi-Fi stays as it was. | MAC-12, MAC-13 | |
| 62 | With the user's Mac Plus ROM as `vMac.ROM` and a System 6 disk as `disk1.dsk`: the Mac boots to the desktop; the pen moves the pointer and clicks; keys type; Net switches to Infinite Mac and Plus back (each starts afresh). ✕, then `ps | grep minivmac`: nothing left. `top`: the emulator's CPU share. | MAC-12, MAC-14, MAC-15 | |
| 63 | With `rm1-macdisk` running, disk images in `/mnt/model-cache/remarkable/mac/disks` and `[mac] disks_url` set: open the Mac Plus with Wi-Fi off: `Turning on Wi-Fi…`, then the library disks show on the desktop, locked; programs on them open; copying one to the local disk works. Stop the service: the Mac still boots, without them. | MAC-16 | |
| 64 | On the Mac, tap Turn and hold the tablet with its buttons on the right: a full refresh, the Mac upright at 3× on the left, the typewriter keyboard under it (q, a, z stepped right; the bottom row taller), the column of buttons, status, pad keys and arrows on the right. The pen moves the pointer where it points; keys type; the hardware buttons are still ← → ↓. Turn: portrait again. | MAC-17 | |
| 65 | Tap the zoom button: 3×, 4×, 2×, the label bigger with each. At 4× the menu bar shows at the top left; hover the pen near the right or bottom edge: the window moves to show more and the pointer stays under the pen. ✕ and open the Mac again (or switch Macs): same way up and zoom. | MAC-18 | |
| 66 | On either Mac, open a text editor (TeachText, MacWrite or Word), tap ✎: it turns black, the keys give way to a writing area (landscape: the keyboard does; the column's keys stay). Write `Hello Mac.` with the pen, Type: `Reading your writing…`, then the words appear in the document, capital and full stop included, and the note says `Typed: Hello Mac.`. Space, Return and Del work from the area. ✎ again: the keys are back. | MAC-19 | |
| 67 | Open the Mac Plus, open a document and type a line, ✕. `ps \| grep minivmac`: still there, state `T` (stopped); `top`: 0% CPU. Open the Mac Plus again: the document is still open, the line still there, within a second or two. Switch to Infinite Mac and back: the same. With library disks: open a file from one after a long pause: it reads. | MAC-20 | |
