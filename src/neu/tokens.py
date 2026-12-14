"""Design tokens for the "cipher bench" look: one gunmetal slab, one lamp accent.

Rule: things you press stick out, things that hold data sink in.
"""
from __future__ import annotations

import ctypes
import os

from PyQt6.QtGui import QColor, QFont, QFontDatabase

# -- palette -----------------------------------------------------------------
BENCH = QColor("#262B33")        # the one continuous surface
BENCH_LIT = QColor("#353C49")    # light edge / highlight shadow
BENCH_SHADE = QColor("#15181D")  # dark shadow
WELL = QColor("#1F232A")         # inset fill
ETCHED = QColor("#D9E0E8")       # primary text
PATINA = QColor("#8E99A8")       # secondary text, unlit lamps
DIM = QColor("#5D6673")          # disabled text, lamp sockets
LAMP = QColor("#F2BE4E")         # the only accent: lit, focus, progress, prompt
VERIFIED = QColor("#7CCFA8")     # success only
FAULT = QColor("#E5696B")        # errors only

# -- retro terminal (the original phosphor palette: black glass, #00FF00) -------
CRT_BG = QColor("#020503")       # tube glass
CRT_TEXT = QColor("#00FF00")     # phosphor green, as in the original terminal
CRT_BRIGHT = QColor("#B9FFB9")   # headings, success
CRT_MUTED = QColor("#00B32D")    # secondary output
CRT_DIM = QColor("#0B6B22")      # hints, comments, separators
CRT_SELECT = QColor("#005500")   # selection, as before
CRT_ERROR = QColor("#FF5C5C")    # errors
CRT_AMBER = QColor("#FFC24A")    # values worth spotting (calc results)


def hex_(c: QColor) -> str:
    return c.name()


def alpha(c: QColor, a: float) -> QColor:
    out = QColor(c)
    out.setAlphaF(max(0.0, min(1.0, a)))
    return out


def mix(a: QColor, b: QColor, t: float) -> QColor:
    t = max(0.0, min(1.0, t))
    return QColor(
        round(a.red() + (b.red() - a.red()) * t),
        round(a.green() + (b.green() - a.green()) * t),
        round(a.blue() + (b.blue() - a.blue()) * t),
        round(a.alpha() + (b.alpha() - a.alpha()) * t),
    )


# -- depth -------------------------------------------------------------------
# level: (offset px, blur px, light alpha, dark alpha)
RAISE = {
    1: (3, 7, 0.55, 0.75),
    2: (5, 12, 0.60, 0.85),
}
INSET = {
    1: (2, 5, 0.45, 0.85),
    2: (4, 10, 0.40, 0.90),
}
SHADOW_MARGIN = {1: 10, 2: 16}

RADIUS_PANEL = 16
RADIUS_KEYCAP = 14
RADIUS_CONTROL = 10
RADIUS_PILL = 999

# -- motion --------------------------------------------------------------------
DUR_PRESS_IN = 90
DUR_PRESS_OUT = 200
DUR_TOGGLE = 140
DUR_FOCUS = 120
DUR_RAIL = 260
DUR_SHEET = 220
DUR_TOAST = 200
DUR_LAUNCH = 520

_motion_pref = True


def set_motion(enabled: bool) -> None:
    global _motion_pref
    _motion_pref = bool(enabled)


def system_animations_on() -> bool:
    if os.name != "nt":
        return True
    try:
        value = ctypes.c_int(1)
        SPI_GETCLIENTAREAANIMATION = 0x1042
        ctypes.windll.user32.SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, ctypes.byref(value), 0)
        return bool(value.value)
    except Exception:
        return True


def motion() -> bool:
    return _motion_pref and system_animations_on()


def dur(ms: int) -> int:
    return ms if motion() else 0


# -- type ----------------------------------------------------------------------
_fonts = {"ui": "Segoe UI", "mono": "Consolas"}


def load_fonts(base_dir: str = ".") -> None:
    """Use bundled Recursive if present, else Bahnschrift / Cascadia Mono / Consolas."""
    font_dir = os.path.join(base_dir, "assets", "fonts")
    if os.path.isdir(font_dir):
        for f in os.listdir(font_dir):
            if f.lower().endswith((".ttf", ".otf")):
                QFontDatabase.addApplicationFont(os.path.join(font_dir, f))
    families = set(QFontDatabase.families())

    def pick(*names):
        for n in names:
            if n in families:
                return n
        return names[-1]

    _fonts["ui"] = pick("Recursive Sans Linear Static", "Recursive", "Bahnschrift", "Segoe UI")
    _fonts["mono"] = pick("Recursive Mono Linear Static", "Cascadia Mono", "JetBrains Mono", "Consolas")
    _fonts["icons"] = pick("Segoe Fluent Icons", "Segoe MDL2 Assets", "Segoe UI Symbol")


def ui_font(px: int = 14, weight: int = 400) -> QFont:
    f = QFont(_fonts["ui"])
    f.setPixelSize(px)
    f.setWeight(QFont.Weight(weight))
    f.setHintingPreference(QFont.HintingPreference.PreferNoHinting)
    return f


def mono_font(px: int = 14, weight: int = 400) -> QFont:
    f = QFont(_fonts["mono"])
    f.setPixelSize(px)
    f.setWeight(QFont.Weight(weight))
    f.setStyleHint(QFont.StyleHint.Monospace)
    return f


def icon_font(px: int = 14) -> QFont:
    f = QFont(_fonts.get("icons", "Segoe MDL2 Assets"))
    f.setPixelSize(px)
    return f


# Segoe MDL2 Assets code points
ICON = {
    "eye": "",
    "eye_off": "",
    "refresh": "",
    "edit": "",
    "folder": "",
    "add": "",
    "file": "",
    "lock": "",
    "unlock": "",
    "terminal": "",
    "panel": "",
    "close": "",
    "check": "",
    "key": "",
    "chev_left": "",
    "chev_right": "",
    "open": "",
}
