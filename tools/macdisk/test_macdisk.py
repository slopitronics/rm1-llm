"""rm1-macdisk and the emulator's library disks (specs/mac.md MAC-16).

    python3 -m unittest tools/macdisk/test_macdisk.py

The emulator tests need tools/minivmac/build.sh host; booting from a library disk also needs a
Mac Plus ROM and a boot disk in tools/minivmac/roms/ (the user's own, never committed): each
test skips without what it needs.
"""

import http.server
import os
import shutil
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "minivmac"))
import macdisk  # noqa: E402
import test_minivmac  # noqa: E402
import test_rom  # noqa: E402

ROMS = os.path.join(HERE, "..", "minivmac", "roms")


class Served(unittest.TestCase):
    """A Library in a temporary folder, served on a free port."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = os.path.join(self.tmp.name, "disks")
        os.mkdir(self.dir)
        self.lib = macdisk.Library(self.dir)
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), macdisk.handler(self.lib))
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.tmp.cleanup()

    def put(self, name, data):
        with open(os.path.join(self.dir, name), "wb") as f:
            f.write(data)

    def get(self, path):
        try:
            with urllib.request.urlopen(self.url + path) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()


class Service(Served):
    def test_mac16_lists_disks_by_name_only_whole_blocks(self):
        self.put("b.dsk", bytes(1024))
        self.put("A Games (1).dsk", bytes(512))
        self.put("odd.dsk", bytes(100))  # not whole 512-byte blocks
        self.put("notes.txt", b"x")
        self.assertEqual(self.get("/disks"), (200, b"512 A Games (1).dsk\n1024 b.dsk\n"))

    def test_mac16_reads_exact_ranges(self):
        self.put("d.dsk", bytes(range(256)) * 8)
        self.assertEqual(self.get("/read?d=d.dsk&o=10&n=4"), (200, bytes([10, 11, 12, 13])))
        self.assertEqual(self.get("/read?d=d.dsk&o=2040&n=8")[1], bytes(range(248, 256)))
        self.assertEqual(self.get("/read?d=d.dsk&o=2045&n=8")[0], 416)
        self.assertEqual(self.get("/read?d=d.dsk&o=0&n=0")[0], 400)
        self.assertEqual(self.get(f"/read?d=d.dsk&o=0&n={(1 << 20) + 1}")[0], 400)
        self.assertEqual(self.get("/read?d=d.dsk")[0], 400)

    def test_mac16_nothing_outside_the_folder(self):
        with open(os.path.join(self.tmp.name, "secret.dsk"), "wb") as f:
            f.write(bytes(512))
        os.symlink(os.path.join(self.tmp.name, "secret.dsk"), os.path.join(self.dir, "link.dsk"))
        for name in ["../secret.dsk", "%2E%2E%2Fsecret.dsk", "link.dsk", "/etc/passwd", ".hidden.dsk"]:
            self.assertEqual(self.get(f"/read?d={name}&o=0&n=1")[0], 404, name)
        self.assertEqual(self.get("/disks"), (200, b""))

    def test_mac16_nothing_but_get(self):
        req = urllib.request.Request(self.url + "/read?d=a.dsk&o=0&n=1", data=b"x", method="PUT")
        with self.assertRaises(urllib.error.HTTPError) as e:
            urllib.request.urlopen(req)
        self.assertEqual(e.exception.code, 501)


@unittest.skipUnless(os.path.exists(test_minivmac.BINARY), "build it first: tools/minivmac/build.sh host")
class Emulator(Served):
    def setUp(self):
        super().setUp()
        self.mac = os.path.join(self.tmp.name, "mac")
        os.mkdir(self.mac)

    def run_mac(self, seconds, url=None):
        return test_minivmac.run(self.mac, [], seconds, ["--disks-url", url or self.url])

    def test_mac16_library_disks_follow_the_local_ones_locked(self):
        with open(os.path.join(self.mac, "vMac.ROM"), "wb") as f:
            f.write(test_rom.rom())
        with open(os.path.join(self.mac, "disk1.dsk"), "wb") as f:
            f.write(bytes(400 * 1024))
        self.put("Games.dsk", bytes(800 * 1024))
        self.put("Apps.dsk", bytes(800 * 1024))
        frames, err, code = self.run_mac(0.5)
        self.assertEqual(code, 0)
        self.assertIn("disk1.dsk", err)
        self.assertIn("library disk Apps.dsk (800 KB, read only)", err)
        self.assertLess(err.index("Apps.dsk"), err.index("Games.dsk"))
        self.assertGreater(len(frames), 3)

    def test_mac16_no_server_no_library_but_the_mac_runs(self):
        with open(os.path.join(self.mac, "vMac.ROM"), "wb") as f:
            f.write(test_rom.rom())
        frames, err, code = self.run_mac(0.5, url="http://127.0.0.1:9")
        self.assertEqual(code, 0)
        self.assertIn("can't reach", err)
        self.assertGreater(len(frames), 3)

    @unittest.skipUnless(os.path.exists(os.path.join(ROMS, "vMac.ROM")) and os.path.exists(os.path.join(ROMS, "disk1.dsk")),
                         "needs your Mac Plus ROM and a boot disk in tools/minivmac/roms/")
    def test_mac16_boots_from_a_library_disk(self):
        shutil.copy(os.path.join(ROMS, "vMac.ROM"), self.mac)  # no local disk: it boots off the server
        shutil.copy(os.path.join(ROMS, "disk1.dsk"), os.path.join(self.dir, "System.dsk"))
        frames, err, code = self.run_mac(20)
        self.assertEqual(code, 0, err)
        self.assertGreater(self.lib.reads, 0)
        screen = test_minivmac.Screen(512, 342)
        for head, bits in frames[1:]:
            screen.apply(head, bits)
        # The Finder's desktop: a white menu bar over a grey (half black) desktop.
        bar = sum(screen.bits[10][x] for x in range(512))
        desk = sum(screen.bits[y][x] for y in range(300, 330) for x in range(100, 140))
        self.assertLess(bar, 120, "the menu bar is mostly white")
        self.assertTrue(300 < desk < 900, f"the desktop pattern ({desk} of 1200 black)")


if __name__ == "__main__":
    unittest.main()
