"""Enigmatrix entry point."""
import os
import sys


def _base_dir() -> str:
    if getattr(sys, "frozen", False):
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.abspath(__file__))


def run() -> int:
    base = _base_dir()
    # assets/, qss/, terminal_texts/ and config.json are resolved relative to here
    os.chdir(base)
    if base not in sys.path:
        sys.path.insert(0, base)

    if os.name == "nt":
        try:
            import ctypes
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("Enigmatrix.App")
        except Exception:
            pass

    from PyQt6.QtGui import QColor, QPalette
    from PyQt6.QtWidgets import QApplication

    app = QApplication(sys.argv)
    app.setStyle("Fusion")

    from neu import tokens as T
    T.load_fonts(base)
    app.setFont(T.ui_font(14))
    pal = QPalette()
    for role, color in ((QPalette.ColorRole.Window, T.BENCH), (QPalette.ColorRole.Base, T.WELL),
                        (QPalette.ColorRole.Text, T.ETCHED), (QPalette.ColorRole.WindowText, T.ETCHED),
                        (QPalette.ColorRole.Button, T.BENCH), (QPalette.ColorRole.ButtonText, T.ETCHED),
                        (QPalette.ColorRole.Highlight, T.alpha(T.LAMP, 0.4)),
                        (QPalette.ColorRole.HighlightedText, T.ETCHED),
                        (QPalette.ColorRole.ToolTipBase, T.WELL), (QPalette.ColorRole.ToolTipText, T.ETCHED)):
        pal.setColor(role, color)
    app.setPalette(pal)
    app.setStyleSheet(
        f"QToolTip {{ background: {T.WELL.name()}; color: {T.ETCHED.name()};"
        f" border: 1px solid {T.BENCH_LIT.name()}; padding: 6px 8px; border-radius: 6px; }}"
        f" QMenu {{ background: {T.WELL.name()}; color: {T.ETCHED.name()}; border: 1px solid {T.BENCH_LIT.name()};"
        f" padding: 4px; }} QMenu::item {{ padding: 6px 18px; border-radius: 4px; }}"
        f" QMenu::item:selected {{ background: {T.BENCH_LIT.name()}; }}"
        f" QMenu::item:disabled {{ color: {T.DIM.name()}; }}")

    import terminal.commands  # noqa: F401  (registers commands)
    from ui.main_window import MainWindow

    window = MainWindow()
    window.start()
    return app.exec()


if __name__ == "__main__":
    sys.exit(run())
