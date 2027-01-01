"""Search MLIR prefixes with Stoneburner and the native replay evaluator."""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import mkdtemp

from llvm_irbridge import MLIR, Pass, Toolchain
from stoneburner import digest, encode
from stoneburner_mlir import Corpus, Rejected, Study, pipeline, pipelines

METRICS = dict.fromkeys(("exact", "built", "output", "objects", "prefix"), "max")
RECOVERY = (Pass("z-recover", facts="facts.json", globals=False, basis=True).render(),)
RECOVER_PREFIX = Pass("z-recover", globals=False, basis=False).render()


def read(path):
    return json.loads(path.read_bytes())


def prefix(stages):
    return tuple(RECOVER_PREFIX if s == "z-recover" else MLIR.function(s).render() for s in stages)


def project(bridge, mlir, stages, ttl):
    result = bridge.run(
        "mlir-opt",
        [
            "--mlir-disable-threading",
            "--mlir-print-debuginfo",
            MLIR.module(*prefix(stages)).flag(),
            "story.mlir",
        ],
        b"",
        cwd=mlir.parent,
        timeout=ttl,
    )
    return digest(result.stdout)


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
        plugin = Path(os.environ["Z_PLUGIN"]).resolve(strict=True)
        manifest = read(plugin.with_suffix(".json"))
        self.bridge = Toolchain.from_manifest(manifest)
        if self.bridge.major != 22 or self.bridge.plugins != (str(plugin),):
            raise ValueError("expected LLVM 22 and the selected Z_PLUGIN")
        self.context = {
            "versions": {
                key: version(key) for key in ("llvm-irbridge", "stoneburner-mlir", "pystoneburner")
            },
            "evaluator": digest(self.exe.read_bytes()),
            "adapter": digest(Path(__file__).read_bytes()),
            "irbridge": manifest["fingerprint"],
            "tools": {
                tool: digest(Path(shutil.which(tool)).read_bytes()) for tool in ("zilf", "zapf")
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
        self.replay_options = [] if getattr(args, "with_source", False) else ["--stories-only"]
        if getattr(args, "retain_expressions", False):
            self.replay_options.append("--retain-expressions")

    def register(self, planner, **settings):
        root = self.args.output
        root.mkdir(exist_ok=self.args.resume)
        manifest = root / "protocol.json"
        self.context.update(
            planner=digest(Path(planner).read_bytes()), budget=self.args.budget, **settings
        )
        if manifest.exists() and read(manifest) != self.context:
            raise ValueError("changed experiment inputs")
        manifest.write_bytes(encode(self.context))

    def schedules(self):
        args = self.args
        if not args.profiles:
            yield from pipelines(args.stages, args.depth)
            return
        report = read(args.profiles / "report.json")
        if report["pipeline"]["prefix"] or report.get("emission_plan"):
            raise ValueError("need unmodified IR profiles")
        inputs = {}
        fingerprints = {}
        for name in sorted(self.stories.keys() - set(args.holdout)):
            game = report["games"][name]
            path = args.profiles / name / "recovered/story.mlir"
            fingerprints[name] = digest(path.read_bytes())
            if (
                game["sha256"] != self.stories[name]
                or fingerprints[name] != game["recovered"]["ir_sha256"]
            ):
                raise ValueError("changed profile inputs")
            inputs[name] = path
        self.context["profiles"] = fingerprints

        def observe(name, stages):
            return project(self.bridge, inputs[name], stages, args.ttl)

        inventory = Corpus((), sorted(inputs), observe, args.projection_budget)
        yield ()
        yield from inventory.proposals(groups={s: (s,) for s in args.stages}, depth=args.depth)

    def candidates(self):
        for stages in self.schedules():
            steps = prefix(stages) + RECOVERY
            self.flags[pipeline(steps)] = stages
            yield steps

    def prepare(self, root, held, only=None):
        selected = {
            k: v
            for k, v in self.stories.items()
            if (k in self.args.holdout) == held and (only is None or k == only)
        }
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

    def native(self, root, stages, emission=None):
        base = root / "recovery" / "report.json"
        if stages or emission:
            attempt = Path(mkdtemp(dir=root, prefix="trial-"))
        else:
            attempt = root
        output = attempt / "recovery"
        cmd = [
            self.exe,
            "roundtrip",
            root / "corpus",
            output,
            "--record-mlir",
            "--jobs",
            str(self.args.jobs),
            "--seeds",
            self.args.seeds,
        ]
        cmd.extend(self.replay_options)
        if stages or emission:
            cmd.extend(["--baseline", base])
        if emission:
            path = attempt / "emission.json"
            path.write_text(json.dumps(emission, sort_keys=True))
            cmd.extend(["--emission-plan", path])
        for stage in stages:
            cmd.extend(["--pass", stage])
        with (attempt / "native.log").open("wb") as log:
            run = subprocess.run(
                cmd, stdout=log, stderr=subprocess.STDOUT, check=False, timeout=self.args.ttl
            )
        if run.returncode and not (output / "report.json").exists():
            if emission and b"unavailable expression" in Path(log.name).read_bytes():
                raise Rejected(f"unavailable expression in {log.name}")
            if emission:
                raise RuntimeError(f"emission evaluation failed in {log.name}")
            raise Rejected(f"native failure {run.returncode} in {log.name}")
        report = read(output / "report.json")
        if bool(run.returncode) != bool(report["regressions"]):
            raise ValueError("native gate disagrees with exit status")
        if emission and report.get("emission_plan") != emission:
            raise ValueError("native emission choices differ from requested plan")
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
        cases, evaluate = self.prepare(self.args.output / "confirmation", True)
        held = Study("dezorkify", METRICS, cases, self.context, self.args.budget)
        return held.confirm(root, self.args.confirm, self.args.primary, evaluate)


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
    parser.add_argument("--profiles", type=Path)
    parser.add_argument("--projection-budget", type=int)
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
    if bool(args.profiles) != (args.projection_budget is not None) or (
        args.profiles and args.projection_budget < 1
    ):
        parser.error("use --profiles with a positive --projection-budget")
    if min(args.depth, args.jobs, args.budget, args.ttl) <= 0:
        parser.error("expected positive limits")
    print(json.dumps(Campaign(args).run(), sort_keys=True))


if __name__ == "__main__":
    main()
