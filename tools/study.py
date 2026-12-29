"""Search MLIR prefixes with Stoneburner and the native replay evaluator."""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import mkdtemp

from stoneburner import Ledger, digest, encode, protected_bundle
from stoneburner_mlir import Rejected, Study, pipeline, pipelines

METRICS = dict.fromkeys(("exact", "built", "output", "objects", "prefix"), "max")
RECOVERY = ("z-recover{facts=facts.json globals=false basis=true}",)


def read(path):
    return json.loads(path.read_bytes())


def schedules(args):
    """Associate rendered MLIR with native flags without parsing pass syntax."""
    for stages in pipelines(args.stages, args.depth):
        steps = (
            tuple(
                "z-recover{globals=false basis=false}" if s == "z-recover" else f"func.func({s})"
                for s in stages
            )
            + RECOVERY
        )
        yield steps, stages


def measurements(stories, cases, report):
    if report["games"].keys() != stories.keys():
        raise ValueError("incomplete title inventory")
    result = {}
    for name, sha in stories.items():
        game = report["games"][name]
        arm = game["recovered"]
        runs = arm["runs"]
        expected = set(cases[sha]) - {"title"}
        if (
            game["sha256"] != sha
            or game["replays"] != len(expected)
            or (set(runs) != (expected if arm["built"] else set()))
        ):
            raise ValueError("wrong story or replay inventory")
        # Title outcomes count once regardless of the number of scripts.
        scores = {key: dict.fromkeys(cases[sha], 0) for key in METRICS}
        scores["exact"]["title"] = int(game["exact"])
        scores["built"]["title"] = int(arm["built"])
        for key, run in runs.items():
            scores["output"][key] = int(run["pass"])
            scores["objects"][key] = int(not run["objects"]["mismatches"])
            scores["prefix"][key] = run["prefix"]
        result[sha] = scores
    return result


class Campaign:
    def __init__(self, args):
        self.args = args
        self.exe = Path(shutil.which(args.binary)).resolve()
        self.stories = {}
        for path in sorted(args.corpus.iterdir()):
            if path.is_dir():
                (story,) = path.glob("input.z*")
                self.stories[path.name] = digest(story.read_bytes())
        if len(set(self.stories.values())) != len(self.stories):
            raise ValueError("need distinct story files")
        if not set(args.holdout) < self.stories.keys():
            raise ValueError("reserve a proper subset of titles for confirmation")
        self.context = {
            "versions": {key: version(key) for key in ("stoneburner-mlir", "pystoneburner")},
            "evaluator": digest(self.exe.read_bytes()),
            "adapter": digest(Path(__file__).read_bytes()),
            "plugin": digest(Path(os.environ["Z_PLUGIN"]).read_bytes()),
            "tools": {
                tool: digest(Path(shutil.which(tool)).read_bytes())
                for tool in ("mlir-opt", "zilf", "zapf")
            },
            "stories": self.stories,
            "holdout": sorted(args.holdout),
            "seeds": args.seeds,
            "jobs": args.jobs,
            "timeout": args.ttl,
            "scripts": {
                str(p.relative_to(args.corpus)): digest(p.read_bytes())
                for p in sorted(args.corpus.rglob("*.txt"))
            },
        }
        self.flags = {}

    def candidates(self):
        for steps, stages in schedules(self.args):
            self.flags[pipeline(steps)] = stages
            yield steps

    def prepare(self, root, held):
        selected = {k: v for k, v in self.stories.items() if (k in self.args.holdout) == held}
        corpus = root / "corpus"
        corpus.mkdir(parents=True, exist_ok=True)
        cases = {}
        for name, sha in selected.items():
            scripts = [
                *self.args.corpus.glob("*.txt"),
                *(self.args.corpus / name / "scripts").glob("*.txt"),
            ]
            cases[sha] = [
                "title",
                *sorted(f"{p.stem}:{int(s)}" for p in scripts for s in self.args.seeds.split(",")),
            ]
            if len(cases[sha]) == 1 or len(set(cases[sha])) != len(cases[sha]):
                raise ValueError("missing or duplicate replay cases")
            if not (corpus / name).exists():
                shutil.copytree(self.args.corpus / name, corpus / name)
        for path in self.args.corpus.glob("*.txt"):
            if not (corpus / path.name).exists():
                shutil.copyfile(path, corpus / path.name)

        def evaluate(text):
            report = self.native(root, self.flags[text])
            native = report["pipeline"]
            if pipeline(filter(None, (native["prefix"], native["recovery"]))) != text:
                raise ValueError("native pipeline differs from the registered schedule")
            return measurements(selected, cases, report)

        return cases, evaluate

    def native(self, root, stages):
        base = root / "recovery" / "report.json"
        if stages:
            attempt = Path(mkdtemp(dir=root, prefix="trial-"))
        else:
            attempt = root
        output = attempt / "recovery"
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
            cmd.extend(["--baseline", base])
        for stage in stages:
            cmd.extend(["--pass", stage])
        with (attempt / "native.log").open("wb") as log:
            run = subprocess.run(
                cmd, stdout=log, stderr=subprocess.STDOUT, check=False, timeout=self.args.ttl
            )
        if run.returncode and not (output / "report.json").exists():
            raise Rejected(f"native failure {run.returncode} in {log.name}")
        report = read(output / "report.json")
        if bool(run.returncode) != bool(report["regressions"]):
            raise ValueError("native gate disagrees with exit status")
        if report["regressions"]:
            raise Rejected(f"{output}: {report['regressions']}")
        return report

    def run(self):
        self.args.output.mkdir(exist_ok=self.args.resume)
        root = self.args.output / "development"
        cases, evaluate = self.prepare(root, False)
        study = Study("dezorkify", METRICS, cases, self.context, self.args.budget)
        result = study.run(root, RECOVERY, self.candidates(), evaluate)
        if not self.args.confirm:
            return result
        arm = self.args.confirm
        text = result["pipelines"][arm]
        if text not in result["recommended"]:
            raise ValueError("confirmation requires a recommended pipeline")
        sealed = self.args.output / "confirmation"
        cases, evaluate = self.prepare(sealed, True)
        plan = read(root / "plan.json")
        baseline = plan["protocol"]["reference"]
        plan.update(
            scope="confirmation",
            units=sorted(cases),
            protected_cases={sha: dict.fromkeys(METRICS, keys) for sha, keys in cases.items()},
        )
        manifest = sealed / "plan.json"
        manifest.write_bytes(encode(plan))
        with Ledger(root / "ledger.sqlite") as ledger:
            key = ledger.register(root / "plan.json", baseline)
            ledger.lock(key, arm, self.args.primary + ".gain", manifest)
            pair = sealed / "pair"
            protected_bundle(
                pair, plan, baseline, arm, evaluate(pipeline(RECOVERY)), evaluate(text), []
            )
            return ledger.confirm(pair)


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
    print(json.dumps(Campaign(args).run(), sort_keys=True))


if __name__ == "__main__":
    main()
