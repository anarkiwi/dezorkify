"""Search MLIR prefixes with Stoneburner and the native replay evaluator."""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import subprocess

from stoneburner import Ledger, bundle, digest, encode, protected_bundle, protected_coordinates
from tqdm import tqdm

METRICS = dict.fromkeys(("exact", "built", "output", "objects", "prefix"), "max")
BASE = "recovery"


def read(path):
    return json.loads(path.read_bytes())


def inventory(corpus):
    units = {}
    for directory in sorted(p for p in corpus.iterdir() if p.is_dir()):
        (story,) = directory.glob("input.z*")
        units[directory.name] = digest(story.read_bytes())
    if not units or len(set(units.values())) != len(units):
        raise ValueError("need distinct story files")
    return units


def measurements(plan, report, other):
    """Protect individual script and seed outcomes within each story."""
    games = report["games"]
    if games.keys() != plan["stories"].keys():
        raise ValueError("incomplete title inventory")
    result = {}
    for title, sha in plan["stories"].items():
        game = games[title]
        if game["sha256"] != sha or not game["replays"]:
            raise ValueError("wrong story or replay inventory")
        arm = game["recovered"]
        runs = arm["runs"]
        peer = other["games"][title]
        if game["reference"] != peer["reference"] or game["replays"] != peer["replays"]:
            raise ValueError("different reference traces")
        cases = sorted(runs.keys() | peer["recovered"]["runs"].keys())
        if len(cases) > game["replays"]:
            raise ValueError("unexpected replay")

        def scores(metric, runs=runs, cases=cases):
            return {key: int(metric(runs[key])) if key in runs else 0 for key in cases} or {
                "unbuilt": 0
            }

        result[sha] = {
            "exact": {"all": int(game["exact"])},
            "built": {"all": int(arm["built"])},
            "output": scores(lambda run: run["pass"]),
            "objects": scores(lambda run: not run["objects"]["mismatches"]),
            "prefix": scores(lambda run: run["prefix"]),
        }
    return result


def proposals(stages, prefixes, depth):
    for parent in prefixes:
        if len(parent) < depth:
            for stage in stages:
                schedule = [*parent, stage]
                yield {
                    "arm": "+".join(schedule),
                    "source": "explore",
                    "behavior": stage,
                    "passes": schedule,
                }


