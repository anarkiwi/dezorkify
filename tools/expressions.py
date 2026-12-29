"""Learn expression substitutions from exact replays, then confirm frozen rules."""

from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor

from stoneburner import digest, encode
from stoneburner_mlir import Alternative, Rejected, discover_facts, refine
from tqdm import tqdm

from tools.study import Campaign, measurements, read

COST = ("stack", "temporaries", "forms", "subtrees")


def compare(before, after):
    if after.get("quality", {}).get("lost"):
        raise Rejected("lost source pairs")
    before, after = before["quality_cost"], after["quality_cost"]
    delta = [after[k] - before[k] for k in COST[:-1]]
    delta.append(
        0
        if None in (before["subtrees"], after["subtrees"])
        else after["subtrees"] - before["subtrees"]
    )
    zero = [0] * len(COST)
    label = "improved" if delta < zero else "tie" if delta == zero else "worse"
    return {"result": label, "after": after, "delta": delta}


def alternatives(planner, retained):
    for choice in planner["choices"]:
        if "key" not in choice:
            continue
        costs = choice["alternatives"]
        current = choice["selected"]
        for form, cost in sorted(costs.items()):
            if form == current or (retained and cost > costs[current]):
                continue
            yield {
                "key": choice["key"],
                "family": f'{choice["kind"]}/{current}/{form}',
                "facts": choice["predicates"],
                "to": form,
                "priority": (cost > costs[current]) - (cost < costs[current]),
            }


def sample(inventory, budget):
    """Visit distinct predicates before repeats, rotating through families and titles."""
    groups = defaultdict(list)
    for title, info in inventory.items():
        seen = set()
        for item in info["alternatives"]:
            pattern = encode([item["family"], item["facts"]])
            if pattern not in seen:
                seen.add(pattern)
                groups[item["priority"], item["family"], title].append(item)
    ordered = (
        (priority, index, family, title, item)
        for (priority, family, title), items in groups.items()
        for index, item in enumerate(items)
    )
    return [(title, item) for _, _, _, title, item in sorted(ordered)[:budget]]


def learn(probes, accepted):
    groups = defaultdict(dict)
    for row in probes:
        name = f'{row["title"]}/{row["key"]}'
        label = row["result"]
        if label == "improved" and accepted.get(name) != row["to"]:
            label = "excluded"
        groups[row["family"]][name] = row["facts"], label
    return {kind: discover_facts(group) for kind, group in groups.items()}


def predict(models, alternatives_for_title):
    choices = {}
    for item in alternatives_for_title:
        for rule in models.get(item["family"], {}).get("rules", []):
            if rule["then"] == "improved" and rule["when"].items() <= item["facts"].items():
                choices.setdefault(item["key"], item["to"])
    return choices


