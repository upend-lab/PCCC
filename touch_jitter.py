"""Bounded continuous touch offsets, independent of the UI and transport."""
from __future__ import annotations

import math
import random


class SmoothJitter:
    """Two cascaded low-pass filters driven by soft, irregular random targets.

    ``hz`` is the average target-change rate, not the MOVE packet rate. Exact
    integration keeps the curve independent of tick spacing during normal use.
    Long stalls advance at most 50 ms, avoiding catch-up bursts and large jumps.
    Each instance owns its random stream and must belong to one held touch.
    """

    MAX_STEP = 0.05

    def __init__(self, x: float, y: float, amount: float, hz: float,
                 now: float, *, rng: random.Random | None = None):
        if not all(math.isfinite(v) for v in (x, y, amount, hz, now)):
            raise ValueError("jitter parameters must be finite")
        if not 0 <= x <= 1 or not 0 <= y <= 1 or not 0 <= amount <= .2 or not 1 <= hz <= 60:
            raise ValueError("jitter parameters out of range")
        # Symmetric reduction near edges avoids repeated clipping and edge bias.
        self.radius = (min(amount, x, 1. - x), min(amount, y, 1. - y))
        self.interval = 1. / hz
        # Keep at least ~2 output frames of smoothing even at high target rates.
        self.tau = max(.03, .45 / hz)
        self.last = now
        self.rng = rng if rng is not None else random.Random()
        self.filtered = (0., 0.)
        self.offset = (0., 0.)
        self._retarget()

    def _retarget(self) -> None:
        # Triangular density favours small offsets over extreme ones.
        self.target = tuple(self.rng.triangular(-radius, radius, 0.)
                            for radius in self.radius)
        self.remaining = self.interval * self.rng.uniform(.75, 1.25)

    def sample(self, now: float) -> tuple[float, float]:
        if not math.isfinite(now):
            raise ValueError("jitter time must be finite")
        if now <= self.last:
            return self.offset
        elapsed = min(now - self.last, self.MAX_STEP)
        self.last = now
        while elapsed > 0.:
            dt = min(elapsed, self.remaining)
            a = dt / self.tau
            decay = math.exp(-a)
            first, second = [], []
            for target, filtered, offset in zip(self.target, self.filtered, self.offset):
                first.append(target + (filtered - target) * decay)
                second.append(target + ((offset - target) + (filtered - target) * a) * decay)
            self.filtered, self.offset = tuple(first), tuple(second)
            elapsed -= dt
            self.remaining -= dt
            if self.remaining <= 1e-12:
                self._retarget()
        return self.offset
