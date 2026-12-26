"""Compare the turns in a second of one batch from Python with those of `dezorkify bench`.

The two alternate, with the same turns, and every run is printed.
"""

import argparse
import itertools
import json
import subprocess
import time
from pathlib import Path

import numpy as np

import dezorkify as dz


def session(program, inputs):
    """The states before each line of a session, and the lines."""
    states, before = program.start().states, None
    for line in inputs:
        before = states if before is None else before + states
        states = states.run([line], text=False).states
    return before


def from_python(before, lines, options, threads, text):
    parents = np.arange(options.jobs) % len(lines)
    begin = time.perf_counter()
    turns = before.run(lines, parents, parents, text=text, threads=threads)
    seconds = time.perf_counter() - begin
    assert (turns.stop != dz.Stop.REFUSED).all()
    return options.jobs / seconds


def from_command(options, threads, text):
    command = [options.command, "bench", options.story, f"--inputs={options.inputs}", "--json"]
    command += [f"--turns={options.jobs}", f"--threads={threads}"] + ["--no-text"] * (not text)
    run = subprocess.run(command, capture_output=True, check=True)
    return json.loads(run.stdout)["rates"][0]["turns_per_second"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("story", type=Path)
    parser.add_argument("inputs", type=Path, help="a line for each prompt")
    parser.add_argument("--command", default="dezorkify", help="the command that measures")
    parser.add_argument("--jobs", type=int, default=100_000)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--threads", type=int, nargs="+", default=[1, 2])
    options = parser.parse_args()
    lines = options.inputs.read_text(encoding="utf-8").splitlines()
    before = session(dz.Program.open(options.story), lines)
    print("threads text   python  command  python/command")
    for threads, text in itertools.product(options.threads, (True, False)):
        rates = []
        for _ in range(options.rounds):
            rates.append((from_python(before, lines, options, threads, text),))
            rates[-1] += (from_command(options, threads, text),)
            print(f"{threads:7} {text!s:5} {rates[-1][0]:8.0f} {rates[-1][1]:8.0f}", flush=True)
        python, command = np.median(rates, axis=0)
        ratio = python / command
        print(f"{threads:7} {text!s:5} {python:8.0f} {command:8.0f} {ratio:.2f} median")


if __name__ == "__main__":
    main()
