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
    trial = campaign / "run-0/report.json"
    games = json.loads(trial.read_bytes())["games"]
    assert set(games) == {"play"}
    assert games["play"]["recovered"]["ir_sha256"]
    assert not (root / "confirmation").exists()
    subprocess.run([*command, "--resume"], check=True)
    assert not (campaign / "run-1").exists()
    (corpus / "short.txt").write_text("quit\n")
    result = subprocess.run([*command, "--resume"], capture_output=True, check=False)
    assert result.returncode and b"study inputs changed" in result.stderr
