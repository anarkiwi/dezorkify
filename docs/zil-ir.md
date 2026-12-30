# ZIL recovery data

Use the [ZIL plugin setup](zil.md#mlir-setup) and request a JSON sidecar with the source.

```sh
dezorkify zil story.z3 --ir recovery.json > recovered.zil
```

The Rust entry point returns the same text, typed data and routine metrics in one pass.

```rust
let result = dezorkify::recover_zil(&story, dezorkify::zil_ir::Options::default())?;
for routine in &result.ir.routines {
    for form in &routine.forms {
        println!("{:?} {}", form.origins, &result.text[form.span.clone()]);
    }
}
```

The existing `zil` API and stdout format are unchanged. The sidecar contains story data including dictionary words and object descriptions. Keep it with the private input and recovered source.

## Coordinates and identity

* Check `schema` as [major, minor]. Version 1.1 adds optional operand paths. Minor releases permit additional fields. Check the major before interpreting fields.
* Match `story.sha256` against the original file and `zil_sha256` against stdout before slicing. Both are lowercase hexadecimal. The header's release, serial and checksum are in `story`, the VM version in `version`. `producer` is the crate version. `revision` hashes the Rust and dialect sources and build inputs, so it works in builds without Git metadata. Record `options` alongside both digests.
* Offsets, PCs and addresses are byte offsets in the input. Ranges are half-open with fields `start` and `end`. A `span` indexes UTF-8 bytes of the emitted file. A routine ID is its original header address or its entry PC for headerless code. Join instructions on routine ID and PC because routines can share tails.
* Use object, property and attribute numbers, dictionary addresses, global slots and original actions as keys within a story. Names can change or repeat. Global slot N corresponds to variable N + 16. Variable 0 denotes the stack and variables 1 through 15 are locals. A global without a declaration has a null span.
* Object fields link raw properties by property ID and payload offset. A two-byte field can have a `candidate_routine` when its packed value points to recovered code. Check how the program reads that field before treating it as a handler.
* Routine `forms` cover emitted statements, tests and control fragments. A folded expression can have several instruction ranges. Structural fragments without an instruction are marked synthetic. The top-level `synthetic` array covers generated entry wrappers and initialization. Some instructions only affect control flow and have no separate form.

## From an exit to candidate commands

1. Match a word in `exits.directions` to its number and look up the room and direction in `exits.exits`. These are [idiom interpretations](idioms.md). Retain the reader and raw record when the interpretation is uncertain.
2. For an attribute guard, find `attribute` effects on that bit. A write to variable 1 as the object operand uses the first local. Follow callers whose `call.targets` include this routine and inspect `call.arguments[0]`, checking intervening assignments. Match caller IDs to object field candidates.
3. Join a dispatch stage's property and receiver to that field. Each candidate lists raw global variables for action, direct object, indirect object, actor and room independently. Empty lists indicate missing evidence. The underlying `dispatch-*` role facts remain in `evidence`, even for ambiguous assignments. The actor list includes dispatcher-specific `dispatch-actor-slot` candidates and paired property reads on a global and its parent. Check the global name for the writer’s selected `WINNER` binding. The sidecar can select `dispatch.perform` independently of emitted routine names. When the same index also feeds a history global, selection requires a single candidate, distinct unambiguous action and object slots and direct calls through both object handlers and both syntax tables. The room phase can use the actor’s parent without identifying a room global.
4. Start with the dispatcher's `entry`, then follow each stage's `continuation`. Both list possible next call PCs and exit PCs before another call. Use the instructions for branch conditions, loops and return values. Stages are stored in PC order. A source gives a candidate phase, the PC reading the target and an optional one-based argument if a helper receives the target. An empty source list preserves an unclassified call.
5. Match action tests to `syntax.alternatives[].action`. Each row retains its verb, aliases, position within the original list, object constraints, prepositions, handler and preaction. `relocated_action` belongs to the generated build. New-parser rows can share a table declaration span. Missing syntax is null.
6. Replay candidates on the original VM and verify the state transition. An earlier handler can consume a command without making the expected write.

## Instruction semantics

Evaluate `operands` once in order. Calls and effects refer to those operands. `origins` contains reaching candidates per operand, with an empty list for unknown values. A variable destination of a store is a variable number, possibly computed. A result effect records the raw store variable. Table accesses use byte widths and element indices. Null values on table and property effects indicate reads.

A branch takes `to` when its predicate equals `when` and falls through to `next` otherwise. An immediate return appears in the branch target. `successors` lists instruction PCs. `join` lists incoming PCs at merges. Each guard gives a necessary predicate result on entry paths, including the polarity of fallthrough. These conditions alone do not guarantee reachability.

Null call targets indicate unresolved calls. An empty target list means no call. Callback targets are marked separately. Calls and interpreter operations can invalidate reaching values. Preserve `may_clobber` when reasoning across them. Optional operation ordinals link to [facts](facts.md) at the same routine and PC. Empty effect, join, guard and return-origin lists are omitted in JSON.

## Correlated operands

For instructions with `origin_paths`, read each row as a unit. The pair `(incoming, join)` identifies the edge into the merge within the routine. Each row's `origins` has one producer or null for each encoded operand, in evaluation order. A variable refers to the value available at the split, which may follow an earlier call. Null means the analysis cannot identify a producer on that arm. Keep nulls unknown, including when the flat `origins` field has candidates.

For example, these two rows describe two possible object and destination pairs for a move. Pairing object 2 with variable 16 would combine different paths.

```json
[
  {"join":83,"incoming":74,"guards":[{"pc":64,"when":true}],"origins":[{"constant":2},{"constant":9}]},
  {"join":83,"incoming":80,"guards":[{"pc":64,"when":false}],"origins":[{"constant":4},{"variable":16}]}
]
```

Combine the instruction's guards with the selected row's guards. The latter include the necessary predicates for reaching its predecessor and any predicate on the incoming edge. Jumps can separate the defining instructions from this edge.

The analysis follows arms with unique predecessors from the merge's immediate dominator and carries the rows along a single continuation, including unconditional jumps. It omits rows at loop headers, for arms with internal merges and where all rows agree. Stack words that predate the split are unknown. Calls can invalidate globals, and writes through unknown variable numbers can also invalidate locals and stack words. If the field is absent, the flat candidate sets alone cannot establish which combinations are possible.
