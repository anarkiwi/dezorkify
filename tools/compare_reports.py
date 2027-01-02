"""Compare what two builds of the command print as JSON for `info`, `disasm` and `audit` of each
story under directories, and list where they differ."""

import argparse
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from tqdm import tqdm

COMMANDS = ("info", "disasm", "audit")
SUFFIXES = {f".z{version}" for version in range(1, 9)}


def report(binary, command, story):
    """The JSON of a command, or what it says when it fails."""
    run = subprocess.run([binary, command, story, "--json"], capture_output=True, check=False)
    if run.returncode:
        return {"failed": run.stderr.decode(errors="replace")}
    return json.loads(run.stdout)


def where(old, new, ignored, path=""):
    """The path of the first difference that is not under an ignored key, if there is one."""
    if isinstance(old, dict) and isinstance(new, dict):
        for key in sorted((old.keys() | new.keys()) - ignored):
            if key not in old or key not in new:
                return f"{path}/{key}"
            if found := where(old[key], new[key], ignored, f"{path}/{key}"):
                return found
        return None
    if isinstance(old, list) and isinstance(new, list) and len(old) == len(new):
        pairs = enumerate(zip(old, new))
        return next((f for n, (a, b) in pairs if (f := where(a, b, ignored, f"{path}/{n}"))), None)
    return None if old == new else path or "/"


def compare(old, new, story, ignored):
    """The commands whose reports differ for a story, each with the first place."""
    found = {}
    for command in COMMANDS:
        place = where(report(old, command, story), report(new, command, story), ignored)
        if place:
            found[command] = place
    return story, found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("directories", type=Path, nargs="+")
    parser.add_argument("--ignore", action="append", default=[], help="a key to leave out")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    found = (p for d in args.directories for p in d.rglob("*") if p.suffix in SUFFIXES)
    stories = sorted(found)
    ignored = frozenset(args.ignore)
    with ThreadPoolExecutor(args.jobs) as pool:
        work = pool.map(lambda story: compare(args.old, args.new, story, ignored), stories)
        found = [item for item in tqdm(work, total=len(stories), unit="story") if item[1]]
    for story, places in found:
        print(
            story.parent.name,
            story.name,
            *(f"{command}:{place}" for command, place in places.items()),
        )
    print(f"{len(found)} of {len(stories)} stories differ")
    sys.exit(bool(found))


if __name__ == "__main__":
    main()
