from collections.abc import Sequence
from os import PathLike
from typing import Any, Literal, final

import numpy as np
from numpy.typing import ArrayLike, NDArray

__all__ = [
    "__version__",
    "Program",
    "Mask",
    "Goal",
    "Coverage",
    "Explored",
    "Facts",
    "States",
    "Frame",
    "Turns",
    "Repeated",
    "Seen",
    "command",
    "repeat",
]

__version__: str

@final
class Program:
    """A story, checked and decoded. All threads can share it.

    Hot code becomes machine code, unless `compiled` is false.
    """

    def __new__(cls, data: bytes, compiled: bool = True) -> Program: ...
    @staticmethod
    def open(path: str | PathLike[str], compiled: bool = True) -> Program: ...
    @property
    def version(self) -> int: ...
    @property
    def sha256(self) -> str: ...
    @property
    def dictionary(self) -> list[str]: ...
    def text(self, address: int) -> tuple[str, int]:
        """The string at an address of the file, and the address after it."""

    def facts(self, path: str | PathLike[str]) -> Facts:
        """What `z-analyze` found of the story, from the file that its option `facts` names."""

    def idioms(self, facts: Facts) -> dict[str, Any]:
        """What the code means in terms of its source: an interpretation, no facts."""

    def info(self) -> dict[str, Any]: ...
    def disasm(self, routines: ArrayLike | None = None, sweep: bool = True) -> dict[str, Any]: ...
    def audit(self) -> dict[str, Any]: ...
    def start(
        self,
        seeds: ArrayLike | None = None,
        columns: int = 80,
        rows: int = 24,
        interpreter: int = 6,
        budget: int = 10_000_000,
        *,
        coverage: Coverage | None = None,
    ) -> Turns:
        """The opening of the story up to the first prompt, for each seed."""

    def explore(
        self,
        inputs: Sequence[str] | None = None,
        *,
        seed: int = 1,
        players: int = 100,
        turns: int = 60,
        rounds: int = 4,
        budget: int = 1_000_000,
        threads: int = 0,
    ) -> Explored:
        """Change memory to take the sides of branches that random play does not."""

@final
class Explored:
    """What an exploration found. A way with changes can lead to a state that no player can reach."""

    @property
    def states(self) -> States:
        """The state after the turn that took each of `sides`."""

    @property
    def sides(self) -> list[dict[str, Any]]: ...
    @property
    def left(self) -> list[dict[str, Any]]: ...
    @property
    def faults(self) -> list[dict[str, Any]]: ...

@final
class Facts:
    """What the analysis of p-code found of a story."""

    @property
    def about(self) -> dict[str, Any]:
        """What all facts rest on."""

    def pcs(self) -> NDArray[np.uint32]:
        """The addresses of all instructions, in order."""

    def at(self, pc: int) -> list[dict[str, Any]]:
        """The operations of the instruction at an address, with their facts."""

@final
class Mask:
    """What a comparison leaves out: ranges of addresses, and the state of random numbers."""

    def __new__(cls, ranges: ArrayLike | None = None, random: bool = False) -> Mask: ...

@final
class Goal:
    """What stops a job, after the instruction that meets it."""

    @staticmethod
    def word(address: int, value: int) -> Goal:
        """The word at an address becomes the value, after it had another one."""

    @staticmethod
    def changed(ranges: ArrayLike) -> Goal:
        """Bytes in the ranges differ from those at the start of the job."""

    @staticmethod
    def at(pc: int) -> Goal:
        """The instruction at an address is next."""

@final
class Seen:
    """The states that a search has met. Hashes find candidates and equality decides."""

    def __new__(cls, mask: Mask | None = None) -> Seen: ...
    def __len__(self) -> int: ...
    def add(self, states: States) -> NDArray[np.bool_]:
        """Add states, and tell whether each is new. Of equal ones the first is."""

@final
class Coverage:
    """The addresses of instructions that ran."""

    def __new__(cls) -> Coverage: ...
    def __len__(self) -> int: ...
    def __contains__(self, pc: int, /) -> bool: ...
    def __or__(self, other: Coverage, /) -> Coverage: ...
    def __ror__(self, other: Coverage, /) -> Coverage: ...
    def pcs(self) -> NDArray[np.uint32]: ...

@final
class Frame:
    """A routine that runs."""

    @property
    def routine(self) -> int: ...
    @property
    def resume(self) -> int: ...
    @property
    def store(self) -> int | None: ...
    @property
    def arguments(self) -> int: ...
    @property
    def locals(self) -> list[int]: ...
    @property
    def stack(self) -> list[int]: ...

