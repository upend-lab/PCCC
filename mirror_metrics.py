"""Immutable snapshots of scrcpy's measured FPS and renderer information."""
from dataclasses import dataclass, replace
import re
import time


@dataclass(frozen=True)
class MirrorMetrics:
    fps: float | None = None
    skipped: int = 0
    renderer: str = ""
    encoder: str = ""
    width: int = 0
    height: int = 0
    sampled_at: float = 0.

    def update(self, line: str, *, now: float | None = None) -> "MirrorMetrics":
        fps = re.search(r"\b(\d+(?:\.\d+)?) fps(?:\s*\(\+(\d+) frames skipped\))?", line)
        if fps:
            return replace(self, fps=float(fps[1]), skipped=int(fps[2] or 0),
                           sampled_at=time.monotonic() if now is None else now)
        texture = re.search(r"\bTexture:\s*(\d+)x(\d+)", line)
        if texture:
            return replace(self, width=int(texture[1]), height=int(texture[2]))
        renderer = re.search(r"\bRenderer:\s*(\S+)", line)
        if renderer:
            return replace(self, renderer=renderer[1])
        encoder = re.search(r"\bUsing video encoder:\s*'([^']+)'", line)
        if encoder:
            return replace(self, encoder=encoder[1])
        return self

    def summary(self, *, now: float | None = None) -> str:
        clock = time.monotonic() if now is None else now
        if self.fps is None:
            text = "投屏帧率待采样"
        elif clock - self.sampled_at > 3.:
            text = "投屏帧率暂无新样本"
        else:
            text = f"实测 {self.fps:g} FPS · 跳过 {self.skipped} 帧/采样"
        if self.width and self.height:
            text = f"{self.width}×{self.height} · " + text
        if self.renderer:
            text += f" · {self.renderer}"
        return text
