"""Compare the million instructions in a second of one batch from Python with `dezorkify bench`.

The two alternate, with the turns of the same search, and every run is printed. The time is that of
the batch until its results are dropped. For a fair comparison set RAYON_NUM_THREADS to the one
value of --threads, as Python collects and drops results on that many threads.
"""

import argparse
import itertools
import json
import subprocess
import time
from pathlib import Path

import numpy as np

import dezorkify as dz


def parents(program, inputs, lines, count):
    """States for `count` turns: those before each line of a session, and what a search breadth
    first finds from them, as in `bench`."""
    front = program.start().states
    states = front
    for line in inputs[:-1]:
        front = front.run([line], key=13, text=False).states
        states = states + front
    seen, front = dz.Seen(dz.Mask(random=True)), states
    seen.add(front)
    while len(front) and len(states) * len(lines) < count:
        turns = front.run(lines, key=13, text=False)
        waits = np.isin(turns.stop, (dz.Stop.LINE, dz.Stop.KEY))
        front = turns.states[np.flatnonzero(seen.add(turns.states) & waits)]
        states = states + front
    return states


def from_python(states, lines, options, threads, text):
    count = min(options.jobs, len(states) * len(lines))
    parent, line = np.divmod(np.arange(options.jobs) % count, len(lines))
    begin = time.perf_counter()
    turns = states.run(lines, parent, line, key=13, text=text, threads=threads)
    steps = int(turns.steps.sum())
    del turns
    return steps / (time.perf_counter() - begin) / 1e6


def from_command(options, threads, text):
    command = [options.command, "bench", options.story, f"--inputs={options.inputs}", "--json"]
    command += [f"--turns={options.jobs}", f"--threads={threads}"] + ["--no-text"] * (not text)
    run = subprocess.run(command, capture_output=True, check=True)
    return json.loads(run.stdout)["rates"][0]["instructions_per_second"] / 1e6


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
    program, different = dz.Program.open(options.story), list(dict.fromkeys(lines))
    states = parents(program, lines, different, options.jobs)
    print("threads text   python  command  python/command")
    for threads, text in itertools.product(options.threads, (True, False)):
        rates = []
        for _ in range(options.rounds):
            rates.append((from_python(states, different, options, threads, text),))
            rates[-1] += (from_command(options, threads, text),)
            print(f"{threads:7} {text!s:5} {rates[-1][0]:8.0f} {rates[-1][1]:8.0f}", flush=True)
        python, command = np.median(rates, axis=0)
        ratio = python / command
        print(f"{threads:7} {text!s:5} {python:8.0f} {command:8.0f} {ratio:.2f} median")


if __name__ == "__main__":
    main()
