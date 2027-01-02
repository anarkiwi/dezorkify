"""The format that retrochipmap describes against what the decoder reads from stories."""

import struct

import pytest
from retrochipmap import ZKind
from retrochipmap import zmachine as z


def _encoding(data, pc):
    """The kind and the number of the opcode at an address (S 4.3)."""
    first = data[pc]
    if first == z.OPCODE_EXTENDED and z.version(data[0]).own_tables:
        return ZKind.EXT, data[pc + 1]
    if first < 0x80:
        return ZKind.TWO, first & 31
    if first < 0xB0:
        return ZKind.ONE, first & 15
    if first < 0xC0:
        return ZKind.ZERO, first & 15
    return (ZKind.VAR if first & 0x20 else ZKind.TWO), first & 31


@pytest.mark.parametrize("number", range(3, 9))
def test_instructions_are_those_of_the_table(story, play, number):
    data = story("play", number).read_bytes()
    code = [insn for routine in play(number).disasm()["routines"] for insn in routine["code"]]
    rows = [z.opcode(number, *_encoding(data, insn["pc"])) for insn in code]
    assert [row.name for row in rows] == [insn["op"] for insn in code]
    for bit, key in ((z.OP_STORE, "store"), (z.OP_BRANCH, "branch")):
        assert [bool(row.flags & bit) for row in rows] == [insn[key] is not None for insn in code]
    assert all(insn["text"] is not None for row, insn in zip(rows, code) if row.flags & z.OP_TEXT)
    ends = [bool(row.flags & z.OP_ENDS) for row in rows]
    falls = [insn["next"] in insn["successors"] for insn in code]
    assert all(e != f or row.name == "jump" for e, f, row in zip(ends, falls, rows))
    assert any(ends) and len({row.name for row in rows}) > 30


@pytest.mark.parametrize("number", range(3, 9))
def test_tables_have_the_shape_of_the_version(story, play, number):
    data, form, program = story("play", number).read_bytes(), z.version(number), play(number)
    info = program.info()

    def word(at):
        return struct.unpack_from(">H", data, at)[0]

    assert info["length"] == word(z.HEADER_LENGTH) * form.length_scale
    assert info["checksum"]["header"] == word(z.HEADER_CHECKSUM)
    first = word(z.HEADER_OBJECTS) + form.defaults_bytes
    link = {1: "B", 2: "H"}[form.link_bytes]
    for item in info["objects"]:
        at = first + (item["id"] - 1) * form.entry_bytes
        flags = int.from_bytes(data[at : at + form.attribute_bytes], "big")
        held = [n for n in range(form.attributes) if flags >> (form.attributes - 1 - n) & 1]
        links = struct.unpack_from(f">3{link}", data, at + form.attribute_bytes)
        assert (held, links) == (
            item["attributes"],
            (item["parent"], item["sibling"], item["child"]),
        )
        assert all(1 <= p["id"] <= form.properties for p in item["properties"])
    assert len(info["objects"]) > 3
    start = word(z.HEADER_DICTIONARY)
    start += 1 + data[start]
    words = info["dictionary"]
    assert [w["address"] for w in words] == [start + 3 + n * data[start] for n in range(len(words))]
    assert {len(w["data"]) for w in words} == {data[start] - form.word_bytes}
    offset = word(z.HEADER_ROUTINES_OFFSET)
    for routine in program.disasm()["routines"]:
        packed = (routine["address"] - 8 * offset * form.packed_offsets) // form.packed_scale
        assert form.address(packed, offset) == routine["address"]
    main = word(z.HEADER_INITIAL_PC)
    assert info["initial_pc"] == (form.address(main, offset) + 1 if form.packed_main else main)


@pytest.mark.parametrize("number", range(3, 9))
def test_words_are_the_text_as_the_file_has_it(story, play, number):
    data, program = story("play", number).read_bytes(), play(number)
    code = [insn for routine in program.disasm()["routines"] for insn in routine["code"]]
    inline = [insn for insn in code if insn["op"] in ("print", "print_ret")]
    for insn in inline:
        held = struct.pack(f">{len(insn['words'])}H", *insn["words"])
        assert data[insn["next"] - len(held) : insn["next"]] == held
        assert insn["words"][-1] & z.TEXT_END and not any(
            w & z.TEXT_END for w in insn["words"][:-1]
        )
        assert program.words(insn["next"] - len(held)) == insn["words"]
    assert len(inline) > 3
    assert all((insn["text"] is None) == (insn["words"] is None) for insn in code)
    assert len(program.info()["abbreviations"]) == z.version(number).abbreviations
    with pytest.raises(ValueError, match="the story ends here"):
        program.words(len(data))
