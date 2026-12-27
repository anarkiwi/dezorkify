//! The command `idioms`.
use super::facts;
use crate::{
    Story,
    idioms::{Act, Datum, Exit, Exits, Grammar, Kind, Line, Test},
    interpret,
};
use clap::Args;
use std::{collections::BTreeMap, error::Error, fmt, io::Write, path::PathBuf};

#[derive(Args)]
pub struct Name {
    pub story: PathBuf,
    /// What `z-analyze` wrote with its option `facts`.
    facts: PathBuf,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

pub fn name(options: &Name, story: &Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let idioms = interpret(story, &facts::read(&options.facts, story)?)?;
    if options.json {
        return Ok(serde_json::to_writer(out, &idioms)?);
    }
    let assumes = idioms.assumes.join(", ");
    writeln!(
        out,
        "An interpretation of the code, no fact. It assumes {assumes}."
    )?;
    let names = story
        .objects()?
        .into_iter()
        .map(|o| (o.id, o.name))
        .collect();
    exits(&idioms.exits, &names, out)?;
    grammar(&idioms.grammar, out)?;
    Ok(())
}

impl fmt::Display for Datum {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Datum::Byte(at) => write!(f, "byte {at}"),
            Datum::Word(at) => write!(f, "word {at}"),
            Datum::Variable(at) => write!(f, "the variable in byte {at}"),
            Datum::Returned { at, .. } => write!(f, "the result of the routine in word {at}"),
        }
    }
}

fn condition((test, holds): &(Test, bool)) -> String {
    let not = if *holds { "" } else { "not " };
    match test {
        Test::Is(datum, number) => format!("{datum} is {not}{number}"),
        Test::Attribute(datum, number) => format!("{datum} has {not}attribute {number}"),
    }
}

type Names = BTreeMap<u16, String>;

fn exits(found: &Exits, names: &Names, out: &mut impl Write) -> std::io::Result<()> {
    writeln!(out, "\nexits: {}", found.extent)?;
    for missing in &found.missing {
        writeln!(out, "  {missing}")?;
    }
    for reader in &found.readers {
        writeln!(
            out,
            "\nrules at {:05x} in {:05x}",
            reader.at, reader.routine
        )?;
        for rule in &reader.rules {
            if rule.deeds.is_empty() {
                writeln!(out, "  size {}: unknown", rule.size)?;
            }
            for deed in &rule.deeds {
                let act = match deed.act {
                    Act::Enter => "enter",
                    Act::Print => "print",
                };
                let mut all: Vec<_> = deed.tests.iter().map(condition).collect();
                all.extend(deed.unclear.iter().map(|at| format!("unclear at {at:05x}")));
                let when = if all.is_empty() { "" } else { " if " };
                let (size, datum, all) = (rule.size, deed.datum, all.join(" and "));
                write!(out, "  size {size}: {act} {datum}{when}{all}")?;
                write!(out, " ; {:05x} by {:05x}", deed.at, deed.by)?;
                let assumes = Vec::from_iter(deed.assumes.iter().map(String::as_str)).join(", ");
                writeln!(
                    out,
                    "{}{assumes}",
                    if assumes.is_empty() { "" } else { " assumes " }
                )?;
            }
        }
    }
    writeln!(out, "\ndirections")?;
    for direction in &found.directions {
        let by: Vec<_> = direction.by.iter().map(|at| format!("{at:05x}")).collect();
        let (words, by) = (direction.words.join(" "), by.join(" "));
        writeln!(out, "  {}: {words} ; {by}", direction.number)?;
    }
    for of_object in found.exits.chunk_by(|a, b| a.object == b.object) {
        let object = of_object[0].object;
        writeln!(out, "\n{}", named(object, names))?;
        for exit in of_object {
            writeln!(
                out,
                "  {} {} ; {:05x}",
                exit.direction,
                shown(exit, names),
                exit.address
            )?;
        }
    }
    Ok(())
}

