"""Painting raised and inset surfaces, and the animated base widget."""
from __future__ import annotations

from PyQt6.QtCore import QEasingCurve, QPointF, QRectF, Qt, QVariantAnimation, pyqtProperty
from PyQt6.QtGui import QColor, QLinearGradient, QPainter, QPen
from PyQt6.QtWidgets import QWidget

from . import tokens as T
from .shadows import inner_shadow, outer_shadow, rgba, rounded_path


def paint_raised(p: QPainter, rect: QRectF, radius: float, level: int = 1,
                 amount: float = 1.0, fill: QColor | None = None) -> None:
    """A surface standing out of the bench. ``amount`` 0..1 scales the relief."""
    off, blur, la, da = T.RAISE[level]
    w, h = max(1, int(rect.width())), max(1, int(rect.height()))
    amount = max(0.0, min(1.0, amount))
    if amount > 0.01:
        o = off * amount
        dark = outer_shadow(w, h, radius, blur, rgba(T.BENCH_SHADE, da))
        light = outer_shadow(w, h, radius, blur, rgba(T.BENCH_LIT, la))
        pad = int(blur) + 2
        p.save()
        p.setOpacity(p.opacity() * amount)
        p.drawPixmap(QPointF(rect.x() - pad + o, rect.y() - pad + o), dark)
        p.drawPixmap(QPointF(rect.x() - pad - o, rect.y() - pad - o), light)
        p.restore()
    base = fill or T.BENCH
    g = QLinearGradient(rect.topLeft(), rect.bottomRight())
    g.setColorAt(0, T.mix(base, T.BENCH_LIT, 0.35 * amount))
    g.setColorAt(1, T.mix(base, T.BENCH_SHADE, 0.18 * amount))
    path = rounded_path(rect, radius)
    p.fillPath(path, g)
    edge = QLinearGradient(rect.topLeft(), rect.bottomLeft())
    edge.setColorAt(0, T.alpha(T.mix(T.BENCH_LIT, T.ETCHED, 0.12), 0.9))
    edge.setColorAt(1, T.alpha(T.BENCH_SHADE, 0.7))
    p.setPen(QPen(edge, 1))
    p.drawPath(rounded_path(rect.adjusted(0.5, 0.5, -0.5, -0.5), radius))


def paint_inset(p: QPainter, rect: QRectF, radius: float, level: int = 1,
                amount: float = 1.0, fill: QColor | None = None) -> None:
    """A well sunk into the bench."""
    off, blur, la, da = T.INSET[level]
    w, h = max(1, int(rect.width())), max(1, int(rect.height()))
    amount = max(0.0, min(1.0, amount))
    path = rounded_path(rect, radius)
    p.fillPath(path, fill or T.WELL)
    if amount > 0.01:
        dark = inner_shadow(w, h, radius, blur, off, off, rgba(T.BENCH_SHADE, da))
        light = inner_shadow(w, h, radius, blur, -off, -off, rgba(T.BENCH_LIT, la))
        p.save()
        p.setOpacity(p.opacity() * amount)
        p.drawPixmap(rect.topLeft(), dark)
        p.drawPixmap(rect.topLeft(), light)
        p.restore()
    edge = QLinearGradient(rect.topLeft(), rect.bottomLeft())
    edge.setColorAt(0, T.alpha(T.BENCH_SHADE, 0.9))
    edge.setColorAt(1, T.alpha(T.BENCH_LIT, 0.9))
    p.setPen(QPen(edge, 1))
    p.drawPath(rounded_path(rect.adjusted(0.5, 0.5, -0.5, -0.5), radius))


def paint_depth(p: QPainter, rect: QRectF, radius: float, depth: float, level: int = 1,
                fill: QColor | None = None) -> None:
    """depth > 0 raised, depth < 0 inset, 0 flat."""
    if depth >= 0:
        paint_raised(p, rect, radius, level, depth, fill)
    else:
        paint_inset(p, rect, radius, 1, -depth, fill or T.mix(T.WELL, T.BENCH, 0.4))


def paint_focus_ring(p: QPainter, rect: QRectF, radius: float, opacity: float = 1.0,
                     color: QColor | None = None) -> None:
    if opacity <= 0.01:
        return
    p.save()
    pen = QPen(T.alpha(color or T.LAMP, 0.95 * opacity), 2)
    p.setPen(pen)
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.drawPath(rounded_path(rect.adjusted(-3, -3, 3, 3), radius + 3))
    p.restore()


class Animated:
    """Mixin: animate a float attribute with a QVariantAnimation."""
    def _anim(self, name: str, target: float, ms: int, curve=QEasingCurve.Type.OutCubic):
        anims = self.__dict__.setdefault("_anims", {})
        a = anims.get(name)
        if a is None:
            a = QVariantAnimation(self)
            a.valueChanged.connect(lambda v, n=name: self._set_anim_value(n, v))
            anims[name] = a
        a.stop()
        ms = T.dur(ms)
        current = getattr(self, name)
        if ms <= 0 or abs(current - target) < 1e-3:
            self._set_anim_value(name, target)
            return
        a.setDuration(ms)
        a.setEasingCurve(QEasingCurve(curve))
        a.setStartValue(float(current))
        a.setEndValue(float(target))
        a.start()

    def _set_anim_value(self, name, v):
        setattr(self, name, float(v))
        self.update()


class Surface(QWidget, Animated):
    """Base for neumorphic widgets. ``reveal`` (0..1) drives the launch extrusion."""
    def __init__(self, parent=None):
        super().__init__(parent)
        self.reveal = 1.0
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, False)

    def _get_reveal(self):
        return self.reveal

    def _set_reveal(self, v):
        self.reveal = float(v)
        self.update()

    revealValue = pyqtProperty(float, fget=_get_reveal, fset=_set_reveal)
