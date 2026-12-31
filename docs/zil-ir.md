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

* Check `schema` as [major, minor]. Version 1.1 adds optional operand paths. Version 1.2 adds the optional `effect_paths` graph. Version 1.3 adds optional story-managed queues to that graph. Version 1.4 adds optional routine guard expressions and object traversals. Version 1.5 adds transition dependencies, outcomes and numeric evidence. Version 1.6 adds initial property defaults and static counted table candidates. Version 1.7 adds optional V3 initial memory. Version 1.8 adds table write equations and their conditional domains. Minor releases permit additional fields. Check the major before interpreting fields.
* Match `story.sha256` against the original file and `zil_sha256` against stdout before slicing. Both are lowercase hexadecimal. The header's release, serial and checksum are in `story`, the VM version in `version`. `producer` is the crate version. `revision` hashes the Rust and dialect sources and build inputs, so it works in builds without Git metadata. Record `options` alongside both digests.
* Offsets, PCs and addresses are byte offsets in the input. Ranges are half-open with fields `start` and `end`. A `span` indexes UTF-8 bytes of the emitted file. A routine ID is its original header address or its entry PC for headerless code. Join instructions on routine ID and PC because routines can share tails.
* Use object, property and attribute numbers, dictionary addresses, global slots and original actions as keys within a story. Names can change or repeat. Global slot N corresponds to variable N + 16. Variable 0 denotes the stack and variables 1 through 15 are locals. A global without a declaration has a null span.
* Object fields link raw properties by property ID and payload offset. A two-byte field can have a `candidate_routine` when its packed value points to recovered code. Check how the program reads that field before treating it as a handler.
* Routine `forms` cover emitted statements, tests and control fragments. A folded expression can have several instruction ranges. Structural fragments without an instruction are marked synthetic. The top-level `synthetic` array covers generated entry wrappers and initialization. Some instructions only affect control flow and have no separate form.

## Initial data

* `properties[].default` is the original unsigned word at `offset`. Use it for an absent property when resolving `get_prop`. An explicit zero on an object takes precedence. Attributes have no default word.
* `globals[].counted_words` is present when `initial` points to a recovered read-only table and the leading unsigned word fits as a count within that table. Element zero in the array is the VM word at `initial + 2`. The count itself equals the array length. An empty array encodes a zero count. Absence leaves the interpretation unresolved.
* The payload cannot cross the next recovered table, code boundary, story end or 16-bit address limit. Check the reader's use of the count and index before assigning meaning to the words. A global can later be reassigned to a different base.

### Optional V3 memory image

Use `dezorkify zil story.z3 --ir recovery.json --initial-memory` or set `zil_ir::Options::initial_memory` to request the V3 byte image. Keep this sidecar private. **It may contain the entire story.** Recovery omits the image by default and rejects requests for other VM versions.

`initial_memory.bytes` is the unsigned byte array from address zero to the smaller of the declared story length and 65,536, excluding the upper bound. If the length word is zero, the file size supplies the length. Use original byte addresses for `loadb` and `loadw`. Words are big-endian. A missing byte outside the image is unknown.

`initial_pc`, `globals`, `objects`, `static_base` and `high` within `initial_memory` give the first instruction, global word table, object property defaults, start of read-only memory and high memory mark. Readable static tables can lie above the high memory mark. These bytes precede interpreter header updates and story initialization. Apply subsequent writes to a shared dynamic memory model to account for aliased reads.

## Transition evidence for graph search

Version 1.5 adds three indexes over the original story. [Command outcomes and clocks](zil-outcomes.md) connect syntax rows to dispatch, control flow, input, stop and queue events. [Numeric and traversal evidence](zil-totals.md) connects comparisons to counter updates, contributors, helpers and traversals. `dependencies` describes the state accessed by those paths. **An absent summary or an unrecognized path leaves the effect unknown.** These are static facts for normal execution of the decoded instructions with a valid story layout. Preserve the live VM state for unsupported behavior, faults, external events and self-modifying code.

### From a root to a summary

For a command root, interpreter callback or schedule registration, let `c` be its `context`. Look up `dependencies.summaries[dependencies.contexts[c]]`. A null registration context is unresolved. The summary covers entry to that handler. It is conditional on the handler running. The entire command also depends on the parser, earlier stages, continuations, time advancement and any callbacks. Include those phases even if no default handler ran.

