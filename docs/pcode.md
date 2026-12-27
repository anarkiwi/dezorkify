# P-code

The lift and the dialect are implemented: `lift` in the library, `dezorkify pcode`, and the plugin in [mlir](../mlir). The solver, and with it facts, bounds and basis, are a design. See the [order of work](#order-of-work). S cites the [Z-Machine Standards Document 1.1](https://inform-fiction.org/zmachine/standards/z1point1/index.html). The [provenance rules](decoder.md#provenance) of the decoder hold here too.

P-code gives the meaning of each routine as values and effects. It is a dialect of [MLIR](https://mlir.llvm.org), `z`, beside the standard dialects `func`, `cf` and `arith`. It follows from the instruction set alone: nothing in it depends on how a story is written. It is exact for runs that break no rule of the Standard, and the [virtual machine](vm.md) can check it. A solver asks it which routines can change a place, what must hold in a routine to reach an instruction, and whether two routines can affect each other.

## Automatic

P-code is computed from the bytes of a story file, and `OBSERVED` facts from runs that the library makes itself.

* Nobody writes or corrects p-code for a story. There are no hints, names, addresses or settings for one story, compiler or company, neither in the code nor in files beside it.
* The only part written by hand is the meaning of each opcode, once for the Z-machine.
* The same bytes and limits give the same result on any number of threads.
* What cannot be derived is reported as such: an explicit row or an open effect, with its cause.

## Shape

```text
story --lift (Rust)--> z + func + cf + arith + memref, as text --> mlir-opt with the plugin --> the same text with facts
                              |                                          one solver, all lattices at once
                              `--> evaluator in the tests, in step with the virtual machine
```

* **The lift is in the library and needs no MLIR.** It writes the textual form. Whoever does not have MLIR can still read it.
* **The plugin is a small shared library** with the operations, their interfaces and one solver. The stock `mlir-opt` of one LLVM version loads it. It is optional and not in the wheel.
* **Facts come back as attributes** on the operations of the same text, which the library reads. Nothing else goes between the two.

What is standard stays standard: a routine is a `func.func`, a branch is `cf.cond_br`, a merge is a block argument, a slot is a `memref.alloca`, and `add`, `sub`, `mul`, `and`, `or` and `cmpi` are those of `arith`. An operation is in `z` only if the standard dialects have none with the meaning of the Standard.

## Operations

1. Each routine is lifted by itself, with all instructions that a path from its entry leads to. Values are `i16`, tests are `i1`, and signedness is in the operation. The line of each location is the address of the instruction, and its column the number of places of the stack that are in slots before it.
2. Locals and places of the stack are slots that `--mem2reg` promotes, so that the lift builds no SSA form itself. The depth of the stack can differ between the paths to an instruction. The slots then hold the fewest places that a path leaves, counted from the top, and an edge that comes with more moves them. They are never fewer than what a path from there takes, so a place that only a path which breaks a rule takes has no value.
3. A routine keeps its variables where that has no answer, and `z.explicit` names the cause. With `depth` a loop takes more from the stack than it puts there, and the routine has `z.push` and `z.pop`. With `name` an instruction names a variable by a value, and the routine has `z.getvar` and `z.setvar` for its locals too. Nothing is guessed.
4. Memory is one byte array. Globals, attributes, properties and links are named operations on it, not separate memories: a story can reach their bytes in other ways.
5. The dialect, whose operations [Z.td](../mlir/Z.td) describes:

| Group | Operations | Why not standard |
| --- | --- | --- |
| Arithmetic | `div rem lsh ash` | `arith` leaves -32768 / -1 and shifts by 16 or more undefined, and [vm.md](vm.md) defines them |
| Memory | `loadb loadw storeb storew`, with base and index apart, `scan copy` | addresses wrap at 65536, and a base is a value |
| Variables | `get set` of globals, `push pop getvar setvar` | globals are at an address of memory, and the others are for routines that keep their variables |
| Objects | `attr setattr parent sibling child insert remove prop setprop propaddr proplen propnext` | |
| Calls | `dispatch %address(args) [@r1, @r2, ...]`, `arguments`, `catch` | a call through a value has the set of its targets, and says whether it is complete. A constant one is `func.call` |
| Input and chance | `line key random` | |
| Outside | `print sys` | |
| Ends of a block | `throw jump stop` | `jump` goes to an address that a value gives. `stop` quits, restarts, or is where no instruction is |

6. A function has a parameter for each local that a call can set, 3 in version 3 and 7 from version 4. `func.call` gives the initial value of the routine for each argument that the instruction leaves out, and `z.given` has the number of arguments where that differs, which is what `z.arguments` gives.
7. **A read with a timer is a loop**: it waits, and either has the input or calls the routine of the timer, whose value ends the input or goes back to waiting. So a known routine of a timer is a call like others, and needs no assumption.
8. `z.sys` has the name of the instruction, and says whether it reads or writes memory. `save_undo` writes, as the run can come back to it with other memory.
9. The module has the version, the ends of dynamic and static memory, the first routine, and the bytes of the file. The meaning is that of code which does not change.

## Interfaces

A rule about an operation is said once, as an interface of it. All passes, standard ones too, then use it. Nothing is encoded in names, in functions made for the purpose, or in arguments that the story does not have. An instruction that stores and branches is several operations, so all branches are those of `cf`.

| Interface | Says |
| --- | --- |
| `MemoryEffectOpInterface` | what it reads and writes, as resources: `Memory`, `Globals`, `Attributes`, `Links`, `Properties`, `Random`, `Input`, `Output`, and `Frame` for variables that a routine keeps and for how it was called. With `TABLES` they are apart. Without, each is a part of memory: an access by an address has an effect on `Memory`, `Globals`, `Attributes`, `Links` and `Properties` |
| `InferIntRangeInterface` | the range of the result: a byte, `random n`, an object of version 3, the number and the size of a property, a key, a remainder, a shift to the right |
| `CallOpInterface`, with the solver | the targets and arguments of a dispatch |
| Folding, with the solver | constants, and loads of bytes that nothing can write |

An operation that can fault has no effect of its own for that: p-code is about runs that break no rule. So a standard pass may drop a load that nothing uses. What must agree with the machine step by step is checked before such passes.

## Solver

All facts come from **one run of one `DataFlowSolver`**. Each analysis reads the lattices of the others while they grow, so that a range can make a branch dead, a dead branch can narrow what a call goes to, and that can bound a table. No fact goes back into the text for a next round.

| Lattice | At | Holds |
| --- | --- | --- |
| Reached | blocks and edges | `DeadCodeAnalysis` of MLIR, and the edges of a dispatch whose address is not in the set of its value |
| Value | each value | a range with a stride, or a small set of constants, and the operation that an address comes from |
| State | each point, through calls and returns | what each global can be. It is a dense analysis |
| Table | each table | the ranges stored to it, by constant offset where the offset is one, joined with the bytes of the file |
| Effects | each routine | the places that it reads and writes, in terms of its arguments |

1. **State follows the program.** A set replaces what a global can be, a call gives its state to the callee, and the return gives it back. One range for a global in all of the program is not enough: a counter that is stepped, used by a routine that is called, and only then tested would have no bound.
2. **A test limits** the value and what it was read from, on each of its edges, as long as nothing has written there in between.
3. **Widening.** A value that still grows after a few visits goes to the next constant that a test of its cycle has, and then to the end of its type. So the time does not depend on how far a story counts.
4. **Writes with an unknown base** go to the tables that the address can come from, which the lattice of values knows. If that is not known, they go to all of dynamic memory.
5. Summaries use the call graph of the solver. Where joining all callers loses a bound, a routine is taken apart by the constants that it is called with, up to a limit that the fact names.

An effect is a place or a set of places, and there is no place "anything":

* An address that comes from an argument stays an expression of that argument in the summary of the routine. Each call puts its own arguments in.
* An address that is read from memory is named by the operation that reads it, with the places that the value can come from as far as they are known.
* A dispatch whose set is not complete makes its effects *open*, with its address as the cause.
* A question about a place answers no, yes, or "only if", with the operations and assumptions that the answer hangs on.

## Bounds

How far an access goes from its base is derived in this order, and the fact says by which:

* *Range*: the lattice of its index. It needs no assumption about this access. Its basis has those of the writes that the index depends on.
* *Format*: the lengths that the Standard gives, for globals, object entries, properties and the dictionary. It needs `TABLES`.
* *Next*: the table ends at the latest where the next known one starts. It needs `NEXT`.
* Otherwise the offset is open, and the fact needs `BOUNDS`.

What runs touch never sets a bound, as other inputs can reach further. Runs check the bounds instead: an access outside a range is an error of the lift or of an assumption, and one past a *Next* end withdraws that end and the facts that rest on it. A changed state of an [exploration](vm.md) can lie outside the facts from its start, so that it only gives leads.

An open access is not a failure to be tuned away. A buffer that tells `read` a larger size than it has, or a list that is appended to without a test, has no bound, and the report says which test is missing.

## Basis

A derived fact carries the set of assumptions that it rests on. The empty set is proven. A fact made from others has the union of their sets. A set of alternatives also says whether it is complete.

| Assumption | The fact holds if |
| --- | --- |
| `LEGAL` | the run breaks no rule of the Standard |
| `TABLES` | object tables are well formed and nothing else overlaps them |
| `NEXT` | an access does not pass the start of the next known table |
| `BOUNDS` | an access through a table's base stays in the table. Published stories break this, so the fact names the accesses that it is assumed of |
| `INTERRUPT` | no routine that the interpreter calls comes in between, where the routine of a timer or of a new line is not known |
| `REFERRED` | a constant in reached code, in a property or in a table, which equals the address of a routine, names it |
| `CANDIDATE` | a routine that only the sweep found, and that nothing names, is code |
| `INITIAL` | a value of the story file was not changed by a write that could not be excluded |
| `OBSERVED` | it is true of the runs seen, and known only from them |

An assumption is an input of the solver. It is on for the whole run, and each value of a lattice carries those that it used. A run of the machine that breaks an assumption takes it off the accesses concerned, and the solver runs again.

Whether a story has code or strings in dynamic memory is one flag of the story, not an assumption of each fact.

## Checks

| Check | Finds |
| --- | --- |
| `tests/pcode.rs`: each instruction in each version on edge values, against the virtual machine. The evaluator in `tests/common/shadow.rs` reads the text and is the only other place that states the meaning | Wrong meaning |
| `tests/pcode.rs`: in step with the virtual machine on real stories, with values of locals and stack, calls, and writes in order | Wrong merges, lost code |
| `tests/pcode.rs`: generated programs with every operation and kind of operand in versions 3 to 8, against the virtual machine | Meanings that no story uses |
| `tests/mlir.rs`: the verifier on all lifted stories, also with slots promoted, and the examples of `mlir/tests` for what it refuses, effects and ranges | Text that MLIR does not take |
| `tools/mutate.py`: mutations of the lift | Tests that prove nothing |
| Later: each `InferIntRangeInterface` against the values of its operation on all bytes and on edge values | Ranges that are too narrow |
| `tests/mlir.rs`: the resources that each operation reads and writes, against a table of their own | Missing effects |
| Later: the effects of each summary against the reads and writes that an observer reports | Missing effects of a call |
| The share of open effects in each story, by cause | Loss of precision |
| All stories of the manifest with one command and no settings | Rules that fit only the stories that they were made from |

The runs in step end where a routine in dynamic memory is called or a jump goes to an address that a value gives, as p-code is about code that does not change and that the lift found.

## Order of work

1. Done: the lift to text in Rust, with the verifier of the dialect and the runs in step with the machine. It is of use without any analysis.
2. The solver in the plugin with the lattices of reached, value and state, with widening, and folding.
3. Tables, dispatch with `CallOpInterface`, and basis.
4. Effects and summaries, for the questions of a solver.
