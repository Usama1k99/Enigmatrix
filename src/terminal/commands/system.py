import json
import os
import sys
import time
import ctypes

from ..registry import CATEGORIES, Arg, Flag, command


def render_help(ctx, topic=None):
    out, reg = ctx.out, ctx.registry
    if not topic:
        out.line("Commands by category", "head")
        rows = [(name.capitalize(), f"{desc}  ({len(reg.in_category(name))})") for name, desc in CATEGORIES.items()]
        out.kv(rows)
        out.muted('Type "help <category>" to list its commands, or "help <command>" for details.')
        return
    topic_l = topic.lower()
    if topic_l in CATEGORIES:
        out.line(f"{topic_l.capitalize()} commands", "head")
        out.kv([(c.name, c.summary) for c in reg.in_category(topic_l)])
        return
    cmd = reg.get(topic_l)
    if cmd is None:
        hint = reg.suggest(topic_l)
        out.error(f"No command or category called \"{topic}\"." + (f" Did you mean \"{hint}\"?" if hint else ""))
        return
    out.spans([(cmd.name, "head"), (f"  {cmd.summary}", "plain")])
    out.spans([("  usage  ", "muted"), (cmd.usage, "lamp")])
    if cmd.args:
        out.line("Arguments", "muted")
        out.kv([(a.display, a.help + ("" if not a.flag or a.rest else f"  (or --{a.name})")) for a in cmd.args], indent=4)
    if cmd.flags:
        out.line("Options", "muted")
        rows = []
        for f in cmd.flags:
            names = f.display + "".join(f", -{a}" if len(a) == 1 else f", --{a}" for a in f.aliases)
            rows.append((names, f.help))
        out.kv(rows, indent=4)
    if cmd.details:
        for line in cmd.details.splitlines():
            out.line("  " + line, "plain")
    if cmd.examples:
        out.line("Examples", "muted")
        for ex in cmd.examples:
            out.line("    " + ex, "path")
    if cmd.aliases:
        out.spans([("  aliases  ", "muted"), (", ".join(cmd.aliases), "plain")])


@command("help", aliases=["h"], category="general", summary="List commands or show how one works",
         args=[Arg("topic", required=False, flag=False, help="A command or category")],
         examples=("help", "help encryption", "help encrypt"))
def help_cmd(ctx, a):
    render_help(ctx, a.get("topic"))


@command("aliases", aliases=["alias"], category="general", summary="Show every name a command answers to",
         args=[Arg("command", required=False, flag=False, help="Command name or alias")])
def aliases_cmd(ctx, a):
    name = a.get("command")
    if not name:
        ctx.out.kv([(c.name, ", ".join(c.aliases) or "—") for c in ctx.registry.commands()])
        return
    cmd = ctx.registry.get(name)
    if cmd is None:
        ctx.out.error(f"Invalid command name \"{name}\"")
        return
    ctx.out.line(f"Aliases for {name}: " + " | ".join((cmd.name, *cmd.aliases)))


@command("clear", aliases=["cls"], category="general", summary="Clear the screen and show the banner",
         flags=[Flag("plain", help="Clear without the banner")],
         details="Ctrl+L does the same.")
def clear_cmd(ctx, a):
    from .fun import show_banner
    if a.get("plain"):
        ctx.out.clear()
    else:
        show_banner(ctx, welcome=True, clear=True, speed=250)


@command("exit", aliases=["close"], category="general", summary="Close Enigmatrix")
def exit_cmd(ctx, a):
    ctx.runner.exit_requested.emit()


@command("run-as-admin", aliases=["admin", "sudo"], category="general",
         summary="Restart Enigmatrix with admin rights")
def admin_cmd(ctx, a):
    script = os.path.abspath(sys.executable)
    params = " ".join(f'"{p}"' if " " in p else p for p in sys.argv)
    working_dir = os.getcwd()
    if os.name == "nt":
        if ctypes.windll.shell32.IsUserAnAdmin():
            ctx.out.line("Already running as admin.")
            return
        response = ctypes.windll.shell32.ShellExecuteW(None, "runas", script, params, working_dir, 5)
        if response > 32:
            ctx.out.line("Restarting Enigmatrix with admin rights…")
            time.sleep(0.5)
            ctx.runner.exit_requested.emit()
        else:
            ctx.out.error("Couldn't restart with admin rights.")
    else:
        if os.geteuid() == 0:
            ctx.out.line("Already running as root.")
            return
        os.execvp("sudo", ["sudo", script] + sys.argv)


@command("history", category="general", summary="Show or clear the command history",
         flags=[Flag("clear", help="Forget every saved command")])
def history_cmd(ctx, a):
    h = ctx.session.history
    if a.get("clear"):
        h.clear()
        ctx.out.line("History cleared.")
        return
    if not h.entries:
        ctx.out.muted("No commands yet.")
        return
    width = len(str(len(h.entries)))
    for i, entry in enumerate(h.entries, 1):
        ctx.out.spans([(str(i).rjust(width) + "  ", "dim"), (entry, "plain")])


@command("motion", category="utility", summary="Turn animations and typing effects on or off",
         args=[Arg("state", required=False, flag=False, choices=("on", "off"), help="on or off")])
def motion_cmd(ctx, a):
    state = a.get("state")
    if state is None:
        ctx.out.line(f"Motion is {'on' if ctx.app.settings.motion else 'off'}.")
        return
    ctx.app.settings.set_prefs(motion=(state == "on"))
    ctx.app.motion_changed.emit(state == "on")
    ctx.out.line(f"Motion turned {state}.")


@command("test", aliases=["testing"], category="misc", summary="Echo parsed arguments (debug)",
         args=[Arg("args", required=False, flag=False, rest=True)], hidden=True, allow_unknown_flags=True)
def test_cmd(ctx, a):
    if a.positionals:
        ctx.out.line(json.dumps(a.positionals, indent=4))
    flags = {**{k: v for k, v in a.values.items() if k != "args"}, **a.extra}
    if flags:
        ctx.out.line(json.dumps(flags, indent=4))

