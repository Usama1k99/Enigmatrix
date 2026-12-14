"""Neumorphic controls: keycaps, buttons, chips, wells, fields and the mode rocker.

Pressable things stick out (raised); things that hold data sink in (wells).
"""
from __future__ import annotations

from PyQt6.QtCore import QEasingCurve, QPointF, QRectF, QSize, Qt, pyqtSignal
from PyQt6.QtGui import QColor, QFontMetrics, QPainter, QPen
from PyQt6.QtWidgets import (QAbstractButton, QFrame, QHBoxLayout, QLineEdit, QSizePolicy,
                             QWidget)

from . import tokens as T
from .shadows import rounded_path
from .surface import Animated, paint_depth, paint_focus_ring, paint_inset, paint_raised

VARIANTS = {
    # name: (level, radius, height, font px, weight, margin)
    "keycap": (2, T.RADIUS_KEYCAP, 54, 16, 650, 12),
    "primary": (2, T.RADIUS_KEYCAP, 54, 16, 650, 12),
    "secondary": (1, T.RADIUS_CONTROL, 36, 13, 600, 8),
    "ghost": (0, T.RADIUS_CONTROL, 30, 13, 500, 4),
    "icon": (1, 999, 34, 15, 400, 8),
    "icon-flat": (0, 8, 28, 14, 400, 2),
}


