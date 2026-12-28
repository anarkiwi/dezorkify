//! Editable ZIL for ZILF.
mod data;
mod flow;
mod grammar;
mod lalr;
pub(crate) mod metrics;
mod types;
mod v6;
use types::Kind;

use crate::{Disassembly, Line, Op, Operand, Routine, Story, Target, opcode::flag};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

fn quote(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "|")
    )
}

/// Infocom and ZILF pack code together. The sweep can also decode parts of
/// the string pools on either side as candidate routines.
struct Symbols<'a> {
    found: &'a Disassembly,
    code: &'a [Routine],
    strings: BTreeSet<u16>,
    parser: Option<v6::Parser>,
    args: BTreeMap<(u32, usize), v6::Argument>,
    lalr: Option<[u32; 2]>,
    properties: data::PropertyUses,
    types: types::Types,
    tables: BTreeSet<u32>,
    pointers: BTreeSet<u32>,
    text_tables: BTreeSet<u32>,
}

pub(crate) fn packed_code(
    story: &Story,
    found: &Disassembly,
) -> Result<std::ops::Range<usize>, String> {
    let all = &found.routines;
    let root = |r: &Routine| r.basis == crate::Basis::Decoded;
    let mut first = all.iter().position(root).ok_or("no entry routine")?;
    let mut end = all.iter().rposition(root).unwrap() + 1;
    let layout = story.layout();
    let limit = |r: &Routine| r.code.last().map_or(r.entry, |l| l.insn.next);
    let adjacent = |i: usize| layout.routines_from(limit(&all[i - 1])).next() == all[i].address;
    // A direct call can bridge padding or dead code between runs of routines.
    let mut pending = vec![(first, end)];
    while let Some((start, stop)) = pending.pop() {
        let (lo, hi) = (first, end);
        for line in all[start..stop].iter().flat_map(|r| &r.code) {
            if let Some(at) = line.insn.routine_address(layout)
                && (at < all[first].start() || at > all[end - 1].start())
                && let Ok(i) = all.binary_search_by_key(&at, Routine::start)
            {
                first = first.min(i);
                end = end.max(i + 1);
            }
        }
        while first > 0 && adjacent(first) {
            first -= 1;
        }
        while end < all.len() && adjacent(end) {
            end += 1;
        }
        if first < lo {
            pending.push((first, lo));
        }
        if end > hi {
            pending.push((hi, end));
        }
    }
    Ok(first..end)
}

impl<'a> Symbols<'a> {
    fn new(story: &Story, found: &'a Disassembly) -> Result<Self, String> {
        let all = &found.routines;
        let layout = story.layout();
        let std::ops::Range {
            start: first,
            mut end,
        } = packed_code(story, found)?;
        let limit = |r: &Routine| r.code.last().map_or(r.entry, |l| l.insn.next);
        let mut pool = limit(&all[end - 1]);
        if layout.version == 6
            && let Some((count, start)) = v6::string_pool(layout, &all[first..])
            && first + count >= end
        {
            end = first + count;
            pool = start;
        }
        let code = &all[first..end];
        let mut strings = BTreeSet::new();
        let start = code[0].address.unwrap_or(code[0].entry);
        for (mut at, until) in [(layout.high, start), (pool, layout.length)] {
            while let Some((address, n)) = layout.string_from(at) {
                if address >= until {
                    break;
                }
                let Ok(next) = crate::decode::text_end(story.memory().until(until), address) else {
                    break;
                };
                strings.insert(n);
                at = next;
            }
        }
        Ok(Self {
            found,
            code,
            strings,
            parser: None,
            args: if layout.version == 6 {
                v6::arguments(code)
            } else {
                BTreeMap::new()
            },
            lalr: None,
            properties: data::property_uses(code),
            types: types::infer(code),
            tables: BTreeSet::new(),
            pointers: BTreeSet::new(),
            text_tables: BTreeSet::new(),
        })
    }
}

