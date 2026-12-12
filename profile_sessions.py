"""Coordinate editing identity and disk revisions independently of Tk."""
from pathlib import Path
import threading
from typing import NamedTuple

from profile_store import ProfileConflictError, profile_revision, save_profile


class ProfileSession(NamedTuple):
    path: Path
    generation: int
    sequence: int
    revision: str | None


class ProfileSessions:
    def __init__(self, path: Path):
        self.path = path.resolve()
        self.generation = 0
        self.sequence = 0
        self._lock = threading.RLock()

    def activate(self, path: Path) -> None:
        with self._lock:
            self.path = path.resolve()
            self.generation += 1
            self.sequence += 1

    def new(self) -> ProfileSession:
        with self._lock:
            revision = profile_revision(self.path)
            self.sequence += 1
            return ProfileSession(self.path, self.generation, self.sequence, revision)

    def current(self, session: ProfileSession) -> bool:
        with self._lock:
            return session[:3] == (self.path, self.generation, self.sequence)

    def save(self, session: ProfileSession, profile):
        with self._lock:
            if not self.current(session):
                raise ProfileConflictError("方案或编辑窗口已变化，请重新打开编辑器后保存")
            return save_profile(session.path, profile, expected_revision=session.revision)
