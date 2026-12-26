"""Compare `Seen` with NumPy on hashes, on the states of a search breadth first.

The mask is learned from the lines whose text starts with `--idle`. The sets alternate, and each
runs in a process of its own, as memory is measured too.
"""

import argparse
import multiprocessing
import os
import time
from pathlib import Path

import numpy as np

import dezorkify as dz


class Hashes:
    """The set in plain NumPy. It takes states with the same hash as equal."""

    def __init__(self, mask):
        self.mask, self.seen = mask, np.array([], dtype=np.uint64)

    def add(self, states):
        hashes = states.hash(self.mask)
        first = np.unique(hashes, return_index=True)[1]
        first = first[~np.isin(hashes[first], self.seen)]
        self.seen = np.concatenate([self.seen, hashes[first]])
        new = np.zeros(len(states), dtype=bool)
        new[first] = True
        return new

    def __len__(self):
        return len(self.seen)


def resident():
    pages = int(Path("/proc/self/statm").read_text(encoding="ascii").split()[1])
    return pages * os.sysconf("SC_PAGE_SIZE") / 1e6


def search(kind, options, whole):
    """Search some levels, and measure the time of the last as one batch, or its memory in batches
    that are dropped, so that only what the set holds stays."""
    lines = options.lines.read_text(encoding="utf-8").splitlines()
    front = dz.Program.open(options.story).start().states
    probe = front.run(lines)
    idle = np.array([text.startswith(tuple(options.idle)) for text in probe.texts()])
    row, first, last = probe.changes()
    mask = dz.Mask(np.column_stack([first, last])[idle[row]], random=True)
    seen = kind(mask)
    seen.add(front)
    for _ in range(options.levels - 1):
        turns = front.run(lines, text=False)
        new = seen.add(turns.states)
        front = turns.states[np.flatnonzero(new & (turns.stop == dz.Stop.LINE))]
    if whole:
        turns = front.run(lines, text=False)
        begin = time.perf_counter()
        seen.add(turns.states)
        return len(turns), (time.perf_counter() - begin) * 1000
    before, size = len(seen), 32
    # The first batch fills the heap with what every batch needs.
    seen.add(front[:size].run(lines, text=False).states)
    start = resident()
    for n in range(size, len(front), size):
        seen.add(front[n : n + size].run(lines, text=False).states)
    return len(seen) - before, resident() - start


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("story", type=Path)
    parser.add_argument("lines", type=Path, help="the lines to try in each state")
    parser.add_argument(
        "--idle", nargs="+", required=True, help="how text begins that tells nothing"
    )
    parser.add_argument("--levels", type=int, default=3)
    parser.add_argument("--rounds", type=int, default=5)
    options = parser.parse_args()
    print("set    states       ms    new      MB")
    spawn = multiprocessing.get_context("spawn")
    for _ in range(options.rounds):
        for kind in (dz.Seen, Hashes):
            with spawn.Pool(1) as pool:
                jobs, milliseconds = pool.apply(search, (kind, options, True))
            with spawn.Pool(1) as pool:
                new, memory = pool.apply(search, (kind, options, False))
            line = f"{kind.__name__:6} {jobs:6} {milliseconds:8.1f} {new:6} {memory:7.1f}"
            print(line, flush=True)


if __name__ == "__main__":
    main()
