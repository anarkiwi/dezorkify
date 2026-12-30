//! Names for what the code of a story does, in terms of its source. They interpret: the facts of
//! the analysis do not rest on them.
mod exits;
pub(crate) mod flow;
mod grammar;
mod lines;
mod typed;
pub(crate) mod whole;
mod words;

pub use exits::{
    Act, Attribute, Datum, Deed, Direction, Exit, Exits, Extent, Kind, Reader, Rule, Test,
};

pub use grammar::{Choice, Grammar, Line, Preposition, Table, Verb, Wanted};

use crate::{Error, Facts, Story, disassemble};
use serde::Serialize;

/// What a story means by an interpretation of its code.
#[derive(Clone, Debug, Serialize)]
pub struct Idioms {
    /// Always true: nothing here is a proven fact.
    pub interpretation: bool,
    pub story: String,
    /// What the interpretation assumes beside what each item names, by name.
    pub assumes: Vec<&'static str>,
    pub exits: Exits,
    pub grammar: Grammar,
}

/// Assumptions (docs/idioms.md).
const ASSUMES: [&str; 6] = ["CELLS", "DATA", "LINES", "ORDER", "PLACES", "WORDS"];

/// Name the idioms of a story from its code and the facts about it.
pub fn interpret(story: &Story, facts: &Facts) -> Result<Idioms, Error> {
    let found = disassemble(story, &facts.roots(), true);
    let whole = whole::Whole::new(story, &found, facts);
    let words = words::Words::new(&whole)?;
    let exits = exits::find(&whole, &words)?;
    let grammar = grammar::find(&whole, &words);
    let mut assumes = ASSUMES.to_vec();
    assumes.extend(words.rests.get().map(|()| "TYPED"));
    assumes.sort_unstable();
    Ok(Idioms {
        interpretation: true,
        story: story.sha256(),
        assumes,
        exits,
        grammar,
    })
}

/// Interpret exit readers against the disassembly used for emission.
pub(crate) fn exit_evidence(
    story: &Story,
    found: &crate::Disassembly,
    facts: &Facts,
) -> Result<Exits, Error> {
    let whole = whole::Whole::new(story, found, facts);
    exits::find(&whole, &words::Words::new(&whole)?)
}
