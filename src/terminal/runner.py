"""Runs terminal input: calculator, comments, commands, confirmations, jobs.

Handlers are plain functions ``handler(ctx, parsed)``. A handler may be a
generator that yields:

* ``Confirm(question, rows)``: the runner asks y/n and sends back True/False
  (on "no" the generator is closed and "Operation cancelled." is printed).
* ``RunJob(fn, label, kind)``: the runner starts it through the shared
  JobRunner, shows a live progress line, and sends back ``(ok, error)``.

State machine: idle -> confirming -> running -> idle. Lines typed while a job
runs are queued and run in order afterwards.
"""
from __future__ import annotations

import inspect
from dataclasses import dataclass, field
from typing import Callable, Optional

from PyQt6.QtCore import QObject, QTimer, pyqtSignal

from app.services import ServiceError
from . import calc
from .output import progress_text
from .parser import ParseError, mask_secrets, missing_required, parse
from .registry import REGISTRY, Registry


@dataclass
class Confirm:
    question: str
    rows: list = field(default_factory=list)


@dataclass
class RunJob:
    fn: Callable
    label: str
    kind: str
    tracks_progress: bool = True


@dataclass
class Context:
    out: object            # TerminalWriter
    session: object        # Session
    app: object            # AppController
    runner: "CommandRunner"
    registry: Registry


