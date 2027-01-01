"""Exercise fact discovery, paired substitutions and projection search."""

from importlib.metadata import version
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

import pytest

ROOT = Path(__file__).parents[2]


def invoke(name, *args):
    command = [sys.executable, "-m", f"tools.{name}", *args]
    result = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    return json.loads(result.stdout)


@pytest.fixture(name="experiment")
def fixture_experiment(tmp_path, story):
    corpus = tmp_path / "corpus"
    for name in ("addresses", "rules"):
        directory = corpus / name
        directory.mkdir(parents=True)
        shutil.copyfile(story(name, 5), directory / "input.z5")
    (corpus / "short.txt").write_text("look\n")
    return corpus


def test_counterexample(experiment, tmp_path):
    out = tmp_path / "probe"
    command = ("probe", experiment, out, "--budget", "2", "--seeds", "1", "--holdout", "rules")
    result = invoke("plan", *command)
    assert result["training"] and result["held"]
    assert all(name.startswith("addresses/") for name in result["training"])
    assert all(name.startswith("rules/") for name in result["held"])
    assert any(
        row[0]["from"] == "table" and row[1] == "regression" for row in result["training"].values()
    )
    assert result["model"] == json.loads((out / "rules.json").read_bytes())
    reports = list(out.rglob("report.json"))
    assert invoke("plan", *command, "--resume") == result
    assert set(out.rglob("report.json")) == set(reports)


def test_native_pipeline_names(experiment, tmp_path):
    result = invoke(
        "study",
        experiment,
        tmp_path / "study",
        "--pass=cse",
        "--pass=z-recover",
        "--depth=1",
        "--budget=2",
        "--seeds=1",
        "--holdout=rules",
    )
    assert not result["failures"]
    recovery = "z-recover{facts=facts.json globals=false basis=true}"
    assert set(result["pipelines"].values()) == {
        f"builtin.module({recovery})",
        f"builtin.module(func.func(cse),{recovery})",
        "builtin.module(z-recover{globals=false basis=false}," + recovery + ")",
    }


def test_profile_and_search(experiment, tmp_path):
    data = tmp_path / "profile"
    subprocess.run(
        [
            "dezorkify",
            "roundtrip",
            experiment,
            data,
            "--record-mlir",
            "--stories-only",
            "--seeds",
            "1",
        ],
        check=True,
    )
    result = invoke("plan", "profile", data, "--holdout", "rules")
    assert result["counts"]["word"] >= 3
    assert result["models"]["word"]["rules"]
    search = invoke(
        "study",
        experiment,
        tmp_path / "search",
        "--profiles",
        data,
        "--projection-budget",
        "4",
        "--pass",
        "cse",
        "--depth",
        "2",
        "--budget",
        "2",
        "--seeds=1",
        "--holdout",
        "rules",
    )
    assert not search["failures"]
    assert search["spent"] <= 1
    plan = json.loads((tmp_path / "search/development/plan.json").read_bytes())
    context = plan["protocol"]["context"]
    assert context["versions"]["llvm-irbridge"] == version("llvm-irbridge")
    assert set(context["profiles"]) == {"addresses"}
    manifest = Path(os.environ["Z_PLUGIN"]).resolve().with_suffix(".json")
    assert context["irbridge"] == json.loads(manifest.read_bytes())["fingerprint"]


@pytest.fixture(name="calls")
def fixture_calls(tmp_path):
    corpus = tmp_path / "calls"
    for name, number in (("train", 8), ("held", 6), ("plain", 4)):
        folder = corpus / name
        folder.mkdir(parents=True)
        source = tmp_path / f"{name}.inf"
        code = """
            Global flag;
            [ Effect; print "done "; return 9; ];
            [ Main;
                @call_1s Effect -> sp;
                @jz flag ?show;
                @print_num 7;
                .show;
                @print_num sp;
                @call_1s Effect -> sp;
        """
        if name == "plain":
            code = "[ Main;"
        source.write_text(
            "Object Token \"token\" with name 'token';\n"
            + code
            + f" @print_num {number}; @quit; ];"
        )
        subprocess.run(
            ["inform6", "-w", "-~S", "-v5", source, folder / "input.z5"],
            check=True,
            capture_output=True,
        )
    (corpus / "start.txt").write_text("")
    return corpus


def test_expression_search(calls, tmp_path):
    out = tmp_path / "search"
    args = ("expressions", calls, out, "--budget=2", "--seeds=1", "--holdout", "held")
    result = invoke("plan", *args, "--retain-expressions")
    development = result["development"]
    assert development["titles"]["plain"]["result"] == "no_alternative"
    assert {row["title"] for row in development["probes"]} == {"train"}
    assert any(row["reason"] == "stack_demand" for row in development["blocked"])
    for split, title in (("development", "train"), ("confirmation", "held")):
        record = result[split]["titles"][title]
        assert record["result"] == "improved"
        assert record["before"]["stack"] - record["after"]["stack"] == 1
        assert set(record["edits"].values()) == {"discard"}
    assert result["rules"] == json.loads((out / "rules.json").read_bytes())
    assert result == json.loads((out / "result.json").read_bytes())
    reports = set(out.rglob("report.json"))
    assert invoke("plan", *args, "--retain-expressions", "--resume") == result
    assert set(out.rglob("report.json")) == reports
    with pytest.raises(subprocess.CalledProcessError):
        invoke("plan", *args, "--resume")


def test_demanded_call_override(calls, tmp_path):
    control = tmp_path / "control"
    command = ["dezorkify", "roundtrip", calls, "--record-mlir", "--stories-only", "--seeds=1"]
    subprocess.run([*command, control], check=True)
    game = json.loads((control / "report.json").read_bytes())["games"]["train"]
    assert game["exact"]
    planner = json.loads((control / "train/recovered/metrics.json").read_bytes())["planner"]
    live = next(
        row
        for row in planner["blocked"]
        if row["kind"] == "call" and row["reason"] == "stack_demand"
    )
    assert live["stack_demand"]
    key = f'{live["entry"]}/{live["pc"]}/call'
    plan = tmp_path / "plan.json"
    plan.write_text(
        json.dumps({"train": {"sha256": game["sha256"], "expressions": {key: "discard"}}})
    )
    trial = tmp_path / "trial"
    rejected = subprocess.run(
        [*command, trial, "--emission-plan", plan], check=False, capture_output=True
    )
    assert rejected.returncode and b"unavailable expression" in rejected.stderr
    assert not (trial / "train/recovered/recovered.zil").exists()
