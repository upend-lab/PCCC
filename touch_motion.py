"""Validated touch timing and bounded, interruption-safe motion curves."""
from dataclasses import dataclass, asdict
import math
from collections.abc import Mapping


@dataclass(frozen=True)
class TouchMotion:
    tap_ms: float = 32.
    joystick_ms: float = 45.
    look_lift_ms: float = 12.
    look_idle_ms: float = 140.

    def __post_init__(self):
        for name, maximum in (('tap_ms', 250), ('joystick_ms', 200),
                              ('look_lift_ms', 80), ('look_idle_ms', 2000)):
            value = getattr(self, name)
            if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or not 0 <= value <= maximum:
                raise ValueError(f'{name} 必须为 0..{maximum} 毫秒的有限数字')

    @classmethod
    def from_dict(cls, value):
        if not isinstance(value, Mapping) or set(value) - set(cls.__dataclass_fields__):
            raise ValueError('touch_motion 参数不支持')
        return cls(**value)

    def to_dict(self):
        return asdict(self)


MOTION_PRESETS = {
    '响应优先': TouchMotion(0, 0, 0, 0),
    '自然均衡': TouchMotion(),
    '柔和平滑': TouchMotion(48, 80, 20, 180),
}


class TouchTransition:
    """Finite smoothstep transition; retarget from the current position."""
    def __init__(self, position, now):
        self.start = self.target = tuple(position)
        self.started = now
        self.duration = 0.

    def sample(self, now):
        progress = 1. if self.duration <= 0 else max(0., min(1., (now - self.started) / self.duration))
        weight = progress * progress * (3. - 2. * progress)
        return tuple(a + (b - a) * weight for a, b in zip(self.start, self.target))

    def move_to(self, target, now, duration):
        target = tuple(target)
        if target != self.target:
            self.start = self.sample(now)
            self.target, self.started, self.duration = target, now, duration
        return self.sample(now)
