"""Inspect writer decisions and test initializer or expression choices against replay."""

import argparse
from collections import Counter, defaultdict, deque
from concurrent.futures import ThreadPoolExecutor
from itertools import islice
import json
from pathlib import Path

from stoneburner import digest, encode
from stoneburner_mlir import Alternative, Rejected, discover_facts, refine
from tqdm import tqdm

from tools.expressions import ExpressionSearch
from tools.study import Campaign, read


def evidence(site):
    sources = site["sources"]
    return {
        "role": site["role"],
        "status": site["status"],
        **{
            reason: reason in site["reasons"]
            for reason in (
                "numeric",
                "blocked",
                "overlap",
                "mixed_roles",
                "unknown_output",
                "excluded_word",
            )
        },
        "operations": ",".join(sorted({s["name"] for s in sources})),
        **{
            f"needs_{key}": any(s["demand"] & mask for s in sources)
            for key, mask in (("routine", 1), ("text", 2), ("table", 4), ("number", 8))
        },
        "multiple_sources": len(sources) > 1,
        "same_routine": len({s["routine"] for s in sources}) == 1,
        "singleton": all(s["span"]["low"] == s["span"]["high"] for s in sources),
        **{f"has_{key}": key in site["forms"] for key in ("routine", "text", "table")},
    }


def decisions(metrics):
    for index, choice in enumerate(metrics["planner"]["choices"]):
        chosen = choice["selected"]
        costs = choice["alternatives"]
        if "key" not in choice and costs[chosen] != min(costs.values()):
            raise ValueError("nonminimal writer choice")
        yield choice["kind"], f'{choice["pc"]}/{index}', choice["predicates"], chosen
    for site in metrics["roles"]["sites"]:
        if site["selected"] and len(set(site["forms"].values())) > 1:
            yield "word", str(site["address"]), evidence(site), site["selected"]


def observe(root, titles):
    groups = defaultdict(dict)
    counts = Counter()
    reasons = Counter()
    for title in tqdm(sorted(titles), unit="title"):
        metrics = read(root / title / "recovered/metrics.json")
        reasons.update(metrics["roles"]["reason_counts"])
        for kind, location, facts, label in decisions(metrics):
            counts[kind] += 1
            groups[kind].setdefault((tuple(sorted(facts.items())), label), f"{title}/{location}")
    return groups, counts, reasons


def rows(group):
    return {name: (dict(facts), label) for (facts, label), name in group.items()}


def validate(model, observations):
    keys = model["predicates"]
    rules = {tuple(r["when"][k] for k in keys): r["then"] for r in model["rules"]}
    results = Counter()
    for facts, label in observations.values():
        predicted = rules.get(tuple(facts[k] for k in keys))
        if predicted is None:
            results["abstained"] += 1
        elif label == predicted:
            results["matched"] += 1
        else:
            results["different"] += 1
    return dict(results)


def profile(args):
    games = read(args.report / "report.json")["games"]
    held = set(args.holdout)
    if not held < games.keys() or len({g["sha256"] for g in games.values()}) != len(games):
        raise ValueError("expected distinct training and held-out stories")
    groups, counts, reasons = observe(args.report, games.keys() - held)
    models = {kind: discover_facts(rows(group)) for kind, group in groups.items()}
    validation, _, _ = observe(args.report, held)
    return {
        "counts": counts,
        "reasons": reasons,
        "models": models,
        "holdout": sorted(held),
        "validation": {
            kind: validate(model, rows(validation[kind])) for kind, model in models.items()
        },
    }


def candidates(sites):
    """Group equivalent questions before spending a replay on a representative."""
    distinct = {}
    for site in sites:
        current = site["selected"]
        if not current or "overlap" in site["reasons"]:
            continue
        features = evidence(site)
        for form, text in sorted(site["forms"].items()):
            if form != "original" and text != site["forms"][current]:
                question = {**features, "from": current, "to": form}
                distinct.setdefault(tuple(sorted(question.items())), site["address"])
    return distinct