Each `dependencies.routines` row provides the same `summary` index, candidate `callees` by routine ID and direct `accesses` by instruction PC. Empty read and write lists are omitted. Join a call PC to `effect_paths.contexts[c].sites` for argument bindings, conditional property-call receivers, nested dispatch and unresolved edges. The fixed point merges all argument bindings of each routine and includes recursive calls, candidate property targets, dispatcher roots and registered scanner callbacks. Different contexts may deliberately share a conservative summary. Use the instruction's guards and incoming operand rows when refining one site. A site's guards are necessary only for paths to that site.

* `may_read` and `may_write` are conservative unions of region indices. Include aliases. Both arms of a branch can contribute. The union can contain infeasible paths.
* `unknown` means the summary reaches a wildcard effect. In particular a dynamic call keeps an unknown region even when some targets are identified. Never infer independence across it.
* `definite_writes` is a proven subset of global words written on every modeled path. The analysis intersects successors, uses an empty guarantee at a possible exit and takes the least fixed point through loops. It can inherit a direct callee's guarantees and stops short of assuming a call returns.
* `overwritten_before_read` is the subset proved overwritten before use. This proof accounts for operand reads preceding stores, read-modify-write operations, indirect reads and overlapping raw loads. `read_before_write` conservatively keeps all may-reads except those proven kills. Preserve unmodeled memory, frames and external dependencies. The solver still has to check which state is observable at its goal and where execution can resume.

### Regions, aliases and writer evidence

A region ID indexes `dependencies.regions`. Byte intervals are half-open original VM addresses. `overlaps` identifies other known intersecting intervals, including word and byte table aliases. A missing range gives no disjointness guarantee. Account for the following additional aliases.

| Region | Interpretation |
|---|---|
| `global` | Raw VM variable and its two bytes |
| `attribute`, `property` | Original object and bit or property number. Null components match any value. A property's bytes describe the initial field when present. Include default-property and metadata dependencies if raw memory can change. |
| `link` | Parent, sibling or child. A move affects the moved object's parent, child lists and sibling chains. A null object includes all possible owners and predecessors. |
| `table` | Byte address and width. A dynamic address or wrapping interval can intersect any story memory. |
| `memory` | Arbitrary story memory, including indirect global access and input buffers |
| `rng`, `clock`, `external`, `interpreter` | Shared generator state, queue or input timing, external input and interpreter state such as output streams |
| `unknown` | All state, including memory, control, RNG and external effects |

An access's `object_operand` is the encoded operand at that PC. A variable names its current value. Use `bindings` for candidate dispatcher roles by raw variable, the context for entry arguments and the reaching definitions for intervening changes. `referents` identifies paired guarded substitutions from a common global into the two object arguments. The direct and indirect lists give substitution PCs. Treat these as pronoun candidates. Keep parser continuation, live buffers and other globals when those roles are ambiguous.

Each region lists direct `writers` by routine and PC. A `literal` records the encoded input word or flag value before narrowing. Consult the instruction for guards, aliasing and evaluation order. Only a global with no uncovered writers in the recovered graph receives `closed: true`. Unknown calls, broad memory writes and overlapping raw stores prevent closure. When every writer of a closed global stores a literal, `possible_values` includes the initial word and every replacement. A single replacement value is `absorbing` within this model. Restart, restored snapshots, undiscovered code and writes outside the model invalidate these guarantees. Open writer lists cannot establish irreversibility or a fixed bound.

### Resolving table writes

`dependencies.table_writes.sites` contains one entry per decoded `storeb` or `storew`, keyed by routine and PC. The first byte is `(address.offset + sum(term.scale * value(term.source))) mod 65536`. Read a `variable` by its raw VM number and a `stack` by depth from the top **before** the instruction. Repeated pops have distinct depths. The offset folds literal operands. A word may begin on an odd byte.

Let A be this address, W the width and E the enclosing `table_writes.end`. Assuming valid operands, the store writes byte B exactly when `A + W <= E` in widened arithmetic and `(B - A) mod 65536 < W`. The first test excludes faults. The second gives a backward constraint for any target byte without enumerating addresses.

A site's optional `domain` carries the [analysis facts](facts.md#index-constraints) for its base, index, table ends, owner exclusions and local assumptions. The operand facts use signed words and retain their individual `needs`. Missing facts impose no restriction. Interpret these within the enabled `table_writes.assumptions` and the legal execution model. A basis with `proven: false` may need additional enabled assumptions.

