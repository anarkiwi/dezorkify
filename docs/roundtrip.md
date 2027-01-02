# Replaying external builds

`dezorkify roundtrip` replays archived stories and builds of them that another program made, with the same inputs and seeds, and compares transcripts and object state. dezorkify compiles nothing. [Deity Informant ZIL](https://github.com/anarkiwi/deity-informant-zil) recovers ZIL and uses this command to check its builds. Keep the corpus, builds, reports and transcripts local.

## Run

Supply a corpus and a directory containing one compiled file per game. The filename is the optional literal prefix followed by the corpus game directory name and the archive's version extension. A game directory named `demo` with a V5 archive uses `build-demo.z5` in this example.

```sh
dezorkify roundtrip games out/check --compiled builds --compiled-prefix build-
dezorkify roundtrip games out/next --compiled next-builds --compiled-prefix build- --baseline out/check/report.json
```

The command needs no ZILF or MLIR installation. Each run needs a new output directory outside the corpus. Workers process independent games, and `--jobs` sets how many. The default is one worker. Missing, unreadable and wrong-version builds count as failed builds. The score denominator still covers the whole corpus.

Compare reports with the same prefix, archive corpus and replay settings. A successful command without a baseline means the measurement completed, even if some builds failed or diverged.

## Corpus

Put shared plain-text `*.txt` scripts at the corpus root and game-specific scripts under each game's `scripts/` directory, one input per line. Each game needs at least one applicable script. Give shared and local scripts distinct filenames. Each immediate subdirectory is a game with one `input.z3`, or another supported story version. Other files of a game directory are not read, and still belong to the corpus fingerprint. Changing the scripts requires a new baseline. Set `--seeds 1,2` and `--budget 1000000` to control replay.

### Infocom games

```sh
bash tools/infocom.sh --archives-only out/infocom
```

The setup script needs Git, tar, curl, GNU sed and coreutils. It prepares cases from pinned [historicalsource](https://github.com/historicalsource) revisions, covering all 35 published Z-machine titles, five Solid Gold editions, German Zork I, three Mini-Zorks, the Infocom Sampler and three unfinished games, with the source of each beside its story.

The cache defaults to `.fixturecache/infocom`. Set `INFOCOM_CACHE` to use existing repositories named by game. Arthur and Wishbringer Gold lack bundled stories. The script verifies their SHA-256 digests against pinned values after copying the cached files or downloading them from the [Infocom Catalog](https://eblong.com/infocom/). Some repositories use `.zip` for a raw Z-machine story.

[Checkpoint](https://eblong.com/infocom/#checkpoint) has source but its bundled story belongs to Journey. Without `--archives-only`, setup compiles `spy.zil` with ZILF 1.10 using synthetic release 1 and serial 000000 as the reference. With it, the 47 archived cases are prepared without running a compiler. Both modes work offline with a populated cache.

The shared scripts exercise movement and a parser clarification. Both editions of Zork I also exercise containers, inventory, light and combat. Both editions of The Hitchhiker’s Guide to the Galaxy exercise clothing, a pocket and a timed sequence. They do not establish full gameplay equivalence.

### Non-Infocom games

[The IF Archive](https://www.ifarchive.org/indexes/if-archive/games/zcode/) provides the raw story files. [The manifest](../tests/ifarchive.tsv) pins 386 distinct IFDB entries by ID, collection, relative archive path and SHA-256. The sample includes 8 version 3, 300 version 5 and 78 version 8 stories from 11 language collections. Each digest and ID occurs once. Translations can have separate entries. Games distributed only as ZIP or Blorb files are outside the sample.

```sh
bash tools/ifarchive.sh out/ifarchive/corpus
dezorkify roundtrip --stories-only out/ifarchive/corpus out/ifarchive/check --compiled builds --jobs 4
```

The setup script needs Bash, curl and GNU coreutils. Set `IFARCHIVE_CACHE` to change the default `.fixturecache/ifarchive` cache. Setup verifies cached files and can run offline with a populated cache. A checksum mismatch stops setup. Keep downloads and generated files local.

Without `--stories-only`, an unreadable archive or a fault or budget stop in an archive replay is an error that stops the command. With it, such a game stays in the report as a failure, and a line is limited to the remaining character capacity of the current prompt. The runner uses a shared interpreted program and fresh machine state per replay. The shared script starts with two returns and tries short commands. The second script uses commands selected by collection. A game can use a different language or require menu choices. Exact matches can cover only the introductory screens.

Use the same downloaded games to run a separate set of title-specific scripts. They include Space at title prompts in Jigsaw and Break-In, numbered choices in Cavern of Doom, and navigation and object interactions in All Things Devours, Theatre and Weather.

```sh
bash tools/ifarchive-paths.sh out/ifarchive/corpus out/ifarchive/paths
dezorkify roundtrip --stories-only out/ifarchive/paths out/ifarchive/paths-check --compiled builds --jobs 4
```

Check the archived transcripts for which actions succeeded. Compare this set only to its own baseline. These extra scripts leave the full corpus fingerprint unchanged.

## Read the results

`report.json` contains the settings with a corpus fingerprint in `config`, per-game results in `games`, title counts in `benchmark`, scores in `summary` and `regressions`. For example, to inspect the first parser difference for Zork I, read `games.zork1.recovered.runs["commands:1"]` and compare the indicated stops in `zork1/archive/commands:1.jsonl` and `zork1/recovered/commands:1.jsonl`. Stop zero is startup. Stop one follows the first input line, which may answer a key prompt.

Each game has the `sha256`, `version`, `release`, `serial` and `compiler` signature of its archive, the number of scheduled `replays`, the digest `reference` of the archive transcripts and whether it is `exact`. Its `recovered` object describes the supplied build: the `file` name, `built`, and for a build that loads its `sha256`, `bytes`, `byte_identical`, `objects` and `runs`. A build that does not load has an `error`.

Each replay compares the sequence of stops, output text, upper window, window events, input room and typed length, timer interval and errors. It ignores relocated PCs, timer routine addresses and instruction counts. A fault or budget stop in the build fails the replay. Each of `runs` lists all differing stop indices in `mismatches`, the matching `prefix` and the `fields` that first differ where both stops exist. Differences include spelling, whitespace and inventory order.

`summary.recovered` counts loaded builds, faults or budget stops, exact passes and matching object-state sequences. The score is 100 times the exact passes divided by all game, script and seed combinations. Failed builds receive zero passes. With `--stories-only`, read `summary.archive` for the number of games loaded and valid reference replays. Unreadable stories appear under `archive_error`, and invalid reference stops under `archive_failures`. These cases remain in the denominator.

With `--baseline`, a lost build, lower object F1, changed archive transcript, newly different transcript or object-state stop, shorter matching prefix, lost pass, lost exact title or new fault or budget stop fails the command. Without a baseline the command records discrepancies and exits successfully if measurement completes. Invalid inputs and incompatible baselines are errors.

### Paths and object state

Each game's `execution` counts distinct archive routine entries, basic block entries, instructions and conditional branch outcomes visited across all scripts and seeds. The totals include sweep candidates. Each conditional branch contributes two possible outcomes, even if one is unreachable. `undecoded` lists executed PCs absent from the disassembly.

Each run's `objects.mismatches` lists stops with different object state or a missing stop. `first` identifies the first differing object at a shared stop, with values in parent, sibling, child and attribute-bitmask order. The comparison uses object numbers, including unnamed objects. The comparison excludes property data and globals, which can contain relocated addresses.

`object_state_passed` counts matching state sequences separately from the transcript score.

`objects` compares the initial multiset of nonempty short names and the multiset of (name, parent name) pairs. Each occurrence matches at most once. F1 is twice the matched count divided by the sum of both counts, or null for two empty sets. Objects with duplicate names can still be ambiguous.

### Title results

`benchmark.total` counts games, builds and exact titles. An exact title requires a build that loads and matching transcripts and object state on every scheduled replay. `versions` and `compilers` group these counts by story version and compiler signature in header bytes 60 through 63. Unrecognized signatures appear as `unknown`. With a baseline, `gained` and `lost` list changes in exact titles. A loss fails the check.

`benchmark.first_divergence` groups replays by their first differing stop. A transcript difference takes precedence over a simultaneous object difference. A later fault can still appear in the separate fault total.
