"""The command `dezorkify`."""

import signal
import sys

from dezorkify._core import command


def main() -> int:
    # The handler of Python would wait for the command to end.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    return 0 if command(["dezorkify", *sys.argv[1:]]) else 1
