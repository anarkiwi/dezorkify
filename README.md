# dezorkify

Parser, decoder, disassembler and virtual machine for Z-machine story files of versions 3 to 8, as a Rust library, a Python package and a command line.

## Linux installation

From the checkout, run `cargo install --locked --path .` or `python3 -m pip install .` in a Python 3.12+ virtual environment. Both source builds need Rust.

For `zil` and `roundtrip`, also build the plugin from the matching checkout. On Debian with the LLVM 22 repository enabled, run

```sh
sudo apt-get install g++ llvm-22-dev libmlir-22-dev mlir-22-tools
python3 -m pip install llvm-irbridge==0.2.0
export LLVM=/usr/lib/llvm-22
mlir/build.sh out/dialect
export Z_PLUGIN="$PWD/out/dialect/z.so"
```

See [ZIL setup](docs/zil.md#mlir-setup) for system installation.

## Usage

```
dezorkify info STORY [--json]
dezorkify disasm STORY [--json | --dot] [--routine=HEX ...] [--no-sweep]
dezorkify pcode STORY [--routine=HEX ...] [--no-sweep]
dezorkify facts STORY FILE [HEX ...] [--json]
dezorkify idioms STORY FILE [--json]
dezorkify zap STORY [--facts=FILE] [--built=FILE] [--move-code=N]
dezorkify zil STORY [--routine=HEX ...] [--no-sweep] [--ir=FILE] [--metrics=FILE [--built=FILE]]
dezorkify zil-metrics FILE_OR_DIRECTORY [--original FILE_OR_DIRECTORY]
dezorkify roundtrip CORPUS OUTPUT [--stories-only] [--baseline REPORT] [--quality-only] [--jobs N] [--seeds 1,2,3]
python3 tools/study.py CORPUS OUTPUT --pass cse --depth 2 --budget 2 --holdout TITLE
python3 -m tools.plan profile OUTPUT --holdout TITLE
python3 -m tools.plan probe CORPUS PROBES --budget N --holdout TITLE
dezorkify audit STORY [--json]
dezorkify run STORY [--inputs=FILE] [--inputs-json] [--coverage=FILE] [--seed=N] [--budget=N] [--json] [--diff [--baseline | --trace]]
dezorkify repeat STORY --line=TEXT ... [--key=N] [--inputs=FILE] [--turns=N] [--json]
dezorkify bench STORY [--inputs=FILE] [--turns=N] [--threads=N] [--no-text] [--interpreted] [--json]
dezorkify explore STORY [--inputs=FILE] [--seed=N] [--players=N] [--turns=N] [--rounds=N] [--budget=N] [--json]
```

`info` prints the header, memory map, objects, dictionary and abbreviations. `disasm` follows all code from the start of the story and the routines that `--routine` names, then sweeps for routines that nothing known calls. `--dot` prints a graph of basic blocks. `pcode` prints the meaning of each routine as a module of [MLIR](https://mlir.llvm.org), which `mlir-opt` reads with the plugin that `mlir/build.sh` makes. `facts` prints what the plugin found at some instructions, from the [file](https://github.com/anarkiwi/dezorkify/blob/main/docs/facts.md) that it writes. `idioms` interprets the code with that file: it [names](https://github.com/anarkiwi/dezorkify/blob/main/docs/idioms.md) the exits of each place and the grammar. `zap` writes a story of version 3 as [assembly](https://github.com/anarkiwi/dezorkify/blob/main/docs/zap.md) that ZAPF, the assembler of [ZILF](https://github.com/taradinoc/zilf), builds. `zil` recovers [editable ZIL](docs/zil.md) for ZILF from Infocom and ZILF stories. `--ir` writes a [structured source map](docs/zil-ir.md). `roundtrip` [compares ZILF builds](docs/roundtrip.md) of source and recovered ZIL with archived stories. Use `--stories-only` for the [non-Infocom corpus](docs/roundtrip.md#non-infocom-games). `audit` says what every byte of the file is and lists what does not fit together. `run` plays a story with a line of the file or of standard input for each prompt. `run --diff` streams [VM changes per input](docs/vm.md#move-diffs) as JSON Lines. `repeat` gives the same lines again and again until the state comes again or the story ends. `bench` repeats the turns of a file of inputs on all threads and prints how many run in a second. `explore` changes memory to take the sides of branches that random play does not, and lists what is left and the faults that it met. What needed a change is a lead and no proof, as no player may come to that state.

```rust
let story = dezorkify::Story::new(std::fs::read("story.z5")?)?;
let insn = story.decode(story.layout().initial_pc)?;
println!("{} {:?}", insn.op.name(), insn.operands());
```

A `Machine` runs a `Program`, which all threads can share. A `Snapshot` keeps a state of it, and `run_batch` runs many turns in parallel. An `Observer` sees instructions, memory and calls.

```rust
use dezorkify::{Config, Coverage, Input, Machine, Program};

let mut machine = Machine::new(Program::new(story), Config::default());
machine.run(&mut (), u64::MAX);
let start = machine.snapshot();
let mut coverage = Coverage::default();
machine.give(&Input::Line("open mailbox".into()))?;
let stop = machine.run(&mut coverage, 1_000_000);
println!("{stop:?} {}", machine.take_output().text);
machine.restore(&start)?;
```

## Python

Wheels are for Linux on x86-64, the platform that is tested. `pip install dezorkify` brings the command and a package that runs batches on all threads. A batch gives each line to each state, and results are NumPy columns.

```python
import dezorkify as dz

program = dz.Program.open("story.z3")
opening = program.start(seeds=[1])
print(opening.text(0))
start = opening.states
turns = start.run(["look", "take key", "take key"])
new = turns.states.unique(dz.Mask(random=True))
for row in new:
    print(turns.line[row], turns.steps[row], turns.text(row))
deeper = turns.states[new].run(["n", "s"], goal=dz.Goal.word(program.info()["map"]["globals"], 1))
print(deeper.stop == dz.Stop.GOAL)
```

[docs/python.md](https://github.com/anarkiwi/dezorkify/blob/main/docs/python.md) has all of it, with a search as an example.

## Documents

[docs/decoder.md](https://github.com/anarkiwi/dezorkify/blob/main/docs/decoder.md) specifies the decoder, the rules and the JSON, [docs/vm.md](https://github.com/anarkiwi/dezorkify/blob/main/docs/vm.md) the machine, [docs/pcode.md](https://github.com/anarkiwi/dezorkify/blob/main/docs/pcode.md) the p-code, and [docs/idioms.md](https://github.com/anarkiwi/dezorkify/blob/main/docs/idioms.md) the interpretation of the code.

## Tests

The tests need the MLIR setup above, `inform6`, `txd`, `dfrotz`, `zilf`, `zapf` and the stories that `tests/stories.toml` pins.

```
pip install '.[dev]'
fixturecache fetch tests/stories.toml
cargo test --release -- --include-ignored
pytest -n auto --dist=worksteal
```

`docker build --target test .` builds the plugin and runs the regular tests with ZIL recovery enabled. `docker build --target mlir .` runs the dedicated MLIR checks.

## License

Apache-2.0
