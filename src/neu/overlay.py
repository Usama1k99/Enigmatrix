"""Toast and confirm sheet."""
from __future__ import annotations

from PyQt6.QtCore import QEasingCurve, QPointF, QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QFontMetrics, QPainter
from PyQt6.QtWidgets import QGridLayout, QHBoxLayout, QVBoxLayout, QWidget

from . import tokens as T
from .controls import NeuButton, label
from .surface import Animated, paint_raised

KIND_COLOR = {"success": T.VERIFIED, "error": T.FAULT, "info": T.LAMP}


class Toast(QWidget, Animated):
    """A raised note that rises from the bottom edge of its host."""
    action_clicked = pyqtSignal()

    def __init__(self, host: QWidget):
        super().__init__(host)
        self.host = host
        self.t = 0.0
        self.kind = "info"
        self.text = ""
        self.m = 16
        self.action = NeuButton("", "ghost", parent=self)
        self.action.clicked.connect(self._on_action)
        self.action.hide()
        self.close_btn = NeuButton("", "icon-flat", icon="close", parent=self, tooltip="Dismiss")
        self.close_btn.clicked.connect(self.dismiss)
        self.hide_timer = QTimer(self)
        self.hide_timer.setSingleShot(True)
        self.hide_timer.timeout.connect(self.dismiss)
        self._cb = None
        self.has_action = False
        self.text_h = 20
        self.hide()

    def show_message(self, text: str, kind: str = "info", action: str = "", callback=None, ms: int = 5000):
        self.text, self.kind, self._cb = text, kind, callback
        self.action.setText(action)
        self.has_action = bool(action)
        self.action.setVisible(self.has_action)
        self._layout()
        self.show()
        self.raise_()
        self._anim("t", 1.0, T.DUR_TOAST)
        self.hide_timer.start(ms)

    def _on_action(self):
        if self._cb:
            self._cb()
        self.dismiss()

    def dismiss(self):
        self.hide_timer.stop()
        self._anim("t", 0.0, T.DUR_TOAST)
        QTimer.singleShot(T.dur(T.DUR_TOAST) + 20, lambda: self.hide() if self.t < 0.05 else None)

    def _set_anim_value(self, name, v):
        super()._set_anim_value(name, v)
        if name == "t":
            self._place()

    # Sized for a narrow host: the text wraps (up to three lines) and the action
    # button sits on its own row under it, so nothing gets cut off.
    def _text_width(self) -> int:
        return self.width() - 2 * self.m - 40 - 48

    def _layout(self):
        w = max(200, self.host.width() - 8)
        self.resize(w, 100)
        fm = QFontMetrics(T.ui_font(14, 500))
        flags = int(Qt.TextFlag.TextWordWrap)
        th = fm.boundingRect(0, 0, self._text_width(), 1000, flags, self.text).height()
        th = min(th, fm.lineSpacing() * 3)
        self.text_h = th
        body_h = max(56, th + 30) + (38 if self.has_action else 0)
        self.resize(w, body_h + 2 * self.m)
        self.close_btn.setGeometry(self.width() - self.m - 44, self.m + 10, 36, 36)
        if self.has_action:
            bh = self.action.sizeHint()
            self.action.setGeometry(self.m + 30, self.m + body_h - bh.height() - 6, bh.width(), bh.height())
        self._place()

    def _place(self):
        x = max(0, (self.host.width() - self.width()) // 2)
        y = self.host.height() - self.height() + int((1 - self.t) * 24)
        self.move(x, y)
        self.update()

    def enterEvent(self, e):
        self.hide_timer.stop()

    def leaveEvent(self, e):
        if self.isVisible() and self.t > 0.5:
            self.hide_timer.start(2500)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setOpacity(self.t)
        body = QRectF(self.rect()).adjusted(self.m, self.m, -self.m, -self.m)
        paint_raised(p, body, 14, 2, 1.0)
        color = KIND_COLOR.get(self.kind, T.LAMP)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(T.alpha(color, 0.25))
        dot = QPointF(body.x() + 22, body.y() + 15 + QFontMetrics(T.ui_font(14, 500)).lineSpacing() / 2)
        p.drawEllipse(dot, 8, 8)
        p.setBrush(color)
        p.drawEllipse(dot, 4, 4)
        p.setPen(T.ETCHED)
        p.setFont(T.ui_font(14, 500))
        text_rect = QRectF(body.x() + 40, body.y() + 15, self._text_width(), self.text_h)
        p.drawText(text_rect, int(Qt.TextFlag.TextWordWrap), self.text)


class ConfirmSheet(QWidget, Animated):
    """A raised panel that rises in place of the action keys to confirm a run."""
    accepted = pyqtSignal()
    rejected = pyqtSignal()

    def __init__(self, parent=None):
        super().__init__(parent)
        self.t = 0.0
        self.m = 12
        outer = QVBoxLayout(self)
        outer.setContentsMargins(self.m + 18, self.m + 16, self.m + 18, self.m + 12)
        outer.setSpacing(10)
        self.title = label("", 16, 650)
        outer.addWidget(self.title)
        self.grid = QGridLayout()
        self.grid.setHorizontalSpacing(14)
        self.grid.setVerticalSpacing(5)
        outer.addLayout(self.grid)
        self.note = label("", 12, 400, T.LAMP, wrap=True)
        self.note.hide()
        outer.addWidget(self.note)
        row = QHBoxLayout()
        row.setSpacing(0)
        self.cancel = NeuButton("Cancel", "secondary")
        self.go = NeuButton("", "primary")
        self.go.h = 46
        row.addWidget(self.cancel)
        row.addWidget(self.go, 1)
        outer.addLayout(row)
        self.cancel.clicked.connect(self.rejected.emit)
        self.go.clicked.connect(self.accepted.emit)
        self.setMaximumHeight(0)
        self.hide()

    def open(self, title: str, rows: list, go_text: str, note: str = ""):
        while self.grid.count():
            w = self.grid.takeAt(0).widget()
            if w:
                w.deleteLater()
        for i, (k, v) in enumerate(rows):
            kl = label(k, 12, 400, T.PATINA)
            vl = label(str(v), 13, 500, T.ETCHED)
            vl.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            fm = QFontMetrics(vl.font())
            vl.setText(fm.elidedText(str(v), Qt.TextElideMode.ElideMiddle, 230))
            vl.setToolTip(str(v))
            self.grid.addWidget(kl, i, 0, Qt.AlignmentFlag.AlignTop)
            self.grid.addWidget(vl, i, 1)
        self.grid.setColumnStretch(1, 1)
        self.title.setText(title)
        self.go.setText(go_text)
        self.note.setText(note)
        self.note.setVisible(bool(note))
        self.show()
        self.setMaximumHeight(0)
        self.layout().activate()
        self._target = self.layout().sizeHint().height()
        self._anim("t", 1.0, T.DUR_SHEET)
        QTimer.singleShot(0, self.go.setFocus)

    def close_sheet(self):
        self._anim("t", 0.0, T.DUR_SHEET)
        QTimer.singleShot(T.dur(T.DUR_SHEET) + 20, lambda: self.hide() if self.t < 0.05 else None)

    def _set_anim_value(self, name, v):
        super()._set_anim_value(name, v)
        if name == "t":
            target = getattr(self, "_target", self.sizeHint().height())
            h = int(target * self.t)
            self.setMaximumHeight(h if self.t < 0.999 else 16777215)
            self.setMinimumHeight(h if self.t > 0.001 else 0)

    def keyPressEvent(self, e):
        if e.key() == Qt.Key.Key_Escape:
            self.rejected.emit()
        else:
            super().keyPressEvent(e)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setOpacity(min(1.0, self.t * 1.4))
        paint_raised(p, QRectF(self.rect()).adjusted(self.m, self.m, -self.m, -self.m), T.RADIUS_PANEL, 2, self.t)
