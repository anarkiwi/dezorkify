"""Score distinct symbols used by the decompiled kinds.zil fixture."""

from pathlib import Path
import sys
import xml.etree.ElementTree as ET


def forms(source):
    """Yield each list of ZIL ``source``, inner ones first: its atoms and lists, no strings."""
    code = " ".join(source.replace('\\"', "").split('"')[::2])
    for mark in "<>()":
        code = code.replace(mark, f" {mark} ")
    opened = [[]]
    for atom in code.split():
        if atom in "<(":
            opened.append([])
        elif atom not in ">)":
            opened[-1].append(atom)
        elif len(opened) > 1:
            form = opened.pop()
            opened[-1].append(form)
            yield form


def expected(debug):
    """ZAPF records direction properties but no separate exit records."""
    root = ET.parse(debug)

    def symbols(tag):
        return {node.findtext("identifier"): node.findtext("value") for node in root.findall(tag)}

    objects = symbols("object")
    properties = symbols("property")
    exits = set()
    fixture = Path(__file__).resolve().parents[1] / "tests/fixtures/kinds.zil"
    for form in forms(fixture.read_text(encoding="utf-8")):
        if form[:1] == ["ROOM"]:
            for field in form[2:]:
                if field[1:2] == ["TO"]:
                    properties.pop("P?" + field[0])
                    exits.add((objects[form[1]], field[0], objects[field[2]]))
    return {
        "object": set(objects.values()),
        "property": set(properties.values()),
        "flag": set(symbols("attribute").values()),
        "action": set(symbols("action").values()),
        "exit": exits,
    }


def _number(atom, prefix):
    """The digits after ``prefix`` in an atom such as ``O1-LOFT``, else None."""
    atom = atom.partition("-")[0] if isinstance(atom, str) else ""
    digits = atom.removeprefix(prefix)
    return digits if digits != atom and digits.isdecimal() else None


def _fields(body):
    """Yield the kind and identity of each field in an object's forms."""
    for field in filter(lambda item: isinstance(item, list), body):
        if number := _number(next(iter(field), None), "PROP"):
            yield "property", number
        yield from (("flag", number) for atom in field if (number := _number(atom, "FLAG")))
        if field[1:2] == ["TO"] and (number := _number(field[2], "O")):
            yield "exit", (field[0], number)


def recovered(source):
    """Count fields in objects, excluding unused property and flag reservations."""
    found = {kind: set() for kind in ("object", "property", "flag", "action", "exit")}
    for form in forms(source):
        if form[:1] in (["OBJECT"], ["ROOM"]) and (origin := _number(form[1], "O")):
            found["object"].add(origin)
            for kind, value in _fields(form[2:]):
                found[kind].add((origin, *value) if kind == "exit" else value)
        elif form[:1] == ["SYNTAX"] and form[-2] == [] and (action := _number(form[-1], "ACT")):
            found["action"].add(action)
    return found


def score(debug, source):
    """Report precision and recall for each kind and reject any differences."""
    actual = recovered(source)
    for kind, truth in expected(debug).items():
        found = actual[kind]
        hits = len(found & truth)
        assert truth, kind
        precision = hits / len(found) if found else 0
        print(f"{kind} ({hits}/{len(truth)}) {precision=} recall={hits / len(truth)}")
        assert found == truth, (kind, found - truth, truth - found)


if __name__ == "__main__":
    score(sys.argv[1], sys.stdin.read())
