#!/usr/bin/env python3
"""rm1-macdisk: the Mac Plus's library disks, read-only over HTTP (C12, specs/mac.md MAC-16).

The emulator on the tablet (rm1-minivmac --disks-url) lists the disk images in one folder and
reads them in chunks as the Mac asks, so a big software library stays on the NAS. Nothing can
be written, and nothing outside the folder can be read. Standard library only.

    GET /disks                        one line per disk: "SIZE NAME" (*.dsk, by name)
    GET /read?d=NAME&o=OFFSET&n=LEN   exactly LEN bytes (at most 1 MiB) from OFFSET
    GET /health                       ok

    python3 tools/macdisk/macdisk.py --port 8094 --dir /mnt/model-cache/remarkable/mac/disks
"""

import argparse
import http.server
import os
import re
import sys
import threading
import time
import urllib.parse

MAX_READ = 1 << 20
NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ._+()-]{0,99}\.dsk$")


def log(msg: str) -> None:
    print(f"rm1-macdisk: {msg}", file=sys.stderr, flush=True)


class Library:
    """The folder of disk images: listing and bounded reads, nothing else."""

    def __init__(self, folder: str):
        self.folder = os.path.realpath(folder)
        self.lock = threading.Lock()
        self.reads = 0
        self.bytes = 0

    def path(self, name: str) -> str | None:
        """The image's path, if `name` is a disk in the folder (no paths, no links out)."""
        if not NAME.match(name):
            return None
        p = os.path.realpath(os.path.join(self.folder, name))
        if os.path.dirname(p) != self.folder or not os.path.isfile(p):
            return None
        return p

    def disks(self) -> list[tuple[int, str]]:
        out = []
        for name in sorted(os.listdir(self.folder)):
            p = self.path(name)
            if p is not None:
                size = os.path.getsize(p)
                if size > 0 and size % 512 == 0:
                    out.append((size, name))
        return out

    def read(self, name: str, offset: int, length: int) -> bytes | str:
        """The bytes, or why not (as an HTTP status line's reason)."""
        p = self.path(name)
        if p is None:
            return "404 no such disk"
        if not (0 < length <= MAX_READ) or offset < 0:
            return "400 bad range"
        if offset + length > os.path.getsize(p):
            return "416 past the end"
        with open(p, "rb") as f:
            f.seek(offset)
            data = f.read(length)
        if len(data) != length:
            return "500 short read"
        with self.lock:
            self.reads += 1
            self.bytes += length
        return data


def handler(lib: Library):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"  # keep-alive: one connection for a session's reads

        def send(self, code: int, body: bytes, kind: str = "application/octet-stream") -> None:
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def fail(self, why: str) -> None:
            code, _, text = why.partition(" ")
            self.send(int(code), (text + "\n").encode(), "text/plain")

        def do_GET(self):  # noqa: N802 (the stdlib's name)
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            if url.path == "/health":
                return self.send(200, b"ok\n", "text/plain")
            if url.path == "/disks":
                disks = lib.disks()
                log(f"{self.client_address[0]} listed {len(disks)} disks")
                return self.send(200, "".join(f"{s} {n}\n" for s, n in disks).encode(), "text/plain")
            if url.path == "/read":
                try:
                    name, off, n = q["d"][0], int(q["o"][0]), int(q["n"][0])
                except (KeyError, ValueError):
                    return self.fail("400 want d, o, n")
                got = lib.read(name, off, n)
                return self.fail(got) if isinstance(got, str) else self.send(200, got)
            self.fail("404 no such path")

        def log_message(self, fmt, *args):  # quiet: reads are many; see the stats line
            pass

    return Handler


def stats(lib: Library, every: float) -> None:
    last = (0, 0)
    while True:
        time.sleep(every)
        with lib.lock:
            now = (lib.reads, lib.bytes)
        if now != last:
            log(f"{now[0] - last[0]} reads, {(now[1] - last[1]) / 1e6:.1f} MB in {every:.0f} s")
            last = now


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=8094)
    ap.add_argument("--bind", default="0.0.0.0")
    ap.add_argument("--dir", required=True, help="the folder of disk images")
    ap.add_argument("--require-mount", default="", help="refuse to start unless this is a mount point (the NAS)")
    cfg = ap.parse_args()
    if cfg.require_mount and not os.path.ismount(cfg.require_mount):
        log(f"{cfg.require_mount} isn't mounted: not starting")
        sys.exit(1)
    if not os.path.isdir(cfg.dir):
        log(f"{cfg.dir} isn't a folder: not starting")
        sys.exit(1)
    lib = Library(cfg.dir)
    threading.Thread(target=stats, args=(lib, 60.0), daemon=True).start()
    server = http.server.ThreadingHTTPServer((cfg.bind, cfg.port), handler(lib))
    log(f"serving {lib.folder} on {cfg.bind}:{cfg.port}, read-only, {len(lib.disks())} disks")
    server.serve_forever()


if __name__ == "__main__":
    main()
