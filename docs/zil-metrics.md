# ZIL routine metrics

The JSON report has a `routines` array keyed by `entry` (the byte address of the first instruction), and `distributions` for the story. Each distribution lists the median, 90th, 95th and 99th percentiles and maximum (`worst`). The percentiles use the nearest rank, position ceil(p × count) starting from 1, with one observation per routine. Undefined ratios are null and left out of the distributions.

| Field | Count |
| --- | --- |
| `operands`, `unnamed`, `unnamed_per_100` | Operand count, indirect calls and large table operands left numeric, and their combined count per hundred operands |
| `unresolved_calls` | Calls and callback addresses supplied by variables |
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

`coverage` counts decoded instructions, those represented in ZIL (including folded expressions and structured edges), their ratio and the number of excluded sweep candidates. A value of 1 means that every decoded instruction was represented. It says nothing about unidentified code.

With `--built`, `comparison` reports the number and share of matching routines and lists the entry addresses left unmatched in each file. Matching consumes one occurrence at a time. The comparison uses the decoded instructions, local initializers, stores, literal text, branch senses and instruction indices. Direct calls use routine indices. Recognized dictionary words and packed strings use their text. Changed routine ordering, compiler optimizations, ambiguous addresses, alternate control flow and new initialization code can all affect the comparison. A match is a structural check. Replay is a separate check.

## Source comparison

Each recovered build in [roundtrip](roundtrip.md) has a `source.json` file. The same scanner measures literal ROUTINE definitions across the source directory and in recovered ZIL. It skips strings and commented forms when counting control constructs. It does not evaluate macros, select conditional includes or establish which source revision built the archive. Incomplete definitions are omitted.

`original` and `recovered` contain distributions for all definitions on each side. `pairs` lists candidates with the same nonempty multiset of literal TELL messages, unique on each side after whitespace normalization. The main report gives the count. These pairs favor routines that print text. A match is useful for inspection and does not certify routine identity or equivalence.

For each pair, `before` and `after` count control depth, cognitive complexity, COND forms and arms, REPEAT loops, explicit AGAIN transfers, generated JOIN blocks, logical chains, decimal integer tokens and nested forms. Source counts include local initializers. Names beginning with `.LOOP-` or `.JOIN-` identify generated named transfers for the cognitive count. Decimal integers include intentional constants.
