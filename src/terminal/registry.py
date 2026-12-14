"""Single source of truth for terminal commands.

Every command is declared once with ``@command(...)``: its name, aliases,
category, help text, arguments and handler. Help output, alias lookup and
tab completion are all generated from these declarations.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Callable, Optional

CATEGORIES = {
    "encryption": "Encrypt and decrypt files",
    "general": "Files, folders and the app itself",
    "utility": "Modes, preferences, RSA keys and benchmarks",
    "misc": "Small extras",
}


@dataclass
class Arg:
    """A positional argument. With ``flag=True`` it can also be given as ``--name value``."""
    name: str
    required: bool = True
    kind: str = "str"            # str | path | int
    flag: bool = True
    secret: bool = False         # masked in history
    choices: tuple = ()
    help: str = ""
    rest: bool = False           # swallow every remaining positional token

    @property
    def display(self) -> str:
        if self.rest:
            return f"[{'|'.join(self.choices)}…]" if self.choices else f"[{self.name}…]"
        return f"<{self.name}>" if self.required else f"[{self.name}]"


@dataclass
class Flag:
    """An option. Boolean flags never consume the next token."""
    name: str
    aliases: tuple = ()
    value: Optional[str] = None  # metavar when the flag takes a value; None = boolean
    kind: str = "str"            # str | path | int
    choices: tuple = ()
    help: str = ""

    @property
    def takes_value(self) -> bool:
        return self.value is not None

    @property
    def display(self) -> str:
        return f"--{self.name} <{self.value}>" if self.takes_value else f"--{self.name}"


@dataclass
class Command:
    name: str
    handler: Callable
    category: str
    summary: str
    aliases: tuple = ()
    args: list = field(default_factory=list)
    flags: list = field(default_factory=list)
    details: str = ""
    examples: tuple = ()
    hidden: bool = False
    raw: bool = False            # handler receives the raw text after the command name
    allow_unknown_flags: bool = False

    @property
    def usage(self) -> str:
        parts = [self.name] + [a.display for a in self.args]
        return " ".join(parts)

    def find_flag(self, name: str) -> Optional[Flag]:
        name = name.lower()
        for f in self.flags:
            if name == f.name or name in f.aliases:
                return f
        for a in self.args:
            if a.flag and name == a.name:
                return Flag(a.name, value=a.name, kind=a.kind, choices=a.choices, help=a.help)
        return None


class Registry:
    def __init__(self):
        self._commands: dict[str, Command] = {}
        self._lookup: dict[str, Command] = {}

    def add(self, cmd: Command) -> Command:
        if cmd.category not in CATEGORIES:
            raise ValueError(f"Unknown category {cmd.category!r} for {cmd.name!r}")
        for name in (cmd.name, *cmd.aliases):
            if name in self._lookup:
                raise ValueError(f"Command name {name!r} is already registered")
            self._lookup[name] = cmd
        self._commands[cmd.name] = cmd
        return cmd

    def get(self, name: str) -> Optional[Command]:
        return self._lookup.get(name.lower())

    def commands(self, include_hidden: bool = False) -> list[Command]:
        return [c for c in self._commands.values() if include_hidden or not c.hidden]

    def in_category(self, category: str) -> list[Command]:
        return [c for c in self.commands() if c.category == category]

    def names(self, include_aliases: bool = True) -> list[str]:
        out = []
        for c in self.commands():
            out.append(c.name)
            if include_aliases:
                out.extend(c.aliases)
        return out

    def suggest(self, name: str) -> Optional[str]:
        import difflib
        match = difflib.get_close_matches(name.lower(), self.names(), n=1, cutoff=0.6)
        if not match:
            return None
        return self._lookup[match[0]].name


REGISTRY = Registry()


def command(name: str, *, category: str, summary: str, aliases=(), args=(), flags=(),
            details: str = "", examples=(), hidden: bool = False, raw: bool = False,
            allow_unknown_flags: bool = False, registry: Registry = REGISTRY):
    """Register the decorated function as a terminal command."""
    def decorator(func):
        registry.add(Command(
            name=name, handler=func, category=category, summary=summary,
            aliases=tuple(aliases), args=list(args), flags=list(flags),
            details=details.strip(), examples=tuple(examples), hidden=hidden,
            raw=raw, allow_unknown_flags=allow_unknown_flags,
        ))
        return func
    return decorator
