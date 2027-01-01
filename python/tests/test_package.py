"""The package as a whole: the stubs, the command, the examples, signals, processes and memory."""

import json
import multiprocessing
import os
import shutil
import signal
import subprocess
import sys
import time
from importlib.metadata import version
from pathlib import Path

import pytest

import dezorkify as dz
from dezorkify import cli

ROOT = Path(__file__).parents[2]


def test_stubs_agree_with_the_module():
    command = [sys.executable, "-m", "mypy.stubtest", "dezorkify"]
    run = subprocess.run(command, capture_output=True, text=True, check=False)
    assert run.returncode == 0, run.stdout


def test_program_agrees_with_the_command(story):
    path = story("play", 5)
    program = dz.Program.open(str(path))
    for name in ("info", "disasm", "audit"):
        run = subprocess.run(["dezorkify", name, path, "--json"], capture_output=True, check=False)
        assert json.loads(run.stdout) == getattr(program, name)()
    assert program.version == 5 and "ball" in program.dictionary
    assert program.sha256 == program.disasm()["sha256"]
    routines = program.disasm(sweep=False)["routines"]
    assert len(routines) < len(program.disasm()["routines"])
    start = program.disasm()["routines"][-1]["address"]
    assert start in {r["address"] for r in program.disasm([start], sweep=False)["routines"]}
    assert dz.Program(path.read_bytes()).sha256 == program.sha256


@pytest.mark.parametrize("number", range(3, 9))
def test_text_agrees_with_the_code_that_has_it(story, number):
    path = story("play", number)
    program = dz.Program.open(path)
    code = [i for r in program.disasm()["routines"] for i in r["code"]]
    # The string of `print` follows its one byte.
    texts = {i["pc"] + 1: (i["text"], i["next"]) for i in code if i["op"] == "print"}
    assert texts and {at: program.text(at) for at in texts} == texts
    end = path.stat().st_size
    with pytest.raises(ValueError, match="address"):
        program.text(end)


def test_what_is_no_story(tmp_path):
    with pytest.raises(ValueError, match="address"):
        dz.Program(b"no story")
    path = tmp_path / "file"
    with pytest.raises(FileNotFoundError):
        dz.Program.open(path)
    path.write_bytes(bytes(100))
    with pytest.raises(ValueError, match="file: address"):
        dz.Program.open(path)


def test_the_command_returns_its_status(story, monkeypatch, capfd):
    monkeypatch.setattr(signal, "signal", lambda *_: None)
    for arguments, status in ((["info", str(story("play", 5))], 0), (["info", "none"], 1)):
        monkeypatch.setattr(sys, "argv", ["dezorkify", *arguments])
        assert cli.main() == status
    out, err = capfd.readouterr()
    assert "dictionary" in out and "none" in err
    run = subprocess.run(["dezorkify", "--version"], capture_output=True, text=True, check=True)
    assert run.stdout.split() == ["dezorkify", version("dezorkify")]
    assert dz.__version__ == version("dezorkify")


def blocks(name):
    _, *found = (ROOT / name).read_text().split("\n```python\n")
    return [block.partition("\n```")[0] + "\n" for block in found]


@pytest.mark.parametrize("name", ["README.md", "docs/python.md"])
def test_examples_run(story, tmp_path, monkeypatch, name):
    shutil.copy(story("search", 3), tmp_path / "story.z3")
    monkeypatch.chdir(tmp_path)
    found = blocks(name)
    assert found
    for block in found:
        exec(compile(block, name, "exec"), {})  # pylint: disable=exec-used


def test_the_search_finds_a_shortest_path(story, tmp_path, monkeypatch):
    shutil.copy(story("search", 3), tmp_path / "story.z3")
    monkeypatch.chdir(tmp_path)
    (search,) = [block for block in blocks("docs/python.md") if "path = []" in block]
    names = {}
    exec(compile(search, "search", "exec"), names)  # pylint: disable=exec-used
    # Four steps to the key, eight to the door, and the two actions.
    assert len(names["path"]) == 14
    states = names["start"]
    for line in names["path"]:
        turns = states.run([line])
        states = turns.states
    assert turns.stop[0] == dz.Stop.QUIT and "door is open" in turns.text(0)
    # 25 places with and without the key, less those farther than the door, and the last state.
    assert 25 < len(names["seen"]) <= 51


