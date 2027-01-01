# Virtual machine

Specification of the Z-machine that solvers and analyzers run in parallel. It covers versions 3 to 8 and builds on the [decoder](decoder.md). S cites the [Z-Machine Standards Document 1.1](https://inform-fiction.org/zmachine/standards/z1point1/index.html). The [provenance rules](decoder.md#provenance) of the decoder hold here too: no other interpreter is read.

## Shape

```text
Story -> Program (immutable, Arc, one for all threads)
           |-- Machine (one for each worker, reused)  <-- restore -- Snapshot (shared pages, Send + Sync)
           `-- decoded code, strings, dictionary index
```

* **Program** holds what no run changes. Code in static and high memory cannot change, so each instruction there is decoded once, at first use, into a form that names its handler and has its operand kinds resolved. Threads share it without locks on the path of a decoded instruction. Code that starts in or reaches into dynamic memory is decoded each time it runs. Strings outside dynamic memory are decoded once if nothing in dynamic memory changes their meaning, which the abbreviation table can. The dictionary of the header has an index when it is in static memory.
* **Machine** has the 64 KB that 16-bit addresses reach as one flat array, so that a data access by a 16-bit address needs no check but the one for writes at or above static memory and the one for the end of a short story. Locals and evaluation stacks of all frames share one array. A machine allocates nothing while it runs, apart from growth of its output, undo states and stacks.
* **Snapshot** has dynamic memory as pages of 256 bytes behind `Arc`. Pages that did not change are shared with the snapshot that the machine last took or restored. A machine marks the pages that it writes. `restore` copies only pages that are marked or that differ in identity, and `snapshot` allocates only marked pages.

## Library

```rust
impl Program {
    pub fn new(story: Story) -> Arc<Program>;
    pub fn uncached(story: Story) -> Arc<Program>;   // decodes every instruction each time it runs
    pub fn story(&self) -> &Story;
}
#[derive(Clone, Debug)] pub struct Config {
    pub seed: u32, pub columns: u8, pub rows: u8,
    pub interpreter: u8, pub interpreter_version: u8,
    pub text: bool,         // false drops printed text of the screen without decoding strings for it
}                           // Default: 1, 80, 24, 6, b'F', true
impl Machine {              // Send
    pub fn new(program: Arc<Program>, config: Config) -> Machine;
    pub fn run<O: Observer>(&mut self, observer: &mut O, budget: u64) -> Stop;
    pub fn give(&mut self, input: &Input) -> Result<(), InputError>;
    pub fn take_output(&mut self) -> Output;
    pub fn snapshot(&mut self) -> Snapshot;
    pub fn restore(&mut self, from: &Snapshot) -> Result<(), InputError>;
    pub fn reseed(&mut self, seed: u32);     // as if this seed had been given at the start, before any draw
    pub fn choose(&mut self, draws: &[u16]); // results of the next draws, before the generator is used
    pub fn poke(&mut self, address: u32, bytes: &[u8]) -> Result<(), InputError>;   // dynamic memory, all or nothing
    pub fn pc(&self) -> u32;                 // of the next instruction, or of the pending input instruction
    pub fn steps(&self) -> u64;              // instructions run since `new`; `restore` leaves it alone
    pub fn draws(&self) -> u64;              // results of `random` with a positive range since `new`, in the same way
    pub fn objects(&self) -> Objects<'_>;    // as they are now
    pub fn memory(&self) -> &[u8];           // dynamic and static memory, at most 64 KB
    pub fn global(&self, variable: u8) -> u16;   // 16 to 255
    pub fn frames(&self) -> Vec<Frame>;      // outermost first
}
pub struct Frame { pub routine: u32, pub resume: u32, pub store: Option<u8>, pub arguments: u8,
                   pub locals: Vec<u16>, pub stack: Vec<u16> }   // routine: header address, 0 for the outermost before version 6
#[derive(Clone, Debug, PartialEq, Eq)] pub enum Input { Line(String), Ended(String, u8), Key(u8), Timeout }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Stop {
    Line { timer: Option<Timer>, room: u8, typed: u8 }, Key { timer: Option<Timer> }, Quit, Budget, Observer, Fault(Fault),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Timer { pub tenths: u16, pub routine: u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Fault { pub pc: u32, pub kind: FaultKind }
#[derive(Clone, Debug, Default)] pub struct Output { pub text: String, pub upper: Vec<String>, pub transcript: String,
                                             pub windows: Vec<(u8, String)> }   // version 6: all text by window, in order
