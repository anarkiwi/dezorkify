# ZIL routine metrics

The JSON report has a `routines` array keyed by `entry` (the byte address of the first instruction), and `distributions` for the story. Each distribution lists the median, 90th, 95th and 99th percentiles and maximum (`worst`). The percentiles use the nearest rank, position ceil(p × count) starting from 1, with one observation per routine. Undefined ratios are null and left out of the distributions.

| Field | Count |
| --- | --- |
| `operands`, `unnamed`, `unnamed_per_100` | Operand count, indirect calls and large table operands left numeric, and their combined count per hundred operands |
| `unresolved_calls` | Calls and callback addresses supplied by variables, plus direct calls outside recovered code |
| `variables`, `added_variables`, `added_per_variable` | Original local slots, new local slots and their ratio. Named exits do not require variable slots |
| `instructions` | Original instructions reachable from the routine entry, including jumps and instructions folded into expressions |
| `branches` | Original conditional branch instructions, including branches that return |
| `decisions` | Binary tests in the output, counting each term of an AND or OR chain. A branch with identical destinations can lose its test |
| `decisions_per_branch` | Decisions divided by branches, undefined when there are no branches |
| `cyclomatic` | One plus decisions for the structured routine with a common exit |
| `cognitive` | Sum of the increments below |
| `depth` | Maximum number of enclosing COND and REPEAT forms, including the current one |
| `forms` | Forms in the emitted body, including nested calls, expressions and control forms. Excludes the ROUTINE declaration, the false literal and delimiters inside quoted text |
| `forms_per_instruction` | Forms divided by instructions |

The `types` section includes `named_globals` keyed by raw variable number and `named_handlers` keyed by routine address. The optional `player` and `action_property` fields are numeric IDs. `named_callbacks` counts routines named from a single owning object or room. `unresolved_callbacks` counts action fields with the wrong width, a conflicting table pointer or a nonzero value that fails to identify a callable routine. Zero words are empty slots. Shared targets can resolve without acquiring an object name. `comparison_contexts` counts comparison operands with a more specific role than the storage-wide demand. The literal planner records which symbols were emitted.

The writer records dispatcher measurements in `types.dispatcher` and
`quality.emission.dispatcher`. The `named_globals` count covers PRSA, PRSO
and PRSI. The `named_routines` count covers PERFORM. For direct calls to
PERFORM, `action_arguments` counts literal first arguments, including action
zero. `object_arguments` counts nonzero literal second and third arguments.
Variable operands and absent objects are excluded. `unresolved_actions`
and `unresolved_objects` count those literals without a proven action or
object name, even if a relocatable reference supplies a different symbol.
These counts cover the emitted routines independently of source matching.

## Emission plan

`planner.signatures` records each routine's entry address, encoded local count, maximum direct and proven indirect call arities, highest possible argument slot tested and selected frame size. A null call count means no observed call of that kind. Zero denotes a call without arguments. The smallest frame satisfying all four bounds preserves surplus arguments and dynamic argument-count tests.

Each item in `planner.choices` identifies the routine `entry`, instruction `pc`, choice `kind`, input `predicates`, admissible `alternatives` and `selected` alternative. The planner minimizes the cost vectors lexicographically and keeps the original orientation on ties. A forced decision has no row. Word relocations and blocked alternatives are recorded separately in `roles.sites`.

| Kind | Alternatives | Cost dimensions, in order |
| --- | --- | --- |
| `branch` | `forward`, `inverted` | COND forms, total enclosing COND depth across source tests, inverted tests where either arm could extend a ladder, remaining unary predicate wrappers |
| `stack` | `materialize`, `inline` | Explicit stack pushes and pops, temporary slots for multiple pops |
| `expression` | `operation`, `operand` | Operator count, operand text length |
| `literal` | `number`, `symbol` | Unnamed fixed IDs, spelling length in bytes |

The control planner works bottom-up after normalizing loop exits. A single conditional in the fallback arm can join the parent's COND. Swapping arms also negates the predicate, preserving short-circuit evaluation order. The child test count and eligibility to merge remain invariant under that swap, so the best child plans compose exactly for this grammar. Branch costs include the child subtrees and cannot be summed across sites.

When both arms are single conditionals the planner prefers fewer inverted edges before considering expression costs. This keeps predicate simplification from changing which subtree is nested. For each branch, `negated` counts inverted tests before simplification and `predicate_forms` counts the remaining orientation-dependent wrappers in the forward alternative. Each term needs either one wrapper or none. Inversion exchanges those two costs. The underlying expression and any short-circuit connective have equal cost in both orientations.

