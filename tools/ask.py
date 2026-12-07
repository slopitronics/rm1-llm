#!/usr/bin/env python3
"""Send a page PNG to an OpenAI-compatible VLM endpoint and stream the answer.

Mirrors the request the tablet app will send (specs/llm-client.md LLM-1) so the
prompt can be tuned on the dev machine. Python 3 stdlib only.

    tools/ask.py page.png [--endpoint http://192.168.1.5:8000/v1] [--model nemotron-omni]
                 [--system FILE_OR_TEXT] [--prompt TEXT] [--show-reasoning] [--json]
"""
import argparse
import base64
import json
import os
import sys
import time
import urllib.error
import urllib.request

DEFAULT_SYSTEM = (
    "You help someone reading on an e-ink tablet. You get a screenshot of the page they are "
    "reading. They have marked something with a pen (a circle, underline, bracket or '?'). "
    "Explain the marked part clearly, using the rest of the page as context. Plain text only, "
    "no markdown tables. Keep it short enough to read on half a screen."
)
DEFAULT_PROMPT = ("Explain what I circled or underlined, using the rest of the page as "
                  "context. Be concise.")


def text_or_file(value: str) -> str:
    return open(value).read() if os.path.isfile(value) else value


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("png")
    ap.add_argument("--endpoint", default=os.environ.get("RM1_ENDPOINT", "http://192.168.1.5:8000/v1"))
    ap.add_argument("--model", default=os.environ.get("RM1_MODEL", "nemotron-omni"))
    ap.add_argument("--system", default=DEFAULT_SYSTEM)
    ap.add_argument("--prompt", default=DEFAULT_PROMPT)
    ap.add_argument("--max-tokens", type=int, default=1024)
    ap.add_argument("--temperature", type=float, default=0.2)
    ap.add_argument("--show-reasoning", action="store_true", help="print reasoning tokens (dim)")
    ap.add_argument("--json", action="store_true", help="print a JSON summary at the end")
    ap.add_argument("--timeout", type=float, default=120)
    ap.add_argument("--extra", default=None,
                    help='JSON merged into the request body, e.g. \'{"chat_template_kwargs": {"enable_thinking": false}}\'')
    a = ap.parse_args()

    with open(a.png, "rb") as f:
        png = f.read()
    body = {
        "model": a.model,
        "stream": True,
        "max_tokens": a.max_tokens,
        "temperature": a.temperature,
        "messages": [
            {"role": "system", "content": text_or_file(a.system)},
            {"role": "user", "content": [
                {"type": "text", "text": text_or_file(a.prompt)},
                {"type": "image_url",
                 "image_url": {"url": "data:image/png;base64," + base64.b64encode(png).decode()}},
            ]},
        ],
    }
    if a.extra:
        body.update(json.loads(a.extra))
    url = a.endpoint.rstrip("/") + "/chat/completions"
    req = urllib.request.Request(url, data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    t0 = time.monotonic()
    t_first_any = t_first_text = None
    answer, reasoning, finish = [], [], None
    usage = None
    try:
        with urllib.request.urlopen(req, timeout=a.timeout) as resp:
            for raw in resp:
                line = raw.decode("utf-8", "replace").strip()
                if not line.startswith("data:"):
                    continue
                data = line[5:].strip()
                if data == "[DONE]":
                    break
                chunk = json.loads(data)
                if chunk.get("usage"):
                    usage = chunk["usage"]
                for ch in chunk.get("choices", []):
                    d = ch.get("delta", {})
                    r = d.get("reasoning_content") or d.get("reasoning")
                    c = d.get("content")
                    if (r or c) and t_first_any is None:
                        t_first_any = time.monotonic() - t0
                    if r:
                        reasoning.append(r)
                        if a.show_reasoning:
                            sys.stdout.write("\033[2m" + r + "\033[0m")
                            sys.stdout.flush()
                    if c:
                        if t_first_text is None:
                            t_first_text = time.monotonic() - t0
                            if a.show_reasoning and reasoning:
                                sys.stdout.write("\n\n")
                        answer.append(c)
                        sys.stdout.write(c)
                        sys.stdout.flush()
                    if ch.get("finish_reason"):
                        finish = ch["finish_reason"]
    except urllib.error.HTTPError as e:
        print(f"HTTP {e.code}: {e.read()[:500].decode('utf-8', 'replace')}", file=sys.stderr)
        return 1
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        print(f"request failed: {e}", file=sys.stderr)
        return 1
    total = time.monotonic() - t0
    print()
    summary = {
        "png_bytes": len(png),
        "first_token_s": t_first_any and round(t_first_any, 2),
        "first_answer_token_s": t_first_text and round(t_first_text, 2),
        "total_s": round(total, 2),
        "reasoning_chars": len("".join(reasoning)),
        "answer_chars": len("".join(answer)),
        "finish_reason": finish,
        "usage": usage,
    }
    if a.json:
        print(json.dumps(summary))
    else:
        print(f"\n--- first token {summary['first_token_s']} s, first answer token "
              f"{summary['first_answer_token_s']} s, total {summary['total_s']} s, "
              f"reasoning {summary['reasoning_chars']} chars, answer {summary['answer_chars']} "
              f"chars, finish {finish}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
