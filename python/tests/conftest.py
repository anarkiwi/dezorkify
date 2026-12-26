"""Stories of our own, compiled once for each worker."""

import subprocess
from functools import cache
from pathlib import Path

import pytest

import dezorkify as dz

ROOT = Path(__file__).parents[2]


@pytest.fixture(name="story", scope="session")
def fixture_story(tmp_path_factory):
    """Compile a program of `tests/fixtures` for a version, and return its path."""
    directory = tmp_path_factory.mktemp("stories")

    @cache
    def story(name, version):
        path = directory / f"{name}.z{version}"
        source = ROOT / "tests" / "fixtures" / f"{name}.inf"
        command = ["inform6", "-w", "-~S", f"-v{version}", str(source), str(path)]
        subprocess.run(command, check=True, capture_output=True)
        return path

    return story


@pytest.fixture(name="play", scope="session")
def fixture_play(story):
    return cache(lambda version: dz.Program.open(story("play", version)))


@pytest.fixture(name="endless", scope="session")
def fixture_endless(story, tmp_path_factory):
    """The path of a story whose first instruction jumps to itself."""
    data = bytearray(story("play", 5).read_bytes())
    pc = int.from_bytes(data[6:8])
    data[pc : pc + 3] = b"\x8c\xff\xff"
    path = tmp_path_factory.mktemp("endless") / "endless.z5"
    path.write_bytes(data)
    return path
