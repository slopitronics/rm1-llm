"""MAC-11 tests: python3 -m unittest tools/mac/test_keytime.py (from the repo root)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from keytime import KeyTimer  # noqa: E402


class KeyTimerTest(unittest.TestCase):
    def test_mac11_a_quick_tap_is_held_long_enough(self):
        k = KeyTimer(min_hold=0.12, gap=0.03)
        k.add(10.0, "ArrowUp", True)
        k.add(10.005, "ArrowUp", False)
        self.assertEqual(k.due(10.005), [("ArrowUp", True)])
        self.assertAlmostEqual(k.next_at(), 10.12)
        self.assertEqual(k.due(10.1), [])
        self.assertEqual(k.due(10.12), [("ArrowUp", False)])

    def test_mac11_a_long_press_is_left_alone(self):
        k = KeyTimer()
        k.add(1.0, "ArrowRight", True)
        k.add(1.5, "ArrowRight", False)
        self.assertEqual(k.due(1.5), [("ArrowRight", True), ("ArrowRight", False)])

    def test_mac11_a_double_tap_stays_two_presses(self):
        k = KeyTimer(min_hold=0.12, gap=0.03)
        for t, down in [(0.0, True), (0.01, False), (0.02, True), (0.03, False)]:
            k.add(t, "ArrowUp", down)
        got = []
        t = 0.0
        while k.next_at() is not None:
            t = k.next_at()
            got += [(round(t, 2), e) for e in k.due(t)]
        self.assertEqual(got, [
            (0.0, ("ArrowUp", True)), (0.12, ("ArrowUp", False)),
            (0.15, ("ArrowUp", True)), (0.27, ("ArrowUp", False)),
        ])

    def test_mac11_other_keys_arent_held_up(self):
        # Up held back; Right pressed meanwhile goes at once (a running jump).
        k = KeyTimer(min_hold=0.12)
        k.add(0.0, "ArrowUp", True)
        k.add(0.01, "ArrowUp", False)
        k.add(0.02, "ArrowRight", True)
        self.assertEqual(k.due(0.02), [("ArrowUp", True), ("ArrowRight", True)])
        self.assertEqual(k.due(0.12), [("ArrowUp", False)])

    def test_mac19_typed_keys_go_one_after_another(self):
        k = KeyTimer()
        k.type(0.0, "KeyH", True)
        k.type(0.0, "KeyI", False)
        k.type(0.0, "KeyI", False)
        got = []
        while k.next_at() is not None:
            t = k.next_at()
            got += [(round(t, 2), e) for e in k.due(t)]
        self.assertEqual(got, [
            (0.0, ("Shift", True)), (0.0, ("KeyH", True)), (0.05, ("KeyH", False)), (0.05, ("Shift", False)),
            (0.08, ("KeyI", True)), (0.13, ("KeyI", False)),
            (0.16, ("KeyI", True)), (0.21, ("KeyI", False)),
        ])


if __name__ == "__main__":
    unittest.main()
