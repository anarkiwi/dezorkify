"""Batches against the command, which runs a machine turn by turn, and against each other."""

import json
import subprocess

import numpy as np
import pytest

import dezorkify as dz
from dezorkify import Stop

LINES = ["c", "r", "m", "ball foo", "f", "n", "s", "t", "z", "d", "q", "w"]
COLUMNS = ["parent", "line", "stop", "pc", "steps", "draws", "room", "typed", "timer", "text_hash"]


def same(a, b):
    """Whether two batches of a program agree in all columns, texts and states."""
    return same_results(a, b) and a.states.same(b.states).all()


def same_results(a, b):
    """Whether two batches agree in all columns, texts and hashes of states."""
    columns = all(np.array_equal(getattr(a, name), getattr(b, name)) for name in COLUMNS)
    states = np.array_equal(a.states.hash(), b.states.hash())
    return columns and states and a.texts() == b.texts()


@pytest.mark.parametrize("version", range(3, 9))
def test_all_columns_agree_with_the_command(story, play, tmp_path, version):
    program = play(version)
    for last in LINES:
        inputs = tmp_path / "inputs"
        inputs.write_text(f"c\nball c\n{last}\n")
        run = subprocess.run(
            ["dezorkify", "run", story("play", version), f"--inputs={inputs}", "--json"],
            capture_output=True,
            text=True,
            check=False,
        )
        rows = [json.loads(line) for line in run.stdout.splitlines()]
        # The command counts the steps from the start.
        totals = [row["steps"] for row in rows]
        for row, before in zip(rows[1:], totals):
            row["steps"] -= before
            row["timer"] = row["timer"] and row["timer"]["tenths"]
        states = program.start().states
        for line, expected in zip(["c", "ball c", last], rows[1:], strict=True):
            turns = states.run([line])
            states = turns.states
            found = {
                "stop": Stop(turns.stop[0]).name.lower(),
                "pc": turns.pc[0],
                "steps": turns.steps[0],
                "text": turns.text(0),
                "upper": turns.upper(0),
                "windows": [list(window) for window in turns.windows(0)],
                "room": turns.room[0],
                "typed": turns.typed[0],
                "timer": turns.timer[0],
                "error": turns.error(0),
            }
            # Where the command has null, a column has 0.
            assert found == {name: expected[name] or type(v)() for name, v in found.items()}


@pytest.fixture(name="batch")
def fixture_batch(play):
    """States of two depths and the pairs of a batch over them."""
    start = play(5).start(seeds=[1, 7]).states
    states = start + start.run(LINES[:4]).states
    rng = np.random.default_rng(3)
    parents = rng.integers(len(states), size=300)
    return states, parents, rng.integers(len(LINES), size=300)


def test_threads_order_and_splits_change_nothing(batch):
    states, parents, which = batch
    whole = states.run(LINES, parents, which)
    for threads in (1, 2, 5):
        assert same(whole, states.run(LINES, parents, which, threads=threads))
    order = np.random.default_rng(4).permutation(300)
    mixed = states.run(LINES, parents[order], which[order])
    assert np.array_equal(mixed.text_hash, whole.text_hash[order])
    assert np.array_equal(mixed.steps, whole.steps[order])
    assert mixed.states.same(whole.states[order]).all()
    parts = [states.run(LINES, parents[n : n + 70], which[n : n + 70]) for n in range(0, 300, 70)]
    assert sum((part.texts() for part in parts), []) == whole.texts()
    assert np.array_equal(
        np.concatenate([part.states.hash() for part in parts]), whole.states.hash()
    )


def test_lines_alone_run_in_each_state(batch):
    states, _, _ = batch
    parents, which = np.divmod(np.arange(len(states) * len(LINES)), len(LINES))
    crossed = states.run(LINES)
    assert same(crossed, states.run(LINES, parents, which))
    assert np.array_equal(crossed.parent, parents) and np.array_equal(crossed.line, which)


