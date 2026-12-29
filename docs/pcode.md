# P-code

The lift and the dialect are implemented: `lift` in the library, `dezorkify pcode`, and the plugin in [mlir](../mlir) with the dialect and the first five lattices of the analysis and the ends of tables. Effects are a design. See the [order of work](#order-of-work). S cites the [Z-Machine Standards Document 1.1](https://inform-fiction.org/zmachine/standards/z1point1/index.html). The [provenance rules](decoder.md#provenance) of the decoder hold here too.

P-code gives the meaning of each routine as values and effects. It is a dialect of [MLIR](https://mlir.llvm.org), `z`, beside the standard dialects `func`, `cf` and `arith`. It follows from the instruction set alone: nothing in it depends on how a story is written. It is exact for runs that break no rule of the Standard, and the [virtual machine](vm.md) can check it. A program that explores or solves a story asks it which routines can change a place, what must hold in a routine to reach an instruction, and whether two routines can affect each other.

## Automatic

P-code is computed from the bytes of a story file, and `OBSERVED` facts from runs that the library makes itself.

* Nobody writes or corrects p-code for a story. There are no hints, names, addresses or settings for one story, compiler or company, neither in the code nor in files beside it.
* The only part written by hand is the meaning of each opcode, once for the Z-machine.
* The same bytes and limits give the same result on any number of threads.
* What cannot be derived is reported as such: an explicit row or an open effect, with its cause.

## Shape

```text
story --lift (Rust)--> z + func + cf + arith + memref, as text --> mlir-opt with the plugin --> the same text with facts
                              |                                          one analysis, all lattices at once
                              `--> evaluator in the tests, in step with the virtual machine
```

* **The lift is in the library and needs no MLIR.** It writes the textual form. Whoever does not have MLIR can still read it.
* **The plugin is a small shared library** with the operations, their interfaces and one analysis. The stock `mlir-opt` of one LLVM version loads it. It is optional and not in the wheel.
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
| Memory | `loadb loadw storeb storew`, with base and index apart, `scan copy` | addresses wrap at 65536, but a word at 65535 stops the run, and a base is a value |
| Variables | `get set` of globals, `push pop getvar setvar` | globals are at an address of memory, and the others are for routines that keep their variables |
| Objects | `attr setattr parent sibling child insert remove prop setprop propaddr proplen propnext` | |
| Calls | `dispatch %address(args) [@r1, @r2, ...]`, `arguments`, `catch` | a call through a value. The analysis gives it the routines that it goes to, and `complete` if they are all. A constant one is `func.call` |
| Input and chance | `line key random` | |
| Outside | `print sys` | |
| Ends of a block | `throw jump stop` | `jump` goes to an address that a value gives. `stop` quits, restarts, or is where no instruction is |

6. A function has a parameter for each local that a call can set, 3 in version 3 and 7 from version 4. `func.call` gives the initial value of the routine for each argument that the instruction leaves out, and `z.given` has the number of arguments where that differs, which is what `z.arguments` gives.
7. **A read with a timer is a loop**: it waits, and either has the input or calls the routine of the timer, whose value ends the input or goes back to waiting. So a known routine of a timer is a call like others, and needs no assumption.
8. `z.sys` has the name of the instruction, and says whether it reads or writes memory. `save_undo` writes, as the run can come back to it with other memory.
9. The module has the version, the ends of dynamic and static memory, the first routine, the bytes of the file up to the length in the header, the SHA-256 of the whole file, and the version of dezorkify. The meaning is that of code which does not change.

## Interfaces

A rule about an operation is said once, as an interface of it. All passes, standard ones too, then use it. Nothing is encoded in names, in functions made for the purpose, or in arguments that the story does not have. An instruction that stores and branches is several operations, so all branches are those of `cf`.

| Interface | Says |
| --- | --- |
| `MemoryEffectOpInterface` | what it reads and writes, as resources: `Memory`, `Globals`, `Attributes`, `Links`, `Properties`, `Random`, `Input`, `Output`, and `Frame` for variables that a routine keeps and for how it was called. With `TABLES` they are apart. Without, each is a part of memory: an access by an address has an effect on `Memory`, `Globals`, `Attributes`, `Links` and `Properties` |
| `InferIntRangeInterface` | the range of the result: a byte, `random n`, an object of version 3, the number and the size of a property, a key, a quotient, a remainder, a shift to the right |
| Folding, with the analysis | constants, and loads of bytes that nothing can write |

An operation that can fault has no effect of its own for that: p-code is about runs that break no rule. So a standard pass may drop a load that nothing uses. What must agree with the machine step by step is checked before such passes.

## Analysis

All facts come from **one run with one worklist**, whose places are the blocks. It is gone through in sweeps in the order of the text, until nothing waits. The rules of each lattice read the others while they grow, so that a range can make a branch dead, a dead branch can narrow what a call goes to, and that can bound a table. No fact goes back into the text for a next round. There are only two causes to start again. If a run finds that an operation writes some value to a global where the text does not say it, the next one takes from it which operations write which variables. And the ends of tables need a completed run, so another one has them as assumptions ([bounds](#bounds)).

| Lattice | At | Holds |
| --- | --- | --- |
| Reached | blocks | whether a run can come to it: over an edge whose test can hold, or by a call. A dispatch goes to the routines whose address is in the set of its value |
| Value | each value | a range with a stride, or a set of numbers. The analysis retains exact lists for filtered objects, their property values, [counted records](#runs-of-loops) and fixed loads at known addresses. Joining two exact lists keeps their union. A wrapping sum, difference or constant product retains the residue modulo the greatest common divisor of its stride and 65536. A full residue class determines alignment alone, so table extents still come from the origins of the pointer. Other operations can form lists with up to 16 numbers besides known routine, property and loop addresses. Also the addresses that it was computed from, if they are at most 16 |
| Version | each version of a variable, through calls and returns | what a global can be from one place that sets it to the next, or a local of a routine that keeps them |
| Property | physical property cell and property number | A read combines the file value with writes to that cell, including writes through shared property tables. Comparisons and table loads use the union of writes by property number. |
| Table | the addresses that one access can read, for each set of them that reached code reads | what is written there as numbers of the width of the access. What it can be is that and what the file has there. Also the addresses that those cells are read through, which are their owners |
| Effects (later) | each routine | the places that it reads and writes, in terms of its arguments |

1. **Globals follow the program, in SSA form.** Each routine has versions of the globals that it can touch with all that it can call: one at its entry, one for each operation that can write the global, one where several come together, and one behind a test of it. A dispatch counts as a call of all routines that have a packed address. That is fixed before the analysis, from the text, and too much of it costs time and no precision. The versions are beside the text, which does not change. A version is passed on only when it has grown, and a block is visited again only if something that it reads has. A set makes a new version, a call gives versions to the entry of the callee, and those at its exit make the ones after the call. A version also has what the routine itself can have written, and whether it can be as it was at the entry. So a global that a callee does not write keeps the value of each caller, although a routine has one entry for all of its callers. A store to a global through an address that only the analysis finds has no version. If it can write anything, as most such do, one bit for each global and block says that this was done since the version that holds there was made. A set clears it, ways that meet and routines that are called take it from where a run comes from, and a routine has a second one that says whether such a store is in it or in what it calls. So what a caller sets after one call is not lost by what is before another. A store of some value goes to all reads of that global without regard to order. That is sound, but wide. So such stores that the first run finds have versions in the second. A load through such an address gives all that the global ever is. What globals are in routines that do not touch them is made at the end, for `z.globals`. Dispatches that can go to the same routines share one entry and one exit, and so do all whose routines are not known. Of the blocks that wait for a visit, the first is one of a routine that the others call, and in a routine one that comes before the others. So most of what a block takes is there when it is visited. One range for a global in all of the program is not enough: a counter that is stepped, used by a routine that is called, and only then tested would have no bound.
2. **A test limits** the value and what it was read from, on each of its edges, as long as nothing has written there in between. A version keeps the value that it is equal to through joins and through calls that turn out not to write it. Two more things make a test say more:
   * *A property and its object.* A test of what `z.prop` gives limits its object to those that have such a value in that property. For that each object has what the file gives it and all that is written to a property with that number anywhere, and 0 has 0. So a property that is not 0 excludes 0 and all objects without one. It needs `TABLES`, as the `z.prop` does. A nonzero test of `z.propaddr` also restricts the object and property operands to those participating in a matching pair in the object tables. Each operand retains its own projection. With a variable selector the address can be zero or one of the matching property data addresses, even when the selector has no numeric bound.
   * *Equal values.* Two operations that only read, are the same and have equal operands, give the same if nothing is written on any way from the first to the second. A test of one is a test of the other. So it holds for a parent that is read once to look at a property, and once more to pass it on. The analysis versions reads across writes, calls and joins. Reads of a global survive changes confined to the explicit frame. Within a chain of single-predecessor blocks, an explicit local or stack read can also share the value of its reaching write.
3. **Widening.** A value can grow without an end only in a cycle of the flow of values, and only by arithmetic. So the operands of arithmetic in such a cycle, and nothing else, are widened: a bound that moves goes to the next bound that a test or an operation of the cycle sets, or that an operation or a constant has of which the operand is a copy, and then to the end of the type. The bound of a value that depends on the cycle is none, as it moves with it. That is so if the cycle flows to the value, and also if the value itself is bounded by the cycle. The tests that hold at the arithmetic limit the operand again after that. The cycles are found without regard to order. Those within routines and globals come first, as arguments of common routines join most values to one cycle, whose tests say nothing of a counter. The other cycles take only the tests that a value goes to as it is, by calls or by the table at a constant address, but not through what all values share: the arguments and results of dispatches, and memory at an address that is not constant. So there is no number of visits to choose, and the time does not depend on how far a story counts. The first value of an operand is not widened. Arithmetic in cycles waits for the rest of the worklist to settle, so that values entering a cycle along separate paths arrive together. Each round computes all waiting arithmetic from the same snapshot before publishing any results. `reverse=true` reverses the order of ordinary visits for tests.
4. **Tables.** A load whose addresses are known, all in dynamic memory, gives what the file has there and what is written there. A store to known addresses gives its value to each cell of the same width that it can be, its low and high byte to the bytes of the word, and all numbers to any other cell that it overlaps. A `z.copy` with a known end stores 0 if it clears, and else what a load of its source gives, whose cells it reads. It does so by words if its size is that of whole words, and by bytes otherwise. A copy forwards (a negative size) goes by bytes too, as it can repeat its own bytes where the two overlap. A store through a computed address, to a range, or to a watched place by an address waits until nothing else is left to visit: an index that grows without an end is a range on its way there, a base can be near a global on its way, and what is written stays. Loads through computed addresses wait before registering new cells or owners. This also applies to a finite set of addresses, even when each address is visited separately. A base that can be anything in the end can be one address on its way, and cells that are read through an address stay so: a write through that address would go to all of them, and to what overlaps them. Nothing is known of a load that can read
   * the header, or its extension, where the interpreter writes;
   * a global that some instruction names by its number. Its versions have more of it;
   * attributes and relatives of an object;
   * a part of the first word of a property. A load of all of it gives what the property can be.
5. **Writes without a known end** go to the cells that share an owner with the base, or whose owners are not known. For all others that is `BOUNDS`. If it is not known what the base comes from, the write goes to none, which is `NAMED`. Globals, properties and the layout of the objects need the same assumptions. A place among them is one global, the first word of one property, or the layout. If the base comes from an address in such a place, the write goes there too, and `BOUNDS` is only for the others. Without the assumptions such a write goes to all of dynamic memory. So does code that the text does not have, and an operation on objects where the file has no tables of them that are well formed. The buffers of `z.line` and `tokenise` have the room that their first byte says. Where that can be any number, the write has no known end, nor has a `z.copy` of any size. `z.setvar` writes to each variable whose number it can have. If that is all globals, it is assumed to go to none that code reads by its number, which is `NAMED`.
6. **Data of properties.** What `z.propaddr` gives is an address of the data of a property with that number, of any object. An access through a base that comes from nothing else stays in such data, whose addresses and sizes the object tables have (S 12.4). From the start of the data of one object it stays in that. If a part of it could go further, that is `BOUNDS`, and no run comes past a load of which no part is left. But a base that can be 0 can be no address at all, so then a load of which no part is left can read there. If the access has table bounds, this fallback waits for the other incoming bases to arrive. So a list in a property has an end without a test for it. Another table has an end if [bounds](#bounds) finds one: a load, or a store whose address has a range, goes only to what is before it.
7. **Properties.** `z.prop` and `z.setprop` go to the first word of the data, or to its byte. A write through an address goes to the properties whose first word it can reach, so the addresses that `z.propaddr` gives are those of the file. A property that comes after one with a lesser number is never found, as the search ends there. All of this needs the layout of the object tables: the pointers of the objects, and the bytes with numbers and sizes. If a write can go there, nothing is known of any property.
8. **Addresses.** A constant and a word of the file can be the address of a table, and the address of a property is one in its data. Sums, differences and masks of it stay addresses in that table, however little is known of the offset. Products, quotients, shifts and bytes are counts. So a write through a base that nothing bounds still has its tables, and needs `BOUNDS` and not `NAMED`.
9. **Loops over tables.** No range relates a pointer to the count that is stepped with it. So a loop over a table that cannot change is evaluated [turn by turn](#runs-of-loops), which gives all addresses that the pointer can have.
10. **Not covered:** two counters that are stepped together of which only one is tested, where a run does not end within 16 turns. Nor a loop over mutable tables, or one with more than 16 starts outside the counted record case. Nor what a test of an attribute says of an object, nor two reads that are equal although something else is written in between.
11. **Routines are not taken apart** by the constants that they are called with. A dispatch that is not complete can call the original too, with any arguments, and an instruction has one entry in the file of facts for all copies. So what a copy knows is lost where they are joined.

### Runs of loops

For a loop with one entry and one back edge, the analysis recognizes a count read at the start of each possible table in fixed memory. The back edge must pass the count decremented by one and test that it stays positive. The pointer starts at a constant positive offset from that same table and advances by a constant positive stride. Each start contributes just its own records, up to its own count. Every start must have a known positive count and a nonwrapping span. A possible null pointer disqualifies this rule.

A store to a property can have incoming edges on which it only writes back the current value. To recognize these edges the analysis checks equality of the property and the same record field before the store. Any intervening assignment must also write back its tested value. On the other edges a test for a zero word at a parameter plus an offset can exclude a null parameter when that offset in the immutable part of the header contains a nonzero word. The analysis tracks arguments of calls that can pass this test separately. When the table starts come from a property of one such argument, the record values from these calls bound what the store can change. The operands of the store still include all paths.

The general method gives the arguments of the block at the head of a loop as tuples, so that a pointer stays with the count of its own table. Their sets by themselves would pair it with the count of another one, and read past the end.

1. A **root** is a value that the first tuple is computed from by arithmetic and loads: the start of the table, of which both the pointer and the count are. A loop has a run from each number of a root, of which a set has at most 16. If the first tuple is constant, there is one run. If there are several roots, each has its runs, in which the others can be any of their numbers.
2. A turn evaluates what the edges back to the head give, from one tuple. It uses the arithmetic of the analysis, without widening, and the bytes of the file at one address in static memory, which nothing can write. Everything else is what the lattice of values has for it: arguments, globals, results of calls, and loads from dynamic memory. Merges of the loop before its head are among these, as they can be of an earlier time than the root.
3. An edge is taken unless a test on all paths to it says no. So a test of something that is not known takes both sides. Where paths meet within a turn, a value is that of each edge that can be taken.
4. An argument that has several numbers in a turn is not told by the runs from that root, and these start again without it. It is then what comes over the edges, as in any other block.
5. A run ends as each tuple is taken once. If one run has more than 16 tuples, which is more than a set has numbers, no argument is told. The loop is then as without runs.
6. What was read of the lattices is watched, and the runs are made again when it grows. So the roots can have more numbers later, all in the one run of the solver. What was told stays in the set. A run makes no assumption: the values that it takes from the lattices have theirs, and with `basis=true` the needs of its results are found as for any other fact.

The pointers of all runs together can be more than 16 and stay a set, as they are addresses that are known. A load from such a set reads each of them.

The pass is `z-analyze`, after `mem2reg`:

```
mlir-opt --load-dialect-plugin="$Z_PLUGIN" --load-pass-plugin="$Z_PLUGIN" \
    '--pass-pipeline=builtin.module(func.func(mem2reg),z-analyze{open=19328,19336})' story.mlir
```

| Option | Sets |
| --- | --- |
| `assume=NAME,...` | the assumptions that may be made. By default all that are marked in [basis](#basis) |
| `open=PC,...` | instructions of which nothing is assumed |
| `globals=true` | that the globals are written at the start of each block |
| `reverse=true` | the opposite order of visits, to test that facts do not depend on it |
| `basis=true` | that each fact has the assumptions that it needs. The finished run goes on without each of them for that |
| `without=NAME` | that the finished run goes on without an assumption, or for `ALL` without all but `FOUND`, and what still holds then is written, to test the needs |
| `closed=true` | that the analysis fails if one more visit of all that a run came to finds more, to test it |
| `facts=FILE` | that all facts are also written to a [file](facts.md), which needs no MLIR to read |

It writes facts as attributes on the same text:

| Attribute | Of | Says |
| --- | --- | --- |
| `z.in`, `z.out` | an operation | what each operand and each result can be: `#z.numbers<1, 5>`, `#z.range<0 to 510 by 2>`, or `unit` for anything. It is absent if all are `unit` |
| `[@r1, @r2] complete` | a dispatch | the routines that it goes to are these, or none for address 0. If the set also has numbers that are no routine, it needs `FOUND`. Without `complete` the list is empty and nothing is known |
| `z.never` | an operation | no run comes to it, nor to the rest of its block |
| `z.globals` | the first operation of a block | what each of the 240 globals can be there. It is `unit` for one that no reached code reads by its number |
| `z.assumes` | an operation | what was assumed of it |
| `z.from` | a load, a `z.copy`, or an operation that reads the size of a buffer | for each operand that is a base, the addresses that it comes from, if what is known of the result rests on a table. The full range is an address that is not known, and `unit` says nothing of the operand |
| `z.apart` | an operation that writes | for each operand that is a base, the addresses that it comes from, if the write has no known end. It is assumed to miss what `z.from` gives to other addresses, and the watched places that none of its addresses is in. The full range is an address that is not known, whose write is assumed to miss all of it. If a base can be a few numbers, one that is itself in the list comes from itself alone, here and in `z.from`. In both, 65536 plus a number is the data of all properties with that number, and a base that is the start of such data comes from it alone. If a base comes from such data only and `BOUNDS` is assumed, the access is assumed to stay in it |
| `z.ends` | a load, a store or a `z.scan` | the tables that its base is in or comes from, as `#z.end<next 1000 to 1010, 1004 to 65536>`: why it ends, where it starts and ends, and the least and the most that the end can be, as [bounds](#bounds) says. The access is assumed to stay in one of them. It is absent if the range of the index keeps the access in its table or in the header, or if one of the tables has no known end |
| `z.assumes` | the module | all assumptions that the facts rest on. It is empty if nothing is known |
| `z.needs` | an operation | with `basis=true`, a byte for each operand and then for each result. A dispatch has one more for its targets, and an operation with `z.never` only one, for that. It is absent where there is no fact |
| `z.needs_globals` | the first operation of a block | the same for each of the 240 globals |
| `z.without` | the module | for each assumption that a run left out, what that run assumed, and for `ALL` what the one with only `FOUND` did. Each is the finished run that went on without it, and the list is empty if nothing is known then |

An effect is a place or a set of places, and there is no place "anything":

* An address that comes from an argument stays an expression of that argument in the summary of the routine. Each call puts its own arguments in.
* An address that is read from memory is named by the operation that reads it, with the places that the value can come from as far as they are known.
* A dispatch that is not `complete` makes its effects *open*, with its address as the cause.
* A question about a place answers no, yes, or "only if", with the operations and assumptions that the answer hangs on.

### Input and table copies

Line input and tokenisation write the token count and four-byte records. Each record contains a dictionary address, a length and an input offset. An immutable dictionary supplies a finite list of possible addresses. Unknown words can supply zero or leave an existing record untouched. Program writes can still change individual fields. A load of the first header word combines the story version with an unknown flags byte.

When a load and store share an SSA index, each copied field retains its possible values. Equal ranges on independent indices do not imply equality.

### Reaching stores

The equality analysis numbers memory versions at writes and joins. For each load, the solver follows those versions backwards to the last store on each incoming path. It joins the stored values, including their pointer origins, when every path defines the whole cell. A byte store contributes the low byte. A word with one dominating source can also stand for that source in later addresses.

The address comparison keeps the SSA base and scaled index separate from the constant byte displacement modulo 65536. It can skip writes to disjoint fields of the same record even if the record address is unknown. A partial overlap, a possible alias or a path reaching routine entry without a definition leaves the load to the ordinary memory analysis. At a loop join, each symbolic address term must be defined strictly before the join.

Direct calls substitute their own arguments into simple summaries. The solver can forward through a routine that preserves memory or has one unconditional field store and no other shared writes. It can specialize a returned argument or a field read in a routine that preserves memory. An indirect call blocks forwarding across the call. A forwarded word used as the target still participates in dispatch resolution.

For a store through a variable address, the solver processes writes to table cells before revisiting possible overlaps with globals. A possible overlap that remains at closure gives the affected globals the full range.

### User stacks and reductions

A user stack holds the free count in word zero. A pull writes the incremented count and reads the word at that index. The solver follows the slot past writes to the count. Indices 0 and −32768 address the count itself, so the result includes those indices whenever they are possible.

At a call the solver records reaching word stores by their displacement from the free count. A callee can read those slots when its first count comes from routine entry and its pulls use constant displacements from that count. An intervening write that may overlap, a merge without a unique incoming stack, or a caller with no definition for the slot leaves the read to ordinary memory analysis.

When a dispatch loads both its routine and first argument from constant fields of the same immutable record, the solver groups possible records by routine. Each routine receives the union of the arguments in its own rows. This keeps a reduction's operand count paired with its action. The ordinary dispatch applies if the rows cannot be enumerated or a target is missing.

## Bounds

A table starts at an address that the base of an access is, unless that address

* was computed from another base, as a pointer that is stepped through a table is. The address that it comes from is a start.
* lies in what another access certainly goes to, as the entries after a first word and a field of a record do. It is a view of that table. An index that is not constant goes to two entries at least, and one that is multiplied by a constant to a whole record.

How far an access goes from there is derived in this order, and `z.ends` says by which. Of all ends that apply to a table it has the earliest:

* *Range*: the lattice of its index. It needs no assumption about this access. Its basis has those of the writes that the index depends on. `z.ends` leaves it out.
* *Length*: the first byte or word of the table is its length, and code uses it so: as the number of fields of a `z.scan`, or as what bounds an index of the same table by tests on all paths. Only memory that cannot change has one. A first word that is only read is no length.
* *Format*: where the areas start and end that the Standard describes: the globals that the text names by constant numbers, the object tables, the data of properties, the dictionary, static memory, and routines that are reached. It needs `TABLES` too.
* *Next*: the table ends at the latest where the next known one starts.
* *Family*: tables that the same value is an index of have as many entries as the shortest of them. It gives no end if code certainly goes further in one of them, if the index is multiplied, or if the base can be in several tables.
* Otherwise the offset is open, and the fact needs `BOUNDS`.

All ends but *Range* need `NEXT`, or `BOUNDS` for a base that comes only from the data of properties. The least end is as far as accesses with a known index certainly go, and the most is the next end by *Format*. An end that is less than the least is not used. A `z.scan` with a constant count says how long its table is. An access has no end if a known number or range of its base has an address in the header, where no table is. Null, which is 0, is not one: an access through it is also outside of every table.

A count-controlled loop can reveal a vector of word pointers in fixed memory. Its first pointer must immediately follow the vector. Every subsequent pointer must equal the end computed from the preceding block's count, first record offset and loop stride. All counts must be positive and every block must fit in fixed memory. The resulting boundaries require `NEXT`.

In version 6 the LALR parser can index a vector of pointers to reduction records immediately following the dictionary. Each record must name a known routine. The vector must cover every record at a consistent stride, and the following state vector must point inside the state data and end at the final state. Open accesses or a known use beyond the proposed end invalidate this inference. The vector boundary requires `NEXT`.

A cursor can share a value with boolean flags. The analysis retains a separate congruence for values other than zero and one. A successful load rules out the flags for dominated uses only when the displacement from either flag misses every candidate table under the active assumptions. Word indices wrap at 32768. The low bits of the effective address come from both operands even if the access can wrap.

Under `LEGAL`, a successful byte or word access fits in the story's readable window for a load, or in dynamic memory for a store. The analysis restricts operand ranges in `z.in` even when no table is known. It lifts the memory interval through every possible wrap of the signed sum `base + width * index`, subtracts the range of the other term and intersects with the operand's stride. The join of those intervals can still span the full domain. A dominating store also restricts uses of the same pointer through constant displacements and proven copies. A direct call supplies this restriction for a store through an argument if the store dominates every normal return and the routine cannot catch a throw. These restrictions apply to solved operands, leaving table discovery independent of the writable window. These limits do not identify an allocation or establish that an access succeeds.

When the possible bases are enumerated and a structural table bound is active, the analysis can restrict an index range at the access. It solves `start <= (base + width * index) mod 65536 <= end - width` for every relevant base and table, unions the solutions and intersects them with the incoming index. The result in `z.in` is conditional on that access staying in its table. An independent checker must test the actual address against `z.ends` before validating this operand. Opening the access removes its assumption. Source recovery must distinguish this set of permitted indices from a choice of literal fields in the code.

A separate countdown can bound a cursor at the loop header. The decrement must guard every back edge and the initial counter must exclude signed underflow. The summary includes the last test and declines a cursor range that could wrap.

The first solve has no inferred ends. After writes stabilize, the solver infers bounds for the next solve. The solver keeps the previous intervals for an access if its ordered table starts change or an interval grows. It repeats when a new access gains a bound or an interval shrinks. The number of operations and the address space are finite, so this process terminates. For example, bounding a vector of pointers can reveal the base of another table and allow its loads to be bounded on the next solve. In each refinement

* a load reads only what is in its tables;
* a store whose address has a range writes only there, and then `z.apart` has nothing of it;
* a wrapping store uses its inferred table limits when available. With only format boundaries it uses the reads that share its origins under `BOUNDS`;
* an access whose base comes from more addresses than the preceding run found has no end.

A newly resolved base can reveal a write previously assumed to miss. If refinement loses the solution or opens a previously resolved dispatch, the solver restores the preceding bounds and writes, replays that solve and stops refining. When the first refinement fails, `z.ends` still reports the independently inferred bounds for diagnostics.

What runs touch never sets a bound, as other inputs can reach further. Runs check the bounds instead: an access outside a range is an error of the lift or of an assumption, and one past the end of its table breaks `NEXT` for that instruction. With its address in `open` it has no ends, and its tables keep only those by *Format* for all others. A changed state of an [exploration](vm.md) can lie outside the facts from its start, so that it only gives leads.

An open access is not a failure to be tuned away. A buffer that tells `read` a larger size than it has, or a list that is appended to without a test, has no bound, and the report says which test is missing.

## Basis

All facts of a run rest on the set of the module, which has each assumption that any of them used. That is sound, but says more than one fact needs. With `basis=true` the finished run **goes on** without each assumption of that set, and without all but `FOUND`: all blocks that it came to are visited again without the assumption, and what grows is passed on until nothing changes. Then the states of the finished run are put back for the next one. No value carries a set of assumptions, as a fact can also rest on a write that is assumed not to be there.

A fact needs an assumption if it does not survive when that is taken away from the finished run. Where the run has gone on to, one more visit of any block changes nothing. So all that is found there holds without the assumption, and a fact that is still there does not need it. It is not said that no other run finds the fact without the assumption: what the finished run had found on its way stays, and a write to a global that is only found now goes to all reads of it without regard to order. So a fact can need more than a run from the start would say. The need is a bit in its byte:

| Bit | Set if the fact |
| --- | --- |
| 1, 2, 4, 8, 16, 32, 64 | needs `TABLES`, `BOUNDS`, `NAMED`, `INTERRUPT`, `REFERRED`, `FOUND`, `NEXT` |
| 128 | needs at most `FOUND`. Of the others only 32 can be set with it. MLIR prints it as -128 |

* A byte of 128 is a fact that rests on `LEGAL` alone, or also on `FOUND` if `ALL` in `z.without` has it and the run did not. What can be anything has this too.
* A byte of 0 is a fact that `FOUND` is not enough for, although it needs no other assumption by itself: one of several is enough.
* Without one assumption a run can make another one instead, which the whole run did not. So a fact that does not need an assumption rests on what `z.without` has for it. If that has `NEXT`, the ends of tables are those of the finished run, which `z.ends` has.
* Every fact rests on `LEGAL`, as nothing is known after a rule is broken.
* If an instruction breaks an assumption in play, the facts that do not need it stay. For those that do, a run with `open` says what is left.

The analysis makes those that are marked with *.

| Assumption | The fact holds if |
| --- | --- |
| `LEGAL` * | the run breaks no rule of the Standard. A machine can go on after it, as Beyond Zork does when it asks for a property of what is no object, and nothing is known from there |
| `TABLES` * | object tables are well formed and nothing else overlaps them |
| `NEXT` * | an access stays in the tables that its base is in or comes from, whose ends [bounds](#bounds) derives |
| `BOUNDS` * | an access through a table's base stays in the table. The analysis needs that of one through the address of a property, whose data has a size, and of others only that a write through a base that comes from known addresses writes to no watched place but those that these addresses are in. Watched are the globals and properties that code reads by their numbers, the layout of the object tables if a fact rests on it, and what is read from tables through other addresses. Published stories break this, so the fact names the accesses that it is assumed of |
| `NAMED` * | a write through a base of which neither the range nor the tables that it comes from are known writes to no watched place, and a `z.setvar` whose number can be that of any global to no global that code reads by its number |
| `INTERRUPT` * | no routine that the interpreter calls comes in between, where the routine of a timer or of a new line is not known |
| `REFERRED` * | an open dispatch goes to a routine whose packed address is a constant in reached code, or a word at any address before the first routine. A word that has a byte of an object entry, of the short name of an object, or of the number and size of a property does not count: those are no addresses of routines |
| `FOUND` * | the code that runs is in the text: a dispatch goes to a routine that the lift has, and no run goes past `z.jump` |
| `CANDIDATE` | a routine that only the sweep found, and that nothing names, is code |
| `INITIAL` | a value of the story file was not changed by a write that could not be excluded |
| `OBSERVED` | it is true of the runs seen, and known only from them |

An assumption is an input of the analysis. It is on for the whole run. Without `FOUND` where it is needed, or without `INTERRUPT`, nothing is known of any value, as other code can run at any point. A run of the machine that breaks an assumption takes it off the accesses concerned, and the analysis runs again.

Whether a story has code or strings in dynamic memory is one flag of the story, not an assumption of each fact.

## Checks

| Check | Finds |
| --- | --- |
| `tests/pcode.rs`: each instruction in each version on edge values, against the virtual machine. The evaluator in `tests/common/shadow.rs` reads the text and is the only other place that states the meaning | Wrong meaning |
| `tests/pcode.rs`: in step with the virtual machine on real stories, with values of locals and stack, calls, and writes in order | Wrong merges, lost code |
| `tests/pcode.rs`: generated programs with every operation and kind of operand in versions 3 to 8, against the virtual machine | Meanings that no story uses |
| `tests/mlir.rs`: the verifier on all lifted stories, also with slots promoted, and the examples of `mlir/tests` for what it refuses, effects and ranges | Text that MLIR does not take |
| `tests/mlir.rs`: exact facts of the small examples in `mlir/tests/analysis.mlir`, without `NEXT` and with only `FOUND`, and exact ends in `mlir/tests/ends.mlir` | Facts that are too wide or too narrow |
| `tests/mlir.rs`: random tables in static memory, whose loop has exactly the addresses and words of their entries, and in dynamic memory, played in both | Runs of loops that leave out or add a turn |
| `tests/mlir.rs`: an object that is moved to each other one, whose properties are tested. The parent that is read after that is exactly one of those that pass, and any if the object was moved again | Tests of properties that say too little or too much of an object |
| `tests/mlir.rs`: the examples, the fixtures and random stories with the order of visits reversed | Facts that depend on that order |
| `tests/mlir.rs`: the same and stories whose routines share globals, with `closed=true`, also after each assumption is taken away | A change that is not passed on to what reads it |
| `tests/mlir.rs`: random stories whose routines share globals through calls, dispatches, throws and addresses that are not known, played with and without `BOUNDS` and `NAMED` | Writes that are lost on the way from one routine to another |
| `tests/mlir.rs`: exact needs in `mlir/tests/basis.mlir`, and those of fixtures, random and published stories, stories whose routines share globals, and random tables, against what still holds when the run goes on without each assumption. All of these runs are closed: one more visit, with each effect as if it were the first time, changes nothing | A basis that names too little or too much |
| `tests/mlir.rs`: fixtures, random and published stories played with their facts. The evaluator looks whether each operand, result and global is in its fact, whether a dispatch goes to one of its targets, and whether what is assumed of each instruction holds. An access that is assumed to stay in a table or in the data of a property breaks that if it leaves it. A write that hits what a fact read from a table or a watched place, and that `z.apart` says it misses, breaks it too. One that breaks an assumption is analyzed again with `open`. `Z_STORIES=a.z3:b.z5` adds stories | Unsound facts, and assumptions that stories break |
| `tests/mlir.rs`: the [file of facts](facts.md#checks) against the text, for fixtures, random and published stories | A file that says something else |
| `tools/mutate.py`: mutations of the lift, of the analysis, and of the file of facts | Tests that prove nothing |
| Later: each `InferIntRangeInterface` against the values of its operation on all bytes and on edge values | Ranges that are too narrow |
| `tests/mlir.rs`: the resources that each operation reads and writes, against a table of their own | Missing effects |
| Later: the effects of each summary against the reads and writes that an observer reports | Missing effects of a call |
| The share of open effects in each story, by cause | Loss of precision |
| All stories of the manifest with one command and no settings | Rules that fit only the stories that they were made from |

The runs in step end where a routine in dynamic memory is called or a jump goes to an address that a value gives, as p-code is about code that does not change and that the lift found.

## Order of work

1. Done: the lift to text in Rust, with the verifier of the dialect and the runs in step with the machine. It is of use without any analysis.
2. Done: the analysis in the plugin with the lattices of reached, value and state, with widening, and folding.
3. Done: the values of properties and of other tables, the ends of tables, the targets of dispatches, and the basis of each fact. Not done: what the [method](#analysis) lists as not covered.
4. Done: the [file of facts](facts.md) and its reader, for programs without MLIR.
5. Begun: an interpretation above the facts, which names [idioms](idioms.md) of the source. The exits and the grammar are done.
6. Effects and summaries, for the questions that other programs ask.

## Adaptive recovery

The LLVM 22 plugin registers `z-recover` as a module pipeline. On the output of `dezorkify pcode`, it writes [format 1.2 facts](facts.md#initializer-roles). Set `Z_PLUGIN` to the [built plugin](../README.md#linux-installation) for these commands.

```sh
dezorkify pcode story.z5 > story.mlir
mlir-opt --load-dialect-plugin="$Z_PLUGIN" --load-pass-plugin="$Z_PLUGIN" \
  '--pass-pipeline=builtin.module(z-recover{facts=a.json trace=true},z-recover{facts=b.json trace=true})' \
  --mlir-timing story.mlir -o /dev/null
cmp a.json b.json
```

* Preparation caches the check for promotable slots in the module analysis manager. Only a module that still has slots enters the nested function pass manager for `mem2reg`.
* The module analysis manager owns dominance, equality and loop information. Dynamic writes and inferred table ends can require another solve on the same structure. A refinement that opens an earlier complete dispatch triggers rollback. The solver schedules dependent operations through its existing queues.
* A preserved solution key covers assumptions, open instructions, globals, order, basis, closure checking and omitted assumptions. Repeating with only a different destination or tracing setting reuses the solution. Changing inputs replaces the cached solution. Solver results live in a side table. Equality ignores generated attributes and retains semantic attributes. Passes that change the program must invalidate the solution and any dependent analyses.
* A facts destination requests the role analysis. The backward worklist joins address requirements and numeric uses across SSA copies, block arguments, selects, calls and returns. A new requirement propagates only when the set grows, including through recursive calls. During the final forward traversal the solver records the spans of word reads and marks bytes reached by writes or other reads. Role inference joins these spans with SSA demands, blocking mixed uses and overlapping reads. Export reads the same cached solution for JSON and replaces owned IR annotations, including dispatch targets. It preserves the analyses.
* `trace=true` prints solver visits, restarts, rollbacks, changed operations, word counts and conflicts to stderr. Use `reverse=true` to force a different schedule and `closed=true` to check closure. Use a fresh invocation to check the result of changing assumptions.

The pipeline defaults to `globals=true basis=true`. Standalone `z-analyze` retains its existing defaults. Structural transformations beyond slot promotion remain outside this pipeline. Role demands do not feed speculative types or bounds back into the forward solve.

## ZIL recovery

`zil` and `roundtrip` use a private lift with one entry block per instruction. An instruction can span several blocks. The function attribute `z.source` records the address after each instruction in entry order. The writer runs `builtin.module(z-recover{facts=facts.json globals=false basis=true})` to retain the assumptions behind [initializer roles](facts.md#initializer-roles) while omitting per-block global snapshots.

The plugin projects the MLIR control-flow graph into reverse postorder and uses `DominanceInfo` to identify immediate dominators. An edge to an earlier or equal node makes the graph irreducible if its destination does not dominate the source. The writer uses this result to select its loop representation. It still checks the projected edges against instruction encodings, since return branches and shared tails need source locations.

The private lift records local reads, definite writes, stack demand, consumed operands and stack results in `z.frame` before slot promotion. Each instruction occupies five entries in the order of `z.source`. The plugin propagates live local masks backwards over the projected edges and connects adjacent stack producers to consumers. A join ends an expression. Calls with no SSA users can still supply a physical stack slot to a later discard. Omitting the result requires zero demand at every successor and a promoted frame. The call itself always executes. A child or sibling lookup that feeds only a branch test can omit its stack store under the same demand check. A two-arm conditional with a single promoted stack result can become a value-producing COND when its guard and both arms preserve evaluation order.

The equality analysis retains operand alternatives for neutral integer operations and idempotent bitwise operations. It propagates representatives in dominance order and treats block arguments as leaves. The rules only contract expressions, so one traversal closes this set of equalities. They do not rewrite the solver's memory versions or change the control-flow graph. A read with intervening writes cannot use a previous memory version. The writer checks stack consumption and literal spelling before extracting a cheaper form.

## Initial memory accesses

For an entry point with no arguments, the solver follows the deterministic
prefix from the story image. Direct calls get separate SSA environments and
share one byte image with their caller. Loads, stores and globals use that
same image, including overlaps. Branches pass their selected operands to the
next block. The solver records the first effective address of each memory
instruction in `z.start_address`. It retains the ordinary `z.in` facts for
all visits, including calls back into the entry routine.

An unsupported operation, interpreter-owned header access or unknown value
ends the prefix. The work allowance is one operation per byte of input to
bound nonterminating code. Missing addresses convey no information.