class Study:
    """A frozen campaign, with one native output directory per attempt."""

    def __init__(self, args):
        self.args = args
        self.root = args.output
        self.exe = Path(shutil.which(args.binary)).resolve()
        self.units = inventory(args.corpus)
        self.test = set(args.holdout)
        if not self.test or not self.test < self.units.keys():
            raise ValueError("reserve a proper subset of titles for confirmation")
        self.protocol = {
            "stoneburner_protected_v1": METRICS,
            "pystoneburner": version("pystoneburner"),
            "evaluator": digest(self.exe.read_bytes()),
            "adapter": digest(Path(__file__).read_bytes()),
            "plugin": digest(Path(os.environ["Z_PLUGIN"]).read_bytes()),
            "tools": {
                tool: digest(Path(shutil.which(tool)).read_bytes())
                for tool in ("mlir-opt", "zilf", "zapf")
            },
            "stages": sorted(set(args.stages)),
            "depth": args.depth,
            "seeds": args.seeds,
            "scripts": {
                str(p.relative_to(args.corpus)): digest(p.read_bytes())
                for p in sorted(args.corpus.rglob("*.txt"))
            },
        }

    def freeze(self, scope):
        selected = {
            k: v for k, v in self.units.items() if (k in self.test) == (scope == "confirmation")
        }
        root = self.root / scope
        plan = {
            "project": "dezorkify",
            "scope": scope,
            "budget": self.args.budget,
            "units": list(selected.values()),
            "stories": selected,
            "coordinates": protected_coordinates(METRICS),
            "gates": ["replay"],
            "protocol": self.protocol,
        }
        manifest = root / "plan.json"
        if manifest.exists():
            if read(manifest) != plan:
                raise ValueError("study inputs changed")
        else:
            root.mkdir()
            manifest.write_bytes(encode(plan))
            corpus = root / "corpus"
            corpus.mkdir()
            for path in self.args.corpus.iterdir():
                if path.is_file():
                    shutil.copyfile(path, corpus / path.name)
                elif path.name in selected:
                    shutil.copytree(path, corpus / path.name)
        return manifest, plan

    def native(self, root, arm, stages):
        output = root / arm
        cmd = [
            self.exe,
            "roundtrip",
            root / "corpus",
            output,
            "--stories-only",
            "--record-mlir",
            "--jobs",
            str(self.args.jobs),
            "--seeds",
            self.args.seeds,
        ]
        if stages:
            cmd.extend(["--baseline", root / BASE / "report.json"])
        for stage in stages:
            cmd.extend(["--pass", stage])
        with (root / f"{arm}.log").open("wb") as log:
            run = subprocess.run(cmd, stdout=log, check=False)
        if run.returncode and not (output / "report.json").exists():
            raise RuntimeError(f"{arm} failed with status {run.returncode}")
        report = read(output / "report.json")
        if bool(run.returncode) != bool(report["regressions"]):
            raise ValueError("native gate disagrees with exit status")
        return report

    def evaluate(self, plan, proposal, attempt):
        root = self.root / plan["scope"]
        base = root / BASE / "report.json"
        before = read(base) if base.exists() else self.native(root, BASE, [])
        arm = proposal["arm"]
        pair = root / f"pair-{attempt}"
        try:
            after = self.native(root, f"run-{attempt}", proposal["passes"])
        except RuntimeError as error:
            bundle(pair, plan, BASE, arm, [], [], {"error": str(error)}, status="invalid")
            return pair
        if before["config"] != after["config"]:
            raise ValueError("incompatible native reports")
        gates = [{"key": "replay", "verdict": "fail" if after["regressions"] else "pass"}]
        protected_bundle(
            pair,
            plan,
            BASE,
            arm,
            measurements(plan, before, after),
            measurements(plan, after, before),
            gates,
            case_witnesses=True,
        )
        return pair

    def develop(self, ledger, study, plan):
        history = ledger.history(study)
        attempted = {item["proposal"]["arm"] for item in history if item["state"] != "expired"}
        seen = set()
        prefixes = [[]]
        root = self.root / "development"

        def observe(report, passes):
            key = tuple(g["recovered"]["ir_sha256"] for _, g in sorted(report["games"].items()))
            if key not in seen:
                seen.add(key)
                if passes:
                    prefixes.append(passes)

        if (root / BASE / "report.json").exists():
            observe(read(root / BASE / "report.json"), [])
        for n, item in enumerate(history):
            if item["state"] not in ("expired", "invalid", "active"):
                observe(read(root / f"run-{n}/report.json"), item["proposal"]["passes"])
        state = ledger.resume(study)
        if state.active:
            raise ValueError("study has active leases")
        for n in tqdm(range(len(history), len(history) + state.remaining), unit="schedule"):
            choices = proposals(self.protocol["stages"], prefixes, self.args.depth)
            lease = ledger.ask(
                study,
                (c for c in choices if c["arm"] not in attempted),
                ttl=self.args.ttl,
                revision=state.revision,
            )
            if lease is None:
                break
            proposal = lease["proposal"]
            attempted.add(proposal["arm"])
            pair = self.evaluate(plan, proposal, n)
            outcome = ledger.ingest(pair, token=lease["token"])
            if not seen:
                observe(read(root / BASE / "report.json"), [])
            if outcome["decision"] != "invalid":
                observe(read(root / f"run-{n}/report.json"), proposal["passes"])
        return ledger.show(study)

    def run(self):
        self.root.mkdir(exist_ok=self.args.resume)
        manifest, plan = self.freeze("development")
        with Ledger(self.root / "study.sqlite") as ledger:
            study = ledger.register(manifest, BASE)
            if not self.args.confirm:
                return self.develop(ledger, study, plan)
            arm = self.args.confirm
            proposal = next(
                item["proposal"] for item in ledger.history(study) if item["proposal"]["arm"] == arm
            )
            manifest, sealed = self.freeze("confirmation")
            ledger.lock(study, arm, self.args.primary + ".gain", manifest)
            return ledger.confirm(self.evaluate(sealed, proposal, 0))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", default="dezorkify")
    parser.add_argument(
        "--pass",
        dest="stages",
        action="append",
        required=True,
        choices=[
            "cse",
            "mem2reg",
            "canonicalize",
            "sccp",
            "int-range-optimizations",
            "loop-invariant-code-motion",
            "z-recover",
        ],
    )
    parser.add_argument("--depth", type=int, required=True)
    parser.add_argument("--budget", type=int, required=True)
    parser.add_argument("--holdout", nargs="+", required=True)
    parser.add_argument("--seeds", default="1,2,3")
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--ttl", type=int, default=3600)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--confirm")
    parser.add_argument("--primary", choices=METRICS, default="exact")
    args = parser.parse_args()
    if min(args.depth, args.jobs, args.budget, args.ttl) <= 0:
        parser.error("expected positive limits")
    print(json.dumps(Study(args).run(), sort_keys=True))


if __name__ == "__main__":
    main()
