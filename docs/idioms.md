# Idioms

`dezorkify idioms STORY FILE [--json]` names what the code of a story does in terms of its source: the exits of each place, and the grammar: what a command can be and which routines it runs. `FILE` is the [file of facts](facts.md) of the story.

**This is an interpretation, and no part of the facts.** It reads them and nothing of it goes back into the analysis. Each item names the instructions and data that it comes from. A story whose code does not fit gives nothing, and says why.

```rust
let facts = dezorkify::Facts::read(&std::fs::read("story.json")?, &story)?;
let idioms = dezorkify::interpret(&story, &facts)?;
for exit in &idioms.exits.exits {
    println!("{} {} {:?} {:?}", exit.object, exit.direction, exit.kind, exit.to);
}
```

[Python](python.md#facts) has the same.

## Method

Nothing is known of a layout before. All comes from the code that reads the data, by these steps:

1. **Origins.** For each instruction that a run can come to, what each variable and place of the stack can hold: a constant, the result of an instruction, or what the variable held when the routine started. Branches of which all runs took the same side are kept too.
2. **Readers.** A `get_prop_addr` with a variable number is followed once for each size that a property of the story has. `get_prop_len` then gives that size, so that only the code for it is left. What that code does with a value that it loads from the data is a *deed*: it *enters* it, if an `insert_obj` puts an object there, itself or in a routine that gets the value as an argument, or it *prints* it as a packed address. The tests of the data on every way to a deed belong to it. Code of which no size enters anything is no reader of exits.
3. **Directions.** The number of the property is followed back through copies, arguments, results and globals to where it comes from a word of the input: a routine that is called with the word and constants, or a byte of the word. The input is what the table of `read` or `tokenise` holds. That routine, run by the machine itself for each word of the dictionary, gives the number of each word. If any number is none of a property, it is not about directions.
   If no word is found that way, the number comes from [runs with each word](#runs-with-each-word): it is a byte of the data of the word if the reader gets just that byte for every word with which a run comes to both.
4. **Exits.** Each property with the number of a direction is read by the deeds for its size.

## Exits

| `kind` | The player | Has |
| --- | --- | --- |
| `to` | goes to an object | `to` |
| `global` | does so if a global is not 0 | `to`, `global`, `text` |
| `attribute` | does so if an object has an attribute, or has not | `to`, `attribute`, `text` |
| `unclear` | does so under a test that is not understood, which the rule names | `to` |
| `routine` | goes to what a routine returns, unless that is 0. The routine can also do anything else, such as move the player itself | `routine`, and `returns` with all that it can return if these are constants |
| `text` | stays, and a text is printed | `text` |
| `unknown` | | no code for the `size` was found, or the data at `address` do not fit it |

`text` is the address of what is printed if the condition does not hold. An exit says what its reader does with the data. Other code can keep the player from moving at all, before or after that.

`extent` is `whole`, `partial` or `nothing`, and `missing` says what is not there and why. `readers` has the rule for each size with its deeds: the instruction, where the act is done, the tests, and the assumptions of the facts at these instructions.

## Grammar

The code that takes the lines of a verb is followed for the number of each verb:

1. **Verbs.** A `loadw` of a known table is a candidate if its index comes, through arithmetic with constants, from the number of a word. The number can go through words of memory. The story's own routine gives it for each word of the dictionary, as for directions.
2. **Runs.** From there the code runs for each verb over all ways that it can take. Only addresses in the table, what is read there, and constants have a value. A branch that they do not decide goes both ways. A routine that gets such an address is entered. That gives each byte that is read, by which instruction, and what it is compared with.
3. **Actions.** A `loadw` whose result is called is a table of routines. What was read in a line and is its index is the number of an action. If there is none, it is no grammar.
4. **Lines.** The code adds the offset of the action to an address: a line starts there, and ends where the next one starts. So lines can have any form and different lengths.
5. **The other bytes** of a line have the meaning of their use:

| Field | The byte is |
| --- | --- |
| `prepositions` | compared with the number of a word of the input. `place` counts the words of memory where the parser keeps these numbers, in their order |
| `objects` | compared with a variable that is only set to constants and counted. If nothing is, it is the last place that the parser looks for an object for when the command has none |
| `attributes` | a number that `test_attr` gets when the parser looks for an object, with the `place` of the preposition that the same call gets. A number that the facts exclude there, such as 0, is left out |
| `action`, `routines` | the number of the action, at the address `at`, and what each of `tables` has for it |
| `others` | read for a use that is not known here |

`choices` has the code that takes the lines and the assumptions of the facts at all instructions that read them. An action can have a routine in more than one table: `tables` says where each is loaded and called, not what it is for. A line with the same `objects` and `prepositions` as one before it is only reached if the parser passes over that one.

The command prints `*` for an object:

```
254: get take ; 00c43 by 01053
  * in/into * (1 has attribute 5) -> 3 01160 01170 ; 00c44
```

## Runs with each word

Some later stories have a parser that is a machine with a stack: tables say for each state and kind of word what it does next. What it takes from a word goes through that stack and through records in memory, and which words can be verbs is in the tables. If nothing is found by following values alone, the machine runs the story for each word of the dictionary, with that word as all that the player types at the first line. If the story waits for keys before that, the nearest line that any keys lead to is taken. Seen are

* the instructions that load something from the data of the word, or of one that its data lead to, as for a synonym,
* the instructions that load the address of the word, and
* the numbers of properties that `get_prop_addr` gets.

Data that are an address stand for the number of a verb, and `number` is that address. A `loadw` in the same routine that takes another address from there is a candidate, as the data themselves are, if following addresses back from the index of a table of routines comes to it. From there the steps of the grammar are the same, over all ways, and `choices` has no `table`. `objects` is the last place whose preposition the line is compared for, even if that is nothing.

When the parser stores a line pointer in a record, the interpreter follows loads of that word through arguments and copies to later byte and word reads. The increment used to advance from one line to the next bounds the fields of the line. For a final line the interpreter uses the common increment found for the same record cell at the same verb selection site. An ambiguous increment leaves those fields unresolved.

A field that reaches the attribute operand of `test_attr` belongs to the preceding preposition slot, including an empty preposition. Other fields such as search options appear under `others` by address. `missing` counts bytes between successive lines for which no reader was found.

A run shows that a word comes to an instruction. A word that does not is only not listed: a verb that the parser does not take when it stands alone would be missing.

## Assumptions

| Name | Says |
| --- | --- |
| `CELLS` | Code writes to a table only where the facts know its address. If the index is unknown and nothing else says what a word of the table has, it can be what is written |
| `DATA` | The data of the properties and the lines of verbs are as in the file |
| `LINES` | The address that code adds the offset of an action to is the start of a line, and what is read before the next one belongs to it |
| `ORDER` | The parser keeps the numbers of prepositions in the order that they have in a command |
| `PLACES` | Each object that has a property with the number of a direction can be the place of the player |
| `TYPED` | The first line that the story reads is a command, and what the parser takes from a word that stands alone it takes from it in any command. Only if something was found by runs with each word |
| `WORDS` | A routine gives the same number for a word in play as at the start of the story |

## Limits

Record recovery requires a known address for the saved pointer and constant field offsets. It does not infer a record layout from byte values. There is no following line to bound the missing-byte check for a final line.

Attribute 0 is ambiguous: a line can have it for no attribute, and it is left out only where the facts know that no test gets it.

## Checks

| Check | Finds |
| --- | --- |
| `tests/idioms.rs`: small worlds in which the meaning of each size is known, and changes of their code | Rules that are wrong, or that hold for code that does something else |
| `tests/common/exits.rs`: play with each direction in each place that these lead to, and in each other place with the player put there. The first place that the reader puts the player in, the text, and the number that the word gave are compared with the exit | Exits that are not what happens |
| `tests/grammar.rs`: parsers with two forms of lines and known tables, and changes of their code | The same for grammar |
| `tests/parser.rs`: a parser with a stack, records and synonyms, including a saved line pointer read by another routine, a changed record slot, and replay with each final object omitted | The same for runs with each word |
| `tests/common/grammar.rs`: play with a command for each word of a verb and each form of its lines. The line that the parser takes the action from and the routine that is called are compared with those that were derived. Then the same commands without their last object, for which the parser looks: the first `test_attr` in `choices.attribute_tests` after it has read the byte of an attribute has to get that number, and the `place` must match the omitted object. A parser that looks for both omitted nouns may advance to the next place after testing the first | Lines and attributes that are not what happens |
| `tests/mlir.rs`: that play for published stories, with the facts of the plugin. `IDIOMS=DIRECTORY` does the same in `tests/idioms.rs` for other stories with their files | Rules that do not hold in published stories |
| `tools/mutate.py`: mutations of the interpretation | Tests that prove nothing |

Play tells apart what agrees, what disagrees, a player who was *held* by something that is no part of the exit, and an exit that is *open*, as it does not say where its routine leads.