def test_seeds_and_draws_belong_to_jobs(play):
    start = play(5).start().states
    jobs = np.zeros(50, dtype=np.uint8)
    seeded = start.run(["r"], jobs, jobs, seeds=np.arange(50))
    single = [play(5).start([seed]).states.run(["r"]).text(0) for seed in range(50)]
    assert seeded.texts() == single
    assert len(set(single)) > 40
    assert start.run(["r", "n", "c"]).draws.tolist() == [1, 6, 0]
    drawn = start.run(["r"], jobs, jobs, draws=np.arange(50)[:, None] + 1)
    assert [int(text.split()[2]) for text in drawn.texts()] == list(range(1, 51))


def test_start_gives_the_opening(story, play):
    path = story("play", 5)
    run = subprocess.run(
        ["dezorkify", "run", path, "--json"], input="", capture_output=True, text=True, check=True
    )
    expected = json.loads(run.stdout)
    opening = play(5).start(seeds=[1, 2])
    assert opening.texts() == [expected["text"]] * 2 and "ready" in opening.text(0)
    assert opening.steps.tolist() == [expected["steps"]] * 2
    assert opening.stop.tolist() == [Stop.LINE] * 2 and opening.fresh is None
    assert opening.parent.tolist() == opening.line.tolist() == [-1, -1]
    # Before the first instruction, memory is that of the file apart from the header.
    memory = opening.states.memory(1)
    data = np.frombuffer(path.read_bytes(), dtype=np.uint8)[: len(memory)]
    row, first, last = opening.changes()
    changed = np.zeros(len(memory), dtype=bool)
    for start, end in zip(first[row == 1], last[row == 1]):
        changed[start:end] = True
    assert np.array_equal(changed[64:], (memory != data)[64:]) and changed.any()


def test_keys_and_timers(story, play):
    program = dz.Program.open(story("keys", 5))
    start = program.start().states
    keyed = start.run(key=ord("d")) if start.stop()[0] == Stop.KEY else None
    assert keyed is not None and keyed.stop[0] != Stop.REFUSED and keyed.line[0] == -1
    keys = start.run(parents=[0, 0], key=[ord("x"), ord("d")])
    assert keys.text(1) == keyed.text(0) != keys.text(0)
    assert same(start.run(["look"], key=ord("d")), start.run(["look"], [0], [0], key=[ord("d")]))
    assert start.run(["look"], key=ord("d")).text(0) == keyed.text(0)
    assert start.run(["look"]).stop[0] == Stop.REFUSED

    waits = play(5).start().states.run(["c"])
    assert waits.timer[0] == 10
    fired = waits.states
    for _ in range(2):
        turns = fired.run(timeout=True)
        assert turns.stop[0] == Stop.LINE
        fired = turns.states
    # The third call of the routine ends the input.
    assert "\n>" in fired.run(timeout=True).text(0)


def test_dead_states_are_refused(play):
    start = play(3).start().states
    dead = start.run(["q", "d", "c"])
    assert dead.stop.tolist() == [Stop.QUIT, Stop.FAULT, Stop.LINE]
    assert "division by zero" in dead.error(1) and dead.error(0) is None
    assert dead.states.stop().tolist() == dead.stop.tolist()
    after = dead.states.run(["c"])
    assert after.stop.tolist() == [Stop.REFUSED, Stop.REFUSED, Stop.LINE]
    assert after.error(0) and not after.text(0) and after.steps[:2].tolist() == [0, 0]
    assert after.states.same(dead.states).tolist() == [True, True, False]
    long = start.run(["x" * 200, "c"])
    assert long.stop.tolist() == [Stop.REFUSED, Stop.LINE]
    assert start.run().stop.tolist() == [Stop.REFUSED]