fn named(object: u16, names: &Names) -> String {
    let name = names.get(&object).map_or("", String::as_str);
    format!("{object} \"{name}\"")
}

fn shown(exit: &Exit, names: &Names) -> String {
    let to = exit.to.map(|to| format!("to {}", named(to, names)));
    let mut all = Vec::from_iter(to);
    all.extend(exit.routine.map(|at| format!("to the result of {at:05x}")));
    if let Some(returns) = &exit.returns {
        let returns: Vec<_> = returns.iter().map(|&id| named(id, names)).collect();
        all.push(format!("which is 0 or one of [{}]", returns.join(", ")));
    }
    all.extend(exit.global.map(|n| format!("if g{:02x} is not 0", n - 16)));
    all.extend(exit.attribute.map(|a| {
        let not = if a.set { "" } else { "not " };
        format!(
            "if {} has {not}attribute {}",
            named(a.object, names),
            a.number
        )
    }));
    match exit.kind {
        Kind::Unclear => all.push("under an unclear condition".into()),
        Kind::Unknown => all.push(format!("unknown, size {}", exit.size)),
        _ => {}
    }
    all.extend(exit.text.map(|at| match exit.kind {
        Kind::Text => format!("prints {at:05x}"),
        _ => format!("or prints {at:05x}"),
    }));
    all.join(" ")
}

fn grammar(found: &Grammar, out: &mut impl Write) -> std::io::Result<()> {
    writeln!(out, "\ngrammar: {}", found.extent)?;
    for missing in &found.missing {
        writeln!(out, "  {missing}")?;
    }
    for choice in &found.choices {
        let assumes = Vec::from_iter(choice.assumes.iter().map(String::as_str)).join(", ");
        let (at, routine) = (choice.at, choice.routine);
        let from = match choice.table {
            Some(table) => format!("the table {table:05x}"),
            None => "the data of words".into(),
        };
        writeln!(
            out,
            "\nlines by {from} at {at:05x} in {routine:05x} ; assumes [{assumes}]"
        )?;
    }
    for table in &found.tables {
        let by: Vec<_> = table.by.iter().map(|at| format!("{at:05x}")).collect();
        let (address, at, by) = (table.address, table.at, by.join(" "));
        writeln!(
            out,
            "routines by the table {address:05x} at {at:05x} ; {by}"
        )?;
    }
    for verb in &found.verbs {
        let by: Vec<_> = verb.by.iter().map(|at| format!("{at:05x}")).collect();
        let (words, by) = (verb.words.join(" "), by.join(" "));
        writeln!(
            out,
            "\n{}: {words} ; {:05x} by {by}",
            verb.number, verb.address
        )?;
        for line in &verb.lines {
            writeln!(out, "  {} ; {:05x}", pattern(line), line.address)?;
        }
    }
    Ok(())
}

/// The form of a line, in which `*` is an object, and its action.
fn pattern(line: &Line) -> String {
    let objects = usize::from(line.objects.unwrap_or(0));
    let last = line.prepositions.iter().map(|p| p.place).max();
    let mut all = Vec::new();
    for place in 0..=objects.max(last.unwrap_or(0)) {
        for preposition in line.prepositions.iter().filter(|p| p.place == place) {
            all.push(match &preposition.words[..] {
                [] => format!("<{}>", preposition.number),
                words => words.join("/"),
            });
        }
        all.extend((1..=objects).contains(&place).then(|| "*".into()));
    }
    for wanted in &line.attributes {
        let place = wanted.place.map_or("?".into(), |place| place.to_string());
        all.push(format!("({place} has attribute {})", wanted.number));
    }
    all.push(format!("-> {}", line.action));
    let name = |at: &Option<u32>| at.map_or("-".into(), |at| format!("{at:05x}"));
    all.extend(line.routines.iter().map(name));
    if !line.others.is_empty() {
        let others: Vec<_> = line.others.iter().map(|at| format!("{at:05x}")).collect();
        all.push(format!("; not known: {}", others.join(" ")));
    }
    all.join(" ")
}
