#!/usr/bin/env python3
"""Prompt/model evaluation on the fixture pages (specs/llm-client.md LLM-15, LLM-16).

    tools/eval_pages.py [--endpoint URL] [--model NAME] [--runs N] [--system FILE]
                        [--extra JSON] [--temperature T] [pages...]

Sends each page in tests/fixtures/pages/*.png with the app's default system prompt (read from
src/config.rs, or --system FILE) and user prompt, the same way the tablet does, and checks the
answer against the page's .json: at least one `expect_any` word, none of `expect_none`. Prints
each answer, then a summary per page: passes, median time to first answer token and total time.
Python 3 stdlib only.
"""
import argparse
import base64
import glob
import json
import os
import re
import statistics
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def rust_const(name):
    src = open(os.path.join(ROOT, "src", "config.rs"), encoding="utf-8").read()
    m = re.search(name + r': &str = "(.*?)";\n', src, re.S)
    s = m.group(1)
    s = re.sub(r"\\\n\s*", "", s)  # Rust line continuations (they also eat leading spaces)
    return s.replace('\\"', '"').replace("\\'", "'").replace("\\\\", "\\")


def ask(endpoint, model, system, user, png, extra, temperature, max_tokens=4000):
    body = {
        "model": model,
        "stream": True,
        "max_tokens": max_tokens,
        "temperature": temperature,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/png;base64," + base64.b64encode(png).decode()}},
                {"type": "text", "text": user},
            ]},
        ],
    }
    body.update(extra)
    req = urllib.request.Request(endpoint.rstrip("/") + "/chat/completions", json.dumps(body).encode(),
                                 {"Content-Type": "application/json"})
    t0 = time.time()
    first = None
    text = []
    with urllib.request.urlopen(req, timeout=600) as r:
        for raw in r:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                break
            ch = json.loads(data).get("choices") or [{}]
            piece = (ch[0].get("delta") or {}).get("content")
            if piece:
                if first is None:
                    first = time.time() - t0
                text.append(piece)
    return "".join(text).strip(), first or 0.0, time.time() - t0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--endpoint", default="http://192.168.1.5:8000/v1")
    ap.add_argument("--model", default=None, help="default: the first model the server lists")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--system", help="file with a system prompt to try instead of the default")
    ap.add_argument("--extra", default='{"chat_template_kwargs": {"enable_thinking": true}}')
    ap.add_argument("--temperature", type=float, default=0.2)
    ap.add_argument("pages", nargs="*")
    a = ap.parse_args()
    model = a.model or json.load(urllib.request.urlopen(a.endpoint.rstrip("/") + "/models", timeout=10))["data"][0]["id"]
    system = open(a.system).read().strip() if a.system else rust_const("DEFAULT_SYSTEM_PROMPT")
    user = rust_const("DEFAULT_USER_PROMPT")
    pages = a.pages or sorted(glob.glob(os.path.join(ROOT, "tests", "fixtures", "pages", "*.png")))
    print(f"model {model} at {a.endpoint}, {a.runs} run(s) per page\n")
    summary = []
    for page in pages:
        spec = json.load(open(page[:-4] + ".json"))
        png = open(page, "rb").read()
        ok, firsts, totals = 0, [], []
        for i in range(a.runs):
            answer, first, total = ask(a.endpoint, model, system, user, png, json.loads(a.extra), a.temperature)
            low = answer.lower()
            good = any(w.lower() in low for w in spec.get("expect_any", [])) and not any(
                w.lower() in low for w in spec.get("expect_none", []))
            ok += good
            firsts.append(first)
            totals.append(total)
            print(f"--- {os.path.basename(page)} #{i + 1}: {'PASS' if good else 'FAIL'}  "
                  f"first answer token {first:.1f} s, total {total:.1f} s")
            print(answer + "\n")
        summary.append((os.path.basename(page), ok, statistics.median(firsts), statistics.median(totals)))
    print(f"=== summary: {model}")
    for name, ok, f, t in summary:
        print(f"  {name:24} {ok}/{a.runs} pass   median first {f:5.1f} s   median total {t:5.1f} s")
    return 0 if all(ok == a.runs for _, ok, _, _ in summary) else 1


if __name__ == "__main__":
    sys.exit(main())