class Experiment(Campaign):
    """Test one change at a time so counterexamples identify their decision."""

    def questions(self, root, held):
        questions = deque()
        for title in sorted(self.stories):
            if (title in self.args.holdout) != held:
                continue
            folder = root / title
            self.prepare(folder, held, title)
            path = folder / "recovery/report.json"
            report = read(path) if path.exists() else self.native(folder, ())
            game = report["games"][title]
            if not game.get("recovered", {}).get("built") or game.get("archive_failures"):
                continue
            sites = read(folder / "recovery" / title / "recovered/metrics.json")["roles"]["sites"]
            remaining = iter(candidates(sites).items())
            if item := next(remaining, None):
                key, address = item
                yield title, str(address), dict(key)
                questions.append((title, remaining))
        while questions:
            title, remaining = questions.popleft()
            if item := next(remaining, None):
                key, address = item
                yield title, str(address), dict(key)
                questions.append((title, remaining))

    def probe(self, root, title, address, question):
        form = question["to"]
        key = digest(encode([title, address, question]))
        path = root / f"{key}.json"
        if not path.exists():
            emission = {title: {"sha256": self.stories[title], "choices": {address: form}}}
            try:
                report = self.native(root, (), emission)
                label = "exact" if report["games"][title]["exact"] else "inconclusive"
                record = {"label": label}
            except Rejected as error:
                record = {"label": "regression", "witness": str(error)}
            path.write_bytes(encode(record))
        return read(path)["label"]

    def verify(self, root, selected):
        plan = defaultdict(dict)
        for site, form in selected.items():
            title, address = site.split("/")
            if form != "keep":
                plan[title][address] = form
        for title, choices in plan.items():
            emission = {title: {"sha256": self.stories[title], "choices": choices}}
            try:
                report = self.native(root / title, (), emission)
                if report["games"][title]["exact"]:
                    continue
                reason = "inexact replay"
            except Rejected as error:
                reason = str(error)
            return {
                "choices": {k: v for k, v in selected.items() if k.startswith(title + "/")},
                "witness": reason,
            }
        return None

    def joint(self, training):
        """Minimize unlabelled words and edits under the protected replay gate."""
        root = self.args.output / "development"
        options = defaultdict(dict)
        for name, (question, label) in training.items():
            if label != "exact":
                continue
            site, form = name.rsplit("/", 1)
            options[site]["keep"] = Alternative(
                (int(question["from"] in ("numeric", "original")), 0)
            )
            options[site][form] = Alternative((int(form == "numeric"), 1))
        if not options:
            return None
        return refine(
            options,
            lambda choices: self.verify(root, choices),
            budget=self.args.budget,
            checkpoint=root / "joint.json",
            context=self.context,
        )

    def sample(self, held):
        root = self.args.output / ("confirmation" if held else "development")

        def observe_one(item):
            title, address, question = item
            name = f'{title}/{address}/{question["to"]}'
            return name, (question, self.probe(root / title, title, address, question))

        batch = list(islice(self.questions(root, held), self.args.budget))
        with ThreadPoolExecutor(max_workers=self.args.jobs) as workers:
            return dict(tqdm(workers.map(observe_one, batch), total=len(batch), unit="probe"))

    def run(self):
        root = self.args.output
        self.register(__file__)
        training = self.sample(False)
        if not training:
            raise ValueError("no competing initializer forms")
        model = (
            discover_facts({k: v for k, v in training.items() if v[1] != "inconclusive"})
            if any(v[1] != "inconclusive" for v in training.values())
            else None
        )
        joint = self.joint(training)
        (root / "rules.json").write_bytes(encode(model))
        held = self.sample(True)
        return {
            "training": training,
            "joint": joint,
            "model": model,
            "held": held,
            "validation": (
                validate(model, {k: v for k, v in held.items() if v[1] != "inconclusive"})
                if model
                else None
            ),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    inspect = modes.add_parser("profile")
    inspect.add_argument("report", type=Path)
    experiment = argparse.ArgumentParser(add_help=False)
    experiment.add_argument("corpus", type=Path)
    experiment.add_argument("output", type=Path)
    experiment.add_argument("--budget", type=int, required=True)
    experiment.add_argument("--jobs", type=int, default=1)
    experiment.add_argument("--seeds", default="1,2,3")
    experiment.add_argument("--ttl", type=int, default=3600)
    experiment.add_argument("--binary", default="dezorkify")
    experiment.add_argument("--resume", action="store_true")
    for mode in (inspect, experiment):
        mode.add_argument("--holdout", nargs="+", required=True)
    modes.add_parser("probe", parents=[experiment])
    expressions = modes.add_parser("expressions", parents=[experiment])
    expressions.add_argument(
        "--retain-expressions", action="store_true", help="start with physical expressions"
    )
    expressions.add_argument(
        "--with-source", action="store_true", help="measure source subtree differences"
    )
    args = parser.parse_args()
    if args.mode != "profile" and min(args.budget, args.jobs, args.ttl) < 1:
        parser.error("expected positive limits")
    if args.mode == "profile":
        result = profile(args)
    else:
        campaign = ExpressionSearch if args.mode == "expressions" else Experiment
        result = campaign(args).run()
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
