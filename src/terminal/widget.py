"""Console widgets: read-only output, the prompt bar, and the panel that holds them."""
from __future__ import annotations

import os

from PyQt6.QtCore import QEasingCurve, QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QColor, QKeySequence, QPainter
from PyQt6.QtWidgets import (QApplication, QHBoxLayout, QLabel, QLineEdit, QPlainTextEdit,
                             QVBoxLayout, QWidget)

from neu import tokens as T
from neu.controls import NeuWell
from neu.surface import Animated
from .completer import Completer, common_prefix, quote
from .output import TerminalWriter
from .parser import KEY_PLACEHOLDER
from .registry import REGISTRY
from .runner import CommandRunner
from .session import History, Session

CRT_SCROLLBAR_QSS = f"""
QScrollBar:vertical {{ background: transparent; width: 10px; margin: 6px 2px 6px 0; }}
QScrollBar::handle:vertical {{ background: {T.CRT_DIM.name()}; border-radius: 4px; min-height: 30px; }}
QScrollBar::handle:vertical:hover {{ background: {T.CRT_MUTED.name()}; }}
QScrollBar::add-line, QScrollBar::sub-line {{ height: 0; width: 0; }}
QScrollBar::add-page, QScrollBar::sub-page {{ background: transparent; }}
QScrollBar:horizontal {{ height: 0; }}
"""

SCROLLBAR_QSS = f"""
QScrollBar:vertical {{ background: transparent; width: 10px; margin: 6px 2px 6px 0; }}
QScrollBar::handle:vertical {{ background: {T.BENCH_LIT.name()}; border-radius: 4px; min-height: 30px; }}
QScrollBar::handle:vertical:hover {{ background: {T.DIM.name()}; }}
QScrollBar::add-line, QScrollBar::sub-line {{ height: 0; width: 0; }}
QScrollBar::add-page, QScrollBar::sub-page {{ background: transparent; }}
QScrollBar:horizontal {{ height: 0; }}
"""


class ConsoleView(QPlainTextEdit):
    """Output only. Selecting and copying work; typing goes to the prompt bar."""
    clicked_empty = pyqtSignal()

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setReadOnly(True)
        self.setUndoRedoEnabled(False)
        self.setFrameShape(QPlainTextEdit.Shape.NoFrame)
        self.setFont(T.mono_font(14))
        self.setLineWrapMode(QPlainTextEdit.LineWrapMode.WidgetWidth)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        self.setStyleSheet(
            f"QPlainTextEdit {{ background: transparent; color: {T.CRT_TEXT.name()}; border: none;"
            f" selection-background-color: {T.CRT_SELECT.name()};"
            f" selection-color: {T.CRT_BRIGHT.name()}; }}" + CRT_SCROLLBAR_QSS)
        self.viewport().setCursor(Qt.CursorShape.IBeamCursor)
        self.document().setDocumentMargin(10)
        self._marker = -1           # block number where the latest command's output starts
        self.busy = False           # brighter gutter while that command is still running

    def set_marker(self, block) -> None:
        self._marker = block.blockNumber() if block is not None and block.isValid() else -1
        self.viewport().update()

    def set_busy(self, busy: bool) -> None:
        self.busy = busy
        self.viewport().update()

    def paintEvent(self, e):
        super().paintEvent(e)
        p = QPainter(self.viewport())
        vw, vh = self.viewport().width(), self.viewport().height()
        # faint scanlines, as on the old CRT look
        p.setPen(T.alpha(QColor("#000000"), 0.22))
        for y in range(0, vh, 3):
            p.drawLine(0, y, vw, y)
        if self._marker < 0:
            return
        block = self.document().findBlockByNumber(self._marker)
        if not block.isValid():
            return
        top = self.blockBoundingGeometry(block).translated(self.contentOffset()).top()
        if top > vh:
            return
        if self._marker > 0 and top > -2:
            # a dashed rule between earlier output and the latest command
            pen = p.pen()
            pen.setColor(T.alpha(T.CRT_DIM, 0.9))
            pen.setStyle(Qt.PenStyle.DashLine)
            p.setPen(pen)
            p.drawLine(4, int(top) - 2, vw - 6, int(top) - 2)
        # a thin gutter beside the latest output
        y0 = max(0, int(top))
        p.fillRect(1, y0, 3, vh - y0 if self.busy else
                   max(0, min(vh, int(self._content_bottom())) - y0),
                   T.alpha(T.CRT_TEXT, 0.75 if self.busy else 0.35))

    def _content_bottom(self) -> float:
        last = self.document().lastBlock()
        return self.blockBoundingGeometry(last).translated(self.contentOffset()).bottom()

    def mouseReleaseEvent(self, e):
        super().mouseReleaseEvent(e)
        if not self.textCursor().hasSelection():
            self.clicked_empty.emit()

    def wheelEvent(self, e):
        super().wheelEvent(e)


