"""TerminalWriter: the only code that puts text into the console.

* Appends through a QTextCursor (no whole-document rewrites).
* Typewriter effect is a queue drained in chunks per frame, so typing cost
  is linear; any key or click finishes it at once.
* Live lines rewrite a single block (used for "Blocks processed").
* Output sticks to the bottom only if the reader is already at the bottom.
"""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field
from typing import Optional

from PyQt6.QtCore import QElapsedTimer, QObject, QTimer, pyqtSignal
from PyQt6.QtGui import QTextBlock, QTextCharFormat, QTextCursor
from PyQt6.QtWidgets import QPlainTextEdit

from neu import tokens as T

TYPE_LIMIT = 2500       # longer output is printed instantly


def _fmt(color, bold=False) -> QTextCharFormat:
    f = QTextCharFormat()
    f.setForeground(color)
    if bold:
        f.setFontWeight(650)
    return f


STYLES = {
    "plain": _fmt(T.CRT_TEXT),
    "muted": _fmt(T.CRT_MUTED),
    "dim": _fmt(T.CRT_DIM),
    "prompt": _fmt(T.CRT_TEXT, bold=True),
    "lamp": _fmt(T.CRT_AMBER),
    "error": _fmt(T.CRT_ERROR),
    "success": _fmt(T.CRT_BRIGHT, bold=True),
    "path": _fmt(T.CRT_BRIGHT),
    "key": _fmt(T.CRT_MUTED),
    "head": _fmt(T.CRT_BRIGHT, bold=True),
    "banner": _fmt(T.CRT_TEXT),
}


@dataclass
class _Item:
    spans: list                      # [(text, style)]
    typed: bool = False
    speed: int = 300                 # chars per second
    op: Optional[str] = None         # None | "clear" | "live"
    live: Optional["LiveLine"] = None
    started: bool = False
    pos: int = 0                     # span index while typing
    offset: int = 0                  # char offset within span


class LiveLine:
    """A line that can be rewritten in place."""
    def __init__(self, writer: "TerminalWriter", style: str):
        self._writer = writer
        self.style = style
        self.block: Optional[QTextBlock] = None
        self.generation = -1
        self.text = ""

    def update(self, text: str, style: Optional[str] = None) -> None:
        self.text = text
        if style:
            self.style = style
        self._writer._rewrite(self)


def progress_text(processed: int, total: int, width: int = 24) -> str:
    """A retro text bar: [██████······]  42%"""
    frac = 0.0 if total <= 0 else max(0.0, min(1.0, processed / total))
    filled = int(round(frac * width))
    return f"[{'█' * filled}{'·' * (width - filled)}]  {int(round(frac * 100)):>3}%"


