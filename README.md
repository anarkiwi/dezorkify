# dezorkify

Parser, decoder and disassembler for Z-machine story files of versions 3 to 8, as a Rust library and a command line.

## Usage

```
cargo install --path .
dezorkify info STORY [--json]
dezorkify disasm STORY [--json | --dot] [--routine=HEX ...] [--no-sweep]
```

`info` prints the header, memory map, objects, dictionary and abbreviations. `disasm` follows all code from the start of the story and the routines that `--routine` names, then sweeps for routines that nothing known calls. `--dot` prints a graph of basic blocks.

```rust
let story = dezorkify::Story::new(std::fs::read("story.z5")?)?;
let insn = story.decode(story.layout().initial_pc)?;
println!("{} {:?}", insn.op.name(), insn.operands());
```

[docs/decoder.md](docs/decoder.md) specifies the library, the rules and the JSON.

## Tests

The tests need `inform6`, `txd` and the stories that `tests/stories.toml` pins.

```
pip install -r requirements-dev.txt
fixturecache fetch tests/stories.toml
cargo test --release -- --include-ignored
```

`docker build --target test .` installs all of these and runs every check.

## License

Apache-2.0