@pytest.mark.parametrize(
    "work",
    [
        "endless[0].run(budget=2**63)",
        "states.run(['s'] * 10_000_000, budget=2**63, text=False)",
        "endless.start(budget=2**63)",
        "dz.repeat(states, ['s', 'c'], turns=10**9)",
    ],
)
def test_a_signal_ends_a_batch(story, endless, work):
    code = f"""
import dezorkify as dz
states = dz.Program.open({str(story("play", 5))!r}).start().states
endless = dz.Program.open({str(endless)!r})
endless = endless if "start" in {work!r} else endless.start(budget=1).states
print("ready", flush=True)
try:
    {work}
except KeyboardInterrupt:
    print("ended", flush=True)
"""
    command = [sys.executable, "-c", code]
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as process:
        assert process.stdout.readline() == "ready\n"
        time.sleep(0.5)
        assert process.poll() is None
        process.send_signal(signal.SIGINT)
        begin = time.monotonic()
        assert process.stdout.readline() == "ended\n"
        # The limit leaves room for a busy machine.
        assert time.monotonic() - begin < 5
        assert process.wait(10) == 0


DROPS = """
import sys, threading, time
import dezorkify as dz

turns = dz.Program.open(sys.argv[1]).start().states.run(["c"] * 5000)
endless = dz.Program.open(sys.argv[2]).start(budget=1).states
jobs = threading.Thread(target=endless.run, args=(None, [0] * 8), kwargs={"budget": 2**63})
jobs.daemon = True
jobs.start()
time.sleep(0.5)
del turns
print("dropped", flush=True)
"""


def test_a_drop_does_not_wait_for_jobs(story, endless):
    environment = os.environ | {"RAYON_NUM_THREADS": "2"}
    command = [sys.executable, "-c", DROPS, str(story("play", 5)), str(endless)]
    with subprocess.Popen(command, env=environment, stdout=subprocess.PIPE, text=True) as process:
        try:
            # The jobs never end, and neither would a drop that waited for them.
            assert process.communicate(timeout=30)[0] == "dropped\n"
        finally:
            process.kill()


def count_stops(path):
    return dz.Program.open(path).start().states.run(["c", "q"]).stop.tolist()


@pytest.mark.filterwarnings("ignore:.*fork.*:DeprecationWarning")
def test_a_forked_process_has_its_own_threads(story):
    path = story("play", 5)
    here = count_stops(path)
    with multiprocessing.get_context("fork").Pool(2) as pool:
        assert pool.map_async(count_stops, [path] * 4).get(60) == [here] * 4


MANY_BATCHES = """
import os, sys
from pathlib import Path
import dezorkify as dz

start = dz.Program.open(sys.argv[1]).start().states
lines = ["c", "r", "ball c", "n"] * 500

def resident(rounds):
    for _ in range(rounds):
        turns = start.run(lines, coverage=dz.Coverage())
        turns.states.run(["c"]).changes()
        turns.texts(), turns.text_hash, turns.states.unique(), turns.states.globals()
    return int(Path("/proc/self/statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")

before = resident(50)
print(resident(200) - before)
"""


def test_many_batches_keep_no_memory(story):
    # Each thread has a heap that fills first, so their number is fixed.
    environment = os.environ | {"RAYON_NUM_THREADS": "2"}
    command = [sys.executable, "-c", MANY_BATCHES, str(story("play", 5))]
    run = subprocess.run(command, env=environment, capture_output=True, text=True, check=True)
    # A round makes 4,000 states of at least a page each.
    assert int(run.stdout) < 200 * 4000 * 256 / 5
