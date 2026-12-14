"""Tests for the Qt-free terminal pieces: tokenizer, parser, registry, history, calculator.

Run from src/:  python -m unittest discover tests
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import terminal.commands  # noqa: E402,F401  (registers commands)
from terminal import calc  # noqa: E402
from terminal.parser import KEY_PLACEHOLDER, ParseError, mask_secrets, parse, tokenize  # noqa: E402
from terminal.registry import REGISTRY  # noqa: E402
from terminal.session import History  # noqa: E402


class TokenizerTests(unittest.TestCase):
    def test_backslashes_and_quotes(self):
        toks = tokenize(r'cd "C:\My Keys" D:\data')
        self.assertEqual([t.text for t in toks], ["cd", r"C:\My Keys", r"D:\data"])

    def test_unclosed_quote(self):
        with self.assertRaises(ParseError):
            tokenize('echo "oops')


class ParserTests(unittest.TestCase):
    def p(self, line):
        return parse(line, REGISTRY)

    def test_encrypt_positional_and_flags_agree(self):
        a = self.p('encrypt a.txt b.enx "my key" pub.pem')
        b = self.p("enc --input a.txt --output b.enx --key=my_key --rsa pub.pem")
        self.assertEqual(a.command.name, "encrypt")
        self.assertEqual(b.command.name, "encrypt")
        self.assertEqual((a.input, a.output, a.key, a.rsa), ("a.txt", "b.enx", "my key", "pub.pem"))
        self.assertEqual(b.key, "my_key")

    def test_mixed_positional_and_flag(self):
        a = self.p("encrypt a --key k123 b")
        self.assertEqual((a.input, a.output, a.key), ("a", "b", "k123"))

    def test_key_is_masked(self):
        line = 'encrypt a b "my key"'
        a = self.p(line)
        self.assertEqual(mask_secrets(line, a.secret_spans), f"encrypt a b {KEY_PLACEHOLDER}")
        line = "enc --input a --output b --key=abc123"
        a = self.p(line)
        self.assertEqual(mask_secrets(line, a.secret_spans), f"enc --input a --output b --key={KEY_PLACEHOLDER}")

    def test_old_history_lines_still_parse(self):
        for line in ["benchmark 2", "help", "help misc", "ascii-art", "utility" if False else "h utility",
                     "h mode", "alias mode", "m --terminal", "m --ui", "m --fullscreen --terminal",
                     "clear", "m --windowed" if False else "m --small", "rsa", "benchmark",
                     "prefer", "prefer --ui terminal --window maximize --cores 4", "benchmark 4",
                     "info", "prefer --cores 10", "info --cfg", "info --v", "echo Hello, World!",
                     "rsa --generate mykey", 'rsa --setdir "C:\\MyKeys"', "rsa --set mykey.pem", "rsa --show",
                     "tree --depth 2", "cwd", "cd ..", "exit", "sudo", "test a --b c"]:
            with self.subTest(line=line):
                self.assertIsNotNone(self.p(line))

    def test_flag_aliases(self):
        self.assertTrue(self.p("info --cfg").config)
        self.assertTrue(self.p("info --v").version)
        self.assertTrue(self.p("m --ui").gui)
        self.assertTrue(self.p("decrypt a b -y").yes)

    def test_choices_and_types(self):
        with self.assertRaises(ParseError):
            self.p("prefer --window huge")
        with self.assertRaises(ParseError):
            self.p("prefer --cores many")
        self.assertEqual(self.p("prefer --window MAXIMIZE").window, "maximize")

    def test_unknown_command_suggests(self):
        with self.assertRaises(ParseError) as cm:
            self.p("encyrpt a b c")
        self.assertIn('"encrypt"', str(cm.exception))

    def test_unknown_flag(self):
        with self.assertRaises(ParseError):
            self.p("cwd --nope")

    def test_echo_is_raw(self):
        self.assertEqual(self.p('say Hello,   "World"!').raw_rest, 'Hello,   "World"!')

    def test_too_many_args(self):
        with self.assertRaises(ParseError):
            self.p("cd a b")


class RegistryTests(unittest.TestCase):
    def test_every_old_command_and_alias_exists(self):
        old = ["help", "h", "aliases", "alias", "encrypt", "enc", "decrypt", "dec", "clear", "cls", "cwd",
               "getcwd", "pwd", "cd", "tree", "ascii-art", "ascii", "art", "mode", "m", "rsa-key", "rsa",
               "set-preference", "preference", "prefer", "benchmark", "benchm", "bmark", "bm", "info",
               "showinfo", "getinfo", "run-as-admin", "admin", "sudo", "test", "testing", "exit", "close",
               "echo", "print", "say", "#"]
        for name in old:
            with self.subTest(name=name):
                self.assertIsNotNone(REGISTRY.get(name))

    def test_categories_are_complete(self):
        for c in REGISTRY.commands(include_hidden=True):
            self.assertTrue(c.summary, c.name)


class HistoryTests(unittest.TestCase):
    def test_dedupe_limit_prefix(self):
        h = History(limit=3)
        for line in ["encrypt a", "encrypt a", "cwd", "enc b", "tree"]:
            h.add(line)
        self.assertEqual(h.entries, ["cwd", "enc b", "tree"])
        self.assertEqual(h.previous("enc"), "enc b")
        self.assertIsNone(h.previous("enc b"))
        self.assertEqual(h.next(), "enc")

    def test_suggest_and_search(self):
        h = History(["cd ..", "encrypt a b <key>", "cwd"])
        self.assertEqual(h.suggest("en"), "encrypt a b <key>")
        self.assertEqual(h.search("CRYPT")[1], "encrypt a b <key>")


class CalcTests(unittest.TestCase):
    def test_values(self):
        self.assertEqual(calc.evaluate("2**10"), 1024)
        self.assertEqual(calc.evaluate("0xff ^ 3"), 252)
        self.assertEqual(calc.evaluate("-5 + 3"), -2)
        self.assertIsNone(calc.evaluate("cwd"))
        self.assertIsNone(calc.evaluate("encrypt a b"))

    def test_limits(self):
        with self.assertRaises(calc.CalcError):
            calc.evaluate("9**999999")
        with self.assertRaises(calc.CalcError):
            calc.evaluate("1/0")


if __name__ == "__main__":
    unittest.main()
