"""Sequences of states against plain NumPy on their memory."""

import numpy as np
import pytest

import dezorkify as dz

LINES = ["c", "m", "r", "f", "ball c", "n"]


@pytest.fixture(name="states", params=[3, 5, 8])
def fixture_states(play, request):
    states = play(request.param).start(seeds=[1, 2, 1])
    return states + states.run(LINES).states + states.run(LINES[::-1]).states


def memories(states):
    return np.stack([states.memory(n) for n in range(len(states))])


def stacks(states):
    """A number for each different call stack."""
    frames = [repr(states.frames(n)) for n in range(len(states))]
    return np.unique(frames, return_inverse=True)[1]


def first_rows(rows):
    """The first place of each different row, in order."""
    return np.sort(np.unique(rows, axis=0, return_index=True)[1])


def test_unique_and_same_against_memory(states):
    memory = memories(states)
    size = memory.shape[1]
    other = states[::-1]
    stack = stacks(states)[:, None]
    for start, end in ((0, 0), (600, 900), (size - 300, size), (0, size)):
        mask = dz.Mask([(start, end)], random=True)
        counted = np.hstack([memory, stack])
        counted[:, start:end] = 0
        assert np.array_equal(states.unique(mask), first_rows(counted))
        assert np.array_equal(states.same(other, mask), (counted == counted[::-1]).all(axis=1))
        hashes = states.hash(mask)
        equal = (counted[:, None] == counted[None]).all(axis=2)
        assert np.array_equal(hashes[:, None] == hashes[None], equal)
    assert len(states.unique()) > len(states.unique(dz.Mask(random=True)))
    assert np.array_equal(states.unique(), first_rows(states.hash()[:, None]))


def test_changes_against_memory(states):
    turns = states.run(LINES)
    row, first, last = turns.changes()
    found = np.zeros((len(turns), len(states.memory(0))), dtype=bool)
    for n, start, end in zip(row, first, last):
        assert start < end and not found[n, max(start, 1) - 1 : end].any()
        found[n, start:end] = True
    before = memories(states)[turns.parent]
    assert np.array_equal(found, before != memories(turns.states))
    assert (np.diff(row) >= 0).all()


def test_values_against_memory(states):
    memory = memories(states)
    size = memory.shape[1]
    addresses = np.array([0, 255, 256, size - 2, 700])
    words = memory[:, addresses].astype(np.uint16) * 256 + memory[:, addresses + 1]
    assert np.array_equal(states.bytes(addresses), memory[:, addresses])
    assert np.array_equal(states.words(addresses), words)
    assert states.words(addresses).dtype == np.uint16
    table = int.from_bytes(memory[0, 12:14].tobytes())
    assert np.array_equal(states.globals(), states.words(table + 2 * np.arange(240)))
    for wrong in ([1 << 16], [65535]):
        with pytest.raises(IndexError):
            states.words(wrong)
    with pytest.raises(ValueError):
        states.words([[1]])


def test_static_memory_can_be_read(story, play):
    data = np.frombuffer(story("play", 5).read_bytes(), dtype=np.uint8)
    states = play(5).start()
    static = np.arange(len(states.memory(0)), len(data) - 512)
    assert np.array_equal(states.bytes(static)[0], data[static])


def test_scores(story, play):
    program = dz.Program.open(story("search", 3))
    states = program.start()
    path = ["e"] * 4 + ["take key"] + ["w"] * 4 + ["s"] * 4 + ["open door"]
    for line in path:
        assert states.score().tolist() == [0]
        states = states.run([line]).states
    assert states.score().tolist() == [10] and states.score().dtype == np.int16
    assert play(5).start().score() is None and play(3).start()[:0].score().size == 0


def test_indexing(states):
    hashes = states.hash()
    count = len(states)
    assert [len(state) for state in states] == [1] * count
    for index in (
        slice(3, 20, 4),
        slice(None, None, -1),
        slice(5, 2),
        np.array([4, -1, 4]),
        [1, 2],
        np.array([], dtype=int),
        np.arange(count) % 3 == 0,
        np.zeros(count, dtype=bool),
        np.array([7], dtype=np.uint8),
    ):
        assert np.array_equal(states[index].hash(), hashes[index])
    assert len(states[[]]) == 0
    assert states[-1].hash() == hashes[-1] and states[np.int64(2)].hash() == hashes[2]
    for wrong, error in (
        (count, IndexError),
        ([0, count], IndexError),
        ([True], IndexError),
        (0.5, TypeError),
        ([0.5], TypeError),
        ([[0]], ValueError),
    ):
        with pytest.raises(error):
            _ = states[wrong]


def test_poke(states):
    count, memory = len(states), memories(states)
    addresses = [700, 64, 701]
    for values in ([1, 2, 3], np.arange(3 * count, dtype=np.uint8).reshape(count, 3)):
        poked = states.poke(addresses, values)
        expected = memory.copy()
        expected[:, addresses] = values
        assert np.array_equal(memories(poked), expected)
        assert np.array_equal(poked.stop(), states.stop())
    assert np.array_equal(memories(states), memory)
    assert states.poke([], []).same(states).all()
    size = memory.shape[1]
    for wrong, values, error in (
        ([size], [1], IndexError),
        ([1], [256], ValueError),
        ([1], [1, 2], ValueError),
        ([1], [[1]], ValueError),
    ):
        with pytest.raises(error):
            states.poke(wrong, values)


def test_states_of_another_program_or_screen(play):
    a = play(5).start()
    for b in (play(8).start(), play(5).start(columns=40)):
        for mix in (lambda b=b: a + b, lambda b=b: a.same(b)):
            with pytest.raises(ValueError):
                mix()
    with pytest.raises(ValueError):
        a.same(a + a)


def test_frames_show_where_a_run_stopped(play):
    start = play(5).start()
    half = int(start.run(["f"]).steps[0]) // 2
    states = start.run(["f"], budget=half).states
    frames = states.frames(0)
    assert len(frames) > 20 and frames[0].store is None
    deep = frames[-10:]
    assert len({frame.routine for frame in deep}) == 1
    assert np.array_equal(np.diff([frame.locals[0] for frame in deep]), [-1] * 9)
    assert "routine=" in repr(deep[0]) and "20 States" in repr(states[[0] * 20])


def test_masks_and_goals_refuse_wrong_ranges():
    for wrong in ([1, 2], [[2, 1]], [[1, 2, 3]], [[-1, 5]]):
        for make in (dz.Mask, dz.Goal.changed):
            with pytest.raises(ValueError):
                make(wrong)
    assert "1290" in repr(dz.Goal.word(1290, 7))
    assert "(3, 4)" in repr(dz.Goal.changed([(3, 4)])) and "9" in repr(dz.Goal.at(9))
