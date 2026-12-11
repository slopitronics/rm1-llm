"""MAC-11: key presses held long enough for a game to see them (plan C12, specs/mac.md).

Games read the keyboard once a tick (Prince of Persia: ~12 a second). A tap on the tablet can
reach the emulator as a key down and up a few milliseconds apart, and the game misses it, or
Wi-Fi can shorten a press. So each press is held at least `min_hold` seconds here, and the next
event for the same key waits at least `gap` after a release: a quick double tap stays two
presses. Other keys aren't held up. Standard library only, so it is tested on the dev box:
    python3 -m unittest tools/mac/test_keytime.py
"""
import heapq
import itertools


class KeyTimer:
    def __init__(self, min_hold: float = 0.12, gap: float = 0.03):
        self.min_hold, self.gap = min_hold, gap
        self.ready: dict[str, float] = {}  # key → earliest time its next event may happen
        self.heap: list[tuple[float, int, str, bool]] = []
        self.n = itertools.count()  # keeps events of the same time in arrival order
        self.typing = 0.0  # MAC-19: when the next typed key may go down

    def type(self, now: float, key: str, shift: bool, hold: float = 0.05, gap: float = 0.03):
        """MAC-19: a typed key (handwriting read by the model): one after another, Shift (if
        wanted) and the key down for `hold`, then up, `gap` before the next typed key."""
        keys = [key] + (["Shift"] if shift else [])
        t = max([now, self.typing] + [self.ready.get(k, 0.0) for k in keys])
        if shift:
            self._push(t, "Shift", True)
        self._push(t, key, True)
        self._push(t + hold, key, False)
        if shift:
            self._push(t + hold, "Shift", False)
        self.typing = t + hold + gap
        for k in keys:
            self.ready[k] = self.typing

    def _push(self, due: float, key: str, down: bool):
        heapq.heappush(self.heap, (due, next(self.n), key, down))

    def add(self, now: float, key: str, down: bool):
        due = max(now, self.ready.get(key, 0.0))
        self.ready[key] = due + (self.min_hold if down else self.gap)
        heapq.heappush(self.heap, (due, next(self.n), key, down))

    def due(self, now: float) -> list[tuple[str, bool]]:
        """The events whose time has come, in order."""
        out = []
        while self.heap and self.heap[0][0] <= now:
            _, _, key, down = heapq.heappop(self.heap)
            out.append((key, down))
        return out

    def next_at(self) -> float | None:
        return self.heap[0][0] if self.heap else None

    def clear(self):
        self.ready.clear()
        self.heap.clear()
        self.typing = 0.0