Optional `records` identify a candidate queue by index into `effect_paths.queues` and the byte offset in its records. A client may constrain the address to a field only if it establishes or explicitly assumes that the base and record bounds hold at the store. Neither source of conditional bounds closes an open region. Output redirection can make printing write story memory when stream 3 can be selected. Selecting only screen or command recording streams leaves print effects on the interpreter.

### Prompt boundaries

Each `dependencies.prompts` entry identifies an input instruction. Its `summary` starts **after** that input completes and stops before the next input in the same frame. `next_inputs` are possible local input PCs, not a prediction of the next command. Nested calls contribute their full summaries. A return into an unknown caller sets `escapes_frame` and adds a wildcard. For a suspended input use `at_input`, which additionally includes the current and next input operations, buffers and candidate timeout callbacks and makes no overwrite guarantee. Preserve live stack, event PCs, pending timers, RNG and parser state across prompts. Exact input-to-input composition remains open where listed in `outcomes.unknown`.

## From an exit to candidate commands

1. Match a word in `exits.directions` to its number and look up the room and direction in `exits.exits`. These are [idiom interpretations](idioms.md). Retain the reader and raw record when the interpretation is uncertain.
2. For an attribute guard, find `attribute` effects on that bit. A write to variable 1 as the object operand uses the first local. Follow callers whose `call.targets` include this routine and inspect `call.arguments[0]`, checking intervening assignments. Match caller IDs to object field candidates.
3. Join a dispatch stage's property and receiver to that field. Each candidate lists raw global variables for action, direct object, indirect object, actor and room independently. Empty lists indicate missing evidence. The underlying `dispatch-*` role facts remain in `evidence`, even for ambiguous assignments. The actor list includes dispatcher-specific `dispatch-actor-slot` candidates and paired property reads on a global and its parent. Check the global name for the writer’s selected `WINNER` binding. The sidecar can select `dispatch.perform` independently of emitted routine names. When the same index also feeds a history global, selection requires a single candidate, distinct unambiguous action and object slots and direct calls through both object handlers and both syntax tables. The room phase can use the actor’s parent without identifying a room global.
4. Start with the dispatcher's `entry`, then follow each stage's `continuation`. Both list possible next call PCs and exit PCs before another call. Use the instructions for branch conditions, loops and return values. Stages are stored in PC order. A source gives a candidate phase, the PC reading the target and an optional one-based argument if a helper receives the target. An empty source list preserves an unclassified call.
5. Match action tests to `syntax.alternatives[].action`. Each row retains its verb, aliases, position within the original list, object constraints, prepositions, handler and preaction. `relocated_action` belongs to the generated build. New-parser rows can share a table declaration span. Missing syntax is null.
6. Replay candidates on the original VM and verify the state transition. An earlier handler can consume a command without making the expected write.

## Reading a guard at an effect site

Match a site's guard PC to the same routine's optional `guard_expressions`. The guard's `when` gives the required predicate outcome, including inverted branches. The expression gives the opcode and operands in VM evaluation order. The list covers comparisons, bit and attribute tests, child and sibling branches, argument count tests, their supported producers and object moves. Missing expressions and null terms are unknown.

| Term | Meaning |
|---|---|
| `{"constant":12}` | Literal VM word |
| `{"variable":1}` | Value at routine entry. For locals use the context's supplied arguments and then header defaults. A null argument stays unknown. Globals use their raw variable numbers. |
| `{"result":40}` | Stored result of the node at PC 40, even if that instruction also branches |
| `{"item":52}` | Cursor in the traversal keyed by sibling PC 52, possibly zero at exhaustion |

Follow result references within this frame. Use a visited set for loops. An expression's optional `alternatives` holds whole operand rows. Match each row to the instruction's `origin_paths` by `(join, incoming)` for its guards. Keep values from that edge together. For example, rows comparing 9 to 2 and 4 to 8 permit no inference about a comparison of 9 to 8.

A `traversals` entry links a `get_child` PC and its `owner` term to a `get_sibling` PC whose input comes exclusively from that child read and its own previous result. `moves` lists transfers using the cursor as the object. Read the destination from the move expression. A nonzero item is evidence of enumeration. A loop may save the next sibling, move the current item and only then test its identity. Keep iteration order and tree mutations when inferring ownership.

