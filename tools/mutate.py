"""Break the descent, the audit or ZAP in one place at a time.

It lists the tests that notice.

Run it from the root of a clean checkout, with the names of changes or files, or with none for all.
Each file is as before when it ends. A change that no test notices, or that no longer fits the code,
gives exit status 1.
"""

import os
import signal
import subprocess
import sys
from pathlib import Path

DESCENT = Path("src/descend.rs")
AUDIT = Path("src/audit.rs")
ZAP = Path("src/zap.rs")
LISTING_TESTS = "cargo test --release --locked --test audit --test decode".split()
ZAP_TESTS = "cargo test --release --locked --test zap -- --include-ignored".split()
TESTS = {DESCENT: LISTING_TESTS, AUDIT: LISTING_TESTS, ZAP: ZAP_TESTS}
# A broken descent can go on for ever.
SECONDS = 600

# What is wrong then, the file, the code, and what replaces it.
CHANGES = [
    ("the main routine has no name", DESCENT, "decoded.head(decoder, &data);", ""),
    ("any byte is the main header", DESCENT, "header == Ok((pc, 0)) && ", ""),
    (
        "the main header needs no name",
        DESCENT,
        "packed.is_some_and(named)",
        "packed.is_some_and(|n| named(n) || n > 0)",
    ),
    (
        "no chain of texts is found",
        DESCENT,
        "if settled.texts.len() > known {",
        "if false {",
    ),
    (
        "routines that fill a gap are text",
        AUDIT,
        "has(Kind::Routine) && has(Kind::Unexplained)",
        "has(Kind::Routine)",
    ),
    ("a chain of texts can go too far", AUDIT, "(from == limit).then_some", "true.then_some"),
    (
        "a chain has any characters",
        AUDIT,
        "if !self.is_text(from) {\n                return None;",
        "if false {\n                return None;",
    ),
    ("a routine that is called is text", AUDIT, "routines[inside].iter().any(is_called)", "false"),
    ("code from outside is text", AUDIT, "|| routines[..first].iter().any(goes_in)", ""),
    ("bytes between instructions are dropped", ZAP, "w[0].insn.next == w[1].insn.pc", "true"),
    ("any encoding is the same", ZAP, "is_same &= new.next - at == size &&", "is_same |="),
    ("a branch goes the other way", ZAP, "if branch.when { '/' }", "if !branch.when { '/' }"),
    ("a print has no label", ZAP, "routines.contains(&to) || is_text", "routines.contains(&to)"),
]


def noticed(path: Path) -> str:
    """The tests that fail, or that there is nothing to run."""
    pipes = {"stdout": subprocess.PIPE, "stderr": subprocess.DEVNULL, "text": True}
    with subprocess.Popen(TESTS[path], start_new_session=True, **pipes) as run:
        try:
            output, ends = run.communicate(timeout=SECONDS)[0], []
        except subprocess.TimeoutExpired:
            # What the tests have started ends with them.
            os.killpg(run.pid, signal.SIGKILL)
            output, ends = run.communicate()[0], ["the time"]
    lines = (line.split() for line in output.splitlines() if line.startswith("test "))
    failed = [name for _, name, *rest in lines if rest == ["...", "FAILED"]] + ends
    return ", ".join(failed) or ("nothing" if run.returncode == 0 else "the compiler")


def main() -> int:
    """Try the changes that are asked for."""
    missed = 0
    wanted = [c for c in CHANGES if not sys.argv[1:] or {c[0], str(c[1])} & set(sys.argv[1:])]
    for number, (name, path, old, new) in enumerate(wanted, 1):
        text = path.read_text(encoding="utf-8")
        found = "not there"
        if text.count(old) == 1:
            try:
                path.write_text(text.replace(old, new), encoding="utf-8")
                found = noticed(path)
            finally:
                path.write_text(text, encoding="utf-8")
        missed += found in ("not there", "nothing", "the compiler")
        print(f"{number}/{len(wanted)} {name}: {found}", flush=True)
    return min(missed, 1)


if __name__ == "__main__":
    sys.exit(main())