class TerminalWriter(QObject):
    typing_changed = pyqtSignal(bool)

    def __init__(self, view: QPlainTextEdit):
        super().__init__(view)
        self.view = view
        self.doc = view.document()
        self.queue: deque[_Item] = deque()
        self.timer = QTimer(self)
        self.timer.setInterval(16)
        self.timer.timeout.connect(self._pump)
        self.clock = QElapsedTimer()
        self.typing_enabled = True
        self._generation = 0
        self._typing = False
        self._lines = 0
        self._follow = True
        self._mark_next = False
        sb = view.verticalScrollBar()
        sb.valueChanged.connect(self._on_scroll)
        sb.rangeChanged.connect(self._on_range)

    # -- public API ----------------------------------------------------------
    def line(self, text="", style: str = "plain", typed: bool = False, speed: int = 300) -> None:
        self.spans([(str(text), style)], typed=typed, speed=speed)

    def spans(self, spans: list, typed: bool = False, speed: int = 300) -> None:
        total = sum(len(t) for t, _ in spans)
        typed = typed and self.typing_enabled and total <= TYPE_LIMIT
        self.queue.append(_Item(list(spans), typed=typed, speed=speed))
        self._kick()

    def error(self, text: str) -> None:
        self.line(text, "error")

    def success(self, text: str) -> None:
        self.line(text, "success")

    def muted(self, text: str) -> None:
        self.line(text, "muted")

    def command(self, text: str, prompt: str = "›") -> None:
        self.spans([(f"{prompt} ", "prompt"), (text, "plain")])

    def kv(self, rows: list, indent: int = 2, value_style: str = "plain") -> None:
        if not rows:
            return
        width = max(len(k) for k, _ in rows) + 3
        for k, v in rows:
            self.spans([(" " * indent + k.ljust(width), "muted"), (str(v), value_style)])

    def blank(self) -> None:
        self.line("")

    def mark(self) -> None:
        """Start a new "latest output" section at the next line (draws the separator)."""
        self.queue.append(_Item([], op="mark"))
        self._kick()

    def clear(self) -> None:
        self.queue.clear()
        self.queue.append(_Item([], op="clear"))
        self._kick()

    def live(self, style: str = "muted") -> LiveLine:
        live = LiveLine(self, style)
        self.queue.append(_Item([], op="live", live=live))
        self._kick()
        return live

    def skip(self) -> None:
        """Finish any typing instantly."""
        for item in self.queue:
            item.typed = False
        self._pump()

    @property
    def typing(self) -> bool:
        return self._typing

    # -- internals -------------------------------------------------------------
    def _kick(self) -> None:
        if not self.timer.isActive():
            self.clock.start()
            self.timer.start()
        self._pump()

    # Follow mode: stay pinned to the newest line unless the reader scrolled up.
    def _on_scroll(self, value: int) -> None:
        sb = self.view.verticalScrollBar()
        self._follow = value >= sb.maximum() - 4

    def _on_range(self, _lo: int, hi: int) -> None:
        if self._follow:
            self.view.verticalScrollBar().setValue(hi)

    def scroll_to_end(self) -> None:
        self._follow = True
        sb = self.view.verticalScrollBar()
        sb.setValue(sb.maximum())

    def _cursor_end(self) -> QTextCursor:
        c = QTextCursor(self.doc)
        c.movePosition(QTextCursor.MoveOperation.End)
        return c

    def _new_block(self, c: QTextCursor) -> None:
        if self._lines > 0:
            c.insertBlock()
        self._lines += 1
        if self._mark_next:
            self._mark_next = False
            if hasattr(self.view, "set_marker"):
                self.view.set_marker(c.block())

    def _pump(self) -> None:
        elapsed = max(16, self.clock.restart()) if self.clock.isValid() else 16
        budget_for_typing = None
        while self.queue:
            item = self.queue[0]
            if item.op == "clear":
                self.view.clear()
                self._lines = 0
                self._follow = True
                self._generation += 1
                if hasattr(self.view, "set_marker"):
                    self.view.set_marker(None)
                self.queue.popleft()
                continue
            if item.op == "mark":
                self._mark_next = True
                self.queue.popleft()
                continue
            c = self._cursor_end()
            if item.op == "live":
                self._new_block(c)
                item.live.block = c.block()
                item.live.generation = self._generation
                c.insertText(item.live.text, STYLES.get(item.live.style, STYLES["plain"]))
                self.queue.popleft()
                continue
            if not item.started:
                self._new_block(c)
                item.started = True
            if not item.typed:
                while item.pos < len(item.spans):
                    text, style = item.spans[item.pos]
                    c.insertText(text[item.offset:], STYLES.get(style, STYLES["plain"]))
                    item.pos += 1
                    item.offset = 0
                self.queue.popleft()
                continue
            # typed: spend this frame's budget, then wait for the next tick
            if budget_for_typing is None:
                budget_for_typing = max(1, int(item.speed * elapsed / 1000))
            while budget_for_typing > 0 and item.pos < len(item.spans):
                text, style = item.spans[item.pos]
                chunk = text[item.offset:item.offset + budget_for_typing]
                c.insertText(chunk, STYLES.get(style, STYLES["plain"]))
                item.offset += len(chunk)
                budget_for_typing -= len(chunk)
                if item.offset >= len(text):
                    item.pos += 1
                    item.offset = 0
            if item.pos >= len(item.spans):
                self.queue.popleft()
                continue
            break
        typing = bool(self.queue) and any(i.typed for i in self.queue)
        if typing != self._typing:
            self._typing = typing
            self.typing_changed.emit(typing)
        if not self.queue:
            self.timer.stop()

    def _rewrite(self, live: LiveLine) -> None:
        if live.block is None or live.generation != self._generation or not live.block.isValid():
            return
        c = QTextCursor(live.block)
        c.movePosition(QTextCursor.MoveOperation.StartOfBlock)
        c.movePosition(QTextCursor.MoveOperation.EndOfBlock, QTextCursor.MoveMode.KeepAnchor)
        c.insertText(live.text, STYLES.get(live.style, STYLES["plain"]))
