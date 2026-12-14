"""The side panel: file → key → RSA key → run, top to bottom."""
from __future__ import annotations

import os
import secrets
import string

from PyQt6.QtCore import QEasingCurve, QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QFontMetrics, QPainter
from PyQt6.QtWidgets import (QFileDialog, QHBoxLayout, QLabel, QLineEdit, QScrollArea,
                             QSizePolicy, QVBoxLayout, QWidget)

import utils
from app.services import NeedsBenchmark, ServiceError
from cfg import MIN_KEY_LEN
from neu import tokens as T
from neu.controls import NeuButton, NeuChip, NeuField, NeuRocker, NeuWell, label
from neu.overlay import ConfirmSheet, Toast
from neu.progress import ProgressMeter
from neu.surface import Animated
from terminal.output import progress_text
from terminal.widget import SCROLLBAR_QSS, _Collapsible

RAIL_WIDTH = 348
RAIL_COLLAPSED = 64


class FileWell(NeuWell):
    """Drop zone and file summary. Click to choose a file."""
    clicked = pyqtSignal()

    def __init__(self):
        super().__init__(level=1, radius=T.RADIUS_PANEL - 2, margin=2)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFixedHeight(104)
        self.name = ""
        self.meta = ""
        self.status = ""
        self.hover = 0.0
        self.setFocusPolicy(Qt.FocusPolicy.TabFocus)
        self.setToolTip("Choose a file, or drop one anywhere on the window")

    def set_file(self, name: str, meta: str, status: str):
        self.name, self.meta, self.status = name, meta, status
        self.update()

    def enterEvent(self, e):
        self._anim("hover", 1.0, 140)

    def leaveEvent(self, e):
        self._anim("hover", 0.0, 200)

    def mouseReleaseEvent(self, e):
        if e.button() == Qt.MouseButton.LeftButton and self.rect().contains(e.position().toPoint()):
            self.clicked.emit()

    def keyPressEvent(self, e):
        if e.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter, Qt.Key.Key_Space):
            self.clicked.emit()
        else:
            super().keyPressEvent(e)

    def focusInEvent(self, e):
        self._anim("focus_op", 1.0, T.DUR_FOCUS)

    def focusOutEvent(self, e):
        self._anim("focus_op", 0.0, T.DUR_FOCUS)

    def paintEvent(self, e):
        super().paintEvent(e)
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        b = self.body().adjusted(20, 14, -18, -14)
        icon_color = T.mix(T.PATINA, T.LAMP, max(self.lit, 0.35 * self.hover))
        p.setFont(T.icon_font(26))
        p.setPen(icon_color)
        glyph = T.ICON["lock"] if self.status == "Encrypted file" else T.ICON["file"]
        p.drawText(QRectF(b.x(), b.y(), 34, b.height()), Qt.AlignmentFlag.AlignVCenter, glyph)
        tx = b.x() + 48
        tw = b.width() - 48
        if not self.name:
            p.setFont(T.ui_font(15, 600))
            p.setPen(T.mix(T.PATINA, T.ETCHED, 0.4 + 0.6 * self.hover))
            p.drawText(QRectF(tx, b.y() + 14, tw, 22), Qt.AlignmentFlag.AlignVCenter, "Drop a file here")
            p.setFont(T.ui_font(13))
            p.setPen(T.PATINA)
            p.drawText(QRectF(tx, b.y() + 38, tw, 20), Qt.AlignmentFlag.AlignVCenter, "or click to choose one")
            return
        p.setFont(T.ui_font(15, 650))
        p.setPen(T.ETCHED)
        fm = QFontMetrics(p.font())
        p.drawText(QRectF(tx, b.y() + 4, tw, 24), Qt.AlignmentFlag.AlignVCenter,
                   fm.elidedText(self.name, Qt.TextElideMode.ElideMiddle, int(tw)))
        p.setFont(T.mono_font(12))
        p.setPen(T.PATINA)
        p.drawText(QRectF(tx, b.y() + 30, tw, 20), Qt.AlignmentFlag.AlignVCenter, self.meta)
        if self.status:
            p.setFont(T.ui_font(12, 600))
            p.setPen(T.LAMP)
            p.drawText(QRectF(tx, b.y() + 52, tw, 20), Qt.AlignmentFlag.AlignVCenter, self.status)