def test_goals_stop_and_runs_go_on(play):
    start = play(5).start().states
    plain = start.run(["c"])
    _, first, last = plain.changes()
    counter = int(last[-1]) - 2
    assert plain.states.words([counter])[0, 0] == 1
    changed = np.column_stack([first, last])[-1:]
    for goal in (dz.Goal.word(counter, 1), dz.Goal.changed(changed)):
        met = start.run(["c", "m"], goal=goal)
        assert met.stop.tolist() == [Stop.GOAL, Stop.LINE], goal
        assert met.states.words([counter])[0, 0] == 1
        assert met.states.stop()[0] == Stop.BUDGET
        rest = met.states[0].run()
        assert met.text(0) + rest.text(0) == plain.text(0)
        assert met.steps[0] + rest.steps[0] == plain.steps[0] and rest.states.same(plain.states)
    at = start.run(["c"], goal=dz.Goal.at(int(met.pc[0])))
    assert (at.stop[0], at.pc[0]) == (Stop.GOAL, met.pc[0])
    assert start.run(["c"], goal=dz.Goal.changed([])).stop[0] == Stop.LINE
    # The word has the value when the job starts, and becomes another one.
    assert met.states[0].run(goal=dz.Goal.word(counter, 1)).stop[0] == Stop.LINE
    assert plain.states.run(["c"], goal=dz.Goal.word(counter, 1)).stop[0] == Stop.LINE
    short = start.run(["s"], budget=100)
    assert (short.stop[0], short.steps[0]) == (Stop.BUDGET, 100)
    assert short.states.run().states.same(start.run(["s"]).states)


def test_coverage_counts_what_is_new(play):
    program = play(5)
    start = program.start().states
    singles = []
    for line in LINES:
        single = dz.Coverage()
        assert start.run([line], coverage=single).fresh[0] == len(single)
        singles.append(set(single.pcs().tolist()))
    coverage = dz.Coverage()
    start.run(LINES[:2], coverage=coverage)
    known = singles[0] | singles[1]
    assert set(coverage.pcs().tolist()) == known
    turns = start.run(LINES, coverage=coverage)
    assert turns.fresh.tolist() == [len(single - known) for single in singles]
    assert set(coverage.pcs().tolist()) == set().union(*singles)
    assert start.run(LINES, coverage=coverage).fresh.tolist() == [0] * len(LINES)
    assert start.run(LINES).fresh is None
    code = {i["pc"] for r in program.disasm()["routines"] for i in r["code"]}
    assert set(coverage.pcs().tolist()) <= code
    opening, first = dz.Coverage(), dz.Coverage()
    turns = program.start(seeds=[1, 2], coverage=opening)
    program.start(budget=0).states.run(coverage=first)
    assert opening.pcs().tolist() == first.pcs().tolist() and len(opening) > 0
    assert turns.fresh.tolist() == [len(opening)] * 2
    assert program.start(coverage=opening).fresh.tolist() == [0]
    other = dz.Coverage()
    assert len(other) == 0 and len(other | coverage) == len(coverage)
    assert int(coverage.pcs()[0]) in coverage and 0 not in coverage


def test_text_can_be_dropped(play):
    start = play(5).start().states
    quiet, loud = start.run(LINES, text=False), start.run(LINES)
    assert quiet.states.same(loud.states).all()
    for read in (quiet.texts, lambda: quiet.text(0), lambda: quiet.text_hash):
        with pytest.raises(ValueError, match="without text"):
            read()
    texts = loud.texts()
    equal = np.equal.outer(loud.text_hash, loud.text_hash)
    assert equal.tolist() == [[a == b for b in texts] for a in texts]