impl Snapshot {             // Clone, Send, Sync, Eq, Hash
    pub fn hash(&self) -> u64;               // of all that Eq compares
    pub fn memory_hash(&self) -> u64;        // of dynamic memory alone
    pub fn memory(&self) -> Vec<u8>;         // dynamic memory
    pub fn hash_without(&self, mask: &Mask) -> u64;
    pub fn same_without(&self, other: &Snapshot, mask: &Mask) -> bool;
    pub fn changes(&self, other: &Snapshot) -> Vec<Range<u32>>;   // of dynamic memory: in order, apart from each other
    pub fn shared_pages(&self, other: &Snapshot) -> usize;   // pages that are the same allocation
    pub fn objects<'a>(&self, program: &'a Program) -> Result<Objects<'a>, InputError>;
}
impl Objects<'_> {          // reads memory and never faults: 0, false, None or nothing for what is no object
    pub fn count(&self) -> u16;              // of the story file. The first is 1
    pub fn parent(&self, id: u16) -> u16;    // and `sibling` and `child`
    pub fn attribute(&self, id: u16, number: u16) -> bool;
    pub fn attributes(&self, id: u16) -> &[u8];      // 4 bytes in version 3 and 6 later, attribute 0 in the highest bit
    pub fn property(&self, id: u16, number: u8) -> Option<&[u8]>;   // of the object itself, without the default
    pub fn name(&self, id: u16) -> String;
    pub fn get(&self, id: u16) -> Option<Object>;
}
impl Mask {                 // Clone, Send, Sync. What a comparison leaves out
    pub fn new(ranges: &[Range<u32>], random: bool) -> Mask;   // addresses, and whether the generator and the chosen draws
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum InputError {
    Unexpected,             // the story does not wait for this
    Story,                  // the snapshot is of another story
    Long,                   // the line has more letters than there is room for
    Address,                // not in dynamic memory
}
#[derive(Clone, Debug)] pub struct Job<'a> {
    pub from: &'a Snapshot, pub input: Option<Input>, pub seed: Option<u32>, pub draws: &'a [u16],
    pub pokes: &'a [(u32, &'a [u8])],
}                           // applied in the order pokes, seed, draws, input. `Job::new(from)` has none of them
pub struct Outcome<O> { pub stop: Stop, pub snapshot: Snapshot, pub output: Output, pub steps: u64, pub draws: u64,
                         pub observer: O }
pub fn run_batch<O: Observer + Default + Send>(program: &Arc<Program>, config: &Config, jobs: &[Job], budget: u64)
    -> Vec<Result<Outcome<O>, InputError>>;  // in the order of the jobs
pub fn run_batch_with<O: Observer + Send>(program: &Arc<Program>, config: &Config, jobs: &[Job], budget: u64,
    observer: impl Fn(usize) -> O + Sync) -> Vec<Result<Outcome<O>, InputError>>;   // an observer for each job by its place
```

`Fault` implements `std::error::Error` and shows the address in hexadecimal. `Input::Line` ends with the return key. `Input::Ended` names the ZSCII code of the key that ended the line.

### Goals and coverage

```rust
pub enum Goal { Word { address: u32, value: u16 }, Changed(Vec<Range<u32>>), At(u32) }
pub struct Plan<'a> { pub config: &'a Config, pub budget: u64, pub goal: Option<&'a Goal>,
                      pub known: Option<&'a Pcs>, pub cancel: &'a AtomicBool }
pub struct Row { pub stop: Result<Stop, InputError>, pub snapshot: Snapshot, pub output: Output,
                 pub pc: u32, pub steps: u64, pub draws: u64, pub fresh: u32 }
pub struct Turns { pub rows: Vec<Row>, pub fresh: Pcs }
pub fn run_turns<'a>(program: &Arc<Program>, plan: &Plan, count: usize, job: impl Fn(usize) -> Job<'a> + Sync)
    -> Option<Turns>;   // None if it was cancelled
pub fn poke_all<'a>(program: &Arc<Program>, config: &Config, snapshots: &[Snapshot], addresses: &[u32],
    values: impl Fn(usize) -> &'a [u8] + Sync) -> Result<Vec<Snapshot>, InputError>;
impl Seen {             // the states that a search has met
    pub fn new(mask: Mask) -> Seen;
    pub fn with_hash(mask: Mask, hash: fn(&Snapshot, &Mask) -> u64) -> Seen;
    pub fn add(&mut self, snapshots: &[Snapshot]) -> Vec<bool>;   // whether each is new. Of equal ones the first is
    pub fn len(&self) -> usize;
}
pub fn unique(snapshots: &[Snapshot], mask: &Mask) -> Vec<usize>;   // the first place of each that differs
pub enum Prompt { Line, Key, Quit, Fault, None }
impl Snapshot {         // without a machine
    pub fn prompt(&self) -> Prompt;
    pub fn pc(&self) -> u32;
    pub fn byte(&self, program: &Program, address: u32) -> Option<u8>;   // dynamic and static memory
    pub fn word(&self, program: &Program, address: u32) -> Option<u16>;
    pub fn global(&self, program: &Program, variable: u8) -> u16;
    pub fn score(&self, program: &Program) -> Option<i16>;
}
```

A batch has one machine for each thread. What a job writes belongs to its thread, apart from the counts of references to pages that its result shares with other states. The results of a large batch take long to drop on one thread: `rows.into_par_iter().for_each(drop)` uses all, as the Python package does.

`run_turns` makes each job when a thread is free for it. A job that meets the goal has `Stop::Observer`. The goal is checked after each instruction that wrote what it depends on, also after `restart` and `restore_undo`. `Word` is met when the word was another one before that instruction, and `At` before the instruction there runs. A job without an input that starts at the goal goes on. `fresh` counts the instructions that are not in `known`, and `Turns::fresh` has them all. Without a goal and `known`, jobs run without an observer. When `cancel` is set, the batch ends soon, also within a job.

### Repeated input

```rust
pub fn repeat(program: &Arc<Program>, config: &Config, from: &Snapshot, lines: &[&str], key: u8, turns: usize, budget: u64) -> Repeated;
pub struct Repeated { pub turns: Vec<Turn>, pub end: End, pub last: Snapshot }
pub struct Turn { pub changes: Vec<Range<u32>>, pub text: String, pub draws: u32, pub restarts: u32,
                  pub frames: u32, pub steps: u64, pub stop: Stop }   // changes: against the state before the turn
