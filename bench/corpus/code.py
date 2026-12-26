"""Rate limiter with a sliding window, backed by an in-memory store."""

from __future__ import annotations

import threading
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Callable, Deque, Dict, Optional


@dataclass
class Window:
    """Timestamps of recent requests for one client."""

    hits: Deque[float] = field(default_factory=deque)
    lock: threading.Lock = field(default_factory=threading.Lock)


class RateLimitExceeded(Exception):
    def __init__(self, retry_after: float) -> None:
        super().__init__(f"rate limit exceeded, retry after {retry_after:.2f}s")
        self.retry_after = retry_after


class SlidingWindowLimiter:
    """Allow at most `limit` calls per `period` seconds for each key.

    The limiter keeps one deque of timestamps per key. Old timestamps are
    dropped on every call, so memory use is bounded by `limit` per active key.
    """

    def __init__(
        self,
        limit: int,
        period: float,
        clock: Callable[[], float] = time.monotonic,
    ) -> None:
        if limit <= 0:
            raise ValueError("limit must be positive")
        if period <= 0:
            raise ValueError("period must be positive")
        self.limit = limit
        self.period = period
        self._clock = clock
        self._windows: Dict[str, Window] = {}
        self._global_lock = threading.Lock()

    def _window_for(self, key: str) -> Window:
        with self._global_lock:
            window = self._windows.get(key)
            if window is None:
                window = Window()
                self._windows[key] = window
            return window

    def check(self, key: str) -> None:
        """Record a call for `key` or raise RateLimitExceeded."""
        now = self._clock()
        window = self._window_for(key)
        with window.lock:
            cutoff = now - self.period
            while window.hits and window.hits[0] <= cutoff:
                window.hits.popleft()
            if len(window.hits) >= self.limit:
                retry_after = window.hits[0] + self.period - now
                raise RateLimitExceeded(max(retry_after, 0.0))
            window.hits.append(now)

    def remaining(self, key: str) -> int:
        """Number of calls `key` can still make in the current window."""
        now = self._clock()
        window = self._window_for(key)
        with window.lock:
            cutoff = now - self.period
            live = sum(1 for t in window.hits if t > cutoff)
            return max(self.limit - live, 0)

    def reset(self, key: Optional[str] = None) -> None:
        """Forget the history of one key, or of every key."""
        with self._global_lock:
            if key is None:
                self._windows.clear()
            else:
                self._windows.pop(key, None)

    def prune(self) -> int:
        """Drop keys with no recent calls. Returns the number removed."""
        now = self._clock()
        removed = 0
        with self._global_lock:
            for key in list(self._windows):
                window = self._windows[key]
                if not window.hits or window.hits[-1] <= now - self.period:
                    del self._windows[key]
                    removed += 1
        return removed


def limited(limiter: SlidingWindowLimiter, key_fn: Callable[..., str]):
    """Decorator that applies `limiter` to a function, keyed by `key_fn`."""

    def decorator(func):
        def wrapper(*args, **kwargs):
            limiter.check(key_fn(*args, **kwargs))
            return func(*args, **kwargs)

        wrapper.__name__ = func.__name__
        wrapper.__doc__ = func.__doc__
        return wrapper

    return decorator
