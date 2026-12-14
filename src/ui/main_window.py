"""Main window: the bench, the rail and the console, plus launch and drag-and-drop."""
from __future__ import annotations

import ctypes
import os

from PyQt6.QtCore import QTimer, Qt, QVariantAnimation, QEasingCurve
from PyQt6.QtGui import QIcon, QKeySequence, QPainter, QShortcut
from PyQt6.QtWidgets import QHBoxLayout, QMainWindow, QWidget

from app.controller import AppController
from neu import tokens as T
from neu.controls import NeuButton, NeuRocker, NeuWell
from terminal.commands.fun import show_banner
from terminal.widget import TerminalPanel
from .rail import Rail

MIN_SIZE = (960, 620)


class Bench(QWidget):
    def paintEvent(self, _):
        p = QPainter(self)
        p.fillRect(self.rect(), T.BENCH)


def dark_title_bar(window: QWidget) -> None:
    if os.name != "nt":
        return
    try:
        hwnd = int(window.winId())
        value = ctypes.c_int(1)
        for attr in (20, 19):  # DWMWA_USE_IMMERSIVE_DARK_MODE (new, then pre-20H1)
            if ctypes.windll.dwmapi.DwmSetWindowAttribute(hwnd, attr, ctypes.byref(value), ctypes.sizeof(value)) == 0:
                break
    except Exception:
        pass


class MainWindow(QMainWindow):
    def __init__(self):
        super().__init__()
        self.app = AppController(self)
        T.set_motion(self.app.settings.motion)
        self.setWindowTitle(self.app.window_title())
        self.setWindowIcon(QIcon("./assets/Enigmatrix.ico"))
        self.setMinimumSize(*MIN_SIZE)
        self.setAcceptDrops(True)

        bench = Bench()
        self.setCentralWidget(bench)
        row = QHBoxLayout(bench)
        row.setContentsMargins(22, 20, 22, 20)
        row.setSpacing(18)
        self.terminal = TerminalPanel(self.app)
        self.rail = Rail(self.app, self.terminal)
        row.addWidget(self.rail)
        row.addWidget(self.terminal, 1)

        self.terminal.writer.typing_enabled = self.app.settings.motion
        self.terminal.runner.exit_requested.connect(self.close)
        self.app.ui_mode_changed.connect(self._on_ui_mode)
        self.app.motion_changed.connect(self._on_motion)

        self._shortcut("Ctrl+O", self.rail.choose_file)
        self._shortcut("Ctrl+E", lambda: self.rail.encrypt_btn.isEnabled() and self.rail.start("encrypt"))
        self._shortcut("Ctrl+D", lambda: self.rail.decrypt_btn.isEnabled() and self.rail.start("decrypt"))
        self._shortcut("Ctrl+T", lambda: self.app.set_ui_mode("gui" if self.app.ui_mode == "terminal" else "terminal"))
        self._shortcut("Ctrl+K", self.terminal.prompt.setFocus)

        self.rail.set_collapsed_mode(self.app.ui_mode, animate=False)
        self._booted = False

    def _shortcut(self, seq, fn):
        sc = QShortcut(QKeySequence(seq), self)
        sc.setContext(Qt.ShortcutContext.WindowShortcut)
        sc.activated.connect(fn)

    # -- startup -----------------------------------------------------------------
    def start(self):
        self.app.apply_window_mode(self.app.settings.window_mode)
        if not self.isVisible():
            self.show()
        dark_title_bar(self)
        QTimer.singleShot(60, self._power_on)

    def _surfaces(self):
        found = []
        for cls in (NeuWell, NeuButton, NeuRocker):
            found.extend(w for w in self.findChildren(cls) if w.isVisible())
        found.sort(key=lambda w: (w.mapTo(self, w.rect().topLeft()).x() > self.width() / 3,
                                  w.mapTo(self, w.rect().topLeft()).y()))
        return found

    def _power_on(self):
        """The one launch moment: the bench starts flat and its relief rises, top to bottom."""
        surfaces = [w for w in self._surfaces() if hasattr(w, "reveal")]
        if not T.motion():
            self._boot()
            return
        for w in surfaces:
            w.reveal = 0.0
            w.update()
        n = max(1, len(surfaces))
        total = T.DUR_LAUNCH
        anim = QVariantAnimation(self)
        anim.setDuration(total + 260)
        anim.setStartValue(0.0)
        anim.setEndValue(1.0)
        anim.setEasingCurve(QEasingCurve(QEasingCurve.Type.Linear))

        def step(v):
            t_ms = v * (total + 260)
            for i, w in enumerate(surfaces):
                local = (t_ms - i * total / n) / 260
                k = max(0.0, min(1.0, local))
                k = 1 - (1 - k) ** 3
                if abs(w.reveal - k) > 1e-3:
                    w.reveal = k
                    w.update()

        anim.valueChanged.connect(step)
        anim.finished.connect(self._boot)
        anim.start()
        self._launch = anim

    def _boot(self):
        if self._booted:
            return
        self._booted = True
        for w in self._surfaces():
            if hasattr(w, "reveal") and w.reveal != 1.0:
                w.reveal = 1.0
                w.update()
        ctx = self.terminal.runner.ctx
        show_banner(ctx, welcome=True, speed=350)
        settings = self.app.settings
        if settings.benchmark_for(settings.cores) is None:
            self.terminal.writer.muted(f"There's no benchmark for {settings.cores} cores yet. "
                                       "Running one so Enigmatrix can estimate times.")
            self.terminal.runner.run_later(f"benchmark {settings.cores}")
        self.terminal.prompt.setFocus()

    # -- modes -------------------------------------------------------------------
    def _on_ui_mode(self, mode):
        self.rail.set_collapsed_mode(mode)
        if mode == "terminal":
            self.terminal.prompt.setFocus()

    def _on_motion(self, on):
        T.set_motion(on)
        self.terminal.writer.typing_enabled = on

    # -- drag and drop -------------------------------------------------------------
    def dragEnterEvent(self, e):
        if e.mimeData().hasUrls() and any(u.isLocalFile() for u in e.mimeData().urls()):
            e.acceptProposedAction()
            if self.app.ui_mode == "gui":
                self.rail.file_well._anim("lit", 1.0, 160)
                self.rail.file_well.sink = 1.0
            else:
                self.terminal.prompt_well._anim("lit", 1.0, 160)

    def dragLeaveEvent(self, e):
        self.rail.file_well._anim("lit", 0.0, 200)
        self.terminal.prompt_well._anim("lit", 0.0, 200)

    def dropEvent(self, e):
        self.dragLeaveEvent(e)
        paths = [u.toLocalFile() for u in e.mimeData().urls() if u.isLocalFile()]
        files = [p for p in paths if os.path.isfile(p)]
        if self.app.ui_mode == "gui" and files:
            self.rail.use_file(files[0])
        elif paths:
            from terminal.completer import quote
            self.terminal.prompt.insert(" ".join(quote(p) for p in paths) + " ")
            self.terminal.prompt.setFocus()
        e.acceptProposedAction()

    def closeEvent(self, e):
        try:
            self.terminal.save_history()
        except Exception:
            pass
        super().closeEvent(e)
