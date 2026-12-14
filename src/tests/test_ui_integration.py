"""Headless end-to-end check of the new UI: window builds, commands run, and
encrypt/decrypt through the terminal produce exactly what the core produces.

Run from src/:  python -m unittest tests.test_ui_integration
"""
import hashlib
import json
import os
import shutil
import sys
import tempfile
import time
import unittest

SRC = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, SRC)
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PyQt6.QtWidgets import QApplication  # noqa: E402

import encryptor  # noqa: E402


def sha(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


class UiIntegration(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="enigmatrix_ui_")
        for d in ("assets", "terminal_texts"):
            shutil.copytree(os.path.join(SRC, d), os.path.join(cls.tmp, d))
        cls.old_cwd = os.getcwd()
        os.chdir(cls.tmp)
        with open("config.json", "w") as f:
            json.dump({"rsa_directory": None,
                       "preferences": {"cores": 2, "window_mode": "normal", "ui_mode": "gui", "motion": False},
                       "benchmarks": {"2": 20.0}, "command_history": []}, f)
        cls.qapp = QApplication.instance() or QApplication([])
        from neu import tokens as T
        T.load_fonts(cls.tmp)
        import terminal.commands  # noqa: F401
        from ui.main_window import MainWindow
        cls.win = MainWindow()
        cls.win.start()
        cls.pump(0.3)

    @classmethod
    def tearDownClass(cls):
        cls.win.close()
        os.chdir(cls.old_cwd)
        shutil.rmtree(cls.tmp, ignore_errors=True)

    @classmethod
    def pump(cls, seconds):
        end = time.time() + seconds
        while time.time() < end:
            cls.qapp.processEvents()
            time.sleep(0.005)

    def run_cmd(self, line, timeout=60):
        t = self.win.terminal
        t.runner.submit(line)
        end = time.time() + timeout
        while time.time() < end:
            self.qapp.processEvents()
            if t.runner.state != "running" and not self.win.app.jobs.busy and not t.runner.queue:
                break
            time.sleep(0.01)
        t.writer.skip()
        self.pump(0.05)
        return t.console.toPlainText()

    def test_1_help_and_basics(self):
        text = self.run_cmd("help")
        self.assertIn("Encryption", text)
        text = self.run_cmd("help encrypt")
        self.assertIn("usage  encrypt <input> <output> <key> [rsa]", text)
        self.assertIn("1024", self.run_cmd("2**10"))
        self.assertIn('Did you mean "encrypt"', self.run_cmd("encyrpt a b c"))
        self.assertIn("Hello, World!", self.run_cmd("say Hello, World!"))
        self.run_cmd("m --terminal")
        self.assertEqual(self.win.app.ui_mode, "terminal")
        self.run_cmd("mode --ui")
        self.assertEqual(self.win.app.ui_mode, "gui")

    def test_2_roundtrip_matches_core(self):
        data = os.urandom(3 * 1024 * 1024 + 12345)
        with open("plain.bin", "wb") as f:
            f.write(data)
        self.run_cmd('encrypt plain.bin out.enx "secret key" -y')
        self.assertTrue(os.path.exists("out.enx"), self.win.terminal.console.toPlainText()[-800:])
        encryptor.encrypt_file("plain.bin", "ref.enx", b"secret key", None, 2)
        self.assertEqual(sha("out.enx"), sha("ref.enx"), "UI encryption differs from the core")
        self.run_cmd('decrypt out.enx back.bin "secret key" -y')
        self.assertEqual(sha("back.bin"), hashlib.sha256(data).hexdigest())
        hist = self.win.terminal.session.history.entries
        self.assertTrue(any("<key>" in h for h in hist))
        self.assertFalse(any("secret key" in h for h in hist))

    def test_3_confirm_flow(self):
        self.run_cmd('encrypt plain.bin out2.enx "secret key"')
        self.assertEqual(self.win.terminal.runner.state, "confirming")
        self.run_cmd("n")
        self.assertEqual(self.win.terminal.runner.state, "idle")
        self.assertFalse(os.path.exists("out2.enx"))
        self.assertIn("Operation cancelled.", self.win.terminal.console.toPlainText())

    def test_4_rsa_roundtrip(self):
        os.makedirs("keys", exist_ok=True)
        self.run_cmd("rsa dir keys")
        self.run_cmd("rsa new t", timeout=120)
        self.assertTrue(os.path.exists(os.path.join("keys", "t_public.pem")))
        self.run_cmd('encrypt plain.bin rsa.enx "k3y!" t_public.pem -y')
        self.run_cmd("decrypt rsa.enx rsa_back.bin --rsa t_private.pem -y")
        self.assertEqual(sha("rsa_back.bin"), sha("plain.bin"))

    def test_5_gui_rail_flow(self):
        rail = self.win.rail
        rail.use_file(os.path.abspath("plain.bin"))
        self.assertTrue(self.win.app.output_path.endswith("plain.bin (1).enx") or
                        self.win.app.output_path.endswith("plain.bin.enx"))
        rail.key.edit.setText("ab")
        rail.start("encrypt")
        self.assertTrue(rail.key_error.isVisibleTo(rail))
        rail.key.edit.setText("secret key")
        rail.app.select_rsa(None)
        rail.start("encrypt")
        self.assertIsNotNone(rail.pending_plan)
        out = rail.pending_plan.output
        rail.run_pending()
        end = time.time() + 60
        while (self.win.app.jobs.busy or not os.path.exists(out)) and time.time() < end:
            self.pump(0.05)
        self.pump(0.2)
        self.assertEqual(sha(out), sha("ref.enx"))

        self.assertEqual(rail.meter.state, "done")
        self.assertEqual(rail.meter.percent, 100)

    def test_6_panel_survives_mode_toggles(self):
        """Regression: Terminal then Panel left the side panel's controls hidden."""
        rail, app = self.win.rail, self.win.app
        controls = (rail.rocker, rail.file_well, rail.key, rail.encrypt_btn, rail.decrypt_btn, rail.reset_btn)
        for final in ("gui", "terminal", "gui"):
            for mode in ("terminal", "gui", "terminal", final):
                app.set_ui_mode(mode)
                self.pump(0.03)
            self.pump(0.6)
            if final == "gui":
                self.assertTrue(rail.scroll.isVisible())
                self.assertTrue(all(c.isVisible() for c in controls))
            else:
                self.assertFalse(rail.scroll.isVisible())
                self.assertTrue(rail.strip.isVisible())

    def test_7_separator_marks_latest_command(self):
        console = self.win.terminal.console
        self.run_cmd("echo first")
        first = console._marker
        self.run_cmd("echo second")
        self.assertGreater(console._marker, first)
        self.assertTrue(console.document().findBlockByNumber(console._marker).text().endswith("echo second"))

    def test_8_tab_fills_field_and_prints_nothing(self):
        term = self.win.terminal
        prompt = term.prompt
        term.writer.skip()
        self.pump(0.05)
        before = term.console.toPlainText()
        prompt.setText("e")
        prompt.setCursorPosition(1)
        seen = []
        for _ in range(4):
            prompt._complete()
            seen.append(prompt.text())
        self.assertTrue(all(s.startswith("e") and len(s) > 1 for s in seen))
        self.assertGreater(len(set(seen)), 1)
        prompt.clear()
        self.pump(0.05)
        self.assertEqual(term.console.toPlainText(), before)

    def test_9_tab_accepts_visible_preview(self):
        from PyQt6.QtCore import Qt
        from PyQt6.QtTest import QTest
        term = self.win.terminal
        prompt = term.prompt
        self.run_cmd("echo preview check")
        prompt.setFocus()
        prompt.clear()
        QTest.keyClicks(prompt, "echo pre")
        self.pump(0.05)
        self.assertEqual(prompt.ghost, "view check")
        QTest.keyClick(prompt, Qt.Key.Key_Tab)
        self.assertEqual(prompt.text(), "echo preview check")
        prompt.clear()


if __name__ == "__main__":
    unittest.main()