class PromptBar(QLineEdit):
    submitted = pyqtSignal(str)

    def __init__(self, panel: "TerminalPanel"):
        super().__init__()
        self.panel = panel
        self.setFrame(False)
        self.setFont(T.mono_font(15))
        self.setAcceptDrops(True)
        self.setStyleSheet(
            f"QLineEdit {{ background: transparent; color: {T.CRT_TEXT.name()}; border: none; padding: 0;"
            f" selection-background-color: {T.CRT_SELECT.name()}; selection-color: {T.CRT_BRIGHT.name()}; }}")
        pal = self.palette()
        pal.setColor(pal.ColorRole.PlaceholderText, T.CRT_DIM)
        self.setPalette(pal)
        self.ghost = ""
        self.search = None           # {"index": int|None, "match": str|None}
        self._cycle = None           # Tab cycling through several matches
        self.textEdited.connect(self._on_edited)

    # -- ghost text --------------------------------------------------------------
    def _on_edited(self, text):
        if self.search is not None:
            self.search["index"], self.search["match"] = self.panel.session.history.search(text)
        else:
            self.panel.session.history.reset_cursor()
        self._refresh_ghost()

    def _refresh_ghost(self):
        if self.search is not None:
            self.ghost = ""
        elif self.cursorPosition() == len(self.text()) and self.text():
            s = self.panel.session.history.suggest(self.text())
            self.ghost = s[len(self.text()):] if s else ""
        else:
            self.ghost = ""
        self.update()

    def paintEvent(self, e):
        super().paintEvent(e)
        extra = None
        if self.search is not None:
            match = self.search.get("match")
            extra = f"   ↳ {match}" if match else ("   ↳ no match" if self.text() else "   type to search history")
        elif self.ghost and self.hasFocus():
            extra = self.ghost
        if not extra:
            return
        p = QPainter(self)
        p.setFont(self.font())
        p.setPen(T.CRT_DIM)
        r = self.cursorRect()
        x = r.center().x() + 1
        p.drawText(QRectF(x, 0, self.width() - x, self.height()), Qt.AlignmentFlag.AlignVCenter, extra)

    # -- keys --------------------------------------------------------------------
    def keyPressEvent(self, e):
        panel = self.panel
        key, mods = e.key(), e.modifiers()
        ctrl = bool(mods & Qt.KeyboardModifier.ControlModifier)
        if panel.writer.typing and key not in (Qt.Key.Key_Control, Qt.Key.Key_Shift, Qt.Key.Key_Alt):
            panel.writer.skip()
            if key in (Qt.Key.Key_Return, Qt.Key.Key_Enter, Qt.Key.Key_Escape):
                return

        if self.search is not None:
            if key in (Qt.Key.Key_Return, Qt.Key.Key_Enter, Qt.Key.Key_Right, Qt.Key.Key_Tab):
                match = self.search.get("match")
                self.search = None
                panel.update_prompt()
                if match:
                    self._set_line(match)
                self._refresh_ghost()
                return
            if key == Qt.Key.Key_Escape or (ctrl and key == Qt.Key.Key_G):
                self.search = None
                self.clear()
                panel.update_prompt()
                self._refresh_ghost()
                return
            if ctrl and key == Qt.Key.Key_R:
                idx = self.search.get("index")
                self.search["index"], m = panel.session.history.search(self.text(), idx)
                self.search["match"] = m or self.search.get("match")
                if self.search["index"] is None:
                    self.search["index"] = idx
                self.update()
                return
            super().keyPressEvent(e)
            return

        if key in (Qt.Key.Key_Return, Qt.Key.Key_Enter):
            line = self.text()
            self.clear()
            self.ghost = ""
            self.submitted.emit(line)
            return
        if key == Qt.Key.Key_Up:
            line = panel.session.history.previous(self.text())
            if line is not None:
                self._set_line(line)
            return
        if key == Qt.Key.Key_Down:
            self._set_line(panel.session.history.next())
            return
        if key == Qt.Key.Key_Tab:
            # Tab takes what the field is showing: the grey preview if there is one,
            # otherwise it completes (and cycles) commands and paths.
            if self._ghost_visible():
                self._accept_ghost()
            else:
                self._complete()
            return
        if key == Qt.Key.Key_Backtab:
            self._complete(backwards=True)
            return
        if key == Qt.Key.Key_Right and self._ghost_visible() \
                and not (mods & Qt.KeyboardModifier.ShiftModifier):
            self._accept_ghost()
            return
        if key == Qt.Key.Key_Escape:
            if panel.runner.state == "confirming":
                panel.runner.cancel_confirm()
            self.clear()
            self.ghost = ""
            panel.session.history.reset_cursor()
            self.update()
            return
        if ctrl and key == Qt.Key.Key_L:
            panel.writer.clear()
            return
        if ctrl and key == Qt.Key.Key_R:
            self.search = {"index": None, "match": None}
            self.clear()
            panel.update_prompt()
            self.update()
            return
        if e.matches(QKeySequence.StandardKey.Copy) and not self.hasSelectedText():
            if panel.console.textCursor().hasSelection():
                panel.console.copy()
            elif panel.runner.state == "confirming":
                panel.runner.cancel_confirm()
            return
        if key in (Qt.Key.Key_PageUp, Qt.Key.Key_PageDown):
            sb = panel.console.verticalScrollBar()
            step = sb.pageStep() * (-1 if key == Qt.Key.Key_PageUp else 1)
            sb.setValue(sb.value() + step)
            return
        if ctrl and key in (Qt.Key.Key_Home, Qt.Key.Key_End):
            sb = panel.console.verticalScrollBar()
            sb.setValue(sb.minimum() if key == Qt.Key.Key_Home else sb.maximum())
            return
        super().keyPressEvent(e)
        self._refresh_ghost()

    def _ghost_visible(self) -> bool:
        return bool(self.ghost) and self.search is None and self.cursorPosition() == len(self.text())

    def _accept_ghost(self):
        self._cycle = None
        self._set_line(self.text() + self.ghost)   # also selects a <key> placeholder

    def _set_line(self, line: str):
        self.setText(line)
        i = line.find(KEY_PLACEHOLDER)
        if i >= 0:
            self.setSelection(i, len(KEY_PLACEHOLDER))
        self.ghost = ""
        self.update()

    def _complete(self, backwards: bool = False):
        """Tab fills the field only; it never prints. One match fills it in; several
        matches first fill their shared start, then each further Tab cycles through
        them in place (Shift+Tab goes back)."""
        text, pos = self.text(), self.cursorPosition()
        cyc = self._cycle
        if cyc and cyc["shown"] == (text, pos):
            cyc["i"] = (cyc["i"] + (-1 if backwards else 1)) % len(cyc["cands"])
            self._apply_candidate(cyc)
            return
        self._cycle = None
        start, cands = self.panel.completer.complete(text, pos)
        if not cands:
            return
        partial = text[start:pos].strip('"')
        if len(cands) == 1:
            c = cands[0]
            rep = quote(c) + ("" if c.endswith(os.sep) else " ")
            self._replace(text, start, pos, rep)
            return
        prefix = common_prefix(cands)
        if len(prefix) > len(partial):
            # leave a spaced prefix's quote open so the next Tab or typing can finish it
            self._replace(text, start, pos, '"' + prefix if " " in prefix else prefix)
            return
        self._cycle = {"head": text[:start], "tail": text[pos:], "cands": cands,
                       "i": len(cands) - 1 if backwards else 0, "shown": None}
        self._apply_candidate(self._cycle)

    def _apply_candidate(self, cyc):
        c = cyc["cands"][cyc["i"]]
        rep = quote(c) if " " in c else c
        new = cyc["head"] + rep + cyc["tail"]
        self.setText(new)
        self.setCursorPosition(len(cyc["head"]) + len(rep))
        cyc["shown"] = (new, self.cursorPosition())
        self.ghost = ""
        self.update()

    def _replace(self, text, start, pos, rep):
        new = text[:start] + rep + text[pos:]
        self.setText(new)
        self.setCursorPosition(start + len(rep))
        self._refresh_ghost()

    def focusNextPrevChild(self, nxt):
        return False  # keep Tab for completion

    # -- drops ---------------------------------------------------------------------
    def dragEnterEvent(self, e):
        if e.mimeData().hasUrls():
            e.acceptProposedAction()
        else:
            super().dragEnterEvent(e)

    def dropEvent(self, e):
        if e.mimeData().hasUrls():
            paths = [quote(u.toLocalFile()) for u in e.mimeData().urls() if u.isLocalFile()]
            self.insert(" ".join(paths) + " ")
            self.setFocus()
            e.acceptProposedAction()
        else:
            super().dropEvent(e)


