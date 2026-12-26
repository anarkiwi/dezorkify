"""Decoder, disassembler and virtual machine for Z-machine story files."""

from enum import IntEnum

from dezorkify._core import (
    Coverage,
    Frame,
    Goal,
    Mask,
    Program,
    Repeated,
    States,
    Turns,
    __version__,
    repeat,
)


class Stop(IntEnum):
    """Why a job stopped."""

    LINE = 0
    KEY = 1
    QUIT = 2
    BUDGET = 3
    GOAL = 4
    FAULT = 5
    REFUSED = 6


__all__ = [
    "Coverage",
    "Frame",
    "Goal",
    "Mask",
    "Program",
    "Repeated",
    "States",
    "Stop",
    "Turns",
    "__version__",
    "repeat",
]
