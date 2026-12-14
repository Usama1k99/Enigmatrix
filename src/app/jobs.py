"""The one place that starts ParallelWorker and wires its WorkerSignals.

Both the GUI and the terminal run long work through ``JobRunner.start``; the
progress meter, the terminal's live progress line and the rail all listen to the
runner instead of to individual workers.
"""
from __future__ import annotations

import time
from typing import Callable, Optional

from PyQt6.QtCore import QObject, QThreadPool, pyqtSignal

from parallel_worker import ParallelWorker


class Job(QObject):
    progress = pyqtSignal(int, int)     # processed, total blocks
    message = pyqtSignal(str)
    finished = pyqtSignal(bool, str)    # ok, error message

    def __init__(self, label: str, kind: str, tracks_progress: bool):
        super().__init__()
        self.label = label
        self.kind = kind                # encrypt | decrypt | benchmark | rsa
        self.tracks_progress = tracks_progress
        self.error: Optional[str] = None
        self.started_at = time.time()
        self.t1: Optional[float] = None
        self.t2: Optional[float] = None
        self.processed = 0
        self.total = 0
        self.done = False

    # Slots run on the GUI thread (bound methods of a GUI-thread QObject).
    def _on_t1(self):
        self.t1 = time.time()

    def _on_t2(self):
        self.t2 = time.time()

    def _on_blocks(self, processed: int, total: int):
        self.processed, self.total = processed, total
        self.progress.emit(processed, total)

    def _on_message(self, text: str, *_):
        text = text.strip()
        # ParallelWorker always emits the old ">>>" prompt when it ends; the new
        # terminal draws its own prompt, so that one is dropped.
        if text and text != ">>>":
            self.message.emit(text)

    def _on_end(self):
        self.done = True
        if self.t2 is None:
            self.t2 = time.time()
        self._runner._release(self)

    @property
    def elapsed(self) -> float:
        start = self.t1 or self.started_at
        end = self.t2 or (time.time() if not self.done else start)
        return max(0.0, end - start)


class JobRunner(QObject):
    busy_changed = pyqtSignal(bool)
    job_started = pyqtSignal(object)
    job_finished = pyqtSignal(object)

    def __init__(self):
        super().__init__()
        self.pool = QThreadPool.globalInstance()
        self.current: Optional[Job] = None
        self._workers = []              # keep references while running

    @property
    def busy(self) -> bool:
        return self.current is not None

    def start(self, fn: Callable, *, label: str, kind: str, tracks_progress: bool = True) -> Job:
        if self.busy:
            raise RuntimeError(f"Wait for \"{self.current.label}\" to finish first")
        job = Job(label, kind, tracks_progress)

        def wrapped(signals):
            try:
                fn(signals)
            except Exception as e:  # reported back on the GUI thread
                job.error = str(e.args[0]) if e.args else e.__class__.__name__

        worker = ParallelWorker(wrapped)
        job._runner = self
        job._worker = worker
        s = worker.signals
        s.time1.connect(job._on_t1)
        s.time2.connect(job._on_t2)
        s.nblock_update.connect(job._on_blocks)
        s.update_terminal.connect(job._on_message)
        s.update_terminal_full.connect(job._on_message)
        s.command_finished.connect(job._on_end)
        self.current = job
        self._workers.append(worker)
        self.busy_changed.emit(True)
        self.job_started.emit(job)
        self.pool.start(worker)
        return job

    def _release(self, job: Job) -> None:
        self.current = None
        if job._worker in self._workers:
            self._workers.remove(job._worker)
        job.finished.emit(job.error is None, job.error or "")
        self.job_finished.emit(job)
        self.busy_changed.emit(False)
