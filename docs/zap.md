# ZAP

`dezorkify zap STORY` writes a story of version 3 as ZAP, the assembly of Infocom, for ZAPF, the assembler of [ZILF](https://github.com/taradinoc/zilf). Other versions are refused.

```
dezorkify zap story.z3 > story.zap
zapf -s "261227" -N story.zap story2.z3
```

The first line of the output is a comment with the options that `zapf` needs: the serial number, and the version of the creator or `-N` if there is none.

```rust
let found = dezorkify::disassemble(&story, &[], true);
let zap = dezorkify::zap(&story, &found, &dezorkify::ZapOptions::default())?;
print!("{}", zap.text);
```

## Output

| Part | Written as |
| --- | --- |
| Header | `.NEW`, `.TIME`, `RELEASEID` and the names that ZAPF makes the header from. A comment names each other byte that is not 0 |
| All below the first routine | `.FSTR` for the abbreviations, so that ZAPF uses them, `.GVAR` for the globals that code names, and bytes. It keeps its addresses |
| Routines | `.FUNCT Rhex` and instructions, with `Xhex` for the target of a branch. `hex` is the address in the story |
| Texts that have a label | `.GSTR Shex` |
| All else after the first routine | bytes |

The operands of direct calls and prints are labels. A routine is written as bytes if ZAP cannot say it: if there are bytes between its instructions, if it shares bytes with another one, if a branch leaves it, or if it uses a variable that it does not have. Its header and the labels in it stay, so that it can move too. The code at the initial PC is a routine if the byte before it is a header without locals.

Each byte is written once, in order. If anything would be left out, or a name of the header is inside something else, the command fails.

## An exact copy

ZAPF packs some texts and branches tighter than other compilers did, and has one encoding for each instruction. `--built=FILE` takes the story that it made of the first output, and writes the routines and texts that came back in another encoding as bytes:

```
dezorkify zap story.z3 > first.zap
zapf ... first.zap first.z3
dezorkify zap story.z3 --built=first.z3 > second.zap
zapf ... second.zap second.z3
```

`second.z3` is `story.z3` up to the length in its header, but for the bytes of the header that a comment names. The other options have to be the same both times. A text that is written as bytes has a fixed address, so this output is for a copy and not for changes.

## Code that can move

If the code or the texts change their size, each packed address of a routine or text has to be a label. In calls and prints with a constant that is known. For all else `--facts=FILE` takes the [file of facts](facts.md) of the story:

1. The address that a call or print gets from a variable is followed back through copies, arguments, results, globals, words of memory and properties, to words of the file: in data, initial values, and constants of instructions. The code gives the ways between instructions, and the facts give the routines that a call goes to, and the addresses that `loadw`, `loadb`, `storew`, `get_prop` and `put_prop` can have.
2. Such a word becomes a label if the facts allow its value at the call or print, and a routine or text starts there.
3. If one `loadw` or `get_prop` can also give a number after the first routine at which none starts, or a word of which something else reads a single byte, the facts do not tell apart what it reads. Then nothing that it reads becomes a label by this way.

A number that only equals the address of something is never made a label. The end of the output lists, in comments,

* the words that equal the packed address of a routine or text and are no labels, with the address of the word and that address. Many are plain numbers, or parts of two words;
* the calls and prints that get an address that is not followed to its end, with each source instruction and the reason tracing stopped there.

The command says on standard error how many there are. If there are none of the second kind, all calls and prints have labels. A comparison of an address with a number can still be in the first list.

`--move-code=N` puts N bytes before the first routine. A story that plays the same after that does not depend on where its code is, as far as it was played.

### Relocating indirect calls and prints

The static pass follows stores into fields with the same table base and word index. For a pointer advanced by a constant stride to a tested end, the stride and field offset select the initial words. A shuffled list has its own rule that checks the count, cursor, random index and containing table. The grammar and room exit readers can also identify action slots and fields of an exit of a specific size. Partial evidence adds labels while leaving unproven cases in the report.

Supply one or more input files to add evidence from play. Each replay starts with a fresh machine. For example,

```sh
dezorkify zap game.z3 --facts=game.json --inputs=commands.txt --inputs=movement.txt --seeds=1,2,3 --move-code=100 > moved.zap
```

The observer follows copies through arguments, locals, the stack, return values, globals, properties and word stores. It checks the original word against the address consumed by a call or print. Equal operands of an observed successful equality test can carry the same label. Arithmetic loses the origin and overlapping writes invalidate it. The observer omits words read as separate bytes. The per-input instruction budget defaults to one million and can be changed with `--budget`.

For relocation with facts or replay evidence, the code is the one region in which Infocom and ZILF pack it: the routines from the first to the last that the descent reached, with those that the two tables of action handlers name and those that lie against them or that a call in the region names. A sweep candidate in an adjacent data table stays in the table even when its PC occurs in the facts. Run the rebuilt story on the same inputs and compare its output. Replay evidence only covers executed paths and does not clear static diagnostics.

## Limits

* The facts say what can be. A word that they let come to a print and that starts a text becomes a label, even if no run prints it.
* Computed packed addresses and unknown table layouts can leave calls or prints unresolved.
* ZAPF numbers the abbreviations in the order of their places. Those that the story has in another order are bytes, and texts that use them are longer until `--built` writes them as bytes.
* A routine that only the sweep found, and that lies in a table of the Standard, is written as data.
* ZAPF has to encode the abbreviations as the story has them, because nothing below the first routine can move. `--built` refuses a story where it does not.
* Bytes after the length in the header are not written.

## Checks

| Check | Finds |
| --- | --- |
| `tests/zap.rs`: a game that ZILF compiles comes back as the same file, and programs of Inform 6 and random stories do so with `--built` | Wrong assembly |
| `tests/common/zap.rs`: each instruction of ZAPF's story against the original, and each byte, label and instruction of the output against its place in the story | Another meaning, and lost or doubled bytes |
| `tests/mlir.rs`: games whose code moved, with the facts of the plugin, play the same. Numbers that only look like addresses stay | Labels that are missing or wrong |
| `Z_STORIES=a.z3:b.z3` adds stories to `published_stories_come_back` | Forms that the fixtures lack |
| `tools/mutate.py`: mutations of the command | Tests that prove nothing |
