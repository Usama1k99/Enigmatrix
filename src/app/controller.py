"""App-wide state shared by the rail and the terminal.

Commands and widgets talk to the controller instead of to each other, so the
terminal never reaches into the GUI and the GUI never reaches into the
terminal.
"""
from __future__ import annotations

import os
from typing import Optional

from PyQt6.QtCore import QObject, Qt, pyqtSignal

import utils
from cfg import NORMAL_WINDOW_SIZE, SMALL_WINDOW_SIZE

from .jobs import JobRunner
from .services import BenchmarkService, CryptoService, RsaService
from .settings import Settings

APP_TITLE = "Enigmatrix"


class AppController(QObject):
    ui_mode_changed = pyqtSignal(str)
    file_changed = pyqtSignal()
    rsa_keys_changed = pyqtSignal()
    rsa_selected = pyqtSignal(str)
    say = pyqtSignal(str, str)           # text, style -> terminal
    toast = pyqtSignal(str, str)         # text, kind (success | error | info)
    motion_changed = pyqtSignal(bool)

    def __init__(self, window=None):
        super().__init__()
        self.window = window
        self.settings = Settings()
        self.rsa = RsaService(self.settings)
        self.crypto = CryptoService(self.settings, self.rsa)
        self.bench = BenchmarkService(self.settings)
        self.jobs = JobRunner()
        self.input_path: Optional[str] = None
        self.output_path: Optional[str] = None
        self.output_is_auto = True
        self.rsa_file: Optional[str] = None
        self.ui_mode = self.settings.ui_mode

    # -- file ----------------------------------------------------------------
    def set_input(self, path: Optional[str]) -> None:
        self.input_path = os.path.abspath(path) if path else None
        if self.input_path and self.output_is_auto:
            op = "decrypt" if utils.check_encrypted(self.input_path) and self.input_path.lower().endswith(".enx") else "encrypt"
            self.output_path = self.crypto.suggest_output(self.input_path, op)
        elif not self.input_path:
            self.output_path, self.output_is_auto = None, True
        self.file_changed.emit()

    def set_output(self, path: Optional[str], auto: bool = False) -> None:
        self.output_path = os.path.abspath(path) if path else None
        self.output_is_auto = auto or not path
        self.file_changed.emit()

    def suggested_output(self, op: str) -> Optional[str]:
        if not self.input_path:
            return None
        if self.output_path and not self.output_is_auto:
            return self.output_path
        return self.crypto.suggest_output(self.input_path, op)

    def reset(self) -> None:
        self.input_path, self.output_path, self.output_is_auto = None, None, True
        self.select_rsa(None)
        self.file_changed.emit()

    # -- RSA -----------------------------------------------------------------
    def refresh_rsa(self) -> None:
        names = {k.filename for k in self.rsa.keys()}
        if self.rsa_file not in names:
            self.rsa_file = None
            self.rsa_selected.emit("")
        self.rsa_keys_changed.emit()

    def select_rsa(self, filename: Optional[str]) -> None:
        self.rsa_file = filename or None
        self.rsa_selected.emit(self.rsa_file or "")

    def set_rsa_directory(self, path: str) -> str:
        path = self.rsa.set_directory(path)
        self.rsa_file = None
        self.rsa_selected.emit("")
        self.rsa_keys_changed.emit()
        return path

    # -- modes ---------------------------------------------------------------
    def set_ui_mode(self, mode: str) -> None:
        mode = "terminal" if mode == "terminal" else "gui"
        if mode != self.ui_mode:
            self.ui_mode = mode
            self.ui_mode_changed.emit(mode)

    def apply_window_mode(self, mode: str) -> None:
        w = self.window
        if w is None:
            return
        if mode == "fullscreen":
            w.showFullScreen()
        elif mode == "maximize":
            w.showMaximized()
        elif mode in ("normal", "small"):
            size = NORMAL_WINDOW_SIZE if mode == "normal" else SMALL_WINDOW_SIZE
            if w.windowState() & Qt.WindowState.WindowFullScreen:
                w.showMaximized()
            w.showNormal()
            w.resize(*size)

    def apply_preferences(self) -> None:
        self.apply_window_mode(self.settings.window_mode)
        self.set_ui_mode(self.settings.ui_mode)
        self.motion_changed.emit(self.settings.motion)

    @staticmethod
    def window_title() -> str:
        return f"(Admin) {APP_TITLE}" if utils.is_admin() else APP_TITLE
