"""Validated, immutable scrcpy video settings independent of the controller."""
from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class VideoSettings:
    """Video limits; zero size/FPS preserve native size or unlimited FPS."""

    max_size: int = 0
    max_fps: int = 60
    bitrate_mbps: int = 32
    low_latency: bool = True

    def __post_init__(self) -> None:
        if type(self.max_size) is not int:
            raise ValueError("max_size 必须是整数（长边像素，0 表示原生分辨率）")
        if self.max_size != 0 and not 320 <= self.max_size <= 8192:
            raise ValueError("max_size 必须为 0 或 320..8192（长边像素）")
        if type(self.max_fps) is not int:
            raise ValueError("max_fps 必须是整数（0 表示不限帧率）")
        if not 0 <= self.max_fps <= 240:
            raise ValueError("max_fps 必须在 0..240 范围内（0 表示不限帧率）")
        if type(self.bitrate_mbps) is not int:
            raise ValueError("bitrate_mbps 必须是整数（Mbps）")
        if not 1 <= self.bitrate_mbps <= 200:
            raise ValueError("bitrate_mbps 必须在 1..200 范围内（Mbps）")
        if type(self.low_latency) is not bool:
            raise ValueError("low_latency 必须是布尔值")

    @classmethod
    def from_dict(cls, value: dict) -> VideoSettings:
        """Load known fields only, retaining defaults for missing fields."""
        if not isinstance(value, dict):
            raise ValueError("投屏配置 value 必须是字典（dict）")
        names = ("max_size", "max_fps", "bitrate_mbps", "low_latency")
        return cls(**{name: value[name] for name in names if name in value})

    def to_dict(self) -> dict:
        return {
            "max_size": self.max_size,
            "max_fps": self.max_fps,
            "bitrate_mbps": self.bitrate_mbps,
            "low_latency": self.low_latency,
        }

    def summary(self) -> str:
        size = "原生" if self.max_size == 0 else f"长边{self.max_size}px"
        fps = "不限帧" if self.max_fps == 0 else f"{self.max_fps}FPS上限"
        return f"{size} / {fps} / {self.bitrate_mbps}Mbps"

    def cli_args(self) -> list[str]:
        """Request realtime encoding and expose actual rendering statistics.

        MediaCodec hints may be ignored by an encoder; they are requests, not
        proof of an end-to-end latency guarantee. Compatibility mode omits them.
        """
        args = ["--video-codec=h264", f"--video-bit-rate={self.bitrate_mbps}M",
                "--video-buffer=0", "--print-fps", "--verbosity=debug"]
        if self.max_size > 0:
            args.append(f"--max-size={self.max_size}")
        if self.max_fps > 0:
            args.append(f"--max-fps={self.max_fps}")
        if self.low_latency:
            args.append("--video-codec-options=max-bframes=0,latency=0,priority=0")
        return args