@pytest.mark.parametrize(
    "error, options",
    [
        (TypeError, {"lines": "look"}),
        (TypeError, {"lines": ["c"], "parents": [0]}),
        (TypeError, {"lines": ["c"], "which": [0]}),
        (TypeError, {"parents": [0], "which": [0]}),
        (TypeError, {"lines": ["c"], "timeout": True}),
        (TypeError, {"lines": ["c"], "parents": [0.5], "which": [0]}),
        (TypeError, {"lines": ["c"], "parents": [True], "which": [0]}),
        (IndexError, {"lines": ["c"], "parents": [1], "which": [0]}),
        (IndexError, {"lines": ["c"], "parents": [-1], "which": [0]}),
        (IndexError, {"lines": ["c"], "parents": [0], "which": [1]}),
        (ValueError, {"lines": ["c"], "parents": [0, 0], "which": [0]}),
        (ValueError, {"lines": ["c"], "parents": [[0]], "which": [0]}),
        (ValueError, {"key": 256}),
        (ValueError, {"key": [1, 2]}),
        (ValueError, {"lines": ["c"], "seeds": [1, 2]}),
        (ValueError, {"lines": ["c"], "seeds": [-1]}),
        (ValueError, {"lines": ["c"], "draws": [1]}),
        (ValueError, {"lines": ["c"], "draws": [[1 << 16]]}),
        (ValueError, {"lines": ["c"], "goal": dz.Goal.word(60000, 1)}),
        (ValueError, {"lines": ["c"], "goal": dz.Goal.changed([[0, 60000]])}),
        (ValueError, {"lines": ["c"], "goal": dz.Goal.at(1 << 30)}),
    ],
)
def test_wrong_arguments_run_nothing(play, error, options):
    coverage = dz.Coverage()
    with pytest.raises(error):
        play(5).start().states.run(coverage=coverage, **options)
    assert len(coverage) == 0


def test_empty_batches(play):
    start = play(5).start().states
    none = np.array([], dtype=np.int64)
    for turns in (start.run([]), start[:0].run(["c"]), start.run(["c"], [], []), start[none].run()):
        assert len(turns) == len(turns.states) == len(turns.stop) == 0
        assert turns.texts() == [] and turns.changes()[0].size == 0
        assert turns.states.unique().size == 0 and turns.states.globals().shape == (0, 240)
    assert len(play(5).start(seeds=[]).states) == 0


def test_columns_cannot_be_written(play):
    turns = play(5).start().states.run(["c"])
    with pytest.raises(ValueError, match="read-only"):
        turns.parent[0] = 5
    with pytest.raises(IndexError):
        turns.text(1)
    assert turns.text(-1) == turns.text(0)


def test_repeat_agrees_with_runs(play):
    start = play(5).start([3]).states
    found = dz.repeat(start, ["c", "r"], turns=9)
    assert (found.end, len(found), found.tail, found.error) == ("turns", 9, None, None)
    state, rows = start, []
    for turn in range(9):
        turns = state.run([["c", "r"][turn % 2]])
        rows.append((turns.text(0), turns.steps[0], turns.stop[0]))
        state = turns.states
    assert list(zip(found.texts(), found.steps, found.stop)) == rows
    assert found.last.same(state).all()
    assert found.draws.tolist() == [n % 2 for n in range(9)]
    assert set(found.restarts.tolist()) == {0} and set(found.frames.tolist()) == {
        len(state.frames(0))
    }
    changed = found.changes()
    assert set(changed[0].tolist()) == set(range(9)) and (changed[1] < changed[2]).all()
    again = dz.repeat(start, ["m"])
    assert again.end == "repeats" and again.tail + again.period == len(again)
    assert dz.repeat(start, ["q"]).end == "quit"
    assert "zero" in dz.repeat(start, ["d"]).error
    assert dz.repeat(start, []).end == "refused"
    with pytest.raises(ValueError):
        dz.repeat(start + start, ["c"])


def test_results_are_the_same_without_machine_code(story):
    path = story("play", 5)
    data = path.read_bytes()
    batches = []
    for program in (
        dz.Program.open(path),
        dz.Program(data, compiled=True),
        dz.Program.open(path, compiled=False),
        dz.Program(data, compiled=False),
    ):
        states = program.start(seeds=[1, 2, 3]).states
        # Enough for code to get hot, and then some that runs it.
        states.run(LINES * 500)
        batches.append(states.run(LINES * 50))
    for batch in batches[1:]:
        assert same_results(batches[0], batch)
