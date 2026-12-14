"""A sunken 0-100 % progress track for the side panel."""
from __future__ import annotations

import time

from PyQt6.QtCore import QRectF, Qt, QTimer
from PyQt6.QtGui import QLinearGradient, QPainter
from PyQt6.QtWidgets import QWidget

from . import tokens as T
from .shadows import rounded_path
from .surface import paint_inset


class ProgressMeter(QWidget):
    """Label and percent on one line, a sunken track with an amber fill below."""

    def __init__(self, parent=None):
        super().__init__(parent)
        self.label = ""
        self.target = 0.0        # 0..1 as reported
        self.shown = 0.0         # 0..1 as drawn (eases toward target)
        self.state = "idle"      # idle | running | done | failed
        self.started = 0.0
        self.ended = 0.0
        self.timer = QTimer(self)
        self.timer.setInterval(16)
        self.timer.timeout.connect(self._tick)
        self.setFixedHeight(58)

    def start(self, label: str):
        self.label, self.target, self.shown = label, 0.0, 0.0
        self.state = "running"
        self.started = time.time()
        self.timer.start()
        self.update()

    def set_progress(self, processed: int, total: int):
        if total > 0:
            self.target = max(self.target, min(1.0, processed / total))
            if not self.timer.isActive():
                self.timer.start()

    def finish(self, ok: bool):
        self.state = "done" if ok else "failed"
        self.ended = time.time()
        if ok:
            self.target = 1.0
        self.timer.start()

    @property
    def percent(self) -> int:
        return int(round(self.target * 100))

    def _tick(self):
        if T.motion():
            self.shown += (self.target - self.shown) * 0.22
            if abs(self.target - self.shown) < 0.002:
                self.shown = self.target
        else:
            self.shown = self.target
        self.update()
        if self.state != "running" and self.shown == self.target:
            self.timer.stop()

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        w = self.width()
        color = {"done": T.VERIFIED, "failed": T.FAULT}.get(self.state, T.LAMP)
        # top line: label left, percent right
        p.setFont(T.ui_font(13, 500))
        p.setPen(T.PATINA)
        status = {"done": "Done", "failed": "Failed"}.get(self.state, self.label)
        if self.state in ("done", "failed") and self.ended:
            status = f"{status} in {self.ended - self.started:.1f} s"
        p.drawText(QRectF(4, 0, w - 70, 22), Qt.AlignmentFlag.AlignVCenter,
                   p.fontMetrics().elidedText(status, Qt.TextElideMode.ElideMiddle, w - 74))
        p.setFont(T.ui_font(15, 700))
        p.setPen(color if self.state != "running" else T.ETCHED)
        p.drawText(QRectF(w - 70, 0, 66, 22), Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight,
                   f"{int(round(self.shown * 100))}%")
        # track
        track = QRectF(2, 30, w - 4, 18)
        paint_inset(p, track, 9, 1, 1.0)
        inner = track.adjusted(4, 4, -4, -4)
        fw = inner.width() * self.shown
        if fw >= 1:
            fill = QRectF(inner.x(), inner.y(), max(fw, inner.height()), inner.height())
            g = QLinearGradient(fill.topLeft(), fill.bottomLeft())
            g.setColorAt(0, T.mix(color, T.ETCHED, 0.25))
            g.setColorAt(1, color)
            p.fillPath(rounded_path(fill, inner.height() / 2), g)
