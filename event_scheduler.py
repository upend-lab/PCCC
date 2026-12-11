"""Bounded, single-writer input scheduling, independent of hooks and the GUI.

The transport supplies send_touch(), send_keycode(), release_all(), and a fast,
lock-free abort(). Socket send deadlines belong to the transport. A failure
callback runs on the submitting/writer thread: only mark state or request an
emergency stop there; do not wait for other threads.

Batches contain ('touch', action, id, x, y), or ('key', keycode, down).
Four-element (action, id, x, y) touch tuples are accepted too. Batch admission
is atomic; socket writes themselves cannot be transactional. A failed or
partially written batch invalidates and aborts its entire transport session.
"""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field
from itertools import islice
import socket
import threading
import time
from typing import Callable, Iterable


@dataclass(eq=False)
class _Session:
    transport: object
    generation: int
    valid: bool = True
    error: Exception | None = None
    keys: set[int] = field(default_factory=set)


@dataclass
class _Work:
    session: _Session
    events: tuple[tuple, ...]
    ticket: int
    created: float
    completed: int = 0

    @property
    def move(self) -> bool:
        return bool(self.events) and all(event[:2] == ('touch', 'move') for event in self.events)


class EventScheduler:
    def __init__(self, transport=None, *, capacity: int = 8192,
                 move_rate_hz: int = 240,
                 on_failure: Callable[[Exception], None] | None = None,
                 on_error: Callable[[Exception], None] | None = None):
        if capacity < 1:
            raise ValueError('capacity must be positive')
        if on_failure is not None and on_error is not None:
            raise ValueError('use either on_failure or on_error')
        if type(move_rate_hz) is not int or not 0 <= move_rate_hz <= 8000:
            raise ValueError('move_rate_hz must be an integer in 0..8000')
        self.capacity = int(capacity)
        self.move_rate_hz = move_rate_hz
        self._move_interval = 1. / move_rate_hz if move_rate_hz else 0.
        self._next_move_at = 0.
        self._flush_ticket = 0
        self._on_failure = on_failure or on_error
        self._condition = threading.Condition()
        self._queue: deque[_Work] = deque()
        self._queued = 0
        self._inflight: _Work | None = None
        self._generation = 0
        self._ticket = 0
        self._session: _Session | None = None
        self._closing = False
        self._sent = self._coalesced = self._dropped = 0
        # Recent completed work only; timestamps and seconds, bounded even at
        # high polling rates. These measure this process, not phone consumption.
        self._latencies: deque[tuple[float, float, float]] = deque(maxlen=512)
        self._writer = threading.Thread(target=self._run, name='event-writer', daemon=True)
        if transport is not None:
            self._generation = 1
            self._session = _Session(transport, self._generation)
        self._writer.start()

    @staticmethod
    def _abort(transport) -> None:
        # abort() must not acquire the transport's send lock or send releases.
        try:
            abort = getattr(transport, 'abort', None)
            if abort is not None:
                abort()
            else:
                sock = getattr(transport, 'sock', None)
                if sock is not None:
                    sock.shutdown(socket.SHUT_RDWR)
        except Exception:
            pass

    def bind_transport(self, transport) -> int:
        """Discard the old generation; every writer work item keeps its transport.

        Rebinding the current healthy object is a no-op. A new connection must
        use a new transport object, never mutate an object with an old write in
        flight. Binding does not wait for the old socket write to finish.
        """
        with self._condition:
            if self._closing:
                raise RuntimeError('scheduler is closing')
            old = self._session
            if (self._inflight is not None
                    and self._inflight.session is not old
                    and self._inflight.session.transport is transport):
                raise ValueError('transport still has an old write in flight')
            if old is not None and old.transport is transport:
                if old.valid:
                    return old.generation
                raise ValueError('a new session requires a fresh transport object')
            if old is not None:
                old.valid = False
            self._dropped += self._queued
            self._queue.clear()
            self._queued = 0
            self._generation += 1
            self._latencies.clear()
            self._next_move_at = 0.
            self._session = (_Session(transport, self._generation)
                             if transport is not None else None)
            self._condition.notify_all()
            generation = self._generation
        if old is not None:
            self._abort(old.transport)
        return generation

    @staticmethod
    def _normalize(event) -> tuple:
        event = tuple(event)
        if len(event) == 4:
            event = ('touch', *event)
        if len(event) == 5 and event[0] == 'touch':
            _, action, pointer_id, x, y = event
            if action not in ('down', 'move', 'up'):
                raise ValueError(f'unknown touch action: {action}')
            return ('touch', action, int(pointer_id), float(x), float(y))
        if len(event) == 3 and event[0] == 'key':
            return ('key', int(event[1]), bool(event[2]))
        raise ValueError(f'invalid event: {event!r}')

    def submit_touch(self, action: str, pointer_id: int, x: float, y: float) -> bool:
        return self._submit((self._normalize((action, pointer_id, x, y)),))

    def submit_key(self, keycode: int, down: bool = True) -> bool:
        return self._submit((('key', int(keycode), bool(down)),))

    def submit_batch(self, events: Iterable[tuple]) -> bool:
        """Admit a complete tap/key pair, or abort instead of admitting half.

        Input iteration is capped as well as queue storage. Keep batches small;
        an oversized batch invalidates the session, even if composed of MOVEs.
        """
        batch = tuple(self._normalize(event) for event in islice(events, self.capacity + 1))
        return self._submit(batch)

    def _invalidate_locked(self, session: _Session, error: Exception) -> bool:
        if not session.valid:
            return False
        session.valid = False
        session.error = error
        self._dropped += self._queued
        self._queue.clear()
        self._queued = 0
        self._condition.notify_all()
        return True

    def _notify_failure(self, session: _Session, error: Exception) -> None:
        self._abort(session.transport)
        if self._on_failure is not None:
            try:
                self._on_failure(error)
            except Exception:
                # A diagnostic callback must not kill the only writer.
                pass

    def _discard_moves_locked(self) -> int:
        kept = deque(work for work in self._queue if not work.move)
        count = self._queued - sum(len(work.events) for work in kept)
        self._queue = kept
        self._queued -= count
        self._dropped += count
        self._condition.notify_all()
        return count

    def discard_moves(self) -> int:
        """Discard pending MOVE-only work, never mixed batches or in-flight writes."""
        with self._condition:
            return self._discard_moves_locked()

    def _submit(self, events: tuple[tuple, ...], *, discard_moves: bool = False) -> bool:
        failure = None
        with self._condition:
            session = self._session
            if self._closing or session is None or not session.valid:
                self._dropped += len(events)
                return False
            if not events:
                return True
            if discard_moves:
                self._discard_moves_locked()
            now = time.monotonic()
            self._ticket += 1
            work = _Work(session, events, self._ticket, now)
            if work.move and len(events) <= self.capacity:
                # Only MOVE-only work may merge. Any mixed batch, key, DOWN/UP,
                # release or geometry update remains an indivisible barrier.
                trailing = []
                for pending in reversed(self._queue):
                    if not pending.move:
                        break
                    trailing.append(pending)
                latest = {}
                old_count = 0
                for pending in reversed(trailing):
                    old_count += len(pending.events)
                    for event in pending.events:
                        latest.pop(event[2], None)
                        latest[event[2]] = event
                for event in events:
                    latest.pop(event[2], None)
                    latest[event[2]] = event
                merged = tuple(latest.values())
                if self._queued - old_count + len(merged) <= self.capacity:
                    for _ in trailing:
                        self._queue.pop()
                    if trailing:
                        # A flush captured before replacement must still wait.
                        work.ticket = min(pending.ticket for pending in trailing)
                        work.created = min(pending.created for pending in trailing)
                    work.events = merged
                    self._queue.append(work)
                    self._queued += len(merged) - old_count
                    self._coalesced += old_count + len(events) - len(merged)
                    self._condition.notify_all()
                    return True
            if self._queued + len(events) > self.capacity:
                critical = any(event[:2] != ('touch', 'move') for event in events)
                self._dropped += len(events)
                if not critical and len(events) <= self.capacity:
                    return False
                # Accepted MOVEs may be a held pointer's final target. Evicting
                # them to admit an unrelated DOWN/UP leaves the caller's state
                # ahead of the transport, with no future input to repair it.
                # Explicit release/geometry barriers discard obsolete MOVEs above.
                failure = BufferError('critical input queue capacity exceeded')
                self._invalidate_locked(session, failure)
            if failure is None:
                self._queue.append(work)
                self._queued += len(events)
                self._condition.notify_all()
                return True
        self._notify_failure(session, failure)
        return False

    def release_all(self, discard_moves: bool = True) -> bool:
        """Release touch and successfully sent key-downs on the writer."""
        return self._submit((('release',),), discard_moves=discard_moves)

    def update_geometry(self, width: int, height: int) -> bool:
        """Writer barrier: discard old MOVEs, release, then set_video_size()."""
        width, height = int(width), int(height)
        if width <= 0 or height <= 0:
            raise ValueError('geometry dimensions must be positive')
        return self._submit((('geometry', width, height),), discard_moves=True)

    def flush(self, timeout: float | None = None) -> bool:
        """Confirm all work accepted before this call, including an in-flight send.

        This confirms successful transport calls, not Android/game consumption.
        A bind or failure while waiting returns False, never a false success.
        """
        deadline = None if timeout is None else time.monotonic() + max(0, timeout)
        with self._condition:
            generation, target = self._generation, self._ticket
            self._flush_ticket = max(self._flush_ticket, target)
            self._condition.notify_all()
            while True:
                if generation != self._generation or self.failed:
                    return False
                pending = any(work.ticket <= target for work in self._queue)
                pending |= self._inflight is not None and self._inflight.ticket <= target
                if not pending:
                    return True
                if threading.current_thread() is self._writer:
                    return False
                remaining = None if deadline is None else deadline - time.monotonic()
                if remaining is not None and remaining <= 0:
                    return False
                self._condition.wait(remaining)

    def _release(self, session: _Session) -> None:
        result = session.transport.release_all()
        if result is False:
            raise OSError('transport release_all returned False')
        for keycode in sorted(session.keys):
            if session.transport.send_keycode(keycode, False) is False:
                raise OSError('transport key release returned False')
            session.keys.remove(keycode)
            with self._condition:
                self._sent += 1

    def _execute(self, work: _Work) -> None:
        session = work.session
        transport = session.transport  # never re-read self._session inside a send
        send_batch = getattr(transport, 'send_batch', None)
        if callable(send_batch) and all(event[0] in ('touch', 'key') for event in work.events):
            with self._condition:
                if not session.valid:
                    self._dropped += len(work.events)
                    return
            keys = set(session.keys)
            for event in work.events:
                if event[0] == 'key':
                    _, keycode, down = event
                    if down:
                        if keycode not in keys and len(keys) >= self.capacity:
                            raise BufferError('pressed key registry capacity exceeded')
                        keys.add(keycode)
                    else:
                        keys.discard(keycode)
            if send_batch(work.events) is False:
                raise OSError('transport send_batch returned False')
            session.keys = keys
            work.completed = len(work.events)
            with self._condition:
                self._sent += work.completed
            return
        for index, event in enumerate(work.events):
            with self._condition:
                if not session.valid:
                    self._dropped += len(work.events) - index
                    return
            kind = event[0]
            if kind == 'touch':
                result = transport.send_touch(*event[1:])
            elif kind == 'key':
                _, keycode, down = event
                if down and keycode not in session.keys and len(session.keys) >= self.capacity:
                    raise BufferError('pressed key registry capacity exceeded')
                result = transport.send_keycode(keycode, down)
                if result is not False:
                    if down:
                        session.keys.add(keycode)
                    else:
                        session.keys.discard(keycode)
            else:
                self._release(session)
                if kind == 'geometry':
                    # Another thread may have rebound during release_all().
                    with self._condition:
                        if not session.valid:
                            return
                    result = transport.set_video_size(*event[1:])
                else:
                    result = None
            if result is False:
                raise OSError(f'transport {kind} returned False')
            work.completed += 1
            if kind in ('touch', 'key'):
                with self._condition:
                    self._sent += 1

    def _run(self) -> None:
        while True:
            final = False
            with self._condition:
                while not self._queue and not self._closing:
                    self._condition.wait()
                if self._queue:
                    first = self._queue[0]
                    delay = self._next_move_at - time.monotonic()
                    # Raw reports keep updating the mapping immediately. Only
                    # pure absolute MOVE targets wait briefly for a newer target.
                    # Lifecycle/key barriers and explicit flush bypass pacing;
                    # never move a pending target across a DOWN/UP or reset.
                    if (first.move and delay > 0. and not self._closing
                            and first.ticket > self._flush_ticket
                            and all(pending.move for pending in self._queue)):
                        self._condition.wait(delay)
                        continue
                    work = self._queue.popleft()
                    self._queued -= len(work.events)
                    if work.move:
                        now = time.monotonic()
                        self._next_move_at = max(now, self._next_move_at) + self._move_interval
                elif self._session is not None and self._session.valid:
                    self._ticket += 1
                    work = _Work(self._session, (('release',),), self._ticket, time.monotonic())
                    final = True
                else:
                    self._condition.notify_all()
                    return
                self._inflight = work
            started = time.monotonic()
            try:
                self._execute(work)
            except Exception as error:
                with self._condition:
                    self._dropped += len(work.events) - work.completed
                    notify = self._invalidate_locked(work.session, error)
                if notify:
                    self._notify_failure(work.session, error)
            finally:
                finished = time.monotonic()
                with self._condition:
                    if (work.session is self._session and work.session.valid
                            and work.completed == len(work.events)
                            and all(event[0] in ('touch', 'key') for event in work.events)):
                        self._latencies.append((finished, max(0., started - work.created),
                                                max(0., finished - started)))
                    self._inflight = None
                    self._condition.notify_all()
            if final:
                return

    def close(self, timeout: float | None = 1.0) -> bool:
        """Stop admission, drop pending MOVEs, drain/release, and join by deadline.

        On expiry abort the session and return False. A broken transport may
        leave a daemon writer until its own send deadline; close still returns
        on time. Calling from a failure callback only requests shutdown.
        """
        with self._condition:
            self._closing = True
            self._discard_moves_locked()
            self._condition.notify_all()
        if threading.current_thread() is self._writer:
            return False
        self._writer.join(None if timeout is None else max(0, timeout))
        if not self._writer.is_alive():
            return not self.failed
        with self._condition:
            session = self._session
            error = TimeoutError('scheduler close deadline exceeded')
            notify = session is not None and self._invalidate_locked(session, error)
        if notify:
            self._notify_failure(session, error)
        return False

    @property
    def failed(self) -> bool:
        with self._condition:
            return self._session is not None and self._session.error is not None

    @property
    def error(self) -> Exception | None:
        with self._condition:
            return self._session.error if self._session is not None else None

    @property
    def generation(self) -> int:
        with self._condition:
            return self._generation

    @property
    def pending_count(self) -> int:
        """Number of queued plus in-flight commands (queue capacity excludes in-flight)."""
        with self._condition:
            return self._queued + (len(self._inflight.events) if self._inflight else 0)

    @property
    def oldest_age(self) -> float:
        """Age in seconds, including in-flight work; zero when idle."""
        with self._condition:
            created = [work.created for work in self._queue]
            if self._inflight is not None:
                created.append(self._inflight.created)
            return max(0.0, time.monotonic() - min(created)) if created else 0.0

    def latency_snapshot(self) -> dict[str, float | int]:
        """Last 512 completed batches within 5 seconds; p95 in milliseconds.

        Queue age starts at the earliest merged work (a conservative backlog
        measure). Send time is a whole batch's transport calls, not a remote ACK.
        In-flight stalls remain visible through oldest_age/pending_count.
        """
        cutoff = time.monotonic() - 5.
        with self._condition:
            samples = [sample for sample in self._latencies if sample[0] >= cutoff]
        if not samples:
            return {'samples': 0, 'queue_p95_ms': 0., 'send_p95_ms': 0.}
        index = (95 * len(samples) + 99) // 100 - 1
        return {
            'samples': len(samples),
            'queue_p95_ms': sorted(sample[1] for sample in samples)[index] * 1000.,
            'send_p95_ms': sorted(sample[2] for sample in samples)[index] * 1000.,
        }

    @property
    def sent_events(self) -> int:
        with self._condition:
            return self._sent

    @property
    def coalesced_events(self) -> int:
        with self._condition:
            return self._coalesced

    @property
    def dropped_events(self) -> int:
        with self._condition:
            return self._dropped