pub enum End { Repeats { tail: usize, period: usize }, Quit, Fault(Fault), Budget, Turns, Refused(InputError), Cancelled }   // Cancelled: only `repeat_until`, which takes a flag to end it
impl Machine { pub fn score(&self) -> Option<i16>; }   // version 3 score games, S 8.2.3.1
```

`repeat` gives a line prompt the next of `lines`, from the start again after the last, and a key prompt `key`. A turn is one input. A state is a snapshot together with the place in `lines`. The machine is deterministic, so the first state that comes again proves all later turns: `tail` turns come before it and `period` turns go round. Hashes only find candidates, and equality decides. Undo levels count too, unless no turn between the two states ran `restore_undo`. What the upper window shows is left out, as no later run depends on it. Timers do not fire. The result holds for this start, these inputs and these draws only. `Quit` and `restarts` are exact, and `last` has the frames at the end, which tell endings apart. What an ending means to a player is not known. `repeat` runs as the job of a batch would, so many can run in parallel.

`dezorkify repeat STORY --line=TEXT ... [--key=N] [--inputs=FILE] [--turns=N] [--budget=N] [--json]` plays the inputs first and then repeats. It prints the turns that differ from the one before, and the end. JSON output has a line for each of these turns, `{"turn": 1, "stop": "line", "steps": 1, "draws": 0, "restarts": 0, "frames": 1, "changes": [[100, 102]], "text": ""}`, with the end of a change exclusive, and one for the end: `{"end": "repeats", "turns": 3, "tail": 1, "period": 2, "error": null}`. `end` is one of `repeats`, `quit`, `fault`, `budget`, `turns` and `refused`. A fault or a refused input gives exit status 1.

### Observers

```rust
pub trait Observer {
    const STEPS: bool = false;    // call `step`
    const MEMORY: bool = false;   // call `read` and `write`
    const FLOW: bool = false;     // call `call`, `leave`, `branch` and `random`
    fn step(&mut self, _machine: &Machine, _pc: u32) -> bool { true }   // before each instruction; false stops before it
    fn read(&mut self, _pc: u32, _address: u32, _size: u8, _value: u16) {}
    fn write(&mut self, _pc: u32, _address: u32, _size: u8, _old: u16, _new: u16) {}
    fn reset(&mut self, _pc: u32) {}      // with MEMORY: `restart` or `restore_undo` replaced dynamic memory
    fn call(&mut self, _pc: u32, _routine: u32, _arguments: &[u16]) {}
    fn leave(&mut self, _pc: u32, _resume: u32, _value: Option<u16>) {}
    fn branch(&mut self, _pc: u32, _taken: bool) {}
    fn random(&mut self, _pc: u32, _range: i16, _value: u16) {}
}
```

`()` observes nothing and a pair of observers is an observer. The constants select code when it is compiled, so a hook that is off costs nothing. A run that an observer stopped goes on with the next `run`, which does not ask about the same instruction again. Reads and writes are those of data by instructions, including globals, objects, properties and the tables of input, and not fetches, stack, locals or text. A `read` is made for all bytes of dynamic memory that the result of an instruction depends on, including those that it passes on its way along a list of properties or siblings. A store counts as a write also when it leaves the value as it was. `call` is made for a routine that is entered, not for a call of address 0.

These rules let an observer keep the last writer of each address and the stack of calls:

* Every change to dynamic memory is a `write` or part of a `reset`. That includes output stream 3 with its length word, `copy_table`, `encode_text`, `tokenise`, and the text and parse buffers of an input instruction. Input changes memory within the next `run`, at the address of the input instruction, and not in `give`. Fields that the interpreter sets in the header are a `write` when an instruction causes them.
* An instruction that faults makes no `write`, `reset`, `call` or `leave`. What it read before the fault may have been reported.
* `call` and `leave` are balanced. `leave` has the value that the routine returns, also when the call discards it. `throw` makes a `leave` for each frame that it ends, innermost first, with the value on the last and `None` on the others. The `call` of a timer routine has the address of the pending input instruction, and its `leave` resumes there. `restart` and `restore_undo` replace the frames without a `leave`.

`Coverage` implements `Observer` and `Default`: `executed(&self) -> impl Iterator<Item = u32>` in order of address, `calls(&self) -> &BTreeSet<(u32, u32)>` of call site and routine, and `merge(&mut self, &Self)`. It marks an instruction in constant time.

## Behaviour

1. `run` goes on until the story waits for input, stops, breaks a rule, or has run `budget` more instructions. It never blocks and never panics on any story. `Stop::Budget` is resumable, and splitting a run into pieces changes nothing.
2. `give` is an error when the story waits for another kind of input or for none, and changes nothing then. `Timeout` runs the timer's routine to its end and goes back to waiting, or ends the input when the routine returns true. The timer routine runs within the next `run`, under its budget and observer. In `Stop::Line`, `typed` is the number of letters that the text buffer has already, which version 5 and later allow and which the new line follows, and `room` is the number that can be added. `give` refuses a longer line.
3. Everything a run does follows from the snapshot, the input and the configuration. `restore` and `run_batch` refuse a snapshot of a story with other bytes, and `restore` changes nothing then. A snapshot has the undo states, which share pages with it. A snapshot of an uncached program of the same story is accepted.
4. Random numbers follow Frotz, so that runs can be compared. The state is a `u32`, at first the seed. A draw sets it to `state * 22695477 + 1` and takes bits 16 to 30 as `r`. `random n` for positive `n` stores `r mod n + 1`. `random 0` sets the state to the seed. `random -n` with `n` from 1000 sets the state to `n`. Below 1000 it starts the sequence 1, 2, ... n, 1, ..., taken mod the range and plus 1 as in `(counter mod range) + 1` with the counter from 0. A seed of 0 is taken as 1. A draw that `choose` gave replaces the next result of `random` with a positive range `n`: `d` from 1 to `n` is the result, and any other `d` becomes `(d - 1) mod n + 1`, with 0 as 65536. It does not advance the generator. `choose` replaces draws that are left, `reseed` and `random` with 0 or less leave them, and snapshots have them.
5. `save` and `restore` to files report failure. `save_undo` and `restore_undo` work, with at least 8 levels. `restart` works and does not reset the random numbers. `verify` tells the truth. `piracy` branches.
6. Output stream 3 nests to 16 levels. Stream 2 goes to `transcript`. Stream 4 is dropped.
7. `text` is what goes to the lower window, unwrapped, with `\n` for ZSCII 13. `upper` is the upper window as rows without trailing spaces, as it is when the output is taken. In version 3 the status line is not in `upper`. In version 6 text of window 0 is `text`, `windows` has the text of all windows, where text that follows other text of the same window joins it, and picture, mouse and menu operations have no effect: `picture_data` does not branch, `make_menu` does not branch.
8. The header is set as S 11 asks: columns, rows, interpreter number and version, standard revision 1.1, and flags of what is there: styles, fixed font, timed input, undo, split windows and status line. Colours, pictures, sound, mouse and menus are not. Requests that are not granted are cleared in Flags 2. The transcript and fixed-pitch bits of Flags 2 survive `restart` and `restore_undo`.
9. Division by zero, a stack that is empty, a call to no routine, a write outside dynamic memory, a read outside the story, or an illegal opcode is a fault at the address of the instruction. A fault leaves dynamic memory as it was before the instruction. Object 0 is no fault: tests on it are false, its relatives are 0, and changes to it do nothing. The same holds for an attribute out of range, which a published story sets (S 12).
10. Equality and hash of snapshots cover all that a later run depends on, apart from undo states and what is shown in the upper window. Two equal snapshots can thus differ in what `restore_undo` does. A mask leaves out more. Addresses that a mask names beyond dynamic memory have no effect. The cost of a masked hash depends on the number of pages that the mask touches, as other pages have their hash already. The step count does not count.
11. Routines that the interpreter calls are the one of timed input (rule 2) and the newline interrupt of version 6 (S 8.8.3.2.2). As text is not wrapped, only a printed ZSCII 13 counts as a new line for it. Its `call` has the address of the instruction that prints. No sound plays, so none ends and the routine of `sound_effect` is not called.
12. Where the Standard leaves a choice, these hold, for this machine and for any other reading of the code:

| Case | Result |
| --- | --- |
| The address of `loadw`, `loadb`, `storew` and `storeb` | `base + 2 * index` or `base + index`, modulo 65536 |
| The address of the entry of an object that there is not, as a published story asks for | as for any other, modulo 65536 |
| `log_shift` by more than 15 places | 0 |
| `art_shift` right by more than 15 places | 0 or -1, by the sign |
| `-32768 / -1` and its remainder | -32768 and 0 |
| `get_prop` of a property longer than 2 bytes | its first word |
| An instruction that names variable 0 when the stack is empty | a fault, also when it only replaces the top |
| `push_stack` | stores at the word whose number is the count of free places, then lowers the count |

## Compiled code

`Program::new` may translate hot code to machine code, once for all machines and threads that share the program. `Program::interpreted` never does, and `Program::uncached` stays the reference.

* The interpreter alone defines the meaning of an instruction. Compiled code handles the plain case. For everything else it leaves *before* the instruction, with the state as the interpreter would have it, and the interpreter runs that instruction. Such cases are a fault, input, output that has an effect, a full stack, a write to the header, and code that can change.
* Stops, step counts, memory, frames, snapshots, output and draws are the same with and without it, for each budget. A budget that ends within compiled code ends at the same instruction.
* The unit is a region: the part of a routine that has run, and the routines that it calls most for their size, until the region has twice the instructions. A call within a region still writes its record and its locals, so the interpreter can take over at each instruction.
* Steps and the room for stack and calls are checked at entries and at each round of a loop, for all that can come until the next check. If there is not enough, the interpreter goes on.
* Text has no effect when the machine and its observer do not keep it, and printing then costs almost nothing. A run that keeps text leaves its prints to the interpreter.
* Only code in memory that cannot change is compiled.
* Observers that ask for events run in the interpreter. An observer that asks for none runs compiled code.
* All `unsafe` code is in one module. It states what it relies on, and nothing outside can break that.
* Only x86-64 has a translator. Elsewhere, or if it fails, the program is interpreted.
* No thread that runs a story waits for the translator. One thread for each program translates, started when code first gets hot, and the others interpret until the code is there. It has a low priority. While it has work it still takes time from players if all processors are busy, which only long runs earn back. `Program::interpreted` suits a program for a short run. It ends with the program, and dropping a program does not wait for more than the region in work.
* `Program::compiled(story, after)` sets how often an instruction runs before it is hot, and `Program::machine_code` tells how many bytes there are. `bench --interpreted` measures without the translator.

## Exploration

```rust
pub struct Exploration<'a> { pub config: &'a Config, pub budget: u64, pub players: usize, pub turns: usize, pub rounds: usize,
                             pub inputs: &'a [String], pub cancel: &'a AtomicBool }
