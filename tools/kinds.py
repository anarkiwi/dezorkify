"""Score distinct symbols used by the decompiled kinds.zil fixture."""

from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET


def expected(debug):
    """ZAPF records direction properties but no separate exit records."""
    root = ET.parse(debug)

    def symbols(tag):
        return {node.findtext("identifier"): node.findtext("value") for node in root.findall(tag)}

    objects = symbols("object")
    properties = symbols("property")
    exits = set()
    for line in (
        Path(__file__)
        .resolve()
        .parents[1]
        .joinpath("tests/fixtures/kinds.zil")
        .read_text(encoding="utf-8")
        .splitlines()
    ):
        if line.startswith("<ROOM "):
            origin = objects[line.split()[1]]
            for direction, target in re.findall(r"\((\w+) TO (\w+)\)", line):
                properties.pop("P?" + direction)
                exits.add((origin, direction, objects[target]))
    return {
        "object": set(objects.values()),
        "property": set(properties.values()),
        "flag": set(symbols("attribute").values()),
        "action": set(symbols("action").values()),
        "exit": exits,
    }


def recovered(source):
    """Count fields in objects, excluding unused property and flag reservations."""
    objects = re.findall(r"<(?:OBJECT|ROOM) O(\d+)\b([^>]*)>", source)
    fields = "\n".join(body for _, body in objects)
    return {
        "object": {number for number, _ in objects},
        "property": set(re.findall(r"\(PROP(\d+)\b", fields)),
        "flag": set(re.findall(r"\bFLAG(\d+)\b", fields)),
        "action": set(re.findall(r"<SYNTAX [^>\n]*?<> ACT(\d+)>", source)),
        "exit": {
            (origin, direction, target)
            for origin, body in objects
            for direction, target in re.findall(r"\((\w+) TO O(\d+)\b", body)
        },
    }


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