fn symbol(story: &Story, symbols: &Symbols<'_>, n: u16) -> Option<String> {
    let at = story.layout().routine(n);
    if let Ok(i) = symbols
        .code
        .binary_search_by_key(&at, |r| r.address.unwrap_or(r.entry))
    {
        return Some(if symbols.code[i].entry == symbols.found.initial_pc {
            "GO".into()
        } else {
            format!("R{at:X}")
        });
    }
    if n == 0 || !symbols.strings.contains(&n) {
        return None;
    }
    story
        .text(story.layout().string(n))
        .ok()
        .map(|(s, _)| quote(&s))
}

fn variable(v: u8) -> String {
    match v {
        0 => "<POP>".into(),
        1..=15 => format!(".L{v}"),
        _ => format!(",G{}", v - 16),
    }
}

fn assign(v: u8, value: &str) -> String {
    match v {
        0 => format!("<PUSH {value}>"),
        1..=15 => format!("<SET L{v} {value}>"),
        _ => format!("<SETG G{} {value}>", v - 16),
    }
}

enum Form {
    Expr(String),
    Tell(String),
}

struct Writer<'a> {
    story: &'a Story,
    found: &'a Symbols<'a>,
    words: BTreeMap<u32, String>,
    objects: Vec<String>,
    grammar: Option<grammar::Grammar>,
}

