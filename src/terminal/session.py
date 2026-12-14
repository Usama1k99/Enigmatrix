"""Terminal session state that doesn't depend on Qt: working folder and history."""
from __future__ import annotations

import os
from typing import Callable, Optional

from cfg import CMD_HISTORY_LIMIT


class History:
    def __init__(self, entries: list[str] | None = None, limit: int = CMD_HISTORY_LIMIT,
                 on_change: Optional[Callable[[list[str]], None]] = None):
        self.limit = limit
        self.entries: list[str] = list(entries or [])[-limit:]
        self.on_change = on_change
        self._cursor = len(self.entries)
        self._prefix = ""

    def add(self, line: str) -> None:
        line = line.strip()
        self.reset_cursor()
        if not line or (self.entries and self.entries[-1] == line):
            return
        self.entries.append(line)
        if len(self.entries) > self.limit:
            del self.entries[0]
        self._cursor = len(self.entries)
        if self.on_change:
            self.on_change(self.entries)

    def clear(self) -> None:
        self.entries.clear()
        self.reset_cursor()
        if self.on_change:
            self.on_change(self.entries)

    def reset_cursor(self, prefix: str = "") -> None:
        self._cursor = len(self.entries)
        self._prefix = prefix

    def previous(self, current: str) -> Optional[str]:
        """Older entry. The text typed before the first press acts as a prefix filter."""
        if self._cursor == len(self.entries):
            self._prefix = current
        i = self._cursor - 1
        while i >= 0:
            if self.entries[i].startswith(self._prefix) and self.entries[i] != current:
                self._cursor = i
                return self.entries[i]
            i -= 1
        return None

    def next(self) -> str:
        i = self._cursor + 1
        while i < len(self.entries):
            if self.entries[i].startswith(self._prefix):
                self._cursor = i
                return self.entries[i]
            i += 1
        self._cursor = len(self.entries)
        return self._prefix

    def suggest(self, prefix: str) -> Optional[str]:
        """Most recent entry that extends ``prefix`` (for the inline ghost text)."""
        if not prefix:
            return None
        for entry in reversed(self.entries):
            if entry.startswith(prefix) and entry != prefix:
                return entry
        return None

    def search(self, needle: str, before: Optional[int] = None) -> tuple[Optional[int], Optional[str]]:
        """Reverse search: newest entry containing ``needle`` older than ``before``."""
        start = (len(self.entries) if before is None else before) - 1
        for i in range(start, -1, -1):
            if needle and needle.lower() in self.entries[i].lower():
                return i, self.entries[i]
        return None, None


class Session:
    def __init__(self, history: History, cwd: Optional[str] = None):
        self.history = history
        self.cwd = os.path.abspath(cwd or os.getcwd())
        self.prev_cwd: Optional[str] = None

    def resolve(self, path: str) -> str:
        path = os.path.expandvars(os.path.expanduser(path))
        return os.path.abspath(os.path.join(self.cwd, path))

    def change_dir(self, target: str) -> str:
        if target == "-":
            if not self.prev_cwd:
                raise ValueError("No previous folder yet")
            full = self.prev_cwd
        else:
            full = self.resolve(target)
        if not os.path.isdir(full):
            raise ValueError(f"No such folder: \"{target}\"")
        self.prev_cwd, self.cwd = self.cwd, full
        return full
