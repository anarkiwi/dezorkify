# Python

The package `dezorkify` gives Python the decoder and the [virtual machine](vm.md) for searches over many states. One call runs a whole batch on all threads without the lock of the interpreter, and results are NumPy columns. Python never runs for each turn, and there are no callbacks.

```python
import dezorkify as dz

program = dz.Program.open("story.z3")
start = program.start(seeds=[1]).states     # States, one for each seed, at the first prompt
turns = start.run(["look", "take key"])     # every line in every state
kept = turns.states[turns.states.unique()]  # States that differ
print(turns.text(0))
```

## Program

`Program(data: bytes)` and `Program.open(path)` check the story, and raise `ValueError` with the address if it is none. `info()`, `disasm(routines=(), sweep=True)` and `audit()` return what the commands print as JSON, as Python objects. `text(address)` returns the string at an address of the file and the address after it, or raises `ValueError`. `version`, `dictionary` (a list of words) and `sha256` are attributes. With `compiled=False`, `Program` and `Program.open` never translate the story to machine code. Results are the same, and it can be better for short runs. `start(seeds=(1,), columns=80, rows=24, interpreter=6, budget=..., *, coverage=None)` runs to the first prompt, and `coverage` collects what runs as in `run`. `routines` are addresses. It returns `Turns`, whose text is the opening of the story, with `parent` and `line` at -1. Its `changes()` are those since the machine was made.

## Facts

`program.facts(path)` reads a [file of facts](facts.md) of the story, and raises `ValueError` if it is of another one, damaged, or of a version that is not read. `about` has what all facts rest on, `pcs()` the addresses of all instructions as `uint32[n]`, and `at(pc)` a list with a `dict` for each operation of an instruction: what `dezorkify facts --json` prints. `program.idioms(facts)` returns what `dezorkify idioms --json` prints: an [interpretation](idioms.md) of the code.

## States

`States` is an immutable sequence of snapshots in Rust memory. They share the pages that are equal.

| Member | Result |
| --- | --- |
| `len(s)`, `s[i]`, `s[array]`, `s[slice]`, `s + t` | `States`, without a copy of memory. An index can be an array of integers or of booleans |
| `run(...)` | `Turns` |
| `stop()` | `uint8[n]`, a `Stop`: what each state waits for, or why it cannot go on. A state that can go on without an input has `BUDGET` |
| `hash(mask=None)` | `uint64[n]` |
| `unique(mask=None)` | `int64[k]`: the first place of each state that differs, in order. Hashes find candidates and equality decides |
| `same(other, mask=None)` | `bool[n]`, place by place |
| `words(addresses)`, `bytes(addresses)` | `uint16[n, k]`, `uint8[n, k]` of memory |
| `globals()` | `uint16[n, 240]` |
| `memory(i)` | `uint8[size]`, a copy |
| `objects(i)` | the objects as they are in that state, in the form of `info()`. One whose tables have been overwritten is left out |
| `frames(i)` | a list of frames |
| `poke(addresses, values)` | `States` with bytes changed. `values` is `uint8[k]` or `uint8[n, k]` |
| `score()` | `int16[n]`, or `None` where the Standard defines none |

`Mask(ranges=(), random=False)` is what a comparison leaves out. `ranges` is an array with a start and an end in each row. States of another program or screen cannot be added or compared.

## Explore

