"""Run ``bench`` of two dezorkify binaries on a story in turn, and give the median rate of
each and their ratio."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess

from tqdm import tqdm


def rates(binary, story, options):
    """The turns for each second of one run, by name."""
    command = [binary, "bench", story, "--json", *options]
    found = subprocess.run(command, check=True, capture_output=True, text=True)
    return {r["name"]: r["turns_per_second"] for r in json.loads(found.stdout)["rates"]}


def main():
    """Compare two binaries from the command line."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("story", type=Path)
    parser.add_argument("--rounds", type=int, default=9)
    parser.add_argument("options", nargs="*", help="options of bench, after --")
    args = parser.parse_args()
    runs = {"old": [], "new": []}
    for _ in tqdm(range(args.rounds), unit="round"):
        for name, found in runs.items():
            found.append(rates(getattr(args, name), args.story, args.options))
    for rate in runs["old"][0]:
        old, new = (median(run[rate] for run in runs[name]) for name in ("old", "new"))
        print(f"{rate}: old {old:.0f} new {new:.0f} turns/s, new/old {new / old:.3f}")


if __name__ == "__main__":
    main()
