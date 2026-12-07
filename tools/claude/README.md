# The Claude shim (C11)

`shim.py` gives the tablet's Claude switch an OpenAI-compatible streaming
`/v1/chat/completions` on port 8092. Each question:

1. is written to the mailbox, `/mnt/model-cache/claude/`: `EPOCH.json` (the messages, images as
   file names, the page key) and `EPOCH-N.png`;
2. is answered by a fresh `claude -p` with the Read tool only, in the mailbox folder;
3. comes back to the tablet as SSE, starting `From Claude: `, and is kept as `reply-EPOCH.json`.

No answer in 300 s, or a failing `claude`: the tablet gets an error and the request files are
removed. Keep-alive comments go out every 5 s meanwhile. See `specs/claude.md`.

## Install (user service, no sudo)

    cp tools/claude/rm1-claude.service ~/.config/systemd/user/
    systemctl --user daemon-reload && systemctl --user enable --now rm1-claude
    journalctl --user -u rm1-claude -f

It needs the NAS share mounted (it won't start otherwise) and `claude` signed in for this user.

## On the tablet

    [claude]
    url = "http://192.168.1.25:8092/v1"

## Try it from the dev box

    curl -sN -H 'Content-Type: application/json' --data-binary @req.json http://127.0.0.1:8092/v1/chat/completions

where `req.json` is an OpenAI chat request with `"stream": true` and PNG `data:` URLs.