`program.explore(inputs=None, *, seed=1, players=100, turns=60, rounds=4, budget=1_000_000, threads=0) -> Explored` changes memory to take the sides of branches that random play does not. [vm.md](vm.md#exploration) says how.

| Member | Result |
| --- | --- |
| `states` | `States` after the turn that took each side, to go on from |
| `sides` | a list of `{"pc", "taken", "way"}` in the same order |
| `left` | a list of `{"pc", "taken"}` that nothing took |
| `faults` | a list of `{"pc", "error", "way"}` |

A `way` is `{"seed", "inputs", "changes"}` from the start of the story. An input is `{"line": text}` or `{"key": code}`. A change has `turn`, the inputs before it, `step`, the instructions of that turn before it, `address`, `old` and `new`. A way with changes can lead to a state that no player can come to, so take what it shows as a lead.

```python
import dezorkify as dz

found = dz.Program.open("story.z3").explore()
leads = [side for side in found.sides if side["way"]["changes"]]
real = [fault for fault in found.faults if not fault["way"]["changes"]]
```

## Seen

`Seen(mask=None)` is the set of states that a search has met. `add(states)` returns `bool[n]`: whether each state is new, where of equal ones in the batch the first is new. Hashes find candidates and equality decides, so a collision never loses a state. It works on all threads, and gives the same result for each number of them. `len(seen)` is its size. It keeps the states, which share their equal pages. All states are of one program and screen.

## Run

`run(lines=None, parents=None, which=None, *, key=None, timeout=False, seeds=None, draws=None, goal=None, coverage=None, text=True, budget=10_000_000, threads=0) -> Turns`

* With `lines` alone, each state gets each line: job `i * len(lines) + j` has state `i` and line `j`.
* With `parents` and `which`, two arrays of one length, a job has state `parents[n]` and line `lines[which[n]]`. So a batch of millions needs each line once.
* A key prompt takes `key`, a number or an array for each job. With `lines` and `key`, a job gets the one that its prompt takes. `timeout=True` gives the timer in place of input.
* With neither, a job goes on from a goal or a budget that stopped it.
* `seeds` and `draws` are arrays with a row for each job. `draws` is `uint16[jobs, k]`, with a random generator in use after them.
* `goal` stops a job when it is met: `Goal.word(address, value)`, `Goal.changed(ranges)`, `Goal.at(pc)`. It is checked in Rust after each instruction that can meet it. `word` is met when the word becomes the value, and not when the same value is written again. A job that starts with the value goes on until the word has had another one and becomes it again. `at` stops before the instruction runs, and a job that goes on from there passes it once.
* `coverage` is a `Coverage`, which collects the instructions of all batches that get it.
* A job whose input does not fit its prompt does not run. It has the stop `REFUSED` and the state of its parent, and the batch goes on.
* An array with a wrong shape, type or place raises before any job runs.
* `threads=0` uses all, or as many as `RAYON_NUM_THREADS` says. `threads` is for the jobs alone: the columns of the results, their drop and all other calls use as many as `threads=0` does. A batch gives the same result for each number of threads. Ctrl-C ends a batch within a second.

`Turns` has these columns, one row for each job:

| Column | Type |
| --- | --- |
| `states` | `States` after the turn |
| `parent`, `line` | `int64` |
| `stop` | `uint8`, a `Stop`: `LINE KEY QUIT BUDGET GOAL FAULT REFUSED` |
| `pc`, `steps`, `draws` | `uint32`, `uint64`, `uint64` |
| `room`, `typed` | `uint8` |
| `timer` | `uint16`, tenths, or 0 |
| `fresh` | `uint32`, instructions that `coverage` did not have before the batch, or `None` |

`text(i)` and `texts()` make strings when they are asked for, and `text_hash` is `uint64[n]`. They raise after `text=False`. `windows(i)` and `upper(i)` are as in the machine. `error(i)` is the text of a fault or a refusal. `changes()` gives `(row, start, end)`, three arrays with a row for each range of bytes that differs from the parent, in order.

`repeat(state, lines, key=13, turns=1000, budget=...)` is `repeat` of the machine, with its turns as columns.

`Coverage()` has `len`, `pcs() -> uint32[k]`, `|` and `in`.

## Search

This search goes breadth first from the start of a story to the first change of the score.

Two states that a player cannot tell apart mostly differ in memory, as a story counts turns and keeps the last line. The search learns these places from lines that did nothing.

```python
import dezorkify as dz
import numpy as np

program = dz.Program.open("story.z3")
lines = ["n", "s", "e", "w", "take key", "open door", "jump"]
start = program.start().states

probe = start.run(lines)
idle = np.array(probe.texts()) == "Nothing happens.\n>"
row, first, last = probe.changes()
mask = dz.Mask(np.column_stack([first, last])[idle[row]], random=True)

score = program.info()["map"]["globals"] + 2
goal = dz.Goal.changed([(score, score + 2)])

front, seen, levels, won = start, dz.Seen(mask), [], []
seen.add(start)
while len(front) and not len(won):
    turns = front.run(lines, goal=goal, text=False)
    won = np.flatnonzero(turns.stop == dz.Stop.GOAL)
    new = np.flatnonzero(seen.add(turns.states) & (turns.stop == dz.Stop.LINE))
    levels.append((turns.parent[new], turns.line[new]))
    front = turns.states[new]

path = []
if len(won):
    place, path = turns.parent[won[0]], [lines[turns.line[won[0]]]]
    for parent, line in reversed(levels[:-1]):
        path.insert(0, lines[line[place]])
        place = parent[place]
print(path)
```

## Package

* The crate `python/` has the module `dezorkify._core`, with `abi3-py312`. The library does not depend on Python. The package has type stubs and `py.typed`.
* The wheels have the command `dezorkify` too.
* Arrays are handed over without a copy where Rust made them.
* Python code does no work for each job.

## Checks

| Check | Finds |
| --- | --- |
| The same jobs with the library in Rust and through `run`, compared by all columns | Wrong columns |
| Any split of a batch, order of jobs and number of threads | State shared by mistake |
| `unique`, `same` and `changes` against plain NumPy on `memory` | Wrong comparisons |
| `Seen` against `unique` and memory, also with a hash that is nearly always the same | States lost to collisions |
| Wrong shapes, types and places, empty batches, dead states | Panics |
| Turns in a second from Python against `bench`, with a batch of 100,000 | Work for each job in Python |
| Many batches in a loop, with constant memory | Leaks |
| `stubtest` | Stubs that differ from the module |

`tools/speed.py STORY INPUTS` makes the comparison with `bench`, `tools/seen.py STORY LINES --idle TEXT` that of `Seen` with NumPy on hashes, and `tools/smoke.sh PACKAGE` installs a wheel or a source distribution alone and plays a story.
