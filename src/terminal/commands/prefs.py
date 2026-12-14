import json
import os

from app.settings import UI_MODES, WINDOW_MODES
from cfg import VERSION
from ..parser import ParseError
from ..registry import Arg, Flag, command
from ..runner import RunJob

UI_WORDS = {"terminal": "terminal", "gui": "gui", "ui": "gui"}


def _words(a):
    return [w.lower() for w in (a.get("words") or [])]


@command("mode", aliases=["m"], category="utility", summary="Switch between panel and terminal, or change the window",
         args=[Arg("words", required=False, flag=False, rest=True,
                   help="Any of: terminal, gui, fullscreen, maximize, normal, small, reset")],
         flags=[Flag("terminal", help="Hide the side panel"),
                Flag("gui", aliases=("ui",), help="Show the side panel"),
                Flag("fullscreen", help="Fullscreen window"),
                Flag("maximize", help="Maximized window"),
                Flag("normal", help="Normal window (1200×800)"),
                Flag("small", help="Small window (1200×700)"),
                Flag("reset", help="Normal window with the side panel")],
         details="With no arguments, shows the current mode. Changes last until you close the app;\n"
                 "use set-preference to keep them.",
         examples=("mode --terminal", "m --fullscreen --terminal", "mode gui normal"))
def mode_cmd(ctx, a):
    words = set(_words(a)) | {k for k, v in a.values.items() if v is True}
    unknown = [w for w in words if w not in (*WINDOW_MODES, *UI_WORDS, "reset")]
    if unknown:
        raise ParseError(f"Unknown mode: {', '.join(unknown)}")
    app = ctx.app
    if not words:
        ctx.out.kv([("Panel", "shown" if app.ui_mode == "gui" else "hidden (terminal only)"),
                    ("Saved window", app.settings.window_mode)])
        return
    if "reset" in words:
        ctx.out.line("Switching to the normal window with the side panel.")
        app.apply_window_mode("normal")
        app.set_ui_mode("gui")
        return
    window = next((w for w in WINDOW_MODES if w in words), None)
    ui = next((UI_WORDS[w] for w in UI_WORDS if w in words), None)
    if window:
        ctx.out.line(f"Switching to {window} window.")
        app.apply_window_mode(window)
    if ui:
        ctx.out.line("Showing the side panel." if ui == "gui" else "Showing only the terminal.")
        app.set_ui_mode(ui)


@command("set-preference", aliases=["preference", "prefer"], category="utility",
         summary="Save window, panel and CPU-core preferences",
         args=[Arg("words", required=False, flag=False, rest=True,
                   help="Values can also be given bare: prefer terminal maximize 4")],
         flags=[Flag("window", value="mode", choices=WINDOW_MODES, help="fullscreen, maximize, normal or small"),
                Flag("ui", value="mode", choices=("terminal", "gui", "ui"), help="terminal or gui"),
                Flag("cores", value="n", kind="int", help="CPU cores for encryption (2 to your CPU count)"),
                Flag("default", help="Restore the default preferences")],
         details="Preferences apply now and every time Enigmatrix starts.\n"
                 "With no arguments, shows the saved preferences.",
         examples=("set-preference --ui terminal --window fullscreen --cores 4", "prefer --default"))