class NeuButton(QAbstractButton, Animated):
    hovered = pyqtSignal(bool)

    def __init__(self, text: str = "", variant: str = "secondary", icon: str | None = None,
                 parent=None, tooltip: str = ""):
        super().__init__(parent)
        self.variant = variant
        self.level, self.radius, self.h, self.px, self.weight, self.m = VARIANTS[variant]
        self.icon_glyph = T.ICON.get(icon, icon) if icon else None
        self.setText(text)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.depth = 1.0 if self.level else 0.0
        self.hover = 0.0
        self.focus_op = 0.0
        self.reveal = 1.0
        self.lit = 0.0
        if tooltip:
            self.setToolTip(tooltip)
        self.setSizePolicy(QSizePolicy.Policy.Expanding if variant in ("keycap", "primary")
                           else QSizePolicy.Policy.Fixed, QSizePolicy.Policy.Fixed)
        self.pressed.connect(lambda: self._anim("depth", self._rest_depth(pressed=True), T.DUR_PRESS_IN))
        self.released.connect(lambda: self._anim("depth", self._rest_depth(), T.DUR_PRESS_OUT,
                                                 QEasingCurve.Type.OutBack))
        self.toggled.connect(lambda _: self._anim("depth", self._rest_depth(), T.DUR_TOGGLE))

    # -- geometry --------------------------------------------------------------
    def sizeHint(self) -> QSize:
        if self.variant in ("icon", "icon-flat"):
            return QSize(self.h + 2 * self.m, self.h + 2 * self.m)
        fm = QFontMetrics(T.ui_font(self.px, self.weight))
        w = fm.horizontalAdvance(self.text()) + (34 if self.level else 16)
        if self.icon_glyph:
            w += 24
        return QSize(w + 2 * self.m, self.h + 2 * self.m)

    def minimumSizeHint(self) -> QSize:
        return self.sizeHint() if self.variant not in ("keycap", "primary") else QSize(80, self.h + 2 * self.m)

    def body(self) -> QRectF:
        return QRectF(self.rect()).adjusted(self.m, self.m, -self.m, -self.m)

    # -- state -----------------------------------------------------------------
    def _rest_depth(self, pressed: bool = False) -> float:
        if not self.level:
            return -0.5 if pressed else 0.0
        if not self.isEnabled():
            return 0.12
        if pressed or (self.isCheckable() and self.isChecked()):
            return -0.8
        return 1.0

    def changeEvent(self, e):
        super().changeEvent(e)
        if e.type() == e.Type.EnabledChange:
            self._anim("depth", self._rest_depth(), T.DUR_TOGGLE)

    def enterEvent(self, e):
        self._anim("hover", 1.0, 140)
        self.hovered.emit(True)
        super().enterEvent(e)

    def leaveEvent(self, e):
        self._anim("hover", 0.0, 200)
        self.hovered.emit(False)
        super().leaveEvent(e)

    def focusInEvent(self, e):
        if e.reason() in (Qt.FocusReason.TabFocusReason, Qt.FocusReason.BacktabFocusReason,
                          Qt.FocusReason.ShortcutFocusReason):
            self._anim("focus_op", 1.0, T.DUR_FOCUS)
        super().focusInEvent(e)

    def focusOutEvent(self, e):
        self._anim("focus_op", 0.0, T.DUR_FOCUS)
        super().focusOutEvent(e)

    def keyPressEvent(self, e):
        if e.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter) and self.isEnabled():
            self.animateClick()
            return
        super().keyPressEvent(e)

    # -- paint -----------------------------------------------------------------
    def legend_color(self) -> QColor:
        if not self.isEnabled():
            return T.DIM
        if self.variant == "primary":
            return T.mix(T.LAMP, T.ETCHED, 0.15 * (1 - self.hover))
        if self.isCheckable() and self.isChecked():
            return T.ETCHED
        if self.variant in ("ghost", "icon-flat"):
            return T.mix(T.PATINA, T.ETCHED, self.hover)
        return T.mix(T.mix(T.ETCHED, T.PATINA, 0.15), T.ETCHED, self.hover)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setOpacity(self.reveal if self.reveal < 1 else 1.0)
        body = self.body()
        if self.level:
            paint_depth(p, body, self.radius, self.depth * self.reveal, self.level)
        elif self.depth < -0.01 or self.hover > 0.01:
            if self.depth < -0.01:
                paint_inset(p, body, self.radius, 1, -self.depth)
            else:
                p.fillPath(rounded_path(body, self.radius), T.alpha(T.BENCH_LIT, 0.35 * self.hover))
        if self.lit > 0.01:
            p.setPen(QPen(T.alpha(T.LAMP, 0.8 * self.lit), 1.5))
            p.drawPath(rounded_path(body.adjusted(1, 1, -1, -1), self.radius))
        shift = 1.0 if self.depth < 0 else 0.0
        text_rect = body.translated(0, shift)
        p.setPen(self.legend_color())
        if self.icon_glyph and not self.text():
            p.setFont(T.icon_font(self.px))
            p.drawText(text_rect, Qt.AlignmentFlag.AlignCenter, self.icon_glyph)
        elif self.icon_glyph:
            fm = QFontMetrics(T.ui_font(self.px, self.weight))
            total = 22 + fm.horizontalAdvance(self.text())
            x = text_rect.center().x() - total / 2
            p.setFont(T.icon_font(self.px - 1))
            p.drawText(QRectF(x, text_rect.y(), 18, text_rect.height()), Qt.AlignmentFlag.AlignCenter, self.icon_glyph)
            p.setFont(T.ui_font(self.px, self.weight))
            p.drawText(QRectF(x + 22, text_rect.y(), total, text_rect.height()),
                       Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignLeft, self.text())
        else:
            p.setFont(T.ui_font(self.px, self.weight))
            p.drawText(text_rect, Qt.AlignmentFlag.AlignCenter, self.text())
        paint_focus_ring(p, body, self.radius, self.focus_op)


class NeuChip(NeuButton):
    """A raised pill for an RSA key. Checked = pressed in with a lit lamp."""
    def __init__(self, name: str, tag: str, parent=None):
        super().__init__(name, "secondary", parent=parent)
        self.tag = tag
        self.radius = 999
        self.h = 32
        self.dim = 0.0
        self.setCheckable(True)
        self.setSizePolicy(QSizePolicy.Policy.Preferred, QSizePolicy.Policy.Fixed)

    def set_dimmed(self, dimmed: bool, reason: str = ""):
        self._anim("dim", 1.0 if dimmed else 0.0, 160)
        self.setToolTip(reason if dimmed else self.text())

    def sizeHint(self) -> QSize:
        fm = QFontMetrics(T.ui_font(13, 500))
        return QSize(fm.horizontalAdvance(self.text()) + 74 + 2 * self.m, self.h + 2 * self.m)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setOpacity(1.0 - 0.6 * self.dim)
        body = self.body()
        paint_depth(p, body, self.radius, self.depth * self.reveal, 1)
        checked = self.isChecked()
        # lamp
        cx, cy = body.x() + 16, body.center().y()
        lamp = T.LAMP if checked else T.DIM
        if checked:
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(T.alpha(T.LAMP, 0.25))
            p.drawEllipse(QPointF(cx, cy), 7, 7)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(lamp)
        p.drawEllipse(QPointF(cx, cy), 3.5, 3.5)
        # tag
        p.setFont(T.mono_font(11, 600))
        p.setPen(T.LAMP if self.tag == "pub" else T.PATINA)
        p.drawText(QRectF(body.x() + 28, body.y(), 30, body.height()), Qt.AlignmentFlag.AlignVCenter, self.tag)
        p.setFont(T.ui_font(13, 600 if checked else 500))
        p.setPen(T.ETCHED if checked else T.mix(T.PATINA, T.ETCHED, 0.4 + 0.6 * self.hover))
        fm = QFontMetrics(p.font())
        text_rect = QRectF(body.x() + 58, body.y(), body.width() - 70, body.height())
        p.drawText(text_rect, Qt.AlignmentFlag.AlignVCenter,
                   fm.elidedText(self.text(), Qt.TextElideMode.ElideMiddle, int(text_rect.width())))
        paint_focus_ring(p, body, self.radius, self.focus_op)