impl Writer<'_> {
    fn operand(&self, op: Op, i: usize, x: Operand) -> String {
        use Op::*;
        if (data::address_operand(op, i) || op == Add)
            && let Some(name) = self.grammar.as_ref().and_then(|g| g.table(x))
        {
            return format!(",{name}");
        }
        let n = match x {
            Operand::Variable(v) => {
                return self
                    .grammar
                    .as_ref()
                    .and_then(|g| g.table(x))
                    .map_or_else(|| variable(v), |name| format!(",{name}"));
            }
            Operand::Small(n) => u16::from(n),
            Operand::Large(n) => n,
        };
        match (op, i) {
            // Lengths, indices and masks may coincide with packed addresses.
            (CopyTable, 2)
            | (ScanTable, 2..)
            | (Loadb | Loadw | Storeb | Storew, 1)
            | (PrintTable, 1..)
            | (
                Test | And | Or | Mul | Div | Mod | Not | Jl | Jg | IncChk | DecChk | PrintNum
                | PrintChar | Random,
                _,
            ) => return (n as i16).to_string(),
            _ if data::address_operand(op, i) && u32::from(n) == self.story.layout().dictionary => {
                return "<GET 0 4>".into();
            }
            (GetProp | GetPropAddr | PutProp | GetNextProp, 1) if n != 0 => {
                return format!(",P?PROP{n}");
            }
            (TestAttr | SetAttr | ClearAttr, 1) => {
                let count = if self.story.layout().version == 3 {
                    32
                } else {
                    48
                };
                return if n < count {
                    format!(",FLAG{n}")
                } else {
                    n.to_string()
                };
            }
            (
                GetParent | GetChild | GetSibling | RemoveObj | PrintObj | TestAttr | SetAttr
                | ClearAttr | GetProp | GetPropAddr | PutProp | GetNextProp,
                0,
            )
            | (Jin | InsertObj, _)
                if n != 0 =>
            {
                if let Some(name) = self.objects.get(usize::from(n) - 1) {
                    return format!(",{name}");
                }
            }
            _ => {}
        }
        if matches!(x, Operand::Large(_)) {
            if self.found.tables.contains(&u32::from(n))
                || self.found.lalr.is_some_and(|a| a.contains(&u32::from(n)))
            {
                return format!(",T{n:X}");
            }
            if let Some(word) = self.words.get(&u32::from(n)) {
                return format!(",{word}");
            }
            if let Some(s) = symbol(self.story, self.found, n) {
                return if s.starts_with('"') {
                    s
                } else {
                    format!(",{s}")
                };
            }
        }
        (n as i16).to_string()
    }

    fn literal(&self, line: &Line, i: usize, x: Operand) -> Option<String> {
        let n = x.constant()?;
        let kind = self.found.types.literals.get(&(line.insn.pc, i))?;
        let v3 = self.story.layout().version == 3;
        match kind {
            Kind::Object => self
                .objects
                .get(usize::from(n.checked_sub(1)?))
                .map(|s| format!(",{s}")),
            Kind::Property if n > 0 && n <= if v3 { 31 } else { 63 } => Some(format!(",P?PROP{n}")),
            Kind::Attribute if n < if v3 { 32 } else { 48 } => Some(format!(",FLAG{n}")),
            Kind::Text if n != 0 && self.found.strings.contains(&n) => self
                .story
                .text(self.story.layout().string(n))
                .ok()
                .map(|(s, _)| quote(&s)),
            Kind::Routine if n != 0 => symbol(self.story, self.found, n)
                .filter(|s| !s.starts_with('"'))
                .map(|s| format!(",{s}")),
            _ => None,
        }
    }

    fn form(&self, line: &Line, mut stack: Vec<String>) -> Result<Form, String> {
        use Op::*;
        let ins = line.insn;
        let op = ins.op;
        let required = match op {
            Store | IncChk | DecChk => 2,
            Pull if ins.store.is_some() => 0,
            Load | Pull | Inc | Dec | Push | CheckArgCount => 1,
            _ => 0,
        };
        if ins.operands().len() < required {
            return Err(format!("missing operand at {:x}", ins.pc));
        }
        let mut pop = || stack.pop().unwrap_or_else(|| "<POP>".into());
        let mut args: Vec<_> = ins
            .operands()
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                if x == Operand::Variable(0) {
                    pop()
                } else if let Some(s) = self.literal(line, i, x) {
                    s
                } else if let Operand::Large(n) = x
                    && let Some(callee) = line.call
                    && let Some(kind) = self.found.args.get(&(callee, i))
                    && n != 0
                {
                    match kind {
                        v6::Argument::Object if usize::from(n) <= self.objects.len() => {
                            format!(",{}", self.objects[usize::from(n) - 1])
                        }
                        v6::Argument::Text if self.found.strings.contains(&n) => self
                            .story
                            .text(self.story.layout().string(n))
                            .map(|(text, _)| quote(&text))
                            .unwrap_or_else(|_| self.operand(op, i, x)),
                        _ => self.operand(op, i, x),
                    }
                } else {
                    self.operand(op, i, x)
                }
            })
            .collect();
        if let Some(g) = &self.grammar
            && g.action_table(ins)
            && let Some(index) = args.get_mut(1)
        {
            *index = format!("<GETB ,ID-TO-ACTION {index}>");
        }
        let arg = || args.first().map(String::as_str).unwrap_or("");
        let text = || quote(line.text.as_deref().unwrap_or_default());
        let expr = match op {
            // ZAPF writes its own compiler signature in the final eight header bytes.
            Loadb
                if ins.operands()[0].constant() == Some(0)
                    && let Some(offset @ 56..=63) = ins.operands()[1].constant() =>
            {
                self.story.bytes()[usize::from(offset)].to_string()
            }
            CheckArgCount => format!("<ASSIGNED? L{}>", arg()),
            Jump | Nop => String::new(),
            Print => return Ok(Form::Tell(text())),
            PrintRet => return Ok(Form::Tell(format!("{} CR", text()))),
            PrintNum => return Ok(Form::Tell(format!("N {}", arg()))),
            PrintObj => return Ok(Form::Tell(format!("D {}", arg()))),
            PrintChar => return Ok(Form::Tell(format!("C {}", arg()))),
            PrintPaddr if line.text.is_some() => return Ok(Form::Tell(text())),
            PrintPaddr => return Ok(Form::Tell(arg().into())),
            NewLine => return Ok(Form::Tell("CR".into())),
            RetPopped => format!("<RETURN {}>", pop()),
            Pop => "<POP>".into(),
            Pull if ins.store.is_some() => {
                if args.is_empty() {
                    pop()
                } else {
                    format!("<POP {}>", arg())
                }
            }
            Push => args.remove(0),
            Load if ins.operands()[0].constant().is_none() => format!("<VALUE {}>", arg()),
            Store if ins.operands()[0].constant().is_none() => {
                format!("<SETG {} {}>", arg(), args[1])
            }
            Inc | Dec if matches!(ins.operands()[0], Operand::Variable(1..)) => {
                let sign = if op == Inc { "+" } else { "-" };
                format!("<SETG {0} <{sign} <VALUE {0}> 1>>", arg())
            }
            Store | Pull | Inc | Dec | IncChk | DecChk | Load => {
                let v = ins.operands()[0]
                    .constant()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| format!("indirect variable at {:x}", ins.pc))?;
                let old = if v == 0 { pop() } else { variable(v) };
                match op {
                    Load if v == 0 => "<VALUE 0>".into(),
                    Load => old,
                    Store => assign(v, &args[1]),
                    Pull => assign(v, &pop()),
                    _ => {
                        let plus = matches!(op, Inc | IncChk);
                        let sign = if plus { "+" } else { "-" };
                        let change = assign(v, &format!("<{sign} {old} 1>"));
                        if ins.branch.is_some() {
                            format!("<{} {change} {}>", if plus { "G?" } else { "L?" }, args[1])
                        } else {
                            change
                        }
                    }
                }
            }
            _ => {
                let name = match op {
                    Add => "+",
                    Sub => "-",
                    Mul => "*",
                    Div => "/",
                    Jg => "G?",
                    Jl => "L?",
                    Jz => "ZERO?",
                    Test => "BTST",
                    SetCursor => "CURSET",
                    _ if ins.has(flag::R0) => {
                        if let Some(at) = line.call {
                            args.remove(0);
                            return Ok(Form::Expr(format!("<R{at:X}{}>", arguments(&args))));
                        } else {
                            "APPLY"
                        }
                    }
                    _ => crate::zap::names::name(op.name())
                        .ok_or_else(|| format!("unsupported {}", op.name()))?,
                };
                format!("<{name}{}>", arguments(&args))
            }
        };
        if self.grammar.as_ref().is_some_and(|g| g.translates(ins)) {
            return Ok(Form::Expr(format!("<GETB ,ACTION-TO-ID {expr}>")));
        }
        Ok(Form::Expr(expr))
    }

    fn forms(&self, r: &Routine) -> Result<Vec<String>, String> {
        let mut targets = BTreeSet::new();
        for l in &r.code {
            if l.insn.op == Op::Jump {
                targets.extend(&l.successors)
            }
            if let Some(Target::Address(to)) = l.insn.branch.map(|b| b.to) {
                targets.insert(to);
            }
        }
        let mut forms: Vec<String> = Vec::new();
        let mut tell: Option<usize> = None;
        let mut pending: Vec<(usize, String, bool)> = Vec::new();
        let mut next = r.entry;
        for l in &r.code {
            let ins = l.insn;
            let reads = ins
                .operands()
                .iter()
                .filter(|&&v| v == Operand::Variable(0))
                .count()
                + usize::from(
                    matches!(ins.op, Op::RetPopped | Op::Pop)
                        || (ins.op == Op::Pull
                            && (ins.store.is_none() || ins.operands().is_empty()))
                        || (matches!(ins.op, Op::Inc | Op::Dec)
                            && ins.operands()[0].constant() == Some(0)),
                );
            if targets.contains(&ins.pc) || next != ins.pc {
                tell = None;
                pending.clear();
            }
            next = ins.next;
            let mut stack = Vec::new();
            let mut pure = matches!(
                ins.op,
                Op::Loadw | Op::Loadb | Op::Add | Op::Sub | Op::Mul | Op::Push
            );
            if reads > 0 {
                // A folded call after a global operand would read the global
                // before the call and force ZILF to save it in a temporary.
                let global_first = ins
                    .operands()
                    .iter()
                    .take_while(|&&v| v != Operand::Variable(0))
                    .any(|v| matches!(v, Operand::Variable(16..)));
                if reads <= pending.len()
                    && ins.op != Op::Pop
                    && ((reads == 1 && !global_first)
                        || pending[pending.len() - reads..].iter().all(|x| x.2))
                {
                    for (i, value, safe) in pending.drain(pending.len() - reads..) {
                        forms[i] = String::new();
                        stack.push(value);
                        pure &= safe;
                    }
                } else {
                    pending.clear();
                    pure = false;
                }
            }
            // Keep a join's zero test independent of the preceding arm's final SET.
            let value = if ins.op == Op::Jz
                && targets.contains(&ins.pc)
                && let [Operand::Variable(v @ 1..=15)] = ins.operands()
            {
                Form::Expr(format!("<BTST 0 .L{v}>"))
            } else {
                self.form(l, stack)?
            };
            let value = match value {
                Form::Tell(part) => {
                    pending.clear();
                    let index = *tell.get_or_insert(forms.len());
                    if index == forms.len() {
                        forms.push("<TELL".into());
                    } else {
                        forms[index].pop();
                        forms.push(String::new());
                    }
                    write!(forms[index], " {part}>").unwrap();
                    if ins.op == Op::PrintRet {
                        forms[index].push_str(" <RTRUE>");
                        tell = None;
                    }
                    continue;
                }
                Form::Expr(value) => value,
            };
            tell = None;
            let dst = ins.store.or((ins.op == Op::Push).then_some(0));
            let form = if dst == Some(0) && ins.branch.is_none() {
                let result = assign(0, &value);
                pending.push((forms.len(), value, pure));
                result
            } else {
                pending.clear();
                if dst == Some(0) {
                    // PUSH itself is true. VALUE 0 peeks at the stored result.
                    format!("<PROG () <PUSH {value}> <VALUE 0>>")
                } else if let Some(v) = dst {
                    assign(v, &value)
                } else {
                    value
                }
            };
            forms.push(form)
        }
        Ok(forms)
    }
}

