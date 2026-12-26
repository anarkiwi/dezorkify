"""Exploration, and its ways played with the other calls of the package."""

import numpy as np
import pytest

import dezorkify as dz

OPTIONS = {"players": 4, "turns": 12}


@pytest.fixture(name="program", scope="module")
def fixture_program(story):
    return dz.Program.open(story("explore", 5))


def go(program, way):
    """Go a way from the start with `States` alone."""
    start = program.start(seeds=[way["seed"]])
    states = start.states
    for turn, given in enumerate(way["inputs"], 1):
        jobs, ran = {"lines": [given["line"]]}, 0
        for change in way["changes"]:
            if change["turn"] == turn:
                states = states.run(**jobs, budget=change["step"] - ran).states
                states = states.poke(
                    [change["address"] + n for n in range(len(change["new"]))],
                    np.uint8(change["new"]),
                )
                jobs, ran = {}, change["step"]
        states = states.run(**jobs).states
    return states


def test_ways_lead_to_the_states(program):
    found = program.explore(["look"], **OPTIONS)
    assert len(found.states) == len(found.sides)
    changed = [n for n, side in enumerate(found.sides) if side["way"]["changes"]]
    assert changed and len(changed) < len(found.sides)
    for n, side in enumerate(found.sides):
        assert go(program, side["way"]).same(found.states[[n]]).all()


def test_what_is_left_and_faults(program):
    found = program.explore(**OPTIONS)
    sides = {(side["pc"], side["taken"]) for side in found.sides}
    assert found.left
    assert all((side["pc"], not side["taken"]) in sides for side in found.left)
    (fault,) = found.faults
    assert fault["error"] == "division by zero"
    assert fault["way"]["changes"]


def test_only_play(program):
    found = program.explore(rounds=0, threads=2, **OPTIONS)
    assert not found.faults
    assert not any(side["way"]["changes"] for side in found.sides)


def test_more_threads_change_nothing(program):
    one, many = (program.explore(threads=threads, **OPTIONS) for threads in (1, 5))
    assert (one.sides, one.left, one.faults) == (many.sides, many.left, many.faults)