For a predicate used as a guard, `invalidated_by` names possible interfering writes and `stale_at` lists PCs where a dependency may already have changed **before** execution. This includes the predicate itself when a saved input may have changed since the read. A stale guard still records the outcome taken. Avoid treating it as a test of current memory. These lists default to empty and cover known dependencies within the routine, through the guarded region. Calls and raw table writes may affect any mutable read. Moves affect tree links, attribute and property writes can alias the same field on other objects, and raw memory reads can alias any memory write. Paths and loop iterations are combined conservatively. Check caller effects separately and replay on the VM to establish reachability.

## Following a command to a write

`effect_paths` shares call chains between commands. It is omitted when there are no command roots, interpreter callbacks or recognized queues. Context indices are local to one sidecar. Use routine IDs and instruction PCs for comparisons across builds.

1. Choose a command in `syntax.alternatives`. Look up its action in `effect_paths.roots` and include applicable object roots. An action root names the original action number. An object root names the required receiver object and leaves the action null. Match `stage` and `read` to the selected dispatcher's stage PC and source read PC to distinguish actor, room, direct object, container, indirect object, preaction and default handlers. A receiver is a condition on that phase, so a direct object need not also be the actor.
2. Follow the dispatcher's entry and continuations. Keep the stage's guards and check earlier handlers for exits that consume the command. A root's `context` indexes `effect_paths.contexts`. A stage that passes the handler as an argument starts at the helper.
3. Find each site's instruction by the context's `routine` and site's `pc`. Sites cover calls, possible clobbers and writes outside the local frame. Read the instruction's `effects` to identify the operation. The site's `operands` gives known words in encoded order, including the target of a call. Null means unknown. A context's `arguments` lists supplied local values. Remaining locals start with their routine defaults. Constant comparisons can rule out an early return or a write. At a merge, constants survive only if all incoming states agree. Calls invalidate global values. Use `origin_paths` for correlated alternatives.
4. Follow each `callees` index as a separate possibility. For `property_call`, check the receiver at `read` and the value of `property` against the original object field before following a candidate's `context`. A dynamic property may have changed. `unresolved: true` leaves the target set open even when the original fields suggest candidates. Missing edge lists are empty. A site with `redispatch: true` can call `dispatch.perform` again. Start a fresh dispatch with that site’s arguments and retain the outer guards.
5. Retain the guards of each call site on the chain and the guards at the final effect, scoped to their respective frames. Site order is PC order. Use the instruction successors for execution order. Recursive edges can return to an existing context. Track visited contexts on the current path when tracing simple chains.
6. Treat `callbacks` as independent entry points. Each identifies the registering instruction by `routine` and `pc` and a possible callback `context`. The interpreter decides whether to invoke it. For timers run by story code, see [story-managed queues](#story-managed-queues).

A chain describes a candidate effect. Replay must still check the receiver, branch conditions, intervening writes and final state. Unresolved calls and unselected dispatchers can leave writes without a chain.

## Story-managed queues

`effect_paths.queues` links a record lookup and registration sites to a turn scanner. Each registration can reference an existing or additional `effect_paths.contexts` entry. Queue entries do not add command roots or interpreter callbacks. The field is omitted when no queue is recognized.

* `base` is an encoded operand. Read its current value in the VM. `initial_base` is the initial address when known. `start` identifies the instruction in routine `scanner` computing the first address for a scan. The scan ends at base plus `limit`. `advance` increments the cursor by `stride`. The active portion of the array can change from turn to turn.
* All offsets, the limit and the stride are in bytes. `enabled` and `delay` give each word's offset and read PC. `countdown` is the scanner's delay write PC. Each entry in `invocations` gives a read of the packed routine at `callback_offset`, the indirect call PC and its necessary guards. A recurring branch may bypass the countdown write. Follow the actual predicates and arithmetic for the release.
* `lookup` identifies the routine matching a callback against the stored word. `parameter` is the one-based local receiving the packed address. `read` and `write` identify the search and creation sites.
* `registrations` includes calls that only look up or disable an entry. Each row identifies the caller's `routine` and call `pc`. For a scheduling wrapper, `via` identifies the inner lookup call. Each `writes` entry gives a routine, PC, byte offset and possible word value. Check guards on the outer call, inner call and writes. Execution order follows the instruction successors.
* `packed` is the supplied callback word. `context` is its zero-based context index when resolved. A null word, value or context means unknown or unavailable. A known target may be disabled, expired or replaced. Verify the live record and the path into the scanner before using its effects.

Recognition requires a shared cursor layout, a lookup that returns matching and newly created records, nonzero enable and delay checks, a delay update and a guarded indirect call with no arguments. A different implementation or ambiguous lookup can leave a queue unrecognized.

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