class _Collapsible(QWidget, Animated):
    def __init__(self, child: QWidget, height: int):
        super().__init__()
        self.t = 0.0
        self.full = height
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 8, 0, 0)
        lay.addWidget(child)
        self.setMaximumHeight(0)

    def open(self, on: bool):
        self._anim("t", 1.0 if on else 0.0, 260, QEasingCurve.Type.InOutCubic)

    def _set_anim_value(self, name, v):
        super()._set_anim_value(name, v)
        self.setMaximumHeight(int(self.full * self.t))


class TerminalPanel(QWidget):
    def __init__(self, controller):
        super().__init__()
        self.app = controller
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(10)

        self.console_well = NeuWell(level=2, radius=T.RADIUS_PANEL, margin=2, fill=T.CRT_BG)
        cw = QVBoxLayout(self.console_well)
        cw.setContentsMargins(22, 18, 10, 14)
        self.console = ConsoleView()
        cw.addWidget(self.console)
        lay.addWidget(self.console_well, 1)

        self.prompt_well = NeuWell(level=1, radius=T.RADIUS_CONTROL + 2, margin=4, fill=T.CRT_BG)
        self.prompt_well.accent = T.CRT_TEXT
        self.prompt_well.setFixedHeight(56)
        pw = QHBoxLayout(self.prompt_well)
        pw.setContentsMargins(20, 4, 16, 4)
        pw.setSpacing(10)
        self.prompt_label = QLabel("›")
        self.prompt_label.setFont(T.mono_font(15, 700))
        pw.addWidget(self.prompt_label)
        self.prompt = PromptBar(self)
        pw.addWidget(self.prompt, 1)
        self.state_label = QLabel("")
        self.state_label.setFont(T.ui_font(12))
        self.state_label.setStyleSheet(f"color: {T.CRT_MUTED.name()}; background: transparent;")
        pw.addWidget(self.state_label)
        lay.addWidget(self.prompt_well)

        # terminal core
        self.writer = TerminalWriter(self.console)
        settings = controller.settings
        history = History(settings.history, on_change=self._queue_history_save)
        self.session = Session(history, os.getcwd())
        self.runner = CommandRunner(self.writer, self.session, controller, REGISTRY)
        self.completer = Completer(REGISTRY, self.session, controller)
        self._history_timer = QTimer(self)
        self._history_timer.setSingleShot(True)
        self._history_timer.setInterval(1000)
        self._history_timer.timeout.connect(self.save_history)

        self.prompt.submitted.connect(lambda _: self.writer.scroll_to_end())
        self.prompt.submitted.connect(self.runner.submit)
        self.prompt.textChanged.connect(lambda _: self.writer.typing and self.writer.skip())
        self.console.clicked_empty.connect(self._focus_prompt)
        self.runner.state_changed.connect(lambda _: self.update_prompt())
        self.prompt.installEventFilter(self)
        self.app.say.connect(self._on_say)
        self.app.jobs.busy_changed.connect(lambda _: self.update_prompt())
        self.app.jobs.busy_changed.connect(self.console.set_busy)
        self.update_prompt()

    # -- prompt state ------------------------------------------------------------
    def update_prompt(self):
        state = self.runner.state
        if self.prompt.search is not None:
            text, color = "search ›", T.CRT_MUTED
        else:
            text, color = self.runner.prompt, T.CRT_TEXT
        self.prompt_label.setText(text)
        self.prompt_label.setStyleSheet(f"color: {color.name()}; background: transparent;")
        job = self.app.jobs.current
        if job is not None:
            self.state_label.setText(f"{job.label}…")
            self.prompt.setPlaceholderText("Type to queue the next command")
        elif state == "confirming":
            self.state_label.setText("Enter = no")
            self.prompt.setPlaceholderText("y or n")
        else:
            self.state_label.setText("")
            self.prompt.setPlaceholderText("Type a command. Tab completes, ↑ recalls, help lists them all")

    def eventFilter(self, obj, e):
        if obj is self.prompt and e.type() in (e.Type.FocusIn, e.Type.FocusOut):
            self.prompt_well._anim("focus_op", 1.0 if e.type() == e.Type.FocusIn else 0.0, T.DUR_FOCUS)
        return False

    def _focus_prompt(self):
        if self.writer.typing:
            self.writer.skip()
        self.prompt.setFocus()

    def _on_say(self, text: str, style: str):
        self.writer.line(text, style or "plain")

    # -- history persistence -----------------------------------------------------
    def _queue_history_save(self, _entries):
        self._history_timer.start()

    def save_history(self):
        self.app.settings.save_history(self.session.history.entries)

