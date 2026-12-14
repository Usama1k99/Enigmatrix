"""Tokenizer and argument binder for terminal input.

The tokenizer keeps Windows backslashes as typed, strips matching quotes and
remembers where each token came from, so secret arguments can be masked in
history. Binding follows the old behaviour: positionals fill arguments in
order, ``--name value`` can set any argument, and flags are case-insensitive.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Optional

from .registry import Command, Registry

KEY_PLACEHOLDER = "<key>"


class ParseError(Exception):
    def __init__(self, message: str, usage: str = ""):
        super().__init__(message)
        self.usage = usage


@dataclass
class Token:
    text: str
    start: int
    end: int
    quoted: bool = False


def tokenize(line: str) -> list[Token]:
    tokens: list[Token] = []
    i, n = 0, len(line)
    while i < n:
        if line[i].isspace():
            i += 1
            continue
        start = i
        buf = []
        quoted = False
        while i < n and not line[i].isspace():
            ch = line[i]
            if ch in "\"'":
                quoted = True
                close = line.find(ch, i + 1)
                if close == -1:
                    raise ParseError(f"Missing closing {ch} quote")
                buf.append(line[i + 1:close])
                i = close + 1
            else:
                buf.append(ch)
                i += 1
        tokens.append(Token("".join(buf), start, i, quoted))
    return tokens


@dataclass
class Parsed:
    command: Command
    name_typed: str
    values: dict = field(default_factory=dict)
    extra: dict = field(default_factory=dict)        # unknown flags (allow_unknown_flags)
    positionals: list = field(default_factory=list)  # raw positional strings
    secret_spans: list = field(default_factory=list)
    raw_rest: str = ""

    def __getattr__(self, item) -> Any:
        values = self.__dict__.get("values", {})
        if item in values:
            return values[item]
        raise AttributeError(item)

    def get(self, name: str, default=None):
        return self.values.get(name, default)


def _convert(value: str, kind: str, label: str, choices: tuple, usage: str):
    if kind == "int":
        try:
            value = int(value)
        except ValueError:
            raise ParseError(f"{label} must be a whole number, got \"{value}\"", usage)
    if choices and str(value).lower() not in choices:
        raise ParseError(f"{label} must be one of: {', '.join(choices)}", usage)
    return value.lower() if choices and isinstance(value, str) else value


def parse(line: str, registry: Registry) -> Optional[Parsed]:
    """Parse one input line. Returns None for a blank line."""
    tokens = tokenize(line)
    if not tokens:
        return None
    name_typed = tokens[0].text
    cmd = registry.get(name_typed)
    if cmd is None:
        hint = registry.suggest(name_typed)
        msg = f"Unknown command \"{name_typed}\"."
        if hint:
            msg += f" Did you mean \"{hint}\"?"
        raise ParseError(msg + " Type help to see all commands.")
    parsed = Parsed(command=cmd, name_typed=name_typed)
    if cmd.raw:
        parsed.raw_rest = line[tokens[0].end:].strip()
        return parsed

    usage = f"usage: {cmd.usage}"
    rest = tokens[1:]
    pos_tokens: list[Token] = []
    i = 0
    while i < len(rest):
        tok = rest[i]
        text = tok.text
        if text.startswith("--") and not tok.quoted:
            body = text[2:]
            if not body:
                raise ParseError("\"--\" must be followed by an option name", usage)
            value = None
            if "=" in body:
                body, value = body.split("=", 1)
            spec = cmd.find_flag(body)
            if spec is None:
                if cmd.allow_unknown_flags:
                    if value is None and i + 1 < len(rest) and not rest[i + 1].text.startswith("--"):
                        value = rest[i + 1].text
                        i += 1
                    parsed.extra[body.lower()] = True if value is None else value
                    i += 1
                    continue
                raise ParseError(f"Unknown option --{body} for {cmd.name}", usage)
            if spec.takes_value:
                if value is None:
                    if i + 1 >= len(rest):
                        raise ParseError(f"--{spec.name} needs a value", usage)
                    i += 1
                    value_tok = rest[i]
                    value = value_tok.text
                    span = (value_tok.start, value_tok.end)
                else:
                    span = (tok.start + text.index("=") + 1, tok.end)
                arg = next((a for a in cmd.args if a.name == spec.name), None)
                if arg is not None and arg.secret:
                    parsed.secret_spans.append(span)
                parsed.values[spec.name] = _convert(value, spec.kind, f"--{spec.name}", spec.choices, usage)
            else:
                if value is not None:
                    raise ParseError(f"--{spec.name} doesn't take a value", usage)
                parsed.values[spec.name] = True
        elif text.startswith("-") and len(text) == 2 and text[1].isalpha() and not tok.quoted:
            spec = next((f for f in cmd.flags if text[1].lower() in f.aliases), None)
            if spec is None or spec.takes_value:
                raise ParseError(f"Unknown option {text} for {cmd.name}", usage)
            parsed.values[spec.name] = True
        else:
            pos_tokens.append(tok)
        i += 1

    parsed.positionals = [t.text for t in pos_tokens]
    free_args = [a for a in cmd.args if a.name not in parsed.values]
    for arg in free_args:
        if not pos_tokens:
            break
        if arg.rest:
            parsed.values[arg.name] = [t.text for t in pos_tokens]
            pos_tokens = []
            break
        tok = pos_tokens.pop(0)
        if arg.secret:
            parsed.secret_spans.append((tok.start, tok.end))
        parsed.values[arg.name] = _convert(tok.text, arg.kind, arg.name, arg.choices, usage)
    if pos_tokens:
        extra = " ".join(t.text for t in pos_tokens)
        raise ParseError(f"Too many arguments: {extra}", usage)
    return parsed


def missing_required(parsed: Parsed) -> list[str]:
    return [a.name for a in parsed.command.args
            if a.required and parsed.values.get(a.name) in (None, "")]


def mask_secrets(line: str, spans: list) -> str:
    """Replace secret token spans (e.g. the encryption key) with a placeholder."""
    if not spans:
        return line
    out = line
    for start, end in sorted(spans, reverse=True):
        out = out[:start] + KEY_PLACEHOLDER + out[end:]
    return out