pub fn explore(program: &Arc<Program>, plan: &Exploration, step: impl Fn(usize, usize, usize) + Sync) -> Option<Explored>;
pub struct Explored { pub sides: Vec<Reached>, pub left: Vec<Side>, pub faults: Vec<Broken> }
pub struct Side { pub pc: u32, pub taken: bool }                            // one way that a branch can go
pub struct Reached { pub side: Side, pub way: Way, pub state: Snapshot }    // after the turn that took it
pub struct Broken { pub fault: Fault, pub way: Way }
pub struct Way { pub seed: u32, pub inputs: Vec<Input>, pub changes: Vec<Change> }
pub struct Change { pub turn: usize, pub step: u64, pub address: u32, pub old: Vec<u8>, pub new: Vec<u8> }
```

`explore` takes sides of branches that play does not, by changes of the live state.

1. Players start at the beginning, each with a seed of its own. They give `inputs`, then random lines made of words of the dictionary. A turn is kept for each side that they take.
2. In each round, a kept turn that comes to a branch runs again for the side that nothing took. It is traced from which cells of memory the test comes, through locals, the stack, arguments and results. One cell is changed just before the instruction that reads it, to values near the constants that it is compared with, until the branch goes the other way.
3. Play goes on from there for a few turns, and the sides that it takes first are kept for the next round.

A way gives all that leads to a state: `Change::step` instructions of the turn after `Change::turn` inputs run before the change. The result is the same for each number of threads. `step` gets the number of the round, 0 for the players, the jobs of it that are done, and all of them.

**A way without changes is one that a player can go. A way with changes is only a lead**, as the state may be one that no player can come to. A global that no known instruction names as its result is never changed, but other memory that the story never writes can be. A fault with changes is a fault of the story only if inputs alone lead to it too.

## Command

`dezorkify run STORY [--inputs=FILE] [--seed=N] [--budget=N] [--json] [--diff]` plays a file with one input for each line. A line prompt takes the line and a key prompt its first character, or return when it is empty. JSON output has a line for each stop: `{"stop": "line", "pc": 1, "steps": 1, "text": "", "upper": [], "windows": [], "room": 60, "typed": 0, "timer": null, "error": null}`, with `stop` one of `line`, `key`, `quit`, `budget` and `fault`. `room` and `typed` are null at other stops than `line`, and `windows` is empty in other versions than 6. A fault gives exit status 1. The end of the inputs ends the run.

### Move diffs

Replay a solution with a matching story release and seed.

```sh
dezorkify run zork1.z3 --inputs=zork1.win --seed=1 --diff > moves.jsonl
jq -c 'select(.state.random) | {move,input,random:.state.random}' moves.jsonl
```

`--diff` implies JSON. The first prompt supplies the baseline. Each accepted input produces one flushed JSON line at the next stop, including quit, budget or fault. EOF adds no record. The usual stop fields describe the result. Additional fields are

* `move` counts inputs from 1, including key presses and commands that leave the game's turn counter unchanged.
* `input` is the supplied line without its line ending. Key prompts consume only the first character.
* `memory` lists maximal contiguous ranges of changed dynamic bytes in address order. For example, `{"address":512,"before":[0,3],"after":[1,0]}` replaces two bytes starting at decimal address 512. Apply each range to the previous prompt's memory. Writes reversed within the move leave no change.
* `state` gives `before` and `after` for each changed component. These include `pc`, the `stack` of words including locals, `calls` from outermost to innermost with stack offsets, `random`, `pending`, `interrupted`, `line`, output `tables`, `screen` and upper window cells (`upper`). `undo` compares 64-bit hashes of the undo history. The trace omits saved undo images.

Use `--inputs-json` with a file or standard input to read one serialized `Input` per line. The diff's `input` field retains that value. Supported forms are `{"line":"look"}`, `{"key":132}`, `{"ended":["look",129]}` and `"timeout"`. Key and terminator numbers are ZSCII codes. The VM rejects input that does not match the pending prompt. A timeout requires a running timer.

#### Startup and execution

Use `--coverage=FILE` to create a JSON report for the entire replay, including startup. The report counts routines, basic blocks, instructions and branch outcomes. `executed` lists all visited PCs, `undecoded` lists executed PCs absent from the disassembly, and `unvisited` lists routine entry PCs that never ran. The report works independently of `--trace` and does not overwrite existing files.

Use `--diff --baseline` to include the first stop as move zero with `input: null`, an empty change list, and the initial values of all `state` fields. The `baseline` object includes the entire story file in `story` and its decoded `info` report. At the first stop, `dynamic` gives the live dynamic bytes, `globals` gives variables 16 through 255 in order and `objects` gives each live object by ID starting at 1, with null for unreadable entries. Apply subsequent changes to `dynamic`. Keep these files private since they contain the story.

Use `--diff --trace` to include the baseline and an `execution` object on every row. `covered` lists PCs first visited during this interval in execution order. Compare the union with instruction PCs in the recovery IR to find unvisited code. `events` records ordered [observer](#observers) events. Each object has a single key.

| Key | Value |
| --- | --- |
| `step` | PC before an instruction |
| `read` | [PC, byte address, size, value] |
| `write` | [PC, byte address, size, old value, new value] |
| `reset` | PC that restarted or restored memory |
| `call` | [PC, routine address, arguments] |
| `leave` | [PC, resume address, result or null] |
| `branch` | [PC, taken] |
| `random` | [PC, signed range, result] |

Completing pending input can generate events before the next `step`. A write followed by its reversal appears twice in the trace even when the change list is empty. Join a read's PC with the IR instruction and its byte address with a global, property or table in the same story. The hooks cover VM data accesses, excluding instruction fetches, stack and local reads, text decoding and cached dictionary probes. Events are buffered until each stop. Use a finite `--budget` for programs that might loop.

### Benchmarks and exploration

`dezorkify bench STORY [--inputs=FILE] [--turns=N] [--threads=N] [--no-text] [--json]` measures the turns of a search. It plays the inputs once, then goes on breadth first from the states of the session with each of its lines, until there are enough states. `run_batch` runs every line from every state, the lines of a state next to each other, and the time includes the drop of the outcomes. It reports turns and instructions for each second, first without an observer, then with `Coverage`, and then for `restore` alone.

`dezorkify explore STORY [--inputs=FILE] [--seed=N] [--players=N] [--turns=N] [--rounds=N] [--budget=N] [--json]` explores. It prints how many sides play took, how many needed changes, those that are left, and the faults. JSON output is `Explored` without the states.

### Unresolved calls

```sh
dezorkify explore STORY --references ir.json --json
```

Supply the ZIL IR for the same story. The command checks its SHA-256 and counts distinct PCs with null `call.targets`. Empty target lists are excluded. It reads instruction origins, guards and call edges. Labels and the exit, syntax and dispatch annotations are unnecessary. No solution inputs are needed.

Use `--rounds 0` for ordinary play alone. For directed exploration, install the Z3 command-line solver on `PATH` (Debian package `z3`). The search uses the following constraints.

* Starting at an indirect call, follow unique operand definitions back through property and word reads. Check known property lengths against branch predicates and unpack candidate routine addresses using the story version. For a variable property number, dictionary data bytes suggest one-word inputs. An equality test against a dictionary address can also supply an input. Check the selector in the running VM before changing the global that supplies the object number. This targeted probe can supply an object even when no instruction stores to the global. The VM reads the actual target. A probe with a constant property number and no input predicate contributes observed calls only. This keeps branches in unrelated callbacks from suppressing probes of earlier states.
* At an initial character prompt, trace equality operands to the active `read_char` instruction. Try nonzero byte constants from those comparisons as key inputs.
* Walk backwards from outstanding calls through their callers, incorporating observed edges after each batch. For supported branches, Z3 solves individual 16-bit comparisons over global reads, bit operations and wrapping arithmetic. The interpreter traces each proposed global to a live read. It tries the changes together and checks the branch outcome. Ambiguous origins, loops in the expression and unsupported instructions leave the ordinary branch explorer available.

Branch exploration stops between batches when every site has a witness, when the branch worklist is exhausted, or at the round limit. Unknown or unsatisfiable individual constraints do not establish that the site is unreachable.

With at least one directed round, a receiver pass revisits startup and retained turns for unwitnessed constant-property calls. It follows direct global operands, copies to locals or the stack, and parent lookups from globals. For a parent lookup the VM supplies the live child-to-parent relation. At the first matching source after any prior edits in a turn, the pass substitutes an object number, then runs the turn again. It prefers fewer edits and shorter input histories. A source search stops on observing a call at the requested site. The object properties and packed routine operands are left intact.

For outstanding sites the explorer recursively follows static callers until it finds an entered routine or an executed indexed dispatch. It uses a worklist to handle cycles. A missing branch outcome can be tried from a retained turn that observed the opposite outcome. At an indexed call the VM supplies the table base and contents. The search finds the target in the contiguous prefix of known routine entries and traces the index back through local values and caller arguments to a global read. If this change causes a prior call to block the dispatch, the search follows zero tests into the observed callee and works back from the required return value. Object attribute and parent conditions use the live object table. A selector change must produce the requested call edge. The explorer replays successful turns, tries newly exposed receivers and revisits the prerequisites until no new turn satisfies a pending goal.

A property call can require a specific combination of receiver, selector and word index. The search visits each execution of its reader separately. It joins live property data with field lengths permitted by the IR and the set of known routine addresses. It follows copies through locals, the stack, call arguments, returns and parent lookups. Edits to a single global at one instruction must agree. A candidate counts only when replay observes the corresponding target at the requested call PC.

If a different invocation took a required branch, the search also checks individual occurrences of supported guards on the outstanding call. It keeps their turn and instruction position, checks the branch on replay and avoids repeating a guard along one path. Earlier turns can supply an operand through a word read. For a direct IR dependency on a word or property read, the explorer replays the prefix and tracks global values copied by word stores or property writes. Overlapping writes invalidate the recorded source. An edit in an earlier turn requires rebuilding the prompt snapshot.

The caller search can still miss paths through unretained contexts, computed addresses, table gaps and inputs that were never tried. The memory trace covers observed writes only. It cannot establish absence of other writers.

The JSON report separates five kinds of evidence.

* `covered`, `total` and `sites`. Each call PC maps observed routine addresses to witnesses with the seed, inputs and timed byte changes. Both address keys are decimal. An empty map means no call was observed there.
* `candidates` and `candidate_edges`. These describe initial property and constant table candidates and the number observed at the corresponding PCs. A candidate may be infeasible or change during play.
* `property_scans`. Per call PC, count initial fields compatible with the selector and supported length guards. A field can be too short for the word, null, outside the story after unpacking, absent from the IR routine list, or accepted. A variable word index counts each complete candidate word separately. Several fields or words can name one routine. A variable selector admits all field numbers. An empty candidate set leaves possible later writes open.
* `guard_sides`. The counts refer to distinct required branch outcomes on the paths to each site, including alternative callers. Coverage counts outcomes retained for further branch exploration.
* `resolution` remains open. A forced state may be impossible during ordinary play. Full site coverage cannot exclude additional targets. The results are evidence for analysis and leave the input IR intact.

### Compare exploration with a transcript

```sh
dezorkify explore STORY --references ir.json --saturate --budget 5000 > coverage.json
cargo run --example coverage-subset -- STORY coverage.json transcript.inputs
```

The first command needs only the story and its static IR. It rejects `--inputs`. The worklist starts at VM startup, uses individual dictionary words or keys at the first prompt and reuses inputs observed to reach dispatch readers after new handler writes. It tries alternative predicate operands, object attributes and parent relations, property receivers and selectors, and table indices. The VM executes the branches and calls. The search memoizes instruction addresses with extra context for live record targets, table comparisons, updated properties and calls whose return point has yet to execute. Exhausting this worklist can still leave reachable paths uncovered.

Each witness starts with the report seed. An `Input` action runs to a prompt and supplies input. A `Set` or `Object` action runs to an absolute instruction count and checks the PC. `Set` checks the old value and replaces a global, local or stack top. `Object` updates an attribute or moves an object in the tree. The budget limits each prompt run and the suffix after the last action. The report includes the union of instruction PCs excluding a first visit that faults, branch outcomes and call edges. It counts witnesses ending in faults or budget stops separately, retaining events up to the stop. The explorer replays all retained paths from startup and requires the same union before writing JSON.

The second command checks the story hash and runs a separate transcript with one JSON input per line. It reports the final score and stop, then fails if any observed PC, branch outcome, call edge, callee or edge at an initially open site is missing. Verify the expected ending separately. The comparison checks sets across synthetic paths, without requiring a single witness to reproduce the order of events.

### Backward score analysis

```sh
cargo run --release --example solve -- STORY ir.json --backward --score 100 > goals.json
```

This mode reads the static IR without playing a turn. It treats the signed V3 score as an exact assignment target. Optional `--coverage coverage.json` adds observed call edges to the graph. An open call stays open even if some targets have been observed.

Start with `roots`, the PCs assigning the requested literal. When no such assignment exists, the slice starts from all known score writers and leaves `roots` empty. The slice follows operand and return origins, necessary predicates, incoming paths, callers, callee returns and possible writers of read regions. Follow `dependencies[pc]` for instruction edges and `reads[pc]` through `region_writers[id]` for shared memory edges. Region IDs refer to `dependencies.regions` in the IR. The graph combines alternatives across contexts. A path in it does not establish reachability. `guards` records predicate truth, which can differ from the direction of a branch.

The `obligations` section separates the immediate predicates from that transitive graph. It reports arithmetic contribution candidates and the sum of positive initial values counted once. This sum is neither an upper bound nor a proof of collectability. A property may be rewritten or inaccessible. For a guarded unit increment in a recovered traversal, the report lists initial attribute matches. A recursive child traversal with a constant container can also yield candidate placements and removals. The `bindings` on a placement join a two-argument syntax handler with the operand roles of a move. Verify the handler guards, parser acceptance and the order of actions separately.

Check `open_regions`, `open_calls`, `missing_pcs`, `unknown_operands` and `unclassified_writers` before using these candidates. Aliasing follows recorded byte overlaps and compatible object, attribute, link and table selectors. Arbitrary indirect writes and effects of unobserved calls can introduce additional dependencies. Backward analysis emits evidence, without passing a plan to Z3 or changing the sampled forward model.

### Bounded score planning

```sh
cargo run --release --example solve -- STORY ir.json --coverage coverage.json \
  --states 1000 --turns 40 --score 10 --query plan.smt2 > candidate.inputs