fn arguments(args: &[String]) -> String {
    if args.is_empty() {
        String::new()
    } else {
        format!(" {}", args.join(" "))
    }
}

/// Recover ZIL declarations and routines from a disassembly of this story.
pub fn zil(story: &Story, found: &Disassembly) -> Result<String, String> {
    Ok(write(story, found)?.0)
}

pub(crate) fn write(
    story: &Story,
    found: &Disassembly,
) -> Result<(String, serde_json::Value), String> {
    let mut rows = Vec::new();
    if !matches!(found.version, 3..=6 | 8) {
        return Err(format!("unsupported ZIL version {}", found.version));
    }
    if story.sha256() != found.sha256 {
        return Err("disassembly belongs to another story".into());
    }
    let mut dictionary = story.dictionary().map_err(|e| e.to_string())?;
    let mut symbols = Symbols::new(story, found)?;
    if let Some(mut parser) = v6::parser(story, symbols.code, &dictionary) {
        if let Some((source, addresses)) = lalr::emit(story, &symbols, &dictionary) {
            symbols.lalr = Some(addresses);
            parser.source.push_str(&source);
        }
        symbols.parser = Some(parser);
    }
    let grammar = if symbols.parser.is_none() {
        grammar::find(story, &symbols, &mut dictionary)
    } else {
        None
    };
    let word_name = if symbols.parser.is_some() {
        v6::word_name
    } else {
        data::word_name
    };
    let words = dictionary
        .iter()
        .filter_map(|w| Some((w.address, word_name(w)?)))
        .collect();
    let tree = story.objects().map_err(|e| e.to_string())?;
    let tables = data::tables(
        story,
        &symbols,
        &tree,
        grammar.as_ref().and_then(|g| g.base),
    )
    .map_err(|e| e.to_string())?;
    symbols.tables = tables.bounds;
    symbols.pointers = tables.pointers;
    symbols.text_tables = tables.text_tables;
    let objects = tree.iter().map(data::object_name).collect();
    let writer = Writer {
        story,
        found: &symbols,
        words,
        objects,
        grammar,
    };
    let mut out = format!(
        "<VERSION {}>\n<CONSTANT RELEASEID {}>\n<SETG PRESERVE-SPACES? T>\n",
        found.version,
        u16::from_be_bytes([story.bytes()[2], story.bytes()[3]])
    );
    if found.version >= 5 {
        out.push_str("<SETG DO-FUNNY-RETURN? <>>\n");
    }
    out.push_str(
        &data::emit(
            story,
            &symbols,
            &dictionary,
            writer.grammar.as_ref().and_then(|g| g.base),
        )
        .map_err(|e| e.to_string())?,
    );
    if let Some(g) = &writer.grammar {
        out.push_str(&g.syntax);
    }
    for r in symbols.code {
        let name = if r.entry == found.initial_pc {
            "GO".to_string()
        } else {
            format!("R{:X}", r.address.unwrap_or(r.entry))
        };
        write!(out, "\n<ROUTINE {name} (").unwrap();
        if !r.locals.is_empty() {
            out.push_str("\"OPT\"");
            for (i, &n) in r.locals.iter().enumerate() {
                if n == 0 {
                    write!(out, " L{}", i + 1).unwrap();
                } else {
                    if symbols.tables.contains(&u32::from(n)) {
                        write!(out, " (L{} ,T{n:X})", i + 1).unwrap();
                    } else {
                        write!(out, " (L{} {})", i + 1, n as i16).unwrap();
                    }
                }
            }
        }
        let (body, mut row) =
            flow::measure(r, &writer.forms(r)?).map_err(|e| format!("{name}: {e}"))?;
        row.variables = r.locals.len();
        for l in &r.code {
            let ins = l.insn;
            row.operands += ins.operands().len();
            if matches!(ins.routine(), Some(Operand::Variable(_))) {
                row.unresolved_calls += 1;
                row.unnamed += 1;
            }
            for (i, &v) in ins.operands().iter().enumerate() {
                if ins.op != Op::Jump
                    && matches!(v, Operand::Large(_))
                    && ins.routine_place() != Some(i)
                    && data::address_operand(ins.op, i)
                    && writer.operand(ins.op, i, v).parse::<i16>().is_ok()
                {
                    row.unnamed += 1;
                }
            }
        }
        row.finish();
        rows.push(row);
        out.push_str(")\n");
        if r.entry == found.initial_pc {
            out.push_str(&data::reorder(&tree));
        }
        for line in body.lines() {
            writeln!(out, "  {line}").unwrap();
        }
        out.push_str(">\n");
    }
    let mut report = metrics::report(&rows);
    let mut counts = BTreeMap::<_, usize>::new();
    for kind in symbols.types.literals.values() {
        *counts.entry(*kind).or_default() += 1;
    }
    report["types"] = serde_json::json!({
        "literals":counts.into_iter().map(|(k,v)|(format!("{k:?}"),v)).collect::<BTreeMap<_,_>>(),
        "object_vectors":symbols.types.vectors.values().filter(|&&kind|kind==Kind::Object).count(),
    });
    let instructions: usize = rows.iter().map(|r| r.instructions).sum();
    report["coverage"] = metrics::coverage(story, &symbols, &tree, instructions);
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_runs_follow_calls_across_gaps() {
        let mut bytes = vec![0; 0x500];
        bytes[0] = 6;
        bytes[4..8].copy_from_slice(&[4, 0, 1, 4]);
        bytes[0x28..0x2c].copy_from_slice(&[0, 0, 0, 0x90]);
        bytes[0x410..0x412].copy_from_slice(&[0, 0xba]);
        for (at, to) in [(0x414, 0x0c), (0x430, 0x00)] {
            bytes[at..at + 5].copy_from_slice(&[0, 0x8f, 1, to, 0xb0]);
        }
        for at in [0x400, 0x404, 0x480] {
            bytes[at..at + 2].copy_from_slice(&[0, 0xb0]);
        }
        let story = Story::new(bytes).unwrap();
        let found = crate::disassemble(&story, &[], true);
        let symbols = Symbols::new(&story, &found).unwrap();
        let starts: Vec<_> = symbols.code.iter().map(Routine::start).collect();
        assert_eq!(starts, [0x400, 0x404, 0x410, 0x414, 0x430]);
    }
}
