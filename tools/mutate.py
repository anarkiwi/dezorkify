"""Break the lift to p-code in one place at a time, and list the tests that notice.

Run it from the root of a clean checkout, with the names of changes or with none for all. Each file
is as before when it ends. A change that no test notices, or that no longer fits the code, gives
exit status 1.
"""

import re
import subprocess
import sys
from pathlib import Path

LIFT = Path("src/pcode.rs")
SHOW = Path("src/pcode/show.rs")
TESTS = "cargo test --release --locked --test pcode -- --include-ignored".split()

# What is wrong then, the file, the code, and what replaces it.
CHANGES = [
    ("jl has no sign", LIFT, '"slt", a, b)', '"ule", a, b)'),
    ("inc_chk tests for less", LIFT, '(1, "sgt")', '(1, "slt")'),
    ("div swaps its operands", LIFT, 'z.div %{}, %{}", a, b', 'z.div %{}, %{}", b, a'),
    ("log_shift keeps the sign", LIFT, "z.lsh %", "z.ash %"),
    ("scan_table looks at bytes", LIFT, "0x82", "0x02"),
    ("loadw doubles the base", LIFT, 'z.loadw %{}[%{}]", a, b', 'z.loadw %{}[%{}]", b, a'),
    ("absent arguments are 0", LIFT, "|&n| Const(n))", "|_| Const(0))"),
    ("a timer ends on 0", LIFT, 'ended = self.compare("ne"', 'ended = self.compare("eq"'),
    ("print_table has no height", LIFT, "or(2, 1)", "or(2, 0)"),
    ("get_cursor writes nothing", LIFT, "GetCursor | PictureData", "PictureData"),
    (
        "a name has two bytes",
        LIFT,
        "Const(n) if n as u8 >= 16 => self.give",
        "Const(n) if n >= 16 => self.give",
    ),
    ("the number of arguments is lost", LIFT, "given == all.len()", "given <= 7"),
    ("branches go the other way", LIFT, "match branch.when", "match !branch.when"),
    (
        "push_stack leaves the count",
        LIFT,
        '%{}, %{} : i16", free, Const(1));\n                        act!',
        '%{}, %{} : i16", free, Const(0));\n                        act!',
    ),
    (
        "pull leaves the value",
        LIFT,
        "let value = self.pop();\n                self.assign",
        "let value = self.load(Const(0));\n                self.assign",
    ),
    ("throw swaps its operands", LIFT, "self.list(&[a, b])", "self.list(&[b, a])"),
    ("jumps by a value are too far", LIFT, "insn.next - 2", "insn.next"),
    ("later locals are 0", SHOW, "text.constant(value)", "text.constant(0)"),
    ("edges move nothing", SHOW, "self.depth.saturating_sub(depth)", "0"),
    ("the first depth stays", SHOW, "depth < depths[to]", "depths[to] == usize::MAX"),
    ("a peek needs nothing", SHOW, "after.max(1)", "after"),
    ("one value is dropped", SHOW, "before - usize::from(*count)", "before - 1"),
]


def noticed() -> str:
    """The tests that fail, or that there is nothing to run."""
    done = subprocess.run(TESTS, capture_output=True, text=True, check=False)
    failed = re.findall(r"^test (\w+) \.\.\. FAILED", done.stdout, re.M)
    return ", ".join(failed) or ("nothing" if done.returncode == 0 else "the compiler")


def main() -> int:
    """Try the changes that are asked for."""
    missed = 0
    wanted = [change for change in CHANGES if change[0] in sys.argv[1:] or not sys.argv[1:]]
    for number, (name, path, old, new) in enumerate(wanted, 1):
        text = path.read_text(encoding="utf-8")
        found = "not there"
        if text.count(old) == 1:
            try:
                path.write_text(text.replace(old, new), encoding="utf-8")
                found = noticed()
            finally:
                path.write_text(text, encoding="utf-8")
        missed += found in ("not there", "nothing", "the compiler")
        print(f"{number}/{len(wanted)} {name}: {found}", flush=True)
    return min(missed, 1)


if __name__ == "__main__":
    sys.exit(main())
