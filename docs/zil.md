# Recovering ZIL

## MLIR setup

For ZIL recovery, follow the [Linux installation instructions](../README.md#linux-installation) even when using a prebuilt Python wheel. `mlir/build.sh` uses irbridge to check LLVM 22 and the plugin and writes `z.json` beside `z.so`. Keep both files in place. Rust reads the manifest on first use and launches the recorded optimizer directly. Only the build needs Python.

To install the plugin system-wide, regenerate its manifest for the installed path.

```sh
sudo install -D -m 755 out/dialect/z.so /usr/local/lib/dezorkify/z.so
irbridge resolve --major 22 --directory "$LLVM/bin" --tool mlir-opt \
    --plugin /usr/local/lib/dezorkify/z.so > out/installed.json
sudo install -m 644 out/installed.json /usr/local/lib/dezorkify/z.json
unset Z_PLUGIN
```

Recovery uses `Z_PLUGIN` when set. Otherwise it checks `/usr/local/lib/dezorkify/z.so` then `/usr/lib/dezorkify/z.so`. Each invocation runs [the MLIR pipeline](pcode.md#zil-recovery) in a private temporary directory. A missing tool, failed pass or invalid result stops recovery.

## Example

```sh
dezorkify zil original.z3 --metrics=quality.json > recovered.zil
zilf recovered.zil
dezorkify zil original.z3 --metrics=comparison.json --built=recovered.z3 > /dev/null
dezorkify run original.z3 --inputs=commands.txt --seed=1 > before
dezorkify run recovered.z3 --inputs=commands.txt --seed=1 > after
diff -u before after
```

ZILF 1.10 invokes ZAPF. If a game prints its serial, use `zilf recovered.zil --asm-options=-s,YYMMDD` with the six characters reported by `dezorkify info`. By default ZAPF supplies the build date. Keep the source separate from the original story so that rebuilding cannot overwrite it.

The library entry point is `zil(&story, &disassembly)`. Versions 3, 4, 5, 6 and 8 are accepted. Use `--routine=HEX` for additional entry points. With `--no-sweep`, routines reached only through data can be missing. Inform support is experimental. Glulx is outside the target.

## What is recovered

* The code interval spans decoded roots and adjacent aligned routines from the sweep. Packed strings can precede and follow it. A candidate outside that interval contributes to the excluded count in the [metrics](zil-metrics.md).
* Object names use the object number and short name. Declarations preserve numbering. Moves at the beginning of GO restore sibling order where definition order cannot express it. Direction words name exit properties. The writer recognizes direct, message, routine, conditional and door exits. A room with no recognizable exits can be written as an object.
* The old parser uses preposition, action, preaction and verb tables. The writer locates these through consecutive globals or direct table accesses. The writer recognizes both the compact Infocom tables and the ZILF layout with 255 verb slots. Fixed eight-byte records and variable-length compact records give object counts, prepositions, flags, search options and actions. ZILF prepends lines and numbers actions in declaration order. When those numbers change, translation tables connect recognized parser loads and dispatches to the original action numbers.
* The classic and version 6 parsers share action naming. A unique global saved from the action table index becomes `PRSA`. Equality tests and direct calls to a proven dispatcher use `ACT-` constants for action numbers backed by syntax records. These keep the story’s original IDs even when ZILF reorders actions. The writer names each unshared action routine using `V-` followed by a dictionary verb. It prefers verbs with one action, suffixes ambiguous verbs with the original ID and keeps address names for shared handlers. A recovered verb may be a synonym or a truncated dictionary spelling.
* The writer names a routine `PERFORM` when its first argument supplies the action table index and `PRSA`, and its second and third arguments bind distinct unique globals `PRSO` and `PRSI`. The table, action global and routine must agree. The analysis follows values through control-flow merges, including paths that bypass pronoun resolution. The slots must share their substitution globals and call results. For complex merges a read of each slot must dominate its binding, which must dominate restoration of the saved value. The indirect slot can also receive the parent of the direct object.
* For direct calls to `PERFORM`, the writer names nonzero object arguments with a unique object role. When object and property roles overlap, an ID above the property range can only be an object. Within the range, the writer requires a direction vocabulary, a value outside that vocabulary and a known action whose syntax records all require the slot. Other unresolved arguments retain their ordinary spelling, including relocatable addresses.
* The writer can name `WINNER` independently when `PERFORM` calls the recovered `ACTION` property on a unique global and its parent. The global must be distinct from `PRSA`, `PRSO` and `PRSI` and agree with any complete movement binding.
* Movement evidence can identify `WINNER`, `HERE` and `PLAYER` together. The dispatcher must call the same property on an actor global and its parent. A movement routine must move an object assigned to that actor, store the destination in a room global and call the same property on that global. Ambiguous matches keep their generated names.
* The writer names a property `ACTION` when the movement evidence identifies it or when the selected dispatcher calls it on both parser objects, an actor and its parent. The two sources must agree when both are present. A direction cannot become `ACTION`. For a unique object or room callback the writer prefixes the object symbol with `F-`. This keeps the object number even when descriptions repeat. Shared callbacks and routines already used by syntax retain their names.
* For version 6 stories with the new parser, the writer restores lexical classes, verb descriptors and counted syntax lines. It follows the LALR state and reduction tables to relocate action lists, goto lists and reduction routines. This depends on recognizing the table layout and direct references to the two indexes.
* The MLIR dominator tree structures forward joins with named PROG exits and backward edges with REPEAT and AGAIN. The algorithm follows [Beyond Relooper](https://www.cs.tufts.edu/~nr/pubs/relooper.pdf). For routines with irreducible loops, a single outer REPEAT routes backward edges to the corresponding named exits. A local variable selects the destination. In an entry point without locals or a routine using all 15 slots, the selector is pushed before AGAIN and popped before the next instruction. Computed jumps remain unsupported.
* For recognized Inform layouts in versions 5 and 8, the writer reconstructs the encoded dictionary, grammar and action tables. READ and TOKENISE use the relocated dictionary. Property 3 can point to a mutable list of individual properties, including methods. The writer checks record sizes and bounds before relocating it. When a parser symbol and a packed routine share a value, both ordinary and individual properties use the packed routine or string if the selector has a [guarded method](facts.md) role, the classifier matches the story layout and the target resolves to a routine or a string boundary. A conflicting property type blocks this choice. The reserved `name` property (1) retains its dictionary entries even when the dispatcher receives that selector. The runtime can also depend on physical addresses. Recognized region tests use the start of the rebuilt string pool, and checked reads and address prints use the new high-memory boundary.
* With `--experimental-inform`, a property number passed to a routine that calls a word from that property identifies a potential method. Such properties prefer a known routine when its packed address coincides with a dictionary entry.
* For Inform 7 dispatch, a checked index bounds a vector of pointers to consecutive rulebooks whose entries resolve to routine headers. With `--experimental-inform`, the writer also permits unresolved entries and direct arrays of packed routines. Each rulebook must end in a negative-one word. A shared empty list may precede the vector. The writer preserves the word boundaries of validated arrays even when a global value coincides with an interior byte. A parallel callback table can also contain null entries.
* Variable selectors in LOAD, STORE, PULL and the increment and decrement instructions can come from a local, global or stack word. Selector zero reads or replaces the current top word. A result stored to zero pushes a word. BIND preserves operand order when the selector or comparison limit must be evaluated before the update. Version 6 PULL retains its separate result and optional user stack.
* GET_CHILD and GET_SIBLING can both push a result and branch on it. When the branch targets the next instruction, the writer emits just the push for a live result. With separate destinations it also tests the stored word with VALUE 0.
* Consecutive output instructions in a basic block share a TELL form. Calls and branch targets separate output runs. Adjacent stack producers are nested in their consumers within a block. Multiple producers are folded together when independent. Explicit PUSH and POP preserve other stack uses. Calls through variables use APPLY. The story does not record which locals were arguments, so locals are optional parameters. MLIR supplies direct call arities. These, [proven indirect calls](facts.md#initializer-roles) and argument-count tests can require extra slots. Where multiple stack operands would exceed the local limit, the writer can save popped values in locals that are dead on all successor paths.
* A jump into another routine keeps the current frame. The writer includes the reachable target instructions in the caller. A direct call to an undecodable address outside the recovered code appears as numeric APPLY. That address cannot be relocated reliably.

## Verification and limits

Treat the result as a reconstruction. Recompilation alone does not establish equivalence. Packed routine and text addresses, dictionary entries, raw table addresses and integers can have the same bits. The writer infers table boundaries from globals, instructions and word tables. It cannot reliably distinguish all mixed tables, restore missing indirect targets, or identify every use of renumbered verbs and actions. Other parser formats and arbitrary computed control transfers are unsupported. Use [ZAP](zap.md) for a version 3 assembly round trip.

`tests/zil.rs` compiles original games, invokes the command, recompiles its output and compares play. Lamp checks output, the object tree, attributes and scalar globals after recorded and seeded random commands. The grammar test also moves the generated parser tables into compact order. Tests use only project fixtures. Keep external games, source archives, generated files and transcripts local.

## Inferred references and control forms

A worklist propagates operand requirements through local definitions, control-flow joins, the top stack value at block boundaries, globals, direct calls, returns and equality comparisons. Callers can learn a parameter's requirements without imposing their own argument types on unrelated calls. A conflicting demand leaves the existing opcode-specific rendering in place. Object-valued global initializers, table words and property vectors use object names when the encoding permits it. A dynamic table index contributes to each statically addressed field of the same table.

For nested read-only tables, the writer checks that each counted vector points to consecutive length-prefixed rows ending at the vector itself. Adjacent vectors must fill the space up to their parent. A counted array of equally spaced records can refer to those parents. Printed properties and global word tables supply evidence for packed strings when the same number could also name a dictionary entry or a table.

The metrics report's `types.literals` histogram counts operand roles, including unknowns and conflicts. `types.object_vectors` counts inferred property and width combinations before validating their contents. These counts describe inference and do not measure how many operands changed spelling.

In routines without loops or named joins, a guard whose successful arm exits can take the following test as its fallback arm. Nested guards that share a failure continuation keep their evaluation order. This lets the planner combine consecutive exits and choose the predicate orientation. The control tree combines conditional ladders into multi-arm COND forms and nests short-circuit predicates in evaluation order. A loop with a single guarded back edge can use a RETURN guard and implicit iteration. Named exits remain where a return crosses a block or loop.

In the ZIL control layout, the writer simplifies unary tests only in branch conditions. For example, `<NOT <ZERO? ,PRSO>>` becomes `,PRSO`. Numeric literals keep explicit zero tests. Inverting an already negated comparison removes the negation. A guard chain shares one AND across adjacent conjunctions and keeps disjunctions grouped. No operand is reordered or evaluated twice. Inform layouts retain their explicit tests and separate guards.

## Shared text and custom alphabets

With `--experimental-inform`, the writer recognizes Inform games and compares the encoded length of repeated print literals with the cost of packed references and one aligned copy. It emits shared strings as `IF-STR-` constants where they save space. A custom alphabet becomes three `CHRSET` declarations. The `IF-UNICODE` constant preserves the order of the game's extended character codes.

ZILF 1.10 emits abbreviations before the Unicode translation table. A repeated phrase in an abbreviation can therefore use incorrect characters even when the same letters appear correctly elsewhere. For an Inform game with a custom alphabet and Unicode table, `roundtrip` supplies an abbreviation file that disables this substitution. When compiling a standalone `recovered.zil` containing `IF-UNICODE`, use a fresh directory and create the companion file with the matching basename.

```sh
printf '\tWORDS=0\n\t.ENDI\n' > recovered_freq.zap
zilf recovered.zil
```
