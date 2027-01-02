# Story decoder

Specification of the parser, decoder and disassembler for Z-machine story files of versions 1 to 8. The reference is the [Z-Machine Standards Document 1.1](https://inform-fiction.org/zmachine/standards/z1point1/index.html), cited below as S.

## Provenance

The code is written from the Standard, story bytes and this document. Do not read or copy another interpreter, disassembler or analyzer, including the sibling project invisisolver and the sources of `txd` and Frotz. Running `txd`, `infodump`, `dfrotz`, Inform 6, ZILF and ZAPF as black boxes is allowed, and so is reading their manuals, but not the library, the samples or the source of ZILF. Libraries from crates.io are allowed when they do not implement the Z-machine.

## Scope

In scope: header, memory map, text, dictionary, objects, instructions, recursive descent, cross-references and the commands `info` and `disasm`. Out of scope: execution, grammar tables, HTML and anything specific to one game.

## Library

The crate `dezorkify` is a library with a thin command line. The decoder is the base of a later virtual machine, so `decode` is a pure function of the memory, a `Copy` layout and an address. It does not allocate.

```rust
pub struct Story;                       // owns the bytes
impl Story {
    pub fn new(bytes: Vec<u8>) -> Result<Story, Error>;
    pub fn bytes(&self) -> &[u8];
    pub fn layout(&self) -> &Layout;
    pub fn decode(&self, pc: u32) -> Result<Insn, Error>;
    pub fn text(&self, address: u32) -> Result<(String, u32), Error>; // the text and the address after it
    pub fn words(&self, address: u32) -> Result<Vec<u16>, Error>;     // the same text as the file has it
    pub fn abbreviations(&self) -> Vec<Result<String, Error>>;        // one for each entry of the table
    pub fn objects(&self) -> Result<Vec<Object>, Error>;
    pub fn dictionary(&self) -> Result<Vec<Word>, Error>;
}
pub fn decode(memory: &[u8], layout: &Layout, pc: u32) -> Result<Insn, Error>;
pub fn disassemble(story: &Story, routines: &[u32], sweep: bool) -> Disassembly; // what `disasm` prints; serializes to its JSON
pub fn audit(story: &Story) -> Audit; // what `audit` prints; serializes to its JSON

#[derive(Clone, Copy)] pub struct Layout {
    pub version: u8,
    pub length: u32,        // the header's length in bytes, or the file size when it is 0
    pub initial_pc: u32,    // the first instruction
    pub high: u32, pub static_base: u32,
    pub dictionary: u32, pub objects: u32, pub globals: u32, pub abbreviations: u32,
    pub alphabet: u32, pub unicode: u32,  // 0 when absent
    /* private: what the packed address methods need */
}
impl Layout {
    pub fn routine(&self, packed: u16) -> u32;   // S 1.2.3
    pub fn string(&self, packed: u16) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Insn {
    pub pc: u32, pub next: u32,
    pub op: Op,
    pub store: Option<u8>,
    pub branch: Option<Branch>,
    pub text: Option<u32>,  // address of inline text
    /* operands, at most 8, stored inline */
}
impl Insn { pub fn operands(&self) -> &[Operand]; }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Operand { Large(u16), Small(u8), Variable(u8) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Branch { pub when: bool, pub to: Target }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Target { Return(bool), Address(u32) }
impl Op { pub fn name(self) -> &'static str; }

pub struct Object { pub id: u16, pub name: String, pub parent: u16, pub sibling: u16, pub child: u16,
    pub attributes: Vec<u8>, pub properties: Vec<Property> }
pub struct Property { pub id: u8, pub address: u32, pub data: Vec<u8> }
pub struct Word { pub address: u32, pub text: String, pub data: Vec<u8> }
pub struct Error { pub address: u32, pub kind: ErrorKind }   // std::error::Error; Display names the address in hexadecimal
```

`Op` is a `#[repr(u8)]` enum with one variant for each operation. An operation whose store, branch or meaning changes with the version may be one variant or several, but `name` gives the name below.

## Rules

1. One table holds the opcodes: the versions that have each, its name, and whether it stores, branches or has inline text. It is `zmachine::OPCODES` of [retrochipmap](https://github.com/anarkiwi/retrochipmap), which also has the header's addresses, the sizes of object entries and dictionary words, the alphabets and the default Unicode table. Nothing else in the crate tests for an opcode's version. The version tests for addresses, object entries and text live in `Layout` or beside the table that they read.
2. Names are those of the Inform column in S 14, for the version of the story: `call` to version 3 and `call_vs` from 4, `sread` to version 4 and `aread` from 5, `not` for both encodings, `pop` to version 4 and `catch` from 5.
3. An opcode that the version does not have is an error. S 14.2.1 lets an interpreter ignore extended opcodes from 29. The decoder accepts 29 in version 6 only and rejects the other undefined ones. In version 4 it recognizes the operandless EXT 21 emitted by Infocom’s `CLEAN-STACK?` as `pop`.
4. Operand types follow S 4.4. An omitted type ends the list. A given operand after an omitted one is an error. `call_vs2` and `call_vn2` have two bytes of types.
5. Branches follow S 4.7. Offsets 0 and 1 return. `decode` accepts a target outside the story when it fits a `u32`, and descent lists it in `errors`.
6. Text follows S 3 with the alphabets, shifts, locks and abbreviations of the version, alphabet tables from version 5, ten-bit ZSCII and the Unicode table. S 3.3.1 forbids an abbreviation inside an abbreviation, published stories have them, and they are read as any other: an abbreviation starts in the first alphabet without a lock, and the text around it goes on as it was. Only an abbreviation that contains itself is an error, and so is a text that expands more abbreviations than a story of its length can name. The words of a text are always there as the file has them, whether or not they can be read. A field of the header that S 11.1 gives to a later version is not read: versions 1 and 2 have no length and no checksum, and version 1 no abbreviations. Text that ends inside a multi-character construction is legal and the construction is dropped. ZSCII 13 is `\n`. Version 3 and 4 text also preserves embedded ZSCII 9 as `\t` for compatibility with Infocom stories.
7. The number of objects is not stored. Entries end where the lowest property table begins. An object table without entries is legal.
8. Property sizes follow S 12.4. In versions 4 and later a second size byte of 0 means 64.
9. The dictionary may be unsorted with a negative count, S 13. Its words have a fixed size and need no end bit.
10. No input panics, overflows, loops without end or allocates in proportion to a number that the file only claims. Every read is checked, and an error carries the address that failed.
11. A file shorter than its header says is an error in `Story::new`. Padding after the stated length is legal and is not code. Versions 1, 2 and above 8 are errors.

## Descent

Roots are the initial PC, the routine header of version 6's main routine, and routines that `--routine` names. From each instruction follow the next one unless it ends the path, the branch target, the target of a `jump` with a constant operand, and the routine in a call with a constant operand that is not 0. Operands that hold a routine besides those of calls are followed too: the fourth of `aread` and of `sread` in version 4, the third of `read_char`, the fourth of `sound_effect`.

`rtrue`, `rfalse`, `ret`, `ret_popped`, `print_ret`, `quit`, `restart` and `throw` end a path, as does `jump`.

Calls through variables and jumps through variables are listed as `unresolved` and never guessed.

In versions other than 6 the code at the initial PC needs no header (S 5.5), and its `address` is `null`. If the byte before it is the header of a routine without locals, and a call, a word of data or another constant in reached code has the packed address of that, the code is this routine.

A sweep then looks for routines in the bytes from the lowest of the high memory mark and the first decoded routine to the end of the file that no decoded instruction covers. A candidate starts at an address that a packed address can name, with at most 15 locals. All paths from it decode, stay in the gap, do not overlap themselves in the middle of an instruction and end properly. The sweep takes the lowest candidate, goes on after its last instruction, and follows its calls. Candidates found by following calls also reserve the bytes between their instructions so that a header in unreachable code cannot split the routine. A routine carries its `basis`: `decoded` when it was reached from a root, `candidate` when only the sweep found it or a candidate calls it. A candidate can be data. `--no-sweep` leaves the sweep out.

Text and code cannot share bytes. A string that code prints by a constant address is text from that address to its end, and the sweep finds no routine there. Where two claims meet, the one with the stronger ground stays: code and constants reached from a root, then those of routines that a constant in reached code or a word of data names, then those of other candidates. With the same ground, a constant call to a routine that decodes completely comes first, then a constant print, then a word of data or another constant in code. Only calls and prints say what is at an address, and the others can be plain numbers. A wrong print shows junk and the story goes on, while a wrong call would run text. The bytes can be both: the routine is listed and the print is a conflict. Routines that print their own bytes or each other's, with nothing to decide between them, all stay out of the listing and are a conflict. Code that is reached from a root is always listed. A constant print claims nothing if its address is in dynamic memory, which the story can fill first, or if no text can be decoded there. A routine that a named routine names is named too. This repeats until nothing changes.

Nearly any bytes are a text, and many are a short routine. So where a gap between two texts of the [audit](#audit) has a routine, the reading that accounts for all of its bytes stays. The gap is text if a chain of texts with only defined characters goes from its start to its end, if the routines and the padding there leave bytes over, if no used code outside of it calls one of them, and if no code from before it goes into it. A word that has the packed address does not count, as in most versions it names a string as well as a routine. Routines that fill a gap stay.

A routine is named when a word of data, reached code or another named routine has its packed address, as a call or as another constant. Words of data are those of global variables, properties, the data of dictionary words and what no table of the Standard holds below the first routine and high memory. They can start at any byte.

An instruction that fails to decode on a path from a root ends that path and is listed in `errors`.

## Audit

`dezorkify audit STORY [--json]` and `audit` in the library account for every byte of the file from the header to its stated length. Each byte has one kind: header, a table that the Standard defines, other data, routine, text, padding, or unexplained. Padding is zeros or less than one packed unit before the next thing.

| Finding | Meaning |
| --- | --- |
| Conflict | Two claims for the same bytes, a constant call to what is not a routine, a constant print of what is not text, or a jump into the middle of an instruction. The disassembly or the story is wrong there |
| Stranded routine | Nothing that is used names it: neither code from the roots, nor data, nor a routine that is used. It can be unused code, a routine that is called by a computed address, or data |
| Stranded text | As above, for a string between other strings |
| Unexplained | Bytes that are none of these |

Each finding has its address, its length and, for a conflict, the instructions that make the claims. A word that equals a packed address can be a plain number, so the audit gives the number of names of each kind and not a verdict. A conflict that rests on code reached from a root is an error, and the command ends with exit code 1 when there are any. Other conflicts and findings are hints, as the code that makes the claim may be none. The text output starts their lines with `hint` in place of `conflict`.

Bytes that no print claims are text when a run of valid texts one after another holds them, between two texts that something used names. The length of a routine is the number of bytes in its header and its instructions. A call or print that leads to nothing has length 0.

## Commands

`dezorkify info STORY [--json]` prints the header, memory map, objects, dictionary and abbreviations.

`dezorkify disasm STORY [--json | --dot] [--routine=HEX ...] [--no-sweep]` prints a listing. Text output starts each routine with a header line and shows addresses in hexadecimal. DOT has a node for each basic block and edges for control flow, and dashed edges for calls. Progress goes to standard error through `indicatif`, only when that is a terminal. A closed pipe ends the program quietly.

An error is one line on standard error with exit status 1. Standard output is empty when the story cannot be opened.

### JSON of `disasm`

All addresses are decimal byte addresses.

```json
{
  "schema": 2, "version": 5, "sha256": "...", "initial_pc": 1557,
  "routines": [{
    "address": 1564, "entry": 1565, "locals": [0, 0], "basis": "decoded",
    "code": [{
      "pc": 1565, "next": 1569, "op": "add",
      "operands": [{"variable": 1}, {"small": 2}, {"large": 300}],
      "store": 0,
      "branch": {"when": true, "to": 1600},
      "text": null, "words": null, "call": null, "successors": [1569]
    }]
  }],
  "unresolved": [{"pc": 1600, "op": "call_vs"}],
  "errors": [{"pc": 1700, "error": "..."}],
  "xrefs": {
    "routines": {"1564": [1557]}, "strings": {"4200": [1580]},
    "globals": {"16": {"read": [1570], "write": [1575]}}
  }
}
```

`address` is the routine header, or null for the code at the initial PC when that has none. `locals` has the initial values, all 0 from version 5. `branch.to` is an address, `"rtrue"` or `"rfalse"`. `text` is the inline text, or the string that `print_paddr` or `print_addr` names with a constant, and `words` has the 16-bit words of that text as the file encodes them, to the one with the end bit. A text that cannot be read has `words` and a null `text`, and its error is in `errors` if the instruction is reached. `call` is the address of a routine called by a constant. `routines` is in order of address and `code` in order of `pc`. Keys of `globals` are variable numbers from 16. An operand that names a variable by its number in a constant counts as a use of that variable: read for `load`, write for `store` and `pull` before version 6, both for `inc`, `dec`, `inc_chk` and `dec_chk`.

### JSON of `audit`

```json
{
  "schema": 2, "version": 5, "sha256": "...", "length": 5120,
  "bytes": {"header": 64, "table": 900, "data": 300, "routine": 2000, "text": 1800, "padding": 56, "unexplained": 0},
  "spans": [{"address": 0, "length": 64, "kind": "header"}],
  "conflicts": [{
    "address": 1564, "length": 40, "names": {"calls": 0, "prints": 1, "constants": 0, "data": 2},
    "conflict": "overlap", "ground": "named", "claims": [1580]
  }],
  "stranded_routines": [{"address": 1700, "length": 9, "names": {"calls": 0, "prints": 0, "constants": 0, "data": 0}}],
  "stranded_texts": [], "unexplained": []
}
```

`spans` covers all bytes in order. `conflict` is `overlap`, `call`, `print` or `jump`. `claims` has the addresses of the instructions, and `ground` is the strongest of theirs: `reached`, `named` or `stranded`. `names` counts the instructions that call and print the address, the other constants in code and the words of data that equal its packed address.

### JSON of `info`

```json
{
  "schema": 2, "version": 5, "release": 1, "serial": "261226", "length": 5120,
  "checksum": {"header": 1, "computed": 1},
  "initial_pc": 1557,
  "map": {"high": 0, "static": 0, "dictionary": 0, "objects": 0, "globals": 0, "abbreviations": 0},
  "objects": [{"id": 1, "name": "", "parent": 0, "sibling": 0, "child": 0, "attributes": [7],
               "properties": [{"id": 5, "address": 600, "data": [0, 9]}]}],
  "dictionary": [{"address": 1500, "text": "lamp", "data": [128, 0, 0]}],
  "abbreviations": ["..."]
}
```

A part that cannot be read is null and its error is in `errors`, and the other parts are still shown. `abbreviations` has an item for each entry of the table, which is null for an entry that cannot be read, with an error for each. A story without a table has an empty list. The checksum covers the bytes from 64 to the length.

## Checks

| Check | Source of truth |
| --- | --- |
| `tests/decode.rs` | Instructions encoded by hand, every opcode of retrochipmap's table of S 14, and text of every version |
| `tests/early.rs` | Stories of versions 1 and 2 written by hand, as Inform 6 compiles neither: text, and a line divided into words of a dictionary that S 3.7.1 encodes |
| `tests/fixtures.rs` | A program that Inform 6 compiles for every version, against `txd`, and version 7 against version 8 because `txd` cannot open version 7 |
| `tests/stories.rs` | Stories that `tests/stories.toml` pins and pyfixturecache keeps, against `txd`, and the routines that a run calls against the listing. Run `fixturecache fetch tests/stories.toml` first. No story file is committed |
| `tests/audit.rs` | Programs that Inform 6 compiles, clean and with one planted conflict of each type |
| `tests/damage.rs` | Property tests on damaged stories |

`txd` also lists code that no path leads to, such as what follows `quit`, which `disasm` leaves out. It calls `aread` and `sread` both `read`, and lists a routine as data when it has an opcode of Standard 1.0 or later.

`python tools/compare_reports.py OLD NEW DIRECTORY...` runs `info`, `disasm` and `audit` of two binaries on every story under the directories and lists where their JSON differs, without the keys that `--ignore` names. `python tools/compare_bench.py OLD NEW STORY -- OPTIONS` runs `bench` of both in turn and gives the median rates and their ratio.
