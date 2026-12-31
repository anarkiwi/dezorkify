"""The thread that makes machine code, in processes that fork or end while it works."""

import multiprocessing
import subprocess
import sys
from pathlib import Path

import pytest

import dezorkify as dz

LINES = ["c", "r", "ball foo", "n", "m", "f"]


def states_of(path, **options):
    return dz.Program.open(path, **options).start().states


def results(states):
    turns = states.run(LINES * 20)
    return turns.stop.tolist(), turns.steps.tolist(), turns.text_hash.tolist()


def working():
    """Whether a thread of this process makes machine code now."""
    for task in Path("/proc/self/task").iterdir():
        try:
            name, _, rest = (task / "stat").read_text().partition(") ")
        except FileNotFoundError:
            continue
        if name.endswith("(translator") and rest.startswith("R"):
            return True
    return False


def test_thread_exits_during_scan(tmp_path, monkeypatch):
    current = tmp_path / "2"
    current.mkdir()
    (current / "stat").write_text("2 (translator) R 0")
    monkeypatch.setattr(Path, "iterdir", lambda _: iter((tmp_path / "1", current)))
    assert working()


def states_with_work(path):
    """States of a new program whose code is being made."""
    for _ in range(20):
        states = states_of(path)
        for _ in range(1_000):
            states.run(LINES * 5, text=False)
            if working():
                return states
    raise AssertionError("no code was being made")


def play_and_drop(states, path, expected):
    assert results(states) == expected
    del states
    # A program of the child's own has a thread again.
    own = states_of(path)
    own.run(LINES * 500)
    assert results(own) == expected


@pytest.mark.filterwarnings("ignore:.*fork.*:DeprecationWarning")
def test_a_process_can_fork_while_code_is_made(story):
    path = story("play", 5)
    expected = results(states_of(path, compiled=False))
    context = multiprocessing.get_context("fork")
    for _ in range(20):
        states = states_with_work(path)
        child = context.Process(target=play_and_drop, args=(states, path, expected))
        child.start()
        assert results(states) == expected
        child.join(60)
        assert child.exitcode == 0


ENDS = """
import sys
import dezorkify as dz

states = dz.Program.open(sys.argv[1]).start().states
states.run(["c", "r", "ball foo", "n", "m", "f"] * int(sys.argv[2]), text=False)
"""


def test_the_interpreter_ends_while_code_is_made(story):
    for size in range(100, 2_100, 100):
        command = [sys.executable, "-c", ENDS, str(story("play", 5)), str(size)]
        run = subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)
        assert (run.returncode, run.stdout, run.stderr) == (0, "", "")