def prefer_cmd(ctx, a):
    app, out = ctx.app, ctx.out
    settings = app.settings
    if a.get("default"):
        p = settings.reset_prefs()
        out.line("Restored the default preferences:")
        out.kv([("Window", p["window_mode"]), ("Panel", p["ui_mode"]), ("Cores", str(p["cores"]))])
        app.apply_preferences()
        return
    window, ui, cores = a.get("window"), a.get("ui"), a.get("cores")
    for w in _words(a):
        if w in WINDOW_MODES:
            window = w
        elif w in UI_WORDS:
            ui = w
        elif w.isdigit():
            cores = int(w)
        else:
            raise ParseError(f"Unknown preference \"{w}\"", "usage: set-preference --window <mode> --ui <mode> --cores <n>")
    if not (window or ui or cores):
        p = settings.prefs
        out.kv([("Window", p.get("window_mode")), ("Panel", p.get("ui_mode")),
                ("Cores", str(p.get("cores"))), ("Motion", "on" if settings.motion else "off")])
        out.muted('Change them with "set-preference --window maximize --ui terminal --cores 4".')
        return
    changes = {}
    if window:
        changes["window_mode"] = window
        out.line(f"Window preference: {window}")
    if ui:
        changes["ui_mode"] = UI_WORDS[ui]
        out.line(f"Panel preference: {UI_WORDS[ui]}")
    needs_bm = False
    if cores:
        hi = os.cpu_count() or 2
        if not 2 <= cores <= hi:
            out.error(f"Core count must be between 2 and {hi}, got {cores}.")
            return
        changes["cores"] = cores
        out.line(f"Core preference: {cores}")
        needs_bm = settings.benchmark_for(cores) is None
    settings.set_prefs(**changes)
    app.apply_preferences()
    out.success("Preferences saved.")
    if needs_bm:
        out.muted(f"No benchmark for {cores} cores yet, running one.")
        ctx.runner.run_later(f"benchmark {cores}")


@command("benchmark", aliases=["benchm", "bmark", "bm"], category="utility",
         summary="Time a 100 MB encryption to estimate future runs",
         args=[Arg("cores", required=False, kind="int", help="Cores to test (default: half your CPU)")],
         details="Encrypts a generated 100 MB file and saves the time for that core count.\n"
                 "The test files are deleted afterwards; your files aren't touched.",
         examples=("benchmark", "bm 4"))
def benchmark_cmd(ctx, a):
    app = ctx.app
    ncores, fn = app.bench.job(a.get("cores"))
    before = app.settings.benchmark_for(ncores)
    ctx.out.muted(f"Running benchmark with {ncores} cores…")
    ok, _ = yield RunJob(fn, label=f"Benchmark ({ncores} cores)", kind="benchmark")
    if ok:
        after = app.settings.benchmark_for(ncores)
        if before and after:
            change = (after - before) / before * 100
            ctx.out.muted(f"Previous run: {before:.2f} s ({change:+.0f}%).")
        ctx.out.success(f"Saved benchmark for {ncores} cores.")


@command("info", aliases=["showinfo", "getinfo"], category="general",
         summary="Show version, CPU cores in use and saved settings",
         args=[Arg("words", required=False, flag=False, rest=True, help="cores, version or config")],
         flags=[Flag("cores", aliases=("core", "cpus", "cpu"), help="CPU cores used for encryption"),
                Flag("version", aliases=("ver", "v"), help="Enigmatrix version"),
                Flag("config", aliases=("cfg",), help="Saved configuration")])
def info_cmd(ctx, a):
    settings = ctx.app.settings
    words = set(_words(a))
    cores = a.get("cores") or words & {"cores", "core", "cpus", "cpu"}
    version = a.get("version") or words & {"version", "ver", "v"}
    config = a.get("config") or words & {"config", "cfg"}
    if not (cores or version or config):
        bm = settings.benchmark_for(settings.cores)
        ctx.out.kv([("Version", VERSION), ("Cores", f"{settings.cores} of {os.cpu_count()}"),
                    ("Benchmark", f"{bm:.2f} s per 100 MB" if bm else "not run yet"),
                    ("RSA folder", settings.rsa_directory or "not set")])
        return
    if cores:
        ctx.out.line(f"Enigmatrix uses {settings.cores} cores of your CPU.")
    if version:
        ctx.out.line(f"Enigmatrix version {VERSION}")
    if config:
        cfg = settings.load()
        cfg.pop("command_history", None)
        ctx.out.line(json.dumps(cfg, indent=4))
