"""Facts of a story from a file, on the example of its document."""

import json
import re
import subprocess
from pathlib import Path

import numpy as np
import pytest

ROOT = Path(__file__).parents[2]


@pytest.fixture(name="example")
def fixture_example(play, tmp_path):
    """Write the example for a story, with some keys replaced, and return its path."""

    def write(**changes):
        text = (ROOT / "docs" / "facts.md").read_text(encoding="utf-8")
        found = json.loads(re.search(r"```json\n(.*?)```", text, re.S)[1])
        found["story"]["sha256"] = play(5).sha256
        found["globals"]["columns"] += [[0, 0]] * (240 - len(found["globals"]["columns"]))
        path = tmp_path / "facts.json"
        path.write_text(json.dumps(found | changes), encoding="utf-8")
        return path

    return write


def test_facts_agree_with_the_command(play, story, example):
    path = example()
    facts = play(5).facts(path)
    pcs = facts.pcs()
    assert pcs.dtype == np.uint32 and pcs.tolist() == [2053, 2060, 2112, 2113]
    for addresses, found in [([], facts.about)] + [([f"{pc:x}"], facts.at(pc)) for pc in pcs]:
        command = ["dezorkify", "facts", story("play", 5), path, *addresses, "--json"]
        run = subprocess.run(command, capture_output=True, check=True)
        assert json.loads(run.stdout) == found
    load = facts.at(2053)[0]
    assert load["name"] == "z.loadw" and load["out"][0]["range"] == [0, 510, 2]
    assert not facts.at(1)


def test_facts_of_another_story_are_refused(play, example, tmp_path):
    with pytest.raises(ValueError, match="another story"):
        play(3).facts(example())
    with pytest.raises(ValueError, match="version 2.0"):
        play(5).facts(example(version=[2, 0]))
    with pytest.raises(FileNotFoundError):
        play(5).facts(tmp_path / "none")


def test_idioms_agree_with_the_command(play, story, example):
    path = example()
    found = play(5).idioms(play(5).facts(path))
    command = ["dezorkify", "idioms", story("play", 5), path, "--json"]
    run = subprocess.run(command, capture_output=True, check=True)
    assert json.loads(run.stdout) == found
    assert found["interpretation"] is True and found["story"] == play(5).sha256
    assert found["exits"]["extent"] == "nothing" and found["exits"]["missing"]