class ExpressionSearch(Campaign):
    def inventory(self, held):
        root = self.args.output / ("confirmation" if held else "development")
        titles = [t for t in self.stories if (t in self.args.holdout) == held]
        blocked = defaultdict(Counter)

        def baseline(title):
            folder = root / title
            cases, _ = self.prepare(folder, held, title)
            path = folder / "recovery/report.json"
            report = read(path) if path.exists() else self.native(folder, ())
            game = report["games"][title]
            info = {"alternatives": []}
            if not game.get("exact") or game.get("archive_failures"):
                info["result"] = "inexact_baseline"
                return info, []
            measurements({title: self.stories[title]}, cases, report)
            planner = read(folder / "recovery" / title / "recovered/metrics.json")["planner"]
            info["before"] = game["recovered"]["quality_cost"]
            info["alternatives"] = list(alternatives(planner, self.args.retain_expressions))
            if not info["alternatives"]:
                info["result"] = "no_alternative"
            return info, planner["blocked"]

        inventory = {}
        with ThreadPoolExecutor(max_workers=self.args.jobs) as workers:
            results = workers.map(baseline, titles)
            for title, (info, blocks) in tqdm(
                zip(titles, results), total=len(titles), unit="title"
            ):
                inventory[title] = info
                for block in blocks:
                    key = block["kind"], block["opcode"], block["reason"]
                    blocked[key][title] += block.get("count", 1)
        patterns = [
            {"kind": k, "opcode": op, "reason": reason, "count": c.total(), "titles": len(c)}
            for (k, op, reason), c in blocked.items()
        ]
        return root, inventory, sorted(patterns, key=lambda r: -r["count"])

    def evaluate(self, root, title, edits, phase):
        folder = root / title
        plan = {title: {"sha256": self.stories[title], "expressions": edits}}
        path = folder / f"{phase}-{digest(encode(plan))}.json"
        if path.exists():
            return read(path)
        try:
            report = self.native(folder, (), plan)
            base = read(folder / "recovery/report.json")
            before, after = [r["games"][title] for r in (base, report)]
            if (
                base["pipeline"] != report["pipeline"]
                or base.get("retain_expressions", False) != self.args.retain_expressions
                or report.get("retain_expressions", False) != self.args.retain_expressions
                or before["reference"] != after["reference"]
                or before["recovered"]["ir_sha256"] != after["recovered"]["ir_sha256"]
            ):
                raise ValueError("changed expression replay inputs")
            if not after["exact"]:
                raise Rejected("inexact replay")
            result = compare(before["recovered"], after["recovered"])
        except Rejected as error:
            status = (
                "unavailable" if str(error).startswith("unavailable expression") else "regression"
            )
            result = {"result": status, "witness": str(error)}
        path.write_bytes(encode(result))
        return result

    def joint(self, root, title, probes):
        options = defaultdict(dict)
        for row in probes:
            if row["result"] == "improved":
                site = options[row["key"]]
                site["keep"] = Alternative((0,) * len(COST))
                site[row["to"]] = Alternative(tuple(row["delta"]))
        if not options:
            outcomes = Counter(p["result"] for p in probes)
            status = next(iter(outcomes)) if len(outcomes) == 1 else "no_improvement"
            return {"result": status, "outcomes": outcomes}

        def verify(selected):
            edits = {k: v for k, v in selected.items() if v != "keep"}
            if edits:
                score = self.evaluate(root, title, edits, "joint")
                if score["result"] != "improved":
                    return {"choices": selected, "witness": score}
            return None

        state = refine(
            options,
            verify,
            budget=self.args.budget,
            checkpoint=root / title / "joint.json",
            context=self.context,
        )
        selected = state.get("plan", {}).get("selected", {})
        edits = {k: v for k, v in selected.items() if v != "keep"}
        score = self.evaluate(root, title, edits, "joint") if edits else {"result": "rejected"}
        return {**score, "edits": edits, "rejections": state["rejections"]}

    def develop(self):
        root, inventory, patterns = self.inventory(False)

        def probe(pair):
            title, item = pair
            score = self.evaluate(root, title, {item["key"]: item["to"]}, "probe")
            return {"title": title, **item, **score}

        batch = sample(inventory, self.args.budget)
        with ThreadPoolExecutor(max_workers=self.args.jobs) as workers:
            probes = list(tqdm(workers.map(probe, batch), total=len(batch), unit="probe"))
        accepted = {}
        by_title = defaultdict(list)
        for row in probes:
            by_title[row["title"]].append(row)
        for title, info in inventory.items():
            info["candidates"] = len(info.pop("alternatives"))
            if title in by_title:
                info.update(self.joint(root, title, by_title[title]))
                for key, form in info.get("edits", {}).items():
                    accepted[f"{title}/{key}"] = form
            info.setdefault("result", "unprobed")
        return {"titles": inventory, "blocked": patterns, "probes": probes}, learn(probes, accepted)

    def confirm(self, models):
        root, inventory, patterns = self.inventory(True)
        for title, info in tqdm(inventory.items(), unit="confirmation"):
            edits = predict(models, info.pop("alternatives"))
            if edits:
                info["edits"] = edits
                info.update(self.evaluate(root, title, edits, "confirmation"))
            info.setdefault("result", "abstained")
        return {"titles": inventory, "blocked": patterns}

    def run(self):
        source = {}
        if self.args.with_source:
            source = {
                str(p.relative_to(self.args.corpus)): digest(p.read_bytes())
                for p in sorted(self.args.corpus.rglob("*"))
                if p.is_file()
            }
        self.register(__file__, retain_expressions=self.args.retain_expressions, source=source)
        development, models = self.develop()
        output = self.args.output
        (output / "rules.json").write_bytes(encode(models))
        result = {
            "cost_order": list(COST),
            "development": development,
            "rules": models,
            "confirmation": self.confirm(models),
        }
        (output / "result.json").write_bytes(encode(result))
        return result