def section(title: str, note: str = "") -> QWidget:
    w = QWidget()
    row = QHBoxLayout(w)
    row.setContentsMargins(4, 0, 4, 0)
    row.setSpacing(8)
    row.addWidget(label(title, 13, 650, T.ETCHED))
    if note:
        row.addWidget(label(note, 12, 400, T.PATINA))
    row.addStretch(1)
    return w


def inline_error() -> QLabel:
    lb = label("", 12, 500, T.FAULT, wrap=True)
    lb.setContentsMargins(6, 0, 6, 0)
    lb.hide()
    return lb


class Rail(QWidget, Animated):
    mode_requested = pyqtSignal(str)

    def __init__(self, controller, terminal_panel):
        super().__init__()
        self.app = controller
        self.term = terminal_panel
        self.t = 1.0                          # 1 expanded, 0 collapsed
        self._expanding = True
        self.pending_plan = None
        self.setFixedWidth(RAIL_WIDTH)

        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        outer.setSpacing(0)

        # collapsed strip (terminal mode)
        self.strip = QWidget()
        sl = QVBoxLayout(self.strip)
        sl.setContentsMargins(4, 2, 0, 0)
        self.expand_btn = NeuButton("", "icon", icon="panel", tooltip="Show the side panel (mode --gui)")
        self.expand_btn.clicked.connect(lambda: self.app.set_ui_mode("gui"))
        sl.addWidget(self.expand_btn)
        sl.addStretch(1)
        self.strip.hide()
        outer.addWidget(self.strip)

        self.content = QWidget()
        self.content.setObjectName("railContent")
        self.scroll = QScrollArea()
        self.scroll.setWidgetResizable(True)
        self.scroll.setFrameShape(QScrollArea.Shape.NoFrame)
        self.scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.scroll.setWidget(self.content)
        self.scroll.setStyleSheet("QScrollArea { background: transparent; } #railContent { background: transparent; }"
                                  + SCROLLBAR_QSS)
        self.scroll.viewport().setAutoFillBackground(False)
        outer.addWidget(self.scroll, 1)
        c = QVBoxLayout(self.content)
        c.setContentsMargins(0, 0, 12, 0)
        c.setSpacing(6)

        # header
        head = QHBoxLayout()
        head.setContentsMargins(6, 0, 0, 4)
        title = label("Enigmatrix", 20, 650, T.ETCHED)
        head.addWidget(title)
        head.addStretch(1)
        c.addLayout(head)
        self.rocker = NeuRocker(("Panel", "Terminal"), ("panel", "terminal"))
        self.rocker.changed.connect(lambda i: self.app.set_ui_mode("terminal" if i else "gui"))
        c.addWidget(self.rocker)
        c.addSpacing(10)

        # file
        c.addWidget(section("File"))
        self.file_well = FileWell()
        self.file_well.clicked.connect(self.choose_file)
        c.addWidget(self.file_well)
        out_row = QHBoxLayout()
        out_row.setContentsMargins(8, 0, 0, 0)
        out_row.setSpacing(4)
        self.out_caption = label("Save to", 12, 400, T.PATINA)
        self.out_label = label("", 12, 500, T.ETCHED)
        self.out_label.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)
        self.out_btn = NeuButton("", "icon-flat", icon="edit", tooltip="Choose where to save")
        self.out_btn.clicked.connect(self.choose_output)
        out_row.addWidget(self.out_caption)
        out_row.addWidget(self.out_label, 1)
        out_row.addWidget(self.out_btn)
        self.out_widget = QWidget()
        self.out_widget.setLayout(out_row)
        self.out_widget.hide()
        c.addWidget(self.out_widget)
        self.file_error = inline_error()
        c.addWidget(self.file_error)
        c.addSpacing(8)

        # key
        c.addWidget(section("Key"))
        self.key = NeuField("Type a key or generate one", mono=True)
        self.key.edit.setEchoMode(QLineEdit.EchoMode.Password)
        self.eye = self.key.add_button("eye", "Show key")
        self.eye.clicked.connect(self.toggle_key)
        self.gen = self.key.add_button("refresh", "Generate a random key")
        self.gen.clicked.connect(self.generate_key)
        self.copy = self.key.add_button("", "Copy key")
        self.copy.clicked.connect(self.copy_key)
        self.key.edit.textChanged.connect(self._on_key_changed)
        c.addWidget(self.key)
        self.key_hint = label("", 12, 400, T.PATINA)
        self.key_hint.setContentsMargins(8, 0, 0, 0)
        c.addWidget(self.key_hint)
        self.key_error = inline_error()
        c.addWidget(self.key_error)
        c.addSpacing(8)

        # RSA
        c.addWidget(section("RSA key", "optional"))
        self.chip_area = QScrollArea()
        self.chip_area.setWidgetResizable(True)
        self.chip_area.setFrameShape(QScrollArea.Shape.NoFrame)
        self.chip_area.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.chip_host_name = "chipHost"
        self.chip_area.setStyleSheet("QScrollArea { background: transparent; } #chipHost { background: transparent; }"
                                     + SCROLLBAR_QSS)
        self.chip_host = QWidget()
        self.chip_host.setObjectName("chipHost")
        self.chip_layout = QVBoxLayout(self.chip_host)
        self.chip_layout.setContentsMargins(0, 0, 0, 0)
        self.chip_layout.setSpacing(0)
        self.chip_area.setWidget(self.chip_host)
        self.chip_area.setMaximumHeight(4 * 48 + 4)
        c.addWidget(self.chip_area)
        self.rsa_empty = label("", 12, 400, T.PATINA, wrap=True)
        self.rsa_empty.setContentsMargins(8, 0, 8, 0)
        c.addWidget(self.rsa_empty)
        self.new_pair_row = QWidget()
        np = QHBoxLayout(self.new_pair_row)
        np.setContentsMargins(0, 0, 0, 0)
        np.setSpacing(0)
        self.pair_name = NeuField("Name for the new pair")
        self.pair_name.edit.returnPressed.connect(self.create_pair)
        np.addWidget(self.pair_name, 1)
        self.pair_ok = NeuButton("Create", "secondary")
        self.pair_ok.clicked.connect(self.create_pair)
        np.addWidget(self.pair_ok)
        self.pair_cancel = NeuButton("", "icon-flat", icon="close", tooltip="Cancel")
        self.pair_cancel.clicked.connect(lambda: self.new_pair_row.hide())
        np.addWidget(self.pair_cancel)
        self.new_pair_row.hide()
        c.addWidget(self.new_pair_row)
        rsa_btns = QHBoxLayout()
        rsa_btns.setSpacing(0)
        self.new_pair_btn = NeuButton("New pair", "ghost", icon="add")
        self.new_pair_btn.clicked.connect(self.start_new_pair)
        self.folder_btn = NeuButton("Folder…", "ghost", icon="folder")
        self.folder_btn.clicked.connect(self.choose_rsa_dir)
        rsa_btns.addWidget(self.new_pair_btn)
        rsa_btns.addWidget(self.folder_btn)
        rsa_btns.addStretch(1)
        c.addLayout(rsa_btns)
        self.rsa_error = inline_error()
        c.addWidget(self.rsa_error)

        c.addStretch(1)

        # progress (any job that reports blocks: panel runs, terminal runs, benchmarks)
        self.meter = ProgressMeter()
        self.meter_holder = _Collapsible(self.meter, 74)
        c.addWidget(self.meter_holder)

        # run
        self.sheet = ConfirmSheet()
        self.sheet.accepted.connect(self.run_pending)
        self.sheet.rejected.connect(self.cancel_pending)
        c.addWidget(self.sheet)
        self.keys_row = QWidget()
        kr = QHBoxLayout(self.keys_row)
        kr.setContentsMargins(0, 0, 0, 0)
        kr.setSpacing(0)
        self.encrypt_btn = NeuButton("Encrypt", "primary")
        self.decrypt_btn = NeuButton("Decrypt", "keycap")
        self.encrypt_btn.clicked.connect(lambda: self.start("encrypt"))
        self.decrypt_btn.clicked.connect(lambda: self.start("decrypt"))
        self.encrypt_btn.hovered.connect(lambda h: self._filter_chips("public" if h else None))
        self.decrypt_btn.hovered.connect(lambda h: self._filter_chips("private" if h else None))
        kr.addWidget(self.encrypt_btn, 1)
        kr.addWidget(self.decrypt_btn, 1)
        c.addWidget(self.keys_row)
        self.general_error = inline_error()
        c.addWidget(self.general_error)
        bottom = QHBoxLayout()
        self.reset_btn = NeuButton("Reset", "ghost")
        self.reset_btn.setToolTip("Clear the file, key and RSA selection")
        self.reset_btn.clicked.connect(self.reset)
        bottom.addWidget(self.reset_btn)
        bottom.addStretch(1)
        c.addLayout(bottom)

        self.chips: list[NeuChip] = []
        controller.file_changed.connect(self.refresh_file)
        controller.rsa_keys_changed.connect(self.refresh_chips)
        controller.rsa_selected.connect(self._on_rsa_selected)
        controller.jobs.busy_changed.connect(self._on_busy)
        controller.ui_mode_changed.connect(self.set_collapsed_mode)
        controller.jobs.job_started.connect(self._on_job_started)
        self.toast = Toast(self)
        controller.toast.connect(self.notify)
        self.refresh_file()
        self.refresh_chips()
        self._on_key_changed("")

    # -- alerts and progress ----------------------------------------------------
    def notify(self, text: str, kind: str = "info", action: str = "", callback=None):
        """Pop-up alert at the bottom of the panel. With the panel folded away the
        terminal already prints the same news, so nothing pops up."""
        if not self._expanding:
            return
        self.toast.show_message(text, kind, action, callback)

    def _on_job_started(self, job):
        if not job.tracks_progress:
            return
        self._meter_job = job
        self.meter.start(job.label)
        self.meter_holder.open(True)
        job.progress.connect(self.meter.set_progress)
        job.finished.connect(lambda ok, _err, j=job: self._on_job_finished(j, ok))

    def _on_job_finished(self, job, ok: bool):
        self.meter.finish(ok)

        def fold():
            if getattr(self, "_meter_job", None) is job and not self.app.jobs.busy:
                self.meter_holder.open(False)
        QTimer.singleShot(2400, fold)

    def resizeEvent(self, e):
        super().resizeEvent(e)
        if self.toast.isVisible():
            self.toast._layout()

    # -- collapse --------------------------------------------------------------
    def set_collapsed_mode(self, mode: str, animate: bool = True):
        expanded = mode != "terminal"
        self._expanding = expanded
        self.rocker.set_index(0 if expanded else 1, animate=animate)
        if expanded:
            self.strip.hide()
            self.scroll.show()
        self._anim("t", 1.0 if expanded else 0.0, T.DUR_RAIL if animate else 0, QEasingCurve.Type.InOutCubic)

    def _set_anim_value(self, name, v):
        super()._set_anim_value(name, v)
        if name == "t":
            w = int(RAIL_COLLAPSED + (RAIL_WIDTH - RAIL_COLLAPSED) * self.t)
            self.setFixedWidth(w)
            if self.t < 0.02 and not self._expanding:
                self.scroll.hide()
                self.strip.show()

    # -- file ----------------------------------------------------------------
    def choose_file(self):
        path, _ = QFileDialog.getOpenFileName(self, "Choose a file", self.term.session.cwd)
        if path:
            self.use_file(path)

    def use_file(self, path: str):
        self.app.output_is_auto = True
        self.app.set_input(path)
        size = utils.readable_size(os.path.getsize(path))
        self.app.say.emit(f"Selected file: {os.path.abspath(path)} ({size})", "muted")

    def choose_output(self):
        start = self.app.output_path or (self.app.input_path or self.term.session.cwd)
        path, _ = QFileDialog.getSaveFileName(self, "Save as", start)
        if path:
            if self.app.input_path and os.path.normcase(os.path.abspath(path)) == os.path.normcase(self.app.input_path):
                self.show_error(ServiceError("Input and output can't be the same file", "output"))
                return
            self.app.set_output(path)
            self.app.say.emit(f"Output: {os.path.abspath(path)}", "muted")

    def refresh_file(self):
        path = self.app.input_path
        self.clear_errors()
        if not path or not os.path.isfile(path):
            self.file_well.set_file("", "", "")
            self.out_widget.hide()
            self._update_actions()
            return
        size = os.path.getsize(path)
        encrypted = utils.check_encrypted(path)
        if encrypted and path.lower().endswith(".enx"):
            meta = utils.readable_size(size)
            status = "Encrypted file"
            if self.app.crypto.needs_rsa(path):
                status += " · needs its private RSA key"
        else:
            meta = f"{utils.readable_size(size)}  →  ~{utils.readable_size(utils.estimate_encrypted_size(size))}"
            status = ""
        self.file_well.set_file(os.path.basename(path), meta, status)
        out = self.app.output_path
        self.out_label.setText(os.path.basename(out) if out else "")
        self.out_label.setToolTip(out or "")
        self.out_widget.setVisible(bool(out))
        self._update_actions()

    def _primary(self) -> str:
        path = self.app.input_path
        if path and utils.check_encrypted(path) and path.lower().endswith(".enx"):
            return "decrypt"
        return "encrypt"

    # -- key -------------------------------------------------------------------
    def toggle_key(self):
        shown = self.key.edit.echoMode() == QLineEdit.EchoMode.Normal
        self.key.edit.setEchoMode(QLineEdit.EchoMode.Password if shown else QLineEdit.EchoMode.Normal)
        self.eye.icon_glyph = T.ICON["eye"] if shown else T.ICON["eye_off"]
        self.eye.setToolTip("Show key" if shown else "Hide key")
        self.eye.update()

    def generate_key(self):
        alphabet = string.ascii_letters + string.digits + "!@#$%^&*-_=+"
        self.key.edit.setText("".join(secrets.choice(alphabet) for _ in range(24)))
        if self.key.edit.echoMode() == QLineEdit.EchoMode.Password:
            self.toggle_key()
        self.app.toast.emit("Generated a 24-character key. Copy it somewhere safe.", "info")

    def copy_key(self):
        from PyQt6.QtWidgets import QApplication
        if self.key.text():
            QApplication.clipboard().setText(self.key.text())
            self.app.toast.emit("Key copied", "info")

    def _on_key_changed(self, text):
        n = len(text)
        if n == 0:
            self.key_hint.setText(f"At least {MIN_KEY_LEN} characters")
            self.key_hint.setStyleSheet(f"color: {T.PATINA.name()}; background: transparent;")
        else:
            ok = n >= MIN_KEY_LEN
            self.key_hint.setText(f"{n} character{'s' if n != 1 else ''}" + ("" if ok else f" · at least {MIN_KEY_LEN}"))
            self.key_hint.setStyleSheet(f"color: {(T.PATINA if ok else T.LAMP).name()}; background: transparent;")
        self.key_error.hide()
        self._update_actions()

    # -- RSA -------------------------------------------------------------------
    def refresh_chips(self):
        for chip in self.chips:
            chip.deleteLater()
        self.chips = []
        while self.chip_layout.count():
            self.chip_layout.takeAt(0)
        keys = self.app.rsa.keys()
        if not self.app.rsa.directory_ok():
            self.rsa_empty.setText("Choose a folder to keep RSA keys in.")
        elif not keys:
            self.rsa_empty.setText("No keys in this folder yet.")
        self.rsa_empty.setVisible(not keys)
        self.chip_area.setVisible(bool(keys))
        for k in keys:
            chip = NeuChip(k.filename, k.tag)
            chip.setChecked(k.filename == self.app.rsa_file)
            chip.clicked.connect(lambda checked, name=k.filename: self._chip_clicked(name, checked))
            chip.kind = k.kind
            self.chips.append(chip)
            self.chip_layout.addWidget(chip)
        self.chip_area.setFixedHeight(min(len(keys), 4) * 48 + 2 if keys else 0)

    def _chip_clicked(self, name, checked):
        self.app.select_rsa(name if checked else None)
        if checked:
            kind = next((c.kind for c in self.chips if c.text() == name), None)
            self.app.say.emit(f"RSA key: {name} ({kind or 'unknown'})", "muted")

    def _on_rsa_selected(self, name):
        for chip in self.chips:
            chip.blockSignals(True)
            chip.setChecked(chip.text() == name)
            chip.blockSignals(False)
            chip._anim("depth", chip._rest_depth(), T.DUR_TOGGLE)
        self.rsa_error.hide()

    def _filter_chips(self, want):
        for chip in self.chips:
            dim = want is not None and chip.kind != want
            verb = "Encrypting" if want == "public" else "Decrypting"
            chip.set_dimmed(dim, f"{verb} needs a {want} key" if dim else "")

    def choose_rsa_dir(self):
        path = QFileDialog.getExistingDirectory(self, "Choose the RSA key folder",
                                                self.app.rsa.directory or self.term.session.cwd)
        if path:
            try:
                self.app.set_rsa_directory(path)
                self.app.say.emit(f"RSA folder: {path}", "muted")
            except ServiceError as e:
                self.show_error(e)

    def start_new_pair(self):
        if not self.app.rsa.directory:
            self.choose_rsa_dir()
            if not self.app.rsa.directory:
                return
        self.new_pair_row.show()
        self.pair_name.edit.clear()
        self.pair_name.setFocus()

    def create_pair(self):
        name = self.pair_name.text().strip()
        try:
            fn = self.app.rsa.generate_job(name)
        except ServiceError as e:
            self.show_error(e)
            self.pair_name.shake()
            return
        if self.app.rsa.pair_exists(name) and not getattr(self, "_overwrite_ok", None) == name:
            self._overwrite_ok = name
            self.show_error(ServiceError(f"\"{name}\" already exists. Press Create again to replace it.", "rsa"))
            return
        self._overwrite_ok = None
        self.new_pair_row.hide()
        self.app.say.emit(f"Generating RSA key pair \"{name}\"…", "muted")
        try:
            job = self.app.jobs.start(fn, label=f"RSA pair {name}", kind="rsa", tracks_progress=False)
        except RuntimeError as e:
            self.show_error(ServiceError(str(e)))
            return

        def done(ok, err):
            if ok:
                self.app.refresh_rsa()
                self.app.say.emit(f"Created {name}_public.pem and {name}_private.pem", "success")
                self.app.toast.emit(f"Created RSA key pair \"{name}\"", "success")
            else:
                self.app.say.emit(f"Error: {err}", "error")
                self.app.toast.emit(err, "error")
        job.finished.connect(done)
        self._keep = done

    # -- run -------------------------------------------------------------------
    def _update_actions(self):
        busy = self.app.jobs.busy
        has_file = bool(self.app.input_path)
        for b, op in ((self.encrypt_btn, "encrypt"), (self.decrypt_btn, "decrypt")):
            b.setEnabled(not busy and has_file)
            b.setToolTip("" if has_file else "Choose a file first")
        primary = self._primary()
        self.encrypt_btn.variant = "primary" if primary == "encrypt" else "keycap"
        self.decrypt_btn.variant = "primary" if primary == "decrypt" else "keycap"
        self.encrypt_btn.update()
        self.decrypt_btn.update()
        self.reset_btn.setEnabled(not busy)
        self.new_pair_btn.setEnabled(not busy)

    def _on_busy(self, busy):
        self._update_actions()

    def clear_errors(self):
        for lb in (self.file_error, self.key_error, self.rsa_error, self.general_error):
            lb.hide()

    def show_error(self, e: ServiceError):
        target = {"file": self.file_error, "output": self.file_error, "key": self.key_error,
                  "rsa": self.rsa_error}.get(e.field, self.general_error)
        target.setText(str(e))
        target.show()
        if e.field == "key":
            self.key.shake()

    def start(self, op: str):
        self.clear_errors()
        app = self.app
        out = app.suggested_output(op)
        try:
            if op == "encrypt":
                plan = app.crypto.plan_encrypt(app.input_path, out, self.key.text(), app.rsa_file)
            else:
                plan = app.crypto.plan_decrypt(app.input_path, out, self.key.text(), app.rsa_file)
        except NeedsBenchmark as e:
            self.show_error(e)
            self.notify(str(e), "info", "Run benchmark",
                        lambda c=e.cores: self.term.runner.submit(f"benchmark {c}"))
            return
        except ServiceError as e:
            self.show_error(e)
            return
        self.pending_plan = plan
        note = "The output file already exists and will be replaced." if os.path.exists(plan.output) else ""
        rows = [(k, v) for k, v in plan.summary_rows() if k not in ("Cores", "Size after", "Input")]
        rows = [("Output", os.path.basename(plan.output)) if k == "Output" else (k, v) for k, v in rows]
        rows.insert(0, ("File", os.path.basename(plan.input)))
        self.keys_row.hide()
        self.sheet.open(f"{plan.verb} this file?", rows, f"{plan.verb} {utils.readable_size(plan.size)}", note)
        QTimer.singleShot(T.dur(T.DUR_SHEET) + 40, lambda: self.scroll.ensureWidgetVisible(self.sheet, 0, 0))

    def cancel_pending(self):
        self.pending_plan = None
        self.sheet.close_sheet()
        QTimer.singleShot(T.dur(T.DUR_SHEET), self.keys_row.show)

    def run_pending(self):
        plan, self.pending_plan = self.pending_plan, None
        self.sheet.close_sheet()
        QTimer.singleShot(T.dur(T.DUR_SHEET), self.keys_row.show)
        if plan is None:
            return
        app = self.app
        name = os.path.basename(plan.input)
        self.term.writer.mark()
        app.say.emit(f"{'Encrypting' if plan.op == 'encrypt' else 'Decrypting'} {plan.input}…", "muted")
        try:
            job = app.jobs.start(app.crypto.job(plan), label=f"{plan.verb} {name}", kind=plan.op)
        except RuntimeError as e:
            self.show_error(ServiceError(str(e)))
            return
        live = {"line": None}

        def progress(p, t):
            if live["line"] is None:
                live["line"] = self.term.writer.live("muted")
            live["line"].update(progress_text(p, t))

        def done(ok, err):
            if ok:
                app.say.emit(f"{plan.past} {plan.input}  →  {plan.output}", "success")
                app.say.emit(f"Time taken for operation: {job.elapsed:.6f} s", "muted")
                folder = os.path.dirname(plan.output)
                self.notify(f"{plan.past} {os.path.basename(plan.output)} in {job.elapsed:.1f} s",
                            "success", "Open folder", lambda: os.startfile(folder))
                app.output_is_auto = True
                app.set_input(app.input_path)
            else:
                app.say.emit(f"Error: {err}", "error")
                self.show_error(ServiceError(err))
                self.notify(err, "error")

        job.progress.connect(progress)
        job.message.connect(lambda m: app.say.emit(m, "muted"))
        job.finished.connect(done)
        self._keep = (progress, done)

    def reset(self):
        self.key.edit.clear()
        if self.key.edit.echoMode() == QLineEdit.EchoMode.Normal:
            self.toggle_key()
        self.new_pair_row.hide()
        self.app.reset()
        self.clear_errors()
        self.app.say.emit("Reset the file, key and RSA selection.", "muted")