class CommandRunner(QObject):
    state_changed = pyqtSignal(str)      # idle | confirming | running
    exit_requested = pyqtSignal()

    def __init__(self, out, session, app, registry: Registry = REGISTRY):
        super().__init__()
        self.ctx = Context(out, session, app, self, registry)
        self.out = out
        self.session = session
        self.app = app
        self.registry = registry
        self.state = "idle"
        self.queue: list[str] = []
        self._gen = None
        self._job = None
        app.jobs.busy_changed.connect(self._on_busy_changed)

    # -- state ---------------------------------------------------------------
    def _set_state(self, state: str) -> None:
        if state != self.state:
            self.state = state
            self.state_changed.emit(state)
        if state == "idle" and self.queue and not self.app.jobs.busy:
            QTimer.singleShot(0, self._drain)

    def _drain(self) -> None:
        if self.state == "idle" and self.queue and not self.app.jobs.busy:
            self.submit(self.queue.pop(0), record=False)

    def _on_busy_changed(self, busy: bool) -> None:
        if not busy and self.state == "idle":
            QTimer.singleShot(0, self._drain)

    @property
    def prompt(self) -> str:
        return "y/n ›" if self.state == "confirming" else "›"

    # -- input ---------------------------------------------------------------
    def submit(self, line: str, record: bool = True) -> None:
        if self.state == "confirming":
            return self._answer(line)
        if self.state == "running" or self.app.jobs.busy:
            if line.strip():
                self.queue.append(line)
                self.out.muted(f"Queued: {line.strip()}")
                if record:
                    self.session.history.add(line)
            return
        self._execute(line, record)

    def run_later(self, line: str) -> None:
        """Run ``line`` after the current command finishes (echoed like typed input)."""
        self.queue.append(line)
        if self.state == "idle" and not self.app.jobs.busy:
            QTimer.singleShot(0, self._drain)

    def cancel_confirm(self) -> None:
        if self.state == "confirming":
            self.out.command("n", self.prompt)
            self._finish_confirm(False)

    def _answer(self, line: str) -> None:
        answer = line.strip().lower()
        self.out.command(line.strip(), self.prompt)
        if answer in ("y", "yes"):
            self._finish_confirm(True)
        elif answer in ("n", "no", ""):
            self._finish_confirm(False)
        else:
            self.out.muted("Type y to continue or n to cancel.")

    def _finish_confirm(self, ok: bool) -> None:
        gen = self._gen
        if not ok:
            self._gen = None
            if gen is not None:
                gen.close()
            self.out.muted("Operation cancelled.")
            self._set_state("idle")
            return
        self._set_state("idle")
        self._drive(gen, True)

    # -- execution -----------------------------------------------------------
    def _execute(self, line: str, record: bool) -> None:
        stripped = line.strip()
        self.out.mark()
        if not stripped:
            self.out.command("")
            return
        if stripped.startswith("#"):
            self.out.spans([("› ", "prompt"), (stripped, "dim")])
            if record:
                self.session.history.add(stripped)
            return
        try:
            value = calc.evaluate(stripped)
        except calc.CalcError as e:
            self.out.command(stripped)
            self.out.error(f"Error: {e}")
            if record:
                self.session.history.add(stripped)
            return
        if value is not None:
            self.out.command(stripped)
            self.out.line(str(value), "lamp")
            if record:
                self.session.history.add(stripped)
            return
        try:
            parsed = parse(stripped, self.registry)
        except ParseError as e:
            self.out.command(stripped)
            self.out.error(str(e))
            if e.usage:
                self.out.muted(e.usage)
            if record:
                self.session.history.add(stripped)
            return
        masked = mask_secrets(stripped, parsed.secret_spans)
        self.out.command(masked)
        if record:
            self.session.history.add(masked)
        cmd = parsed.command
        missing = missing_required(parsed)
        if missing:
            self.out.error(f"{cmd.name}: missing {', '.join('<' + m + '>' for m in missing)}")
            self.out.muted(f"usage: {cmd.usage}")
            self.out.muted(f"Type \"help {cmd.name}\" for details.")
            return
        try:
            result = cmd.handler(self.ctx, parsed)
        except ParseError as e:
            self.out.error(str(e))
            self.out.muted(e.usage or f"usage: {cmd.usage}")
            return
        except ServiceError as e:
            self.out.error(str(e))
            return
        except Exception as e:
            self.out.error(f"Error: {e}")
            return
        if inspect.isgenerator(result):
            self._drive(result, None)

    def _drive(self, gen, value) -> None:
        while True:
            try:
                item = gen.send(value)
            except StopIteration:
                self._gen = None
                self._set_state("idle")
                return
            except ParseError as e:
                self.out.error(str(e))
                if e.usage:
                    self.out.muted(e.usage)
                self._gen = None
                self._set_state("idle")
                return
            except ServiceError as e:
                self.out.error(str(e))
                self._gen = None
                self._set_state("idle")
                return
            except Exception as e:
                self.out.error(f"Error: {e}")
                self._gen = None
                self._set_state("idle")
                return
            if isinstance(item, Confirm):
                if item.rows:
                    self.out.kv(item.rows)
                self.out.spans([(item.question + " ", "plain"), ("(y/n)", "lamp")])
                self._gen = gen
                self._set_state("confirming")
                return
            if isinstance(item, RunJob):
                try:
                    job = self.app.jobs.start(item.fn, label=item.label, kind=item.kind,
                                              tracks_progress=item.tracks_progress)
                except RuntimeError as e:
                    value = (False, str(e))
                    continue
                self._gen = gen
                self._set_state("running")
                self._attach(job, item)
                return
            value = None

    def _attach(self, job, item: RunJob) -> None:
        live = {"line": None}

        def on_progress(processed, total):
            if live["line"] is None:
                live["line"] = self.out.live("muted")
            live["line"].update(progress_text(processed, total))

        def on_message(text):
            self.out.muted(text)

        def on_finished(ok, error):
            if ok and job.tracks_progress and job.t1:
                self.out.muted(f"Time taken for operation: {job.elapsed:.6f} s")
            if not ok:
                self.out.error(f"Error: {error}")
            gen, self._gen = self._gen, None
            self._set_state("idle")
            if gen is not None:
                self._drive(gen, (ok, error))

        if item.tracks_progress:
            job.progress.connect(on_progress)
        job.message.connect(on_message)
        job.finished.connect(on_finished)
        self._job_slots = (on_progress, on_message, on_finished)  # keep alive