`planner.discarded_call_results` lists pairs of routine entry and call PC. `planner.branch_only_results` lists object tests that need no saved stack value. `planner.conditional_values` records routine entry, test PC and consumer PC for inline conditional expressions. `planner.stack_inputs` counts operands linked to producers and operands materialized through stack access. `roles.sites[].authority` identifies the MLIR proof, explicit override or fallback used for each selected initializer. A null value means the writer did not select a form. The separate `uncovered` count includes words with no initializer record.

Stack folding only consumes adjacent values within a straight-line region while preserving effect order and local capacity. Literal alternatives cover known object, action, property and attribute IDs. Relocatable routine, table and string addresses require separate evidence.

## Cognitive complexity

The rules adapt [Cognitive Complexity, version 1.7](https://assets-eu-01.kc-usercontent.com/5a869490-919a-0159-3da4-b8c3c397c0bc/39475230-c3ff-4e73-8ab3-fe0c9f21e9dd/Cognitive_Complexity_Sonar_Guide_2023.pdf) to the generated forms. The emitter counts structural costs on the control tree and counts expression forms in its leaves.

| Construct | Increment | Nesting for contents |
| --- | --- | --- |
| COND | 1 plus enclosing depth | +1 in both arms |
| Each additional arm, including (T ...) | 1 | Same as the first arm |
| REPEAT | 1 plus enclosing depth | +1 |
| AND, OR | 1 for each same-operator chain | Unchanged |
| AGAIN to a loop label, RETURN to a forward join | 1 per transfer | Unchanged |
| Direct self-call | 1 per recursive routine | Unchanged |
| PROG, NOT, routine returns including RETURN to DONE, other calls, assignment, input, output and other operations | 0 | Unchanged |

The report does not identify mutual or indirect recursion. Counts describe the generated ZIL before compiler optimizations. They do not measure equivalence to an original source file.

## Coverage and rebuilding

`coverage.decoded` counts all decoded instructions, including speculative sweep candidates. `emitted` counts instructions represented in ZIL, including folded expressions and structured edges. `share` is the raw ratio of emitted to decoded instructions.

`excluded_candidates` counts omitted sweep candidates. Each entry in `exclusions` gives the candidate's byte range, instruction count and supporting data spans. A candidate counts toward `data_instructions` only when recovered read-only tables or referenced packed strings cover its entire range, header included. A string must be in the pool after the code, decode successfully and have a reference from a typed text operand, an accessed global variable or a word in a recovered table or property. Each span gives its start, exclusive end and, for a string, the reference address and kind.

`shared_instructions` counts instructions copied into callers for jumps across routine boundaries. Coverage excludes those extra copies. `code_share` divides emitted instructions by decoded instructions minus those explained as data. `unresolved` counts remaining unrepresented instructions. The data classification is an interpretation of the compiler layout. Neither ratio detects code that was never decoded.

With `--built`, `comparison` reports the number and share of matching routines and lists the entry addresses left unmatched in each file. Matching consumes one occurrence at a time. The comparison uses the decoded instructions, local initializers, stores, literal text, branch senses and instruction indices. Direct calls use routine indices. Recognized dictionary words and packed strings use their text. Changed routine ordering, compiler optimizations, ambiguous addresses, alternate control flow and new initialization code can all affect the comparison. A match is a structural check. Replay is a separate check.

## Source comparison

Each recovered build in [roundtrip](roundtrip.md) has a `source.json` file. The same scanner measures literal ROUTINE definitions across the source directory and in recovered ZIL. It skips strings and commented forms when counting control constructs. It does not evaluate macros, select conditional includes or establish which source revision built the archive. Incomplete definitions are omitted.

`original` and `recovered` contain distributions for all definitions on each side. `pairs` lists candidates with the same nonempty multiset of literal TELL messages, unique on each side after whitespace normalization. The main report gives the count. These pairs favor routines that print text. A match is useful for inspection and does not certify routine identity or equivalence.

For each pair, `before` and `after` count control depth, cognitive complexity, COND forms and arms, REPEAT loops, explicit AGAIN transfers, generated JOIN blocks, logical chains, decimal integer tokens and nested forms. Source counts include local initializers. Names beginning with `.LOOP-` or `.JOIN-` identify generated named transfers for the cognitive count. Decimal integers include intentional constants.

The `comparison_*` fields count each value compared with a global or local in
`EQUAL?` and each argument to `PRSO?`, `PRSI?`, `ROOM?` and `VERB?`. For example,
`<EQUAL? ,PRSO ,BOX 7>` contributes one object and one number if the same
source set declares `BOX`. Each side uses its own declarations.

| Field | Operands |
| --- | --- |
| `comparison_numbers` | Decimal integers, including intentional constants |
| `comparison_properties` | Property references beginning with `,P?`, including directions |
| `comparison_actions` | References beginning with `,V?` or `,ACT-` and bare verb names in `VERB?` |
| `comparison_objects` | Remaining global references or bare names matching a literal `OBJECT` or `ROOM` declaration |
| `comparison_other` | Other operands, including locals and nested expressions |

The scanner recognizes these uppercase spellings without expanding macros.
Counts measure visible symbols. They cannot establish whether a particular
symbol is correct, match individual comparisons across builds or determine
which remaining numbers denote objects. Older baselines contribute deltas
only for the measurements they contain.

For paired routines, `different_subtrees` counts the unmatched subtrees on both sides, including duplicate occurrences. The comparison preserves the order of children, lists and control operators. It ignores atomic operands, names and distinctions between ordinary calls. Zero indicates the same form structure under those rules. `cognitive_ratio` divides the recovered cognitive complexity by the original and is null when the original has zero complexity.

### ZIL family

The `zil` object in `source.json` uses version 1 of the scanner, measurement
rules and normalization. The same scanner handles standalone text and each
side of a source comparison. Each item in `inputs` records a SHA-256 digest
of the supplied UTF-8 text, the number of literal routine declarations and
the number skipped. Source files read with replacement characters have a
digest of the decoded text. Pair spans are triples of zero-based file index,
start byte and exclusive end byte in that text. The scanner includes all
literal definitions it can read, regardless of build configuration. A source
revision can differ from the story.

The raw `original` and `recovered` summaries cover their entire populations.
Each summary gives the routine count, totals in four groups and per-routine
`distributions`. The `paired` summaries cover only unique message matches.
The pairing counts on each side separate definitions without messages,
definitions with duplicated messages and unique candidates without a match.
The subtree difference share divides the number of differing subtrees by
the combined subtree count of both paired populations. A zero denominator
gives null. Without a source comparison the original and paired results are
null.

| Group | Measures |
| --- | --- |
| `control` | COND forms and arms, logical chains, loops, AGAIN transfers, named joins, cognitive complexity and the sum of routine nesting depths |
| `expressions` | Forms, NOT forms, PUSH and POP operations, temporary idioms, nested expressions and calls to declared macros |
| `references` | Decimal tokens and comparison operand categories, including unresolved or ambiguous declaration lookups |
| `structure` | Subtrees in the ordered representation, including routine and list nodes |

The expression scanner counts one temporary for a local SET from a direct
POP and one for a REPEAT binding of ROUTE to zero. These patterns can occur
in hand-written code. A nested expression is a form directly inside a form
other than ROUTINE, COND, REPEAT or PROG. `opaque_macros` counts calls to
names declared by DEFMAC in the same inputs. The scanner cannot identify
undeclared macros or verify their meaning.

`reference_positions` groups the comparison categories by candidate
position starting at one, excluding the subject. The declaration lookup
checks comma references and bare macro candidates against OBJECT, ROOM,
GLOBAL, CONSTANT, ROUTINE and DEFMAC names across the input files. Missing
and repeated declarations contribute to `unresolved` and `ambiguous`.
Implicit compiler symbols can be unresolved. The role spelling counts still
include those operands. No independent identity check is implied.

`normalized` repeats the raw summaries after flattening nonempty AND or OR
forms directly inside the same operator. This preserves operand order and
short circuiting. A declaration shadowing that operator or an enclosing
declared macro prevents flattening. Comparison macros remain unexpanded.

When both reports have compatible versions, inclusion policy and identical
original inputs, the baseline comparison includes a `zil` summary over the
shared pairs with matching source spans and measurements. It gives the
same `count` for the original, previous recovery and current recovery, with
both raw and normalized totals. This summary is null for older reports
without matching versioned measurements.

### Comparing decompiler revisions

Keep the previous build directories alongside the baseline report. With `--baseline`, the runner reads each corresponding `source.json` when present. The build's `quality` summary reports stable, lost and gained pair counts, signed totals in `delta` and a count of changed pairs. The new build's `quality.json` lists the changes by routine.

For renamed handlers `address_name` preserves the routine’s address-based identifier. A stable pair has the same original and recovered identifiers, using this address when available, unique as a pair in both reports, with unchanged original measurements. Only stable pairs contribute to deltas. Positive values mean an increase in the measured count. Lost and gained counts include ambiguous pairs. These diagnostics do not affect the replay gate.

### Expression evidence

`quality_cost.stack` sums routine `stack_ops` counts for PUSH and POP forms,
ignoring quoted strings. `temporaries` counts spill assignments and generated
dispatch variables. `forms` sums routine form counts. The replay report adds
`subtrees` when original routines can be paired. A null value means there
is no source comparison.

`planner.blocked` records retained operations by routine entry, PC, opcode,
kind, reason and count. Evidence includes successor stack demand, explicit
frame status, linked producer PCs, ordering constraints, live local mask
and direct SSA user locations of operations at stack-producing sites.
Locations include same-instruction users and branch operands. They do not
trace through block arguments. A selected retention can be reversed using
the corresponding choice. A demand or ordering constraint needs a proof
before it can be relaxed. Inspect recurring unlinked operands and missing
rules when extending the writer.

## Quality reports and budgets

Use `dezorkify zil-metrics PATH` on a ZIL file or a directory of ZIL files.
Add `--original SOURCE` when PATH is a recovered file. Neither input is
executed. Directory scans read the immediate ZIL files in filename order.
The standalone result appears in `quality.zil.recovered`. It uses the same
rules as `zil --metrics` and the recovered arm of `roundtrip`.

| Field under `quality` | Evidence |
| --- | --- |
| `zil` | Raw and normalized source measurements. With a compatible baseline, `zil.three_way` contains the shared population. |
| `emission` | Planner costs, stack inputs, role counts and blocked operations |
| `bytecode` | Instruction coverage and optional comparison to a rebuilt story |
| `replay` | Build status and per-run transcript and object differences when replay was requested |
| `performance` | Monotonic wall time through ZIL generation in nanoseconds, exclusive limit and pass status |

The corpus timer sums disassembly and recovery through in-memory emission,
including lifting, MLIR startup and analysis. It excludes corpus preparation,
source scanning, output files, compilation and replay. The single-story
`zil` timer also includes opening the story. Concurrent workers compete for
resources. Use identical builds, hardware and worker counts for timing
comparisons.

### Ratcheting the Infocom corpus

With the release CLI and its matching plugin, install the pinned
[virtuous-cycles](https://github.com/anarkiwi/virtuous-cycles) release and
prepare the [Infocom corpus](roundtrip.md). Choose a fresh output directory
for each run. The checked-in configuration reads `out/quality/report.json`.

```sh
pip install 'https://codeload.github.com/anarkiwi/virtuous-cycles/zip/bde1cd4ea58cd8222b181b22a4984ff90c1fe161'
tools/infocom.sh out/infocom
dezorkify roundtrip out/infocom out/quality --quality-only --jobs 2
virtuous-cycles check --against origin/main
virtuous-cycles report
virtuous-cycles tighten
git diff -- budgets
```

Only tighten on the complete pinned corpus. Commit the tighter budgets
with the change. CI checks them against the base revision. The story count
and per-story pair counts have lower bounds. Each story has upper bounds on
explicit stack operations and temporaries.

Dispatcher budgets apply to the whole story, including stories with zero
paired routines. Each story has separate lower bounds for named globals,
named routines and both argument populations. Upper bounds limit unresolved
actions and objects separately. This prevents a lost dispatcher or fewer
recognized arguments from appearing as an improvement. Missing counters
or unresolved counts exceeding their populations fail measurement.

For matched routines, upper bounds apply to absolute differences between original and recovered totals
and to the raw and normalized shares of unmatched subtrees. When no pairs
exist, the count is zero and no distance is charged. New coverage needs
budgets for the newly measurable distances. Inspect pair churn and the
three-way summaries before interpreting changes as improvements.

`--quality-only` needs no compiler, scripts or replay. With `--stories-only`
it also skips original source comparisons. A missing recovery fails the
run. Each successful recovery must take less than 60 seconds. The report
records every measured time, and the performance budget limits excess
above 59,999,999,999 ns to zero. This keeps each story independently gated
without tightening to incidental timer fluctuations. The command finishes
the measurements and writes the report before failing for elapsed time.
Use the full roundtrip replay gate separately for behavioral checks.

For a fast three-way comparison, keep the entire previous output directory
and add `--baseline PREVIOUS/report.json` to `--quality-only`. Each input
must have the same title and story digest as its baseline. Missing
`source.json` files leave the comparison unavailable.

The CI performance check also runs two pinned IF Archive stories with
interdependent counters. Run the same checks locally with

```sh
tools/ifarchive.sh out/timing-input 3q4jekm4creceb58 4qfjt6y5pkan2220
dezorkify roundtrip out/timing-input out/timing --stories-only --quality-only
```
