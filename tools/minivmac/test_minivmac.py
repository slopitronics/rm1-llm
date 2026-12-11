"""rm1-minivmac end to end, with our own test ROM (specs/mac.md MAC-12..15, MAC-19, MAC-20).

Needs the host build: tools/minivmac/build.sh host (the tests skip without it).

    python3 -m unittest tools/minivmac/test_minivmac.py
"""

import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import test_rom  # noqa: E402

BINARY = os.path.join(HERE, "..", "..", "target", "minivmac", "host", "rm1-minivmac")


def read_frames(stream, frames):
    """Frames from the stream into the list until it ends: (header, bits)."""
    while True:
        line = stream.readline()
        if not line:
            return
        head = json.loads(line)
        n = (head["rw"] + 7) // 8 * head["rh"]
        frames.append((head, stream.read(n)))


class Screen:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.bits = [[0] * w for _ in range(h)]

    def apply(self, head, bits):
        row = (head["rw"] + 7) // 8
        for y in range(head["rh"]):
            for x in range(head["rw"]):
                b = bits[y * row + x // 8] >> (7 - x % 8) & 1
                self.bits[head["y"] + y][head["x"] + x] = b


def run(folder, stdin_lines, seconds, args=()):
    """Run the emulator for a while, feeding it lines; returns (frames, stderr, exit code)."""
    p = subprocess.Popen([BINARY, "--dir", folder, *args], stdin=subprocess.PIPE,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    frames = []
    t = threading.Thread(target=read_frames, args=(p.stdout, frames))
    t.start()
    end = time.monotonic() + seconds
    for at, line in stdin_lines:
        time.sleep(max(0, at - (seconds - (end - time.monotonic()))))
        p.stdin.write(line.encode() + b"\n")
        p.stdin.flush()
    time.sleep(max(0, end - time.monotonic()))
    p.stdin.close()  # end of input: the Mac turns off
    code = p.wait(timeout=5)
    t.join()
    err = p.stderr.read().decode()
    p.stdout.close()
    p.stderr.close()
    return frames, err, code


@unittest.skipUnless(os.path.exists(BINARY), "build it first: tools/minivmac/build.sh host")
class MiniVMac(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.folder = self.dir.name

    def tearDown(self):
        self.dir.cleanup()

    def write_rom(self):
        with open(os.path.join(self.folder, "vMac.ROM"), "wb") as f:
            f.write(test_rom.rom())

    def test_mac13_no_rom_is_an_error_frame(self):
        frames, _, code = run(self.folder, [], 0.2)
        self.assertEqual(code, 0)
        self.assertEqual(len(frames), 1)
        head, bits = frames[0]
        self.assertEqual(head["state"], "error")
        self.assertIn("vMac.ROM", head["msg"])
        self.assertEqual((head["w"], head["h"], head["rw"]), (512, 342, 0))

    def test_mac13_a_wrong_rom_is_an_error_frame(self):
        with open(os.path.join(self.folder, "vMac.ROM"), "wb") as f:
            f.write(bytes(0x20000))
        frames, _, _ = run(self.folder, [], 0.2)
        self.assertEqual([h["state"] for h, _ in frames], ["error"])

    def test_mac12_frames_stream_and_the_mouse_moves(self):
        self.write_rom()
        frames, err, code = run(self.folder, [(0.5, "m:100:50"), (1.0, "m:300:200")], 2.0)
        self.assertEqual(code, 0, err)
        self.assertEqual(frames[0][0]["state"], "starting")
        self.assertTrue(all(h["state"] == "running" for h, _ in frames[1:]))
        seqs = [h["seq"] for h, _ in frames]
        self.assertEqual(seqs, sorted(seqs))
        # The counter keeps changing: frames keep coming, at most ~30 a second.
        self.assertGreater(len(frames), 20)
        self.assertLess(len(frames), 2.0 * 32)
        screen = Screen(512, 342)
        for head, bits in frames[1:]:
            self.assertEqual(head["x"] % 8, 0)
            screen.apply(head, bits)
        for x, y in [(100, 50), (300, 200)]:
            block = [screen.bits[y + dy][x // 8 * 8 + dx] for dy in range(4) for dx in range(8)]
            self.assertEqual(block, [1] * 32, (x, y))
        self.assertEqual(screen.bits[100][400], 0)

    def test_mac12_end_of_input_turns_the_mac_off(self):
        self.write_rom()
        start = time.monotonic()
        _, _, code = run(self.folder, [], 0.3)
        self.assertEqual(code, 0)
        self.assertLess(time.monotonic() - start, 2.0)

    def test_mac14_disks_are_found_in_order(self):
        self.write_rom()
        for name in ["disk1.dsk", "disk2.dsk", "disk4.dsk"]:  # disk3 missing: disk4 isn't used
            with open(os.path.join(self.folder, name), "wb") as f:
                f.write(bytes(400 * 1024))
        _, err, _ = run(self.folder, [], 0.3)
        self.assertIn("disk1.dsk", err)
        self.assertIn("disk2.dsk", err)
        self.assertNotIn("disk4.dsk", err)

    def test_bad_input_is_reported_not_fatal(self):
        self.write_rom()
        frames, err, code = run(self.folder, [(0.2, "k:NoSuchKey:1,zz,m:5:5")], 0.8)
        self.assertEqual(code, 0)
        self.assertIn("unknown key NoSuchKey", err)
        self.assertIn("bad input zz", err)
        self.assertGreater(len(frames), 5)

    def test_mac19_typed_keys_are_taken(self):
        self.write_rom()
        _, err, code = run(self.folder, [(0.2, "t:KeyH:1,t:KeyI:0,t:Enter:0,t:Nope:0")], 0.6)
        self.assertEqual(code, 0)
        self.assertIn("unknown key Nope", err)
        self.assertNotIn("KeyH", err)

    def test_mac20_frozen_and_thawed_it_carries_on_and_f_sends_the_whole_screen(self):
        import signal
        self.write_rom()
        p = subprocess.Popen([BINARY, "--dir", self.folder], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        frames = []
        t = threading.Thread(target=read_frames, args=(p.stdout, frames))
        t.start()
        time.sleep(0.6)
        p.send_signal(signal.SIGSTOP)
        time.sleep(0.3)
        n = len(frames)
        time.sleep(1.5)
        self.assertEqual(len(frames), n, "no frames while frozen")
        p.send_signal(signal.SIGCONT)
        p.stdin.write(b"f\n")
        p.stdin.flush()
        time.sleep(0.6)
        after = frames[n:]
        # Carries on at its pace (no rush to catch up the lost time), and one frame is whole.
        self.assertTrue(0 < len(after) <= 0.6 * 32 + 2, len(after))
        self.assertTrue(any((h["x"], h["y"], h["rw"], h["rh"]) == (0, 0, 512, 342) for h, _ in after))
        p.stdin.close()
        p.wait(timeout=5)
        t.join()
        p.stdout.close()


if __name__ == "__main__":
    unittest.main()
