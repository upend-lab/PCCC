"""Pure transforms: physical client pixels -> video -> current device display.

All public normalized coordinates use closed [0, 1] extents. Pixel conversion
uses [0, width - 1], including 1-pixel displays. Callers supply client coordinates
and client dimensions in the same DPI-scaled physical units. Geometry instances
are immutable, so controller can replace one after its writer release barrier.
"""
from __future__ import annotations

import math
from dataclasses import dataclass


def _positive_size(size: tuple[int, int]) -> None:
    if len(size) != 2 or any(isinstance(n, bool) or not isinstance(n, int) or n <= 0 for n in size):
        raise ValueError("size must contain two positive integers")


def _unit(value: float) -> float:
    value = float(value)
    if not math.isfinite(value):
        raise ValueError("coordinates must be finite")
    return min(1.0, max(0.0, value))


@dataclass(frozen=True)
class CoordinateMapper:
    device_size: tuple[int, int]
    video_size: tuple[int, int]
    rotation: int = 0
    crop: tuple[int, int, int, int] | None = None

    def __post_init__(self) -> None:
        _positive_size(self.device_size)
        _positive_size(self.video_size)
        if self.rotation not in (0, 90, 180, 270):
            raise ValueError("rotation must be clockwise 0, 90, 180 or 270 degrees")
        if self.crop is not None:
            if len(self.crop) != 4 or any(isinstance(n, bool) or not isinstance(n, int) for n in self.crop):
                raise ValueError("crop must be integer (left, top, width, height)")
            left, top, width, height = self.crop
            if (left < 0 or top < 0 or width <= 0 or height <= 0
                    or left + width > self.device_size[0]
                    or top + height > self.device_size[1]):
                raise ValueError("crop must fit within device display")

    def content_rect(self, client_width: float, client_height: float) -> tuple[float, float, float, float]:
        """Aspect-fit video rectangle (left, top, width, height), with black bars."""
        if (not math.isfinite(client_width) or not math.isfinite(client_height)
                or client_width <= 0 or client_height <= 0):
            raise ValueError("client dimensions must be finite and positive")
        vw, vh = self.video_size
        scale = min(client_width / vw, client_height / vh)
        width, height = vw * scale, vh * scale
        return (client_width - width) / 2, (client_height - height) / 2, width, height

    def client_to_video(self, x: float, y: float, client_width: float,
                        client_height: float) -> tuple[float, float] | None:
        if not math.isfinite(x) or not math.isfinite(y):
            raise ValueError("coordinates must be finite")
        left, top, width, height = self.content_rect(client_width, client_height)
        if x < left or x > left + width or y < top or y > top + height:
            return None
        return _unit((x - left) / width), _unit((y - top) / height)

    def video_to_device(self, x: float, y: float) -> tuple[float, float]:
        """Undo clockwise video rotation, then place crop in device pixels.

        crop is specified before rotation in current device display coordinates;
        video_size is the final encoded (possibly downscaled/rotated) extent.
        """
        x, y = _unit(x), _unit(y)
        if self.rotation == 90:
            x, y = y, 1 - x
        elif self.rotation == 180:
            x, y = 1 - x, 1 - y
        elif self.rotation == 270:
            x, y = 1 - y, x
        if self.crop is not None:
            left, top, width, height = self.crop
            dw, dh = self.device_size
            x = (left + x * (width - 1)) / (dw - 1) if dw > 1 else 0.0
            y = (top + y * (height - 1)) / (dh - 1) if dh > 1 else 0.0
        return x, y

    def client_to_device(self, x: float, y: float, client_width: float,
                         client_height: float) -> tuple[float, float] | None:
        point = self.client_to_video(x, y, client_width, client_height)
        return None if point is None else self.video_to_device(*point)

    @staticmethod
    def pixel_position(x: float, y: float, width: int, height: int) -> tuple[int, int]:
        _positive_size((width, height))
        return round(_unit(x) * (width - 1)), round(_unit(y) * (height - 1))

    def device_pixels(self, x: float, y: float) -> tuple[int, int]:
        """Quantize normalized device coordinates, preserving inclusive edges."""
        return self.pixel_position(x, y, *self.device_size)