class NeuWell(QFrame, Animated):
    """An inset container. ``lit`` lights its rim (drop target / focus)."""
    def __init__(self, parent=None, level: int = 1, radius: int = T.RADIUS_CONTROL, margin: int = 0,
                 fill: QColor | None = None):
        super().__init__(parent)
        self.fill = fill
        self.accent = None          # focus-ring colour; None = amber
        self.level = level
        self.radius = radius
        self.m = margin
        self.lit = 0.0
        self.focus_op = 0.0
        self.reveal = 1.0
        self.sink = 1.0
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, False)

    def body(self) -> QRectF:
        return QRectF(self.rect()).adjusted(self.m, self.m, -self.m, -self.m)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        body = self.body()
        paint_inset(p, body, self.radius, self.level, self.reveal * self.sink, self.fill)
        accent = self.accent or T.LAMP
        if self.lit > 0.01:
            p.setPen(QPen(T.alpha(accent, 0.85 * self.lit), 1.5))
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.drawPath(rounded_path(body.adjusted(1, 1, -1, -1), self.radius))
        paint_focus_ring(p, body, self.radius, self.focus_op, accent)


class _FieldEdit(QLineEdit):
    focus_changed = pyqtSignal(bool)

    def focusInEvent(self, e):
        super().focusInEvent(e)
        self.focus_changed.emit(True)

    def focusOutEvent(self, e):
        super().focusOutEvent(e)
        self.focus_changed.emit(False)


class NeuField(NeuWell):
    """A single-line text input sunk into the bench, with optional trailing icon buttons."""
    def __init__(self, placeholder: str = "", mono: bool = False, parent=None, margin: int = 4):
        super().__init__(parent, level=1, radius=T.RADIUS_CONTROL, margin=margin)
        self.edit = _FieldEdit(self)
        self.edit.setPlaceholderText(placeholder)
        self.edit.setFrame(False)
        self.edit.setFont(T.mono_font(15) if mono else T.ui_font(14))
        self.edit.setStyleSheet(
            f"QLineEdit {{ background: transparent; color: {T.ETCHED.name()}; border: none;"
            f" selection-background-color: {T.alpha(T.LAMP, 0.35).name(QColor.NameFormat.HexArgb)};"
            f" selection-color: {T.ETCHED.name()}; padding: 0; }}")
        pal = self.edit.palette()
        pal.setColor(pal.ColorRole.PlaceholderText, T.DIM)
        self.edit.setPalette(pal)
        self.edit.focus_changed.connect(lambda f: self._anim("focus_op", 1.0 if f else 0.0, T.DUR_FOCUS))
        self.row = QHBoxLayout(self)
        self.row.setContentsMargins(margin + 12, margin + 2, margin + 4, margin + 2)
        self.row.setSpacing(0)
        self.row.addWidget(self.edit, 1)
        self.setFixedHeight(44 + 2 * margin)
        self.setFocusProxy(self.edit)

    def add_button(self, icon: str, tooltip: str) -> NeuButton:
        b = NeuButton("", "icon-flat", icon=icon, tooltip=tooltip)
        b.setFocusPolicy(Qt.FocusPolicy.TabFocus)
        self.row.addWidget(b)
        return b

    def text(self) -> str:
        return self.edit.text()

    def shake(self):
        from PyQt6.QtCore import QPropertyAnimation, QPoint
        if not T.motion():
            return
        a = QPropertyAnimation(self, b"pos", self)
        start = self.pos()
        a.setDuration(240)
        for t, dx in ((0, 0), (0.2, -3), (0.45, 3), (0.7, -2), (1.0, 0)):
            a.setKeyValueAt(t, start + QPoint(dx, 0))
        a.start()
        self._shake = a


