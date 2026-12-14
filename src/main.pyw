"""Windowless launcher (double-click on Windows). Same as main.py without a console."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from main import run  # noqa: E402

sys.exit(run())
