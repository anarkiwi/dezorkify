"""Exercise the search adapter against native recovery and a real ledger."""

import json
from pathlib import Path
import shutil
import subprocess
import sys


def test_study(tmp_path, story):
    corpus = tmp_path / "stories"
    root = tmp_path / "study"
    for name in ("addresses", "play"):
        directory = corpus / name
        directory.mkdir(parents=True)
        shutil.copyfile(story(name, 5), directory / "input.z5")
    (corpus / "short.txt").write_text("look\nquit\n")
    command = [
        sys.executable,
        Path(__file__).parents[2] / "tools/study.py",
        corpus,
        root,
        "--pass",
        "cse",
        "--depth",
        "1",
        "--budget",
        "2",
        "--seeds",
        "1",
        "--holdout",
        "addresses",
    ]
    subprocess.run(command, check=True)
    campaign = root / "development"
    result = json.loads((campaign / "result.json").read_bytes())
    assert result["spent"] == 1 and not result["failures"]
    (arm,) = result["arms"]
    assert result["pipelines"][arm].startswith("builtin.module(func.func(cse),z-recover{")
    (trial,) = campaign.glob("trial-*/recovery/report.json")
    report = json.loads(trial.read_bytes())
    assert not report["regressions"]
    assert report["pipeline"]["prefix"] == "func.func(cse)"
    games = report["games"]
    assert set(games) == {"play"}
    assert games["play"]["recovered"]["ir_sha256"]
    assert not (root / "confirmation").exists()
    subprocess.run([*command, "--resume"], check=True)
    assert list(campaign.glob("trial-*/recovery/report.json")) == [trial]
    scores = json.loads((campaign / f"{arm}.json").read_bytes())
    title = games["play"]
    assert (
        scores[title["sha256"]]["prefix"]["short:1"]
        == title["recovered"]["runs"]["short:1"]["prefix"]
    )
    failed = tmp_path / "invalid"
    subprocess.run([*command[:3], failed, *command[4:], "--pass", "canonicalize"], check=True)
    outcome = json.loads((failed / "development/result.json").read_bytes())
    (rejected,) = outcome["failures"]
    assert "func.func(canonicalize)" in outcome["pipelines"][rejected]
    assert rejected not in outcome["arms"]
    assert arm in outcome["arms"]
    (corpus / "short.txt").write_text("quit\n")
    result = subprocess.run([*command, "--resume"], capture_output=True, check=False)
    assert result.returncode and b"output belongs to a different study" in result.stderr
