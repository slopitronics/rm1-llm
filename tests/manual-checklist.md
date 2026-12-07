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
