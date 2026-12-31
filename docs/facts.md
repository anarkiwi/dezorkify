# Facts

A file of facts has what the [analysis](pcode.md#analysis) of p-code found of one story, and what each fact [needs](pcode.md#basis). The plugin writes it, and the library reads it without MLIR.

```
dezorkify pcode story.z5 > story.mlir
mlir-opt --load-dialect-plugin="$Z_PLUGIN" --load-pass-plugin="$Z_PLUGIN" -o /dev/null \
    '--pass-pipeline=builtin.module(func.func(mem2reg),z-analyze{globals=true basis=true facts=story.json})' story.mlir
dezorkify facts story.z5 story.json 4b8c
```

`facts=FILE` is an option of `z-analyze` beside [the others](pcode.md#analysis). `dezorkify facts STORY FILE [HEX ...] [--json]` prints the facts of the instructions at some addresses, or without any what all facts rest on.

```rust
let facts = dezorkify::Facts::read(&std::fs::read("story.json")?, &story)?;
for operation in facts.at(0x4b8c) {
    println!("{} {:?} {:?}", operation.name(), operation.operands(), operation.targets());
}
```

[Python](python.md#facts) has the same.

## Choices

* **The pass writes the file**, from the cached solver result, with the JSON writer of LLVM. A command that reads the text would have to follow how MLIR prints, and to read text of which nearly all is repeated.
* **JSON**, as what the other commands print. LLVM and `serde_json` have it, so neither side has a parser or a writer of its own. What makes it compact is that nothing is there twice: equal needs, values and facts have one entry in a table, and a global has an entry only where it changes.
* **The reader** takes memory in proportion to the file. It checks each number that names something before it is used.

## Keys

An operation is named by three things that do not depend on MLIR:

* its routine, by the address, or by none for the code that a story of all versions but 6 starts with. Two routines can share an instruction, and what is known of it can differ;
* the address of the instruction. What sets up the locals of a routine has the address of the routine, or 0 where that has none. A fault block for a jump outside the image has the attempted address and contains a single `z.stop` operation;
* its place among the operations of that instruction in that routine, in the order of the text that `lift` writes. Constants and slots do not count, as `mem2reg` removes slots, and passes add and merge constants.

`mem2reg` moves no other operation, so the places are those of `lift`. The name of the operation is there too.

## Format

This example is for a story with two routines. `columns` has 240 rows, of which it shows two.

```json
{
  "version": [1, 1],
  "dezorkify": "0.3.0",
  "story": {"sha256": "SHA256", "release": 1, "serial": "261227", "checksum": 4660},
  "options": {"assume": ["BOUNDS", "FOUND", "NEXT", "TABLES"], "open": [2100], "globals": true, "basis": true},
  "assumes": ["LEGAL", "BOUNDS", "TABLES", "NEXT"],
  "without": {"ALL": ["LEGAL"], "BOUNDS": ["LEGAL", "TABLES", "NEXT"], "NEXT": ["LEGAL", "BOUNDS", "TABLES"], "TABLES": ["LEGAL", "BOUNDS", "NEXT"]},
  "needs": [
    {"assumptions": [], "proven": true},
    {"assumptions": ["BOUNDS"], "proven": false},
    {"assumptions": [], "proven": false}
  ],
  "values": [
    {},
    {"numbers": [1, 5], "needs": 0},
    {"range": [0, 510, 2], "needs": 1},
    {"numbers": [1536, 65541]},
    {"numbers": [0], "needs": 2}
  ],
  "facts": [
    {"name": "cf.br"},
    {"name": "z.loadw", "in": [0, 1], "out": [2], "from": [3, 0], "assumes": ["BOUNDS"]},
    {"name": "z.dispatch", "in": [1], "targets": [2112], "needs": 1},
    {"name": "z.storew", "in": [4, 0, 1], "apart": [0, 3, 0], "assumes": ["BOUNDS", "NEXT"],
     "ends": [{"why": "next", "start": 1536, "end": 1600, "least": 1540, "most": 2048}]},
    {"name": "func.return", "never": true, "needs": 0}
  ],
  "routines": [
    {"code": [[2053, 1, 0], [2060, 2, 4]]},
    {"address": 2112, "code": [[2060, 2], [2112, 0], [2113, 3, 4]]}
  ],
  "globals": {
    "blocks": [0, 2, 4, 6],
    "columns": [[0, 1, 2, 4], [0, 0]]
  }
}
```

All addresses are in decimal, as in the other JSON. A number in a table counts from 0.

| Key | Has |
| --- | --- |
| `version` | the major and the minor version of the format |
| `dezorkify` | the version of dezorkify that lifted the story |
| `story` | the SHA-256 of the whole file, and the release, serial number and checksum of the header. A reader refuses the facts if its story has another SHA-256. The others are for people |
| `options` | what `z-analyze` was told: the assumptions that it was free to make, the `open` instructions, and whether it wrote `globals` and `basis` |
| `assumes` | `z.assumes` of the module: the assumptions that all facts together rest on. It is empty if nothing is known |
| `without` | `z.without`: for each assumption that a run left out, what that run assumed, and for `ALL` what the one with only `FOUND` did. Each is the finished run that [goes on](pcode.md#basis) without the assumption. The list is empty if nothing is known then. It is absent without `basis` |
| `needs` | the table of needs. `assumptions` are those that a fact does not survive without, if they are taken away from the finished run. `proven` says that it rests on nothing but these and `LEGAL`. If that is false, the fact can need one of several others too |
| `values` | the table of values. Each has `numbers` in order, or a `range` with the least, the greatest and the step, or neither if it can be anything. `needs` is a place in that table |
| `facts` | the table of facts of an operation |
| `routines` | the `address` of each routine, and in `code` a row for each instruction in order of address: the address, and then the place in `facts` for each of its operations |
| `globals` | the globals at the start of each block that a run can come to, if the option was given |

A fact has these keys. All but `name` can be absent, which says that there is no such fact.

| Key | Attribute | Has |
| --- | --- | --- |
| `name` | | the operation with its dialect |
| `in`, `out` | `z.in`, `z.out` | the value of each operand and result. They are absent if all can be anything |
| `never` | `z.never` | that no run comes to it. An operation after one of these in its block has this too, with the needs of the first |
| `targets` | `[...] complete` | the addresses of all routines that a dispatch goes to, in order. It is absent if they are not known |
| `needs` | `z.needs` | what `never` or `targets` needs |
| `assumes` | `z.assumes` | what was assumed of it |
| `from`, `apart` | `z.from`, `z.apart` | the addresses that each base comes from, as values without needs. 65536 plus a number is the data of all properties with that number |
| `ends` | `z.ends` | the tables that an access is assumed to stay in: `why` each ends, its `start` and its `end`, and the `least` and the `most` that the [end](pcode.md#bounds) can be. Since version 1.1 |
| `start_address` | `z.start_address` | Effective byte address of a load or store on its first visit during deterministic startup. Later visits may differ. Since version 1.5 |

A fact and what it needs are one value, so that no reader takes one without the other. Without `basis` no value has `needs`, and each fact rests on `assumes`. What can be anything needs nothing.

In `globals`, operations have numbers in the order of `routines`. `blocks` has those that start a block. A column is for one global, from variable 16, and has pairs of a place in `blocks` and a value, one after the other: the global has that value from this block on, up to the next pair. So in the example, the first global is 1 or 5 at the operations 0 and 2, and 0 at 4 and 6.

## Index constraints

For byte and word accesses, `Operation::table_indices(base)` projects the MLIR table ends onto half-open unsigned index intervals for a concrete base. Intersect them with the index operand and retain the operation's assumptions. `None` means there is no such constraint. An empty collection means there is no complete cell for that base. A word index and the same index plus 32768 address the same bytes. For example, a 100-byte table accessed from its start allows word indices in `0..50` and `32768..32818`. An index in `in` can depend on the same guard. To diagnose an overrun, check the effective address against `ends` first and repeat the analysis with `open=PC` at a failing instruction.

## Versions

A reader takes files with its own major version and any minor one.

* **A minor version only adds.** What was there before keeps its meaning, and holds for a reader that does not know of the rest. New attributes of an operation, forms of a value, and names of assumptions are such additions.
* **The major version changes** if a fact would be wrong for a reader that does not know the new part.
* **Nothing is dropped in silence.** `Facts::about.unknown` lists the keys that a reader does not know, and the command names them. `Operation::others` has those of an operation with their values. A value in a form that is not known can be anything.
* **Assumptions are names**, in every place, and have no bits in the file. One that a reader does not know is given to the program like others, so a program has to treat a name that it does not know as an assumption that does not hold.
* In a file that has not a newer minor version, a key that is not known is an error.

To add an attribute of an operation:

1. Write it in `Writer::fact` in [facts.cpp](../mlir/facts.cpp), which refuses attributes that it does not know, and raise `Minor`.
2. Read it as a field of `Fact` in [facts.rs](../src/facts.rs) with a method of `Operation`, and raise `VERSION`.
3. Read it from the text in `tests/common/facts.rs`, so that the two are compared.

An assumption that the analysis can go without comes from `Assumptions` in [basis.h](../mlir/basis.h), and needs a new minor version but no other change of the format.

## Checks

| Check | Finds |
| --- | --- |
| `tests/facts.rs`: the example above, its breakages, and a newer version of it | A reader that differs from this document |
| `tests/facts.rs`: changed bytes, numbers and ends of a file | Panics |
| `tests/mlir.rs`: the file against the text of the same run, for fixtures, random and published stories | A writer that differs from the attributes |
| `tests/mlir.rs`: the keys of all operations against those that the lift has without MLIR | Keys that are not unique, or that depend on a pass |
| `tests/mlir.rs`: stories played with the facts of the file, and needs against what still holds when the run goes on without an assumption | Facts that are not true of a story |
| `tools/mutate.py`: mutations of the writer and the reader | Tests that prove nothing |

## Size

With `globals` and `basis`, for three published stories:

| Story | Text | File | Writing | Reading, with the start of the command |
| --- | --- | --- | --- | --- |
| Zork II, release 48 | 18.2 MB | 0.29 MB | 0.06 s | 0.01 s |
| Shogun | 85.2 MB | 1.01 MB | 0.2 s | 0.02 s |
| Trinity | 98.3 MB | 1.11 MB | 0.2 s | 0.02 s |

## Initializer roles

Files with a first-visit address use format 1.5 and keep the same recovery fields. Otherwise, on ordinary p-code, [adaptive recovery](pcode.md#adaptive-recovery) writes format 1.2. [ZIL recovery](pcode.md#zil-recovery) uses a private format 1.4 file with additional control flow and direct call arities. Its `roles` array has one record per identified original word. A record comprises the byte `address`, unsigned `word`, `role` (routine, text, table or conflict), index `needs` and `sources`. Each source specifies an optional routine address, PC, operation ordinal and name. The ordinal starts at zero within that routine and PC. A role belongs to this location alone. A different location holding the same number can have a different role.

Each source may also carry a `span` and a `demand` mask. The span gives inclusive first and last possible word starts (`low` and `high`), the byte stride `step` (zero for a singleton) and `width` in bytes. The reader checks that the site address belongs to each supplied span. Demands on the read's SSA result use bits 1 for routine, 2 for text, 4 for table and 8 for numeric. Demands include uses through calls, returns and copies.

Each conflict records all applicable `reasons`. Older files may omit this array and the source details.

| Reason | Condition |
|---|---|
| `blocked` | An independently observable byte, write, alias or reserved word prevents relocation. |
| `numeric` | A numeric use reads at least one byte of this word. |
| `overlap` | Another address-bearing word starts one byte away. |
| `mixed_roles` | More than one address interpretation reaches this site. |
| `unknown_output` | The forward solver has no constraint on a read result. |
| `excluded_word` | The initializer value falls outside a solved read result. |

The basis for a relocation includes the assumptions of the entire solve because other accesses must also stay disjoint. A proven dispatch target alone does not justify replacing a word. Unbounded aliases, writes, mixed numeric uses and overlapping reads can prevent recovery. Where the analysis finds no role, the writer uses its local inference. `Facts::initializers()` yields each initializer and its resolved basis.

ZIL recovery generates its own facts for the story. The reader checks story identity, original words and operation references. The writer checks routine coverage and reachable source instructions, including shared tails. A relocation requires a known destination, a proven role under the standard LEGAL and FOUND conditions and no open instructions or unknown extensions. See `roles.sites` in the metrics for the original choice, candidate, provenance and status at each site.

In `metrics.json`, `roles.reason_counts` counts sites per reason. A single site may contribute to several reasons. Each entry in `roles.sites` records the printable `forms` at that location and the key `selected` by the writer. The available keys are `original`, `numeric`, `routine`, `text` and `table`. When two keys print the same text, the report prefers the more specific key over `original`. A site outside a supported initializer has no forms and a null selection. Availability only means the writer can construct that spelling. The proof requirements still apply to ordinary emission. A [roundtrip](roundtrip.md) experiment can select a different form by key for a specific story and address. Adjacent word overrides and unavailable forms are rejected.

Proven indirect dispatches also supply the maximum number of arguments observed at call sites for each possible target. The writer can extend the optional parameter list when callers supply more arguments than the original locals. It keeps the indirect call and its argument evaluations intact. Timed input callbacks supply no arguments. See `roles.arity` in the metrics report.

### Source demands

In the private ZIL lift an `arith.constant` can carry a `z.operand` index. The story location and operand index distinguish identical integers passed to different parameters. The `types` rows in format 1.4 contain a storage class, identifier, field and demand mask. A literal uses the instruction PC and operand index. A parameter uses the routine address and one-based parameter number. Field records use a table base and word index, with -1 for a variable index. Vector records distinguish word and byte elements.

The low bits 1, 2, 4, 8, 16, 32 and 64 denote routine, text, table, number, object, property and attribute demands respectively. Multiple demands on a value produce a conflict. The SSA worklist follows copies, joins, function arguments, returns and storage cells. Element demands propagate from a load to its base. A routine demand on a property vector can reach its property-number argument through calls. These source classifications are separate from the proof required for initializer relocation.

A `table-site` row identifies a table operand by PC and original operand index. The more specific `byte-read`, `word-read`, `word-write` and `capture-buffer` rows describe the access. A `printed-table` row marks a literal address of ZSCII bytes. A `comparison-table` row associates a comparison PC with the global holding the table passed to a word reader. The writer checks the table extent, cursor, packed strings and literal membership before assigning a text role.

A `scalar-initial` row records the use PC and global variable number. Only uses in selected code count. Direct scalar uses and object demands support a numeric initializer when there is no address demand. A `numeric-operand` row identifies a specific instruction PC and operand index. It preserves literals stored into arithmetic globals and the original sign of a fixed scan base compared with zero. A write to that global or an unresolved indirect variable write prevents folding the sign test.

The optional `callbacks` array groups direct call arguments by formal parameter. Each `sites` entry records the instruction PC, operand index and packed value. The `witnesses` list contains distinct nonzero routine constants passed to that parameter or to parameters receiving its unchanged SSA value. A nonroutine constant or incompatible role blocks inference. A scan key may carry a numeric demand because the scan compares raw words. The writer resolves a collision with a dictionary or table address only when another witness names a selected routine without a competing data symbol.

## Emission facts

Private format 1.4 adds routine-scoped `frame` rows. Each contains the instruction PC, live local mask, ordering constraint, unneeded stack result flag, stack operand count, equivalent operand mask, stack producer PCs, successor stack demand, explicit frame flag and distinct direct SSA user PCs for stack-producing sites. Producer order runs from the deepest linked value to the top. Bit zero of the equivalent operand mask selects the first operand. An empty list of producers leaves the physical stack intact.

`checked` bounds the optional slots needed by argument tests. `irreducible` selects loop routing. `load_bases` lists constant word-load bases. `string_bounds` records comparison PC and packed string and routine bases. `checked_loads` records comparison PC, readable limit and load width. Width zero identifies a checked PRINT_ADDR on the compared argument. Widths one and two identify byte and word loads. The writer validates the addresses against the story layout.

Each `selects` row lists the consumer, test, true producer and false producer PCs of a conditional value. The arms must be exclusive and supply a single block argument with one use in the join block. The writer accepts simple read-only arms and keeps other joins explicit.

The type spaces `byte-base`, `word-base` and `table-base` describe address arguments by routine and one-based argument index. Mixed widths establish only a base. `text-elements` identifies word arguments with a packed text demand and no competing address role. `induction-base` records the starting address of an advancing table pointer at a loop header. `computed-base` records constants in address additions. The spaces `dispatch-global` and `dispatch-table` associate an action table with the global receiving its index through a shared SSA value.

The source role analysis first solves SSA demands through copies, joins, parameters and returns. It groups global reads by the memory version and dominating read found by the equality analysis. It then adds storage-wide edges and resumes propagation. An object/property conflict on an equality operand can have a `comparison-context` row with its PC, operand index and role. A single local demand resolves the comparison. With no local demand, an ID above the version's property limit excludes that interpretation. The writer checks the object number against the story. The storage mask and initializer relocation evidence are unchanged.

When the dispatch index comes from the first formal argument, `dispatch-direct-slot` and `dispatch-indirect-slot` associate the dispatcher address with global destinations of the second and third arguments. The analysis also follows paired two-way joins where each argument can be replaced by a read of the same global, as in pronoun resolution. At more complex joins, both object arguments must share the same substitutions, including any table read, and the bindings must be saved and restored. When several globals receive the index, `dispatch-global` retains all of them. For `dispatch-routine`, the analysis prefers saved and restored bindings that dominate the table read. The writer requires a recognized action table, a unique action global and two distinct unambiguous object globals.

A `guarded-method` row records the classifier comparison PC, property selector and routine demand. A routine-class branch must guard the indirect call on every incoming path. The classifier and call must read the same base and index, with no intervening property write. The base can come from a property lookup in the dispatcher or a helper returning a property address. The analysis binds the helper's selector at that call site and follows forwarded arguments to literal selectors before adding comparison and shared storage edges. A `guarded-selector` row identifies a property whose value reaches that selector. The writer checks its single-word initializers for common property numbers and applies the same classifier checks.

A `dispatch-action-property` row associates a dispatcher address with a property number. The direct and indirect objects must supply callbacks through the same constant property. A separate global and its parent must also supply callbacks through that property. The analysis follows a callback through direct calls when the forwarded parameter reaches a dispatch target. Callbacks on the parent of a parser object are separate container callbacks. Each `dispatch-actor-slot` row associates the dispatcher address with a global whose value and parent both supply callbacks for that property. Multiple rows preserve ambiguity.

The `dispatch-actor`, `dispatch-room`, `dispatch-player` and `dispatch-property` rows give the action global and, respectively, an actor global, room global, object number and property number. Each candidate requires matching actor and parent callbacks in the dispatcher, a movement to the saved room, a room callback through that property and an assignment of the moving object to the actor. The writer uses these roles only when each has a single candidate.