```

The example needs Z3 on PATH and a version 3 story with a score and a line prompt. The story hash must match the IR and optional saturation report. The target is a minimum status score. A game may use a separate victory condition. Only the hash and observed call edges are read from the report. No solution file or state edits are accepted.

The sampler grounds verbs, prepositions and directions from the IR. It picks object names using dictionary references, restricts arguments to the current object tree and objects guarding exits, and uses recovered slot attributes when available. With no syntax it tries dictionary entries individually. It expands prompts with new world facts or call edges. It also tests earlier changes followed by previously observed command suffixes to expose new locations or new pairs of objects satisfying grammar slots. `--states` limits the prompts expanded when supplied and `--turns` bounds both sampling depth and the plan.

Each sampled turn supplies guards on observed world bytes, effects, a score delta and a terminal flag. The projection includes location, object attributes, parents, properties and globals guarding exits. Commands that reset the VM are excluded. The planner combines observed rules symbolically. Each turn selects one applicable rule and carries unmodified cells forward. After reaching the goal the only choice is to stop. The action numbers in the SMT-LIB comments map to input text.

If each positive rule consumes a fact that no rule restores, the generator groups mutually exclusive rewards by that fact. Summing the largest gain in each group bounds the achievable score. When this bound excludes the goal, the query contains just the necessary score inequalities. Otherwise the query encodes the bounded transition sequence.

Only commands verified by replay in a fresh VM are written to stdout. A missing transition, an untracked parser flag, a random draw or a timer can cause a missed plan or a replay failure. An unsatisfiable result applies only to the sampled model. Run `cargo test --example solve` for the independent-action composition and bound checks.

## Checks

| Check | Source of truth |
| --- | --- |
| `tests/compiled.rs` | The interpreter, on random, damaged and published stories, for state, text and steps at each stop |
| `tests/conformance.rs` | The CZECH and Praxix test stories |
| `tests/explore.rs` | A machine of its own that goes each way from the start and compares the side and the state |
| `tests/frotz.rs` | `dfrotz` on random commands made of words of each story |
| `tests/machine.rs` | Fixtures for faults, inputs, snapshots, observers and batches |
| `tests/seen.rs` | Every pair of states, with good and with weak hashes |
| `tests/translator.rs` | Fixtures for the life of the translator's thread |
| `tests/turns.rs` | Goals checked from outside after each instruction, coverage of single jobs, and a machine that reads what a snapshot does |

`Program::uncached` runs the same handlers on instructions that are decoded anew. Both programs must agree on every step.
