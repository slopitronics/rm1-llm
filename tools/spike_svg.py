#!/usr/bin/env python3
"""C7 spike: can Super VL explain with a drawing? Sends fixture pages with a prompt that offers
one SVG drawing, saves the SVG and the text, and times it. Render with
`cargo run --example svg2png -- x.svg x.png`. Python 3 stdlib only.

    tools/spike_svg.py OUTDIR [pages...]
"""
import base64, glob, json, os, re, sys, time, urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
from eval_pages import rust_const  # noqa: E402

DRAW_PROMPT = """The panel can also show ONE drawing, above your text, when a picture explains better \
than words: a diagram, a graph of a function, a timeline, steps of an algorithm, a geometric figure. \
Write it as SVG, between <svg and </svg>, before your text. Rules for the drawing:
- viewBox="0 0 1300 800"; white background; black and greys only (e-ink, no colour);
- lines at least 3 wide, text at least 28 high, sans-serif; label the important parts;
- simple and correct beats detailed; no images, no scripts, no external fonts;
- draw graphs from computed points (a <polyline> or <path>), with labelled axes.
Then explain in plain text as usual, referring to the drawing. If a drawing wouldn't help, don't draw."""

USER = "Help me understand this. Draw it if a picture helps. Be concise."


def main():
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    pages = sys.argv[2:] or sorted(glob.glob(os.path.join(ROOT, "tests", "fixtures", "pages", "*.png")))
    system = rust_const("DEFAULT_SYSTEM_PROMPT") + "\n\n" + DRAW_PROMPT
    for page in pages:
        name = os.path.splitext(os.path.basename(page))[0]
        png = base64.b64encode(open(page, "rb").read()).decode()
        body = {"model": "nemotron-super-vl", "stream": False, "max_tokens": 8000, "temperature": 0.2,
                "chat_template_kwargs": {"enable_thinking": True},
                "messages": [{"role": "system", "content": system},
                             {"role": "user", "content": [{"type": "text", "text": USER},
                                                          {"type": "image_url", "image_url": {"url": "data:image/png;base64," + png}}]}]}
        t0 = time.time()
        r = json.load(urllib.request.urlopen(urllib.request.Request(
            "http://192.168.1.5:8000/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"}), timeout=600))
        msg = r["choices"][0]["message"]
        text = msg.get("content") or ""
        m = re.search(r"<svg.*?</svg>", text, re.S)
        if m:
            open(os.path.join(out, name + ".svg"), "w").write(m.group(0))
        rest = (text[:m.start()] + text[m.end():]).strip() if m else text.strip()
        open(os.path.join(out, name + ".txt"), "w").write(rest)
        u = r.get("usage", {})
        print(f"{name}: {time.time() - t0:.1f}s, {u.get('completion_tokens')} tokens, "
              f"svg {len(m.group(0)) if m else 0} chars, finish {r['choices'][0].get('finish_reason')}")
        print("   " + rest[:250].replace("\n", " ") + "\n")


if __name__ == "__main__":
    main()
