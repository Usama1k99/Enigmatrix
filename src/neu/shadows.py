"""Soft shadows for neumorphic relief, rendered once and cached.

QSS has no box-shadow and QGraphicsDropShadowEffect allows one shadow per
widget, so relief is painted from cached pixmaps: an alpha mask of the shape
is blurred with three box passes in numpy (close to a Gaussian), tinted, and
reused for every paint at that size.
"""
from __future__ import annotations

from functools import lru_cache

import numpy as np
from PyQt6.QtCore import QRectF, Qt
from PyQt6.QtGui import QColor, QImage, QPainter, QPainterPath, QPixmap


def rounded_path(rect: QRectF, radius: float) -> QPainterPath:
    r = min(radius, rect.height() / 2, rect.width() / 2)
    path = QPainterPath()
    path.addRoundedRect(rect, r, r)
    return path


def _box_blur(a: np.ndarray, r: int) -> np.ndarray:
    if r < 1:
        return a
    k = 2 * r + 1
    for axis in (0, 1):
        pad = [(0, 0), (0, 0)]
        pad[axis] = (r + 1, r)
        p = np.pad(a, pad, mode="constant")
        c = np.cumsum(p, axis=axis, dtype=np.float32)
        if axis == 0:
            a = (c[k:] - c[:-k]) / k
        else:
            a = (c[:, k:] - c[:, :-k]) / k
    return a


def _blur(a: np.ndarray, radius: float) -> np.ndarray:
    # three box passes ≈ gaussian with sigma ≈ radius / 2
    r = max(1, int(round(radius / 3)))
    for _ in range(3):
        a = _box_blur(a, r)
    return a


def _mask(w: int, h: int, draw) -> np.ndarray:
    img = QImage(w, h, QImage.Format.Format_Grayscale8)
    img.fill(0)
    p = QPainter(img)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor(255, 255, 255))
    draw(p)
    p.end()
    ptr = img.constBits()
    ptr.setsize(img.sizeInBytes())
    arr = np.frombuffer(ptr, dtype=np.uint8).reshape(h, img.bytesPerLine())[:, :w]
    return arr.astype(np.float32) / 255.0


def _to_pixmap(alpha: np.ndarray, color: QColor) -> QPixmap:
    h, w = alpha.shape
    a = np.clip(alpha * color.alphaF() * 255.0, 0, 255).astype(np.uint32)
    r = (a * color.red() // 255)
    g = (a * color.green() // 255)
    b = (a * color.blue() // 255)
    argb = np.ascontiguousarray((a << 24) | (r << 16) | (g << 8) | b, dtype=np.uint32)
    img = QImage(argb.data, w, h, w * 4, QImage.Format.Format_ARGB32_Premultiplied).copy()
    return QPixmap.fromImage(img)


@lru_cache(maxsize=256)
def outer_shadow(w: int, h: int, radius: float, blur: float, rgba: tuple) -> QPixmap:
    """Blurred silhouette of a rounded rect, padded by ``pad = blur`` on each side."""
    pad = int(blur) + 2
    W, H = w + 2 * pad, h + 2 * pad
    m = _mask(W, H, lambda p: p.drawPath(rounded_path(QRectF(pad, pad, w, h), radius)))
    return _to_pixmap(_blur(m, blur), QColor(*rgba))


@lru_cache(maxsize=256)
def inner_shadow(w: int, h: int, radius: float, blur: float, dx: int, dy: int, rgba: tuple) -> QPixmap:
    """Shadow cast inside a rounded rect by its rim, shifted by (dx, dy), clipped to the shape."""
    pad = int(blur) + abs(dx) + abs(dy) + 2
    W, H = w + 2 * pad, h + 2 * pad
    shape = rounded_path(QRectF(pad, pad, w, h), radius)

    def draw_rim(p):
        outer = QPainterPath()
        outer.addRect(QRectF(0, 0, W, H))
        p.drawPath(outer.subtracted(shape.translated(dx, dy)))

    rim = _blur(_mask(W, H, draw_rim), blur)
    clip = _mask(W, H, lambda p: p.drawPath(shape))
    return _to_pixmap((rim * clip)[pad:pad + h, pad:pad + w], QColor(*rgba))


def rgba(c: QColor, a: float) -> tuple:
    return (c.red(), c.green(), c.blue(), int(max(0.0, min(1.0, a)) * 255))
