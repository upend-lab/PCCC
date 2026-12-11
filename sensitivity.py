"""Measured desktop-to-touch sensitivity alignment (no guessed game yaw constants).

Both cm/360 measurements must use the same mouse DPI. Camera/touch acceleration
must be disabled. Desktop setting changes are modelled as a linear multiplier.
The saved baseline is immutable across repeated target-setting changes.
"""
from __future__ import annotations

import math
from collections.abc import Mapping
from dataclasses import asdict, dataclass

GAMES = {"delta_force": "三角洲行动 / Delta Force（实测校准）", "custom": "自定义端游（实测校准）"}
ALIGNMENT_KEY = "desktop_alignment"


def positive(value, label, maximum=1e9):
    if isinstance(value, bool):
        raise ValueError(f"{label}须为有限正数")
    try:
        number = float(value)
    except (ValueError, TypeError, OverflowError):
        raise ValueError(f"{label}须为有限正数") from None
    if not math.isfinite(number) or not 0 < number <= maximum:
        raise ValueError(f"{label}须大于 0 且不超过 {maximum:g}")
    return number


@dataclass(frozen=True)
class DesktopAlignment:
    game: str
    reference_sensitivity: float
    reference_cm360: float
    target_sensitivity: float
    project_cm360: float
    base_x: float
    base_y: float

    def __post_init__(self):
        if not isinstance(self.game, str) or self.game not in GAMES:
            raise ValueError("请选择三角洲行动或自定义端游")
        for key, label in (
            ("reference_sensitivity", "端游测量时的灵敏度"),
            ("reference_cm360", "端游转一圈距离"),
            ("target_sensitivity", "目标端游灵敏度"),
            ("project_cm360", "项目转一圈距离"),
            ("base_x", "基准水平系数"), ("base_y", "基准垂直系数"),
        ):
            value = positive(getattr(self, key), label, 1 if key.startswith("base_") else 1e9)
            if key.startswith("base_") and value < 1e-12:
                raise ValueError(f"{label}须至少为 1e-12")
            object.__setattr__(self, key, value)
        # Validate derived values as well (tiny denominators may overflow).
        try:
            derived = (self.target_cm360, *self.gains)
        except (ZeroDivisionError, OverflowError):
            raise ValueError("换算结果超出范围，请检查测量值") from None
        for value in derived:
            if not math.isfinite(value) or value <= 0:
                raise ValueError("换算结果超出范围，请检查测量值")
        if any(not 1e-12 <= value <= 1 for value in self.gains):
            raise ValueError("换算后的滑动系数须位于 1e-12..1，请检查测量值")

    @property
    def target_cm360(self):
        return self.reference_cm360 * (self.reference_sensitivity / self.target_sensitivity)

    @property
    def gains(self):
        factor = self.project_cm360 / self.target_cm360
        return self.base_x * factor, self.base_y * factor

    def to_dict(self):
        return asdict(self)

    @classmethod
    def from_dict(cls, data):
        if not isinstance(data, Mapping):
            raise ValueError("端游校准参数须为对象")
        try:
            return cls(**dict(data))
        except (TypeError, ZeroDivisionError, OverflowError) as exc:
            raise ValueError("端游校准参数缺失或格式无效") from exc

    def apply_to(self, mouse):
        """Return a detached mouse section; normal runtime still consumes sx/sy."""
        result = dict(mouse)
        sx, sy = self.gains
        result.update(sensitivity=sx, sensitivity_x=sx, sensitivity_y=sy)
        result[ALIGNMENT_KEY] = self.to_dict()
        return result


def active_alignment(mouse):
    """Ignore stale calibration after an external/manual edit of effective gains."""
    data = mouse.get(ALIGNMENT_KEY)
    if data is None:
        return None
    alignment = DesktopAlignment.from_dict(data)
    for key, expected in zip(("sensitivity_x", "sensitivity_y"), alignment.gains):
        actual = mouse.get(key, mouse.get("sensitivity", .0003))
        if not math.isclose(actual, expected, rel_tol=1e-9, abs_tol=1e-15):
            return None
    return alignment
