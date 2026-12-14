from cfg import ASCII_FILE
from .. import calc
from ..registry import Arg, Flag, command

WELCOME = "Welcome to Enigmatrix. Type help to see what it can do."


def show_banner(ctx, welcome=False, clear=False, speed=300):
    out = ctx.out
    if clear:
        out.clear()
    try:
        with open(ASCII_FILE, "r", encoding="utf-8") as f:
            art = f.read().rstrip("\n")
    except OSError:
        art = "Enigmatrix"
    out.line(art, "banner", typed=True, speed=speed * 4)
    if welcome:
        out.blank()
        out.line(WELCOME, "plain", typed=True, speed=speed // 4 * 3)


@command("ascii-art", aliases=["ascii", "art"], category="misc", summary="Show the Enigmatrix banner",
         args=[Arg("mode", required=False, flag=False, choices=("clear",), help="\"clear\" clears the screen first")],
         flags=[Flag("clear", help="Clear the screen, then show the banner with the welcome line")])
def ascii_cmd(ctx, a):
    clear = bool(a.get("clear")) or a.get("mode") == "clear"
    show_banner(ctx, welcome=clear, clear=clear, speed=220)


@command("echo", aliases=["print", "say"], category="misc", summary="Print text (arithmetic is worked out)",
         raw=True, examples=("echo Hello, World!", "say 2**16"))
def echo_cmd(ctx, a):
    text = a.raw_rest
    try:
        value = calc.evaluate(text) if text else None
    except calc.CalcError:
        value = None
    ctx.out.line(str(value) if value is not None else text)


@command("#", category="misc", summary="A comment: does nothing", raw=True)
def comment_cmd(ctx, a):
    pass
