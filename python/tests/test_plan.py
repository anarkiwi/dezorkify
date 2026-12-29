"""Exercise fact discovery, paired substitutions and projection search."""

import json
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
    assert set(
        json.loads((tmp_path / "search/development/plan.json").read_bytes())["protocol"]["context"][
            "profiles"
        ]
    ) == {"addresses"}
