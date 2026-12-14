"""Typed access to config.json through the existing utils helpers.

The file keeps its original shape: rsa_directory, preferences, benchmarks,
command_history. ``preferences.motion`` is the only new (optional) key.
"""
from __future__ import annotations

import os

import utils
from cfg import CONFIG_FILE

WINDOW_MODES = ("fullscreen", "maximize", "normal", "small")
UI_MODES = ("gui", "terminal")


def default_config() -> dict:
    return {
        "rsa_directory": None,
        "preferences": {
            "cores": utils.get_default_core_count(),
            "window_mode": "normal",
            "ui_mode": "gui",
        },
        "benchmarks": {},
        "command_history": [],
    }


class Settings:
    def __init__(self):
        if not os.path.exists(CONFIG_FILE):
            utils.dump_config(default_config())
        cfg = self.load()
        changed = False
        for key, value in default_config().items():
            if key not in cfg or cfg[key] is None and key != "rsa_directory":
                cfg[key] = value
                changed = True
        for key, value in default_config()["preferences"].items():
            if key not in cfg["preferences"]:
                cfg["preferences"][key] = value
                changed = True
        if changed:
            utils.dump_config(cfg)

    # -- raw access ---------------------------------------------------------
    @staticmethod
    def load() -> dict:
        return utils.load_config() or default_config()

    @staticmethod
    def save(cfg: dict) -> None:
        utils.dump_config(cfg)

    def update(self, fn) -> dict:
        cfg = self.load()
        fn(cfg)
        self.save(cfg)
        return cfg

    # -- preferences --------------------------------------------------------
    @property
    def prefs(self) -> dict:
        return dict(self.load().get("preferences", {}))

    @property
    def cores(self) -> int:
        return int(self.prefs.get("cores") or utils.get_default_core_count())

    @property
    def ui_mode(self) -> str:
        mode = self.prefs.get("ui_mode", "gui")
        return mode if mode in UI_MODES else "gui"

    @property
    def window_mode(self) -> str:
        mode = self.prefs.get("window_mode", "normal")
        return mode if mode in WINDOW_MODES else "normal"

    @property
    def motion(self) -> bool:
        return bool(self.prefs.get("motion", True))

    def set_prefs(self, **values) -> None:
        def apply(cfg):
            cfg.setdefault("preferences", {}).update(values)
        self.update(apply)

    def reset_prefs(self) -> dict:
        defaults = default_config()["preferences"]
        self.update(lambda cfg: cfg.__setitem__("preferences", {**cfg.get("preferences", {}), **defaults}))
        return defaults

    # -- benchmarks ---------------------------------------------------------
    @property
    def benchmarks(self) -> dict:
        return dict(self.load().get("benchmarks", {}))

    def benchmark_for(self, cores: int):
        return self.benchmarks.get(str(cores))

    def save_benchmark(self, cores: int, seconds: float) -> None:
        def apply(cfg):
            bms = cfg.get("benchmarks", {})
            bms[str(cores)] = round(seconds, 6)
            cfg["benchmarks"] = {str(k): bms[str(k)] for k in sorted(map(int, bms))}
        self.update(apply)

    # -- RSA ----------------------------------------------------------------
    @property
    def rsa_directory(self) -> str:
        return self.load().get("rsa_directory") or ""

    def set_rsa_directory(self, path: str) -> None:
        utils.save_rsa_directory(path)

    # -- history ------------------------------------------------------------
    @property
    def history(self) -> list[str]:
        return list(utils.load_command_history())

    def save_history(self, entries: list[str]) -> None:
        self.update(lambda cfg: cfg.__setitem__("command_history", list(entries)))
