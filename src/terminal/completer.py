"""Tab completion: commands, aliases, options, option values, RSA keys and paths."""
from __future__ import annotations

import os

from app.settings import WINDOW_MODES
from .parser import ParseError, tokenize
from .registry import CATEGORIES, Registry

MODE_WORDS = ("terminal", "gui", *WINDOW_MODES, "reset")


def _split(before: str) -> tuple[list[str], str, int]:
    """Complete tokens, the partial token being typed, and where it starts."""
    try:
        toks = tokenize(before)
        if before and not before[-1].isspace() and toks:
            last = toks[-1]
            return [t.text for t in toks[:-1]], last.text, last.start
        return [t.text for t in toks], "", len(before)
    except ParseError:
        q = max(before.rfind('"'), before.rfind("'"))
        done = [t.text for t in tokenize(before[:q])] if q > 0 else []
        return done, before[q + 1:], q


def common_prefix(items: list[str]) -> str:
    if not items:
        return ""
    lo, hi = min(items, key=str.lower), max(items, key=str.lower)
    i = 0
    while i < len(lo) and i < len(hi) and lo[i].lower() == hi[i].lower():
        i += 1
    return lo[:i]


class Completer:
    def __init__(self, registry: Registry, session, app):
        self.registry = registry
        self.session = session
        self.app = app

    def complete(self, text: str, pos: int) -> tuple[int, list[str]]:
        """Returns (start index of the partial token, candidate replacements)."""
        done, partial, start = _split(text[:pos])
        if not done:
            names = sorted(set(self.registry.names()))
            return start, [n for n in names if n.startswith(partial.lower())]
        cmd = self.registry.get(done[0])
        if cmd is None or cmd.raw:
            return start, []
        prev = done[-1] if len(done) > 1 else ""
        if partial.startswith("-"):
            names = []
            for f in cmd.flags:
                names.append(f"--{f.name}")
            for a in cmd.args:
                if a.flag and not a.rest:
                    names.append(f"--{a.name}")
            return start, [n for n in names if n.startswith(partial.lower())]
        if prev.startswith("--"):
            spec = cmd.find_flag(prev[2:])
            if spec is not None and spec.takes_value:
                if spec.choices:
                    return start, [c for c in spec.choices if c.startswith(partial.lower())]
                if spec.name in ("rsa", "set"):
                    return start, self._keys(partial)
                if spec.kind == "path" or spec.name in ("input", "output", "setdir"):
                    return start, self._paths(partial, dirs_only=spec.name == "setdir")
                return start, []
        positional_index = self._positional_index(cmd, done[1:])
        name = cmd.name
        if name in ("help", "aliases"):
            pool = list(CATEGORIES) + sorted(set(self.registry.names())) if name == "help" \
                else sorted(set(self.registry.names()))
            return start, [c for c in pool if c.startswith(partial.lower())]
        if name in ("mode",):
            return start, [w for w in MODE_WORDS if w.startswith(partial.lower())]
        if name == "set-preference":
            return start, [w for w in ("terminal", "gui", *WINDOW_MODES) if w.startswith(partial.lower())]
        if name == "info":
            return start, [w for w in ("cores", "version", "config") if w.startswith(partial.lower())]
        if name == "motion":
            return start, [w for w in ("on", "off") if w.startswith(partial.lower())]
        if name == "rsa-key":
            if positional_index == 0:
                return start, [w for w in ("list", "use", "new", "dir") if w.startswith(partial.lower())]
            action = next((t for t in done[1:] if not t.startswith("--")), "")
            if action == "use":
                return start, self._keys(partial)
            if action == "dir":
                return start, self._paths(partial, dirs_only=True)
            return start, []
        args = [a for a in cmd.args]
        if positional_index < len(args):
            arg = args[positional_index]
            if arg.name == "rsa":
                return start, self._keys(partial)
            if arg.kind == "path":
                return start, self._paths(partial, dirs_only=cmd.name == "cd")
        return start, []

    @staticmethod
    def _positional_index(cmd, tokens: list[str]) -> int:
        i, n = 0, 0
        while i < len(tokens):
            t = tokens[i]
            if t.startswith("--"):
                spec = cmd.find_flag(t[2:].split("=")[0])
                if spec is not None and spec.takes_value and "=" not in t:
                    i += 1
            else:
                n += 1
            i += 1
        return n

    def _keys(self, partial: str) -> list[str]:
        return [k.filename for k in self.app.rsa.keys() if k.filename.lower().startswith(partial.lower())]

    def _paths(self, partial: str, dirs_only: bool = False) -> list[str]:
        head, tail = os.path.split(partial)
        base = self.session.resolve(head or ".")
        try:
            entries = sorted(os.listdir(base), key=str.lower)
        except OSError:
            return []
        out = []
        for e in entries:
            if not e.lower().startswith(tail.lower()):
                continue
            full = os.path.join(base, e)
            is_dir = os.path.isdir(full)
            if dirs_only and not is_dir:
                continue
            cand = os.path.join(head, e) if head else e
            out.append(cand + (os.sep if is_dir else ""))
        return out


def quote(candidate: str) -> str:
    return f'"{candidate}"' if " " in candidate else candidate
