#!/usr/bin/env python3
"""C4 spike: does the model call Wikipedia tools sensibly, with a page image and streaming?

    tools/spike_tools.py [--endpoint URL] [--model NAME] [--kiwix URL] [pages...]

Sends each fixture page (tests/fixtures/pages/*.png) the way the tablet does, plus two tools.
Prints every streamed tool call. Tool results come from kiwix-serve if --kiwix is given (e.g.
http://127.0.0.1:8090), otherwise a canned stand-in, so nothing leaves the network. Loops until the
model answers (at most 4 tool rounds). Python 3 stdlib only.
"""
import argparse
import base64
import glob
import json
import os
import re
import sys
import time
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
from eval_pages import rust_const  # noqa: E402

TOOLS = [
    {"type": "function", "function": {
        "name": "search_wikipedia",
        "description": "Search an offline copy of English Wikipedia. Returns the titles and first lines of the best matching articles.",
        "parameters": {"type": "object", "properties": {"query": {"type": "string", "description": "a few keywords"}},
                       "required": ["query"]}}},
    {"type": "function", "function": {
        "name": "open_article",
        "description": "Read the start of a Wikipedia article (about 4,000 characters of plain text).",
        "parameters": {"type": "object", "properties": {"title": {"type": "string", "description": "exact article title from search_wikipedia"}},
                       "required": ["title"]}}},
]

TOOL_PROMPT = ("\n\nYou can look things up in an offline copy of Wikipedia with the tools search_wikipedia "
               "and open_article. Use them when you are not sure of a fact you need (who someone is, dates, "
               "names, details of a result) and the page doesn't say; don't use them for what the page itself "
               "explains or for well-known basics. At most two lookups, then answer.")


def canned(name, args):
    if name == "search_wikipedia":
        return ("1. Peterson's algorithm: Peterson's algorithm (or Peterson's solution) is a concurrent programming "
                "algorithm for mutual exclusion that allows two or more processes to share a single-use resource "
                "without conflict, using only shared memory for communication. It was formulated by Gary L. "
                "Peterson in 1981.\n2. Dekker's algorithm: the first known correct solution to the mutual exclusion "
                "problem in concurrent programming.")
    return ("Peterson's algorithm ... formulated by Gary L. Peterson in 1981. While Peterson's original "
            "formulation worked with only two processes, the algorithm can be generalized for more than two.")


def kiwix_call(base, name, args):
    if name == "search_wikipedia":
        q = urllib.parse.quote(args.get("query", ""))
        xml = urllib.request.urlopen(f"{base}/search?pattern={q}&format=xml&pageLength=5", timeout=20).read().decode()
        items = re.findall(r"<item>(.*?)</item>", xml, re.S)
        out = []
        for i, it in enumerate(items, 1):
            t = re.search(r"<title>(.*?)</title>", it, re.S)
            d = re.search(r"<description>(.*?)</description>", it, re.S)
            text = re.sub(r"<[^>]+>|&lt;[^&]*&gt;", "", (d.group(1) if d else ""))
            out.append(f"{i}. {t.group(1) if t else '?'}: {text.strip()[:300]}")
        return "\n".join(out) or "no results"
    return "(open_article not wired in the spike)"


def stream(endpoint, body):
    req = urllib.request.Request(endpoint.rstrip("/") + "/chat/completions", json.dumps(body).encode(),
                                 {"Content-Type": "application/json"})
    text, calls, finish = [], {}, None
    with urllib.request.urlopen(req, timeout=600) as r:
        for raw in r:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:") or line[5:].strip() == "[DONE]":
                continue
            ch = (json.loads(line[5:]).get("choices") or [{}])[0]
            d = ch.get("delta") or {}
            if d.get("content"):
                text.append(d["content"])
            for tc in d.get("tool_calls") or []:
                c = calls.setdefault(tc.get("index", 0), {"id": None, "name": "", "args": ""})
                c["id"] = tc.get("id") or c["id"]
                f = tc.get("function") or {}
                c["name"] += f.get("name") or ""
                c["args"] += f.get("arguments") or ""
            finish = ch.get("finish_reason") or finish
    return "".join(text), [calls[k] for k in sorted(calls)], finish


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--endpoint", default="http://192.168.1.5:8000/v1")
    ap.add_argument("--model", default="nemotron-super-vl")
    ap.add_argument("--kiwix")
    ap.add_argument("pages", nargs="*")
    a = ap.parse_args()
    system = rust_const("DEFAULT_SYSTEM_PROMPT") + TOOL_PROMPT
    user = rust_const("DEFAULT_USER_PROMPT")
    pages = a.pages or sorted(glob.glob(os.path.join(ROOT, "tests", "fixtures", "pages", "*.png")))
    for page in pages:
        png = base64.b64encode(open(page, "rb").read()).decode()
        msgs = [{"role": "system", "content": system},
                {"role": "user", "content": [{"type": "text", "text": user},
                                             {"type": "image_url", "image_url": {"url": "data:image/png;base64," + png}}]}]
        print(f"=== {os.path.basename(page)}")
        t0 = time.time()
        for rnd in range(5):
            body = {"model": a.model, "stream": True, "max_tokens": 4000, "temperature": 0.2, "messages": msgs,
                    "tools": TOOLS, "tool_choice": "auto", "chat_template_kwargs": {"enable_thinking": True}}
            text, calls, finish = stream(a.endpoint, body)
            print(f"  round {rnd}: {time.time() - t0:.1f} s, finish={finish}, {len(calls)} tool call(s)")
            if not calls:
                print("  ANSWER: " + text.strip().replace("\n", "\n          ")[:900])
                break
            msgs.append({"role": "assistant", "content": text or None,
                         "tool_calls": [{"id": c["id"] or f"call{i}", "type": "function",
                                         "function": {"name": c["name"], "arguments": c["args"]}} for i, c in enumerate(calls)]})
            for i, c in enumerate(calls):
                try:
                    args = json.loads(c["args"] or "{}")
                except ValueError:
                    args = {}
                print(f"    -> {c['name']}({json.dumps(args)})")
                result = kiwix_call(a.kiwix, c["name"], args) if a.kiwix else canned(c["name"], args)
                msgs.append({"role": "tool", "tool_call_id": c["id"] or f"call{i}", "content": result})
        print()


if __name__ == "__main__":
    main()