class NeuRocker(QWidget, Animated):
    """Two-position rocker switch (e.g. Panel | Terminal) in a well."""
    changed = pyqtSignal(int)

    def __init__(self, labels=("Panel", "Terminal"), icons=("panel", "terminal"), parent=None):
        super().__init__(parent)
        self.labels = labels
        self.icons = icons
        self.index = 0
        self.pos_t = 0.0
        self.hover = -1
        self.focus_op = 0.0
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.setMouseTracking(True)
        self.setFixedHeight(46)
        self.setMinimumWidth(200)

    def set_index(self, i: int, animate: bool = True, emit: bool = False):
        i = 1 if i else 0
        changed = i != self.index
        self.index = i
        self._anim("pos_t", float(i), T.DUR_RAIL if animate else 0, QEasingCurve.Type.InOutCubic)
        if changed and emit:
            self.changed.emit(i)

    def mousePressEvent(self, e):
        self.set_index(0 if e.position().x() < self.width() / 2 else 1, emit=True)

    def mouseMoveEvent(self, e):
        h = 0 if e.position().x() < self.width() / 2 else 1
        if h != self.hover:
            self.hover = h
            self.update()

    def leaveEvent(self, e):
        self.hover = -1
        self.update()

    def keyPressEvent(self, e):
        if e.key() in (Qt.Key.Key_Left, Qt.Key.Key_Right, Qt.Key.Key_Space, Qt.Key.Key_Return):
            self.set_index(1 - self.index, emit=True)
        else:
            super().keyPressEvent(e)

    def focusInEvent(self, e):
        if e.reason() in (Qt.FocusReason.TabFocusReason, Qt.FocusReason.BacktabFocusReason):
            self._anim("focus_op", 1.0, T.DUR_FOCUS)

    def focusOutEvent(self, e):
        self._anim("focus_op", 0.0, T.DUR_FOCUS)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        well = QRectF(self.rect()).adjusted(2, 2, -2, -2)
        paint_inset(p, well, 14, 1)
        half = (well.width() - 8) / 2
        thumb = QRectF(well.x() + 4 + half * self.pos_t, well.y() + 4, half, well.height() - 8)
        paint_raised(p, thumb, 11, 1, 0.9)
        for i, label in enumerate(self.labels):
            seg = QRectF(well.x() + 4 + half * i, well.y() + 4, half, well.height() - 8)
            active = 1.0 - abs(self.pos_t - i)
            color = T.mix(T.mix(T.PATINA, T.ETCHED, 0.5 if self.hover == i else 0), T.ETCHED, active)
            fm = QFontMetrics(T.ui_font(13, 600))
            total = 20 + fm.horizontalAdvance(label)
            x = seg.center().x() - total / 2
            p.setPen(T.mix(color, T.LAMP, active))
            p.setFont(T.icon_font(13))
            p.drawText(QRectF(x, seg.y(), 16, seg.height()), Qt.AlignmentFlag.AlignCenter, T.ICON[self.icons[i]])
            p.setPen(color)
            p.setFont(T.ui_font(13, 600))
            p.drawText(QRectF(x + 20, seg.y(), total, seg.height()), Qt.AlignmentFlag.AlignVCenter, label)
        paint_focus_ring(p, well, 14, self.focus_op)


def label(text: str = "", px: int = 13, weight: int = 400, color: QColor | None = None,
          mono: bool = False, wrap: bool = False):
    from PyQt6.QtWidgets import QLabel
    lb = QLabel(text)
    lb.setFont(T.mono_font(px, weight) if mono else T.ui_font(px, weight))
    lb.setStyleSheet(f"color: {(color or T.ETCHED).name()}; background: transparent;")
    lb.setWordWrap(wrap)
    return lb