@final
class States:
    """A sequence of states that cannot change. They share the memory that is equal."""

    def __len__(self) -> int: ...
    def __getitem__(self, index: int | slice | ArrayLike, /) -> States: ...
    def __add__(self, other: States, /) -> States: ...
    def __radd__(self, other: States, /) -> States: ...
    def stop(self) -> NDArray[np.uint8]: ...
    def hash(self, mask: Mask | None = None) -> NDArray[np.uint64]: ...
    def unique(self, mask: Mask | None = None) -> NDArray[np.int64]: ...
    def same(self, other: States, mask: Mask | None = None) -> NDArray[np.bool_]: ...
    def words(self, addresses: ArrayLike) -> NDArray[np.uint16]: ...
    def bytes(self, addresses: ArrayLike) -> NDArray[np.uint8]: ...
    def globals(self) -> NDArray[np.uint16]: ...
    def score(self) -> NDArray[np.int16] | None: ...
    def memory(self, index: int) -> NDArray[np.uint8]: ...
    def objects(self, index: int) -> list[dict[str, Any]]: ...
    def frames(self, index: int) -> list[Frame]: ...
    def poke(self, addresses: ArrayLike, values: ArrayLike) -> States: ...
    def run(
        self,
        lines: Sequence[str] | None = None,
        parents: ArrayLike | None = None,
        which: ArrayLike | None = None,
        *,
        key: ArrayLike | None = None,
        timeout: bool = False,
        seeds: ArrayLike | None = None,
        draws: ArrayLike | None = None,
        goal: Goal | None = None,
        coverage: Coverage | None = None,
        text: bool = True,
        budget: int = 10_000_000,
        threads: int = 0,
    ) -> Turns:
        """Run a batch of jobs on all threads: each line in each state, or those that `parents`
        and `which` pair."""

@final
class Turns:
    """What came of a batch, with a row for each job. The columns cannot be written."""

    @property
    def states(self) -> States: ...
    @property
    def parent(self) -> NDArray[np.int64]: ...
    @property
    def line(self) -> NDArray[np.int64]: ...
    @property
    def stop(self) -> NDArray[np.uint8]: ...
    @property
    def pc(self) -> NDArray[np.uint32]: ...
    @property
    def steps(self) -> NDArray[np.uint64]: ...
    @property
    def draws(self) -> NDArray[np.uint64]: ...
    @property
    def room(self) -> NDArray[np.uint8]: ...
    @property
    def typed(self) -> NDArray[np.uint8]: ...
    @property
    def timer(self) -> NDArray[np.uint16]: ...
    @property
    def fresh(self) -> NDArray[np.uint32] | None: ...
    @property
    def text_hash(self) -> NDArray[np.uint64]: ...
    def __len__(self) -> int: ...
    def text(self, index: int) -> str: ...
    def texts(self) -> list[str]: ...
    def windows(self, index: int) -> list[tuple[int, str]]: ...
    def upper(self, index: int) -> list[str]: ...
    def error(self, index: int) -> str | None: ...
    def changes(self) -> tuple[NDArray[np.int64], NDArray[np.uint32], NDArray[np.uint32]]:
        """The row, start and end of each range of bytes that differs from the parent."""

@final
class Repeated:
    """What came of repeated input, with a row for each turn."""

    @property
    def end(self) -> Literal["repeats", "quit", "fault", "budget", "turns", "refused"]: ...
    @property
    def tail(self) -> int | None: ...
    @property
    def period(self) -> int | None: ...
    @property
    def error(self) -> str | None: ...
    @property
    def last(self) -> States: ...
    @property
    def stop(self) -> NDArray[np.uint8]: ...
    @property
    def steps(self) -> NDArray[np.uint64]: ...
    @property
    def draws(self) -> NDArray[np.uint32]: ...
    @property
    def restarts(self) -> NDArray[np.uint32]: ...
    @property
    def frames(self) -> NDArray[np.uint32]: ...
    def __len__(self) -> int: ...
    def texts(self) -> list[str]: ...
    def changes(self) -> tuple[NDArray[np.int64], NDArray[np.uint32], NDArray[np.uint32]]: ...

def repeat(
    state: States,
    lines: Sequence[str],
    key: int = 13,
    turns: int = 1000,
    budget: int = 10_000_000,
) -> Repeated:
    """Give one state the lines again and again until a state comes again or the story ends."""

def command(arguments: Sequence[str]) -> bool: ...
