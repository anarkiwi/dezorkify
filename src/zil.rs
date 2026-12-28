//! Editable ZIL for ZILF.
mod data;
mod flow;
mod grammar;
pub(crate) mod metrics;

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

/// ZILF normalizes sentence spacing within a literal. Keep the following
/// spaces in their own TELL argument.
fn tell(text: &str) -> String {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(c, '\n' | '.' | '!' | '?') && text[i + 1..].starts_with("  ") {
            parts.push(quote(&text[start..=i]));
            start = i + 1;
        }
    }
    parts.push(quote(&text[start..]));
    parts.join(" ")
}

/// Infocom and ZILF pack code together. The sweep can also decode parts of
/// the string pools on either side as candidate routines.
struct Symbols<'a> {
    found: &'a Disassembly,
    code: &'a [Routine],
    strings: BTreeSet<u16>,
    tables: BTreeSet<u32>,
    pointers: BTreeSet<u32>,
}

impl<'a> Symbols<'a> {
    fn new(story: &Story, found: &'a Disassembly) -> Result<Self, String> {
        let all = &found.routines;
        let root = |r: &Routine| r.basis == crate::Basis::Decoded;
        let mut first = all.iter().position(root).ok_or("no entry routine")?;
        let mut end = all.iter().rposition(root).unwrap() + 1;
        let layout = story.layout();
        let limit = |r: &Routine| r.code.last().map_or(r.entry, |l| l.insn.next);
        let adjacent =
            |i: usize| layout.string_from(limit(&all[i - 1])).map(|p| p.0) == all[i].address;
        while first > 0 && adjacent(first) {
            first -= 1;
        }
        while end < all.len() && adjacent(end) {
            end += 1;
        }
        let code = &all[first..end];
        let mut strings = BTreeSet::new();
        let start = code[0].address.unwrap_or(code[0].entry);
        for (mut at, until) in [(layout.high, start), (limit(&all[end - 1]), layout.length)] {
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
            tables: BTreeSet::new(),
            pointers: BTreeSet::new(),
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
    if !symbols.strings.contains(&n) {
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
        let n = match x {
            Operand::Variable(v) => {
                return self
                    .grammar
                    .as_ref()
                    .and_then(|g| g.global(v))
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
            (TestAttr | SetAttr | ClearAttr, 1) => return format!(",FLAG{n}"),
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
            if self.found.tables.contains(&u32::from(n)) {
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

    fn form(&self, line: &Line, mut stack: Vec<String>) -> Result<String, String> {
        use Op::*;
        let ins = line.insn;
        let op = ins.op;
        let required = match op {
            Store | IncChk | DecChk => 2,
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
        let text = || tell(line.text.as_deref().unwrap_or_default());
        let expr = match op {
            CheckArgCount => format!("<ASSIGNED? L{}>", arg()),
            Jump | Nop => String::new(),
            Print => format!("<TELL {}>", text()),
            PrintRet => format!("<TELL {} CR> <RTRUE>", text()),
            PrintNum => format!("<TELL N {}>", arg()),
            PrintObj => format!("<TELL D {}>", arg()),
            PrintChar => format!("<TELL C {}>", arg()),
            PrintPaddr => format!("<TELL {}>", arg()),
            NewLine => "<CRLF>".into(),
            RetPopped => format!("<RETURN {}>", pop()),
            Pop => "<POP>".into(),
            Push => args.remove(0),
            Load if ins.operands()[0].constant().is_none() => format!("<VALUE {}>", arg()),
            Store if ins.operands()[0].constant().is_none() => {
                format!("<SETG {} {}>", arg(), args[1])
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
                            return Ok(format!("<R{at:X}{}>", arguments(&args)));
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
            return Ok(format!("<GETB ,ACTION-TO-ID {expr}>"));
        }
        Ok(expr)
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
        let mut forms = Vec::new();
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
                    matches!(ins.op, Op::RetPopped | Op::Pull | Op::Pop)
                        || (matches!(ins.op, Op::Inc | Op::Dec)
                            && ins.operands()[0].constant() == Some(0)),
                );
            if targets.contains(&ins.pc) || next != ins.pc {
                pending.clear();
            }
            next = ins.next;
            let mut stack = Vec::new();
            let mut pure = matches!(
                ins.op,
                Op::Loadw | Op::Loadb | Op::Add | Op::Sub | Op::Mul | Op::Push
            );
            if reads > 0 {
                // Z-machine pops left to right. Only reorder independent reads.
                if reads <= pending.len()
                    && ins.op != Op::Pop
                    && (reads == 1 || pending[pending.len() - reads..].iter().all(|x| x.2))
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
            let value = self.form(l, stack)?;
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
    if !matches!(found.version, 3 | 4 | 5 | 8) {
        return Err(format!("unsupported ZIL version {}", found.version));
    }
    if story.sha256() != found.sha256 {
        return Err("disassembly belongs to another story".into());
    }
    let dictionary = story.dictionary().map_err(|e| e.to_string())?;
    let mut symbols = Symbols::new(story, found)?;
    let grammar = grammar::find(story, &symbols, &dictionary);
    let words = dictionary
        .iter()
        .filter_map(|w| Some((w.address, data::word_name(w)?)))
        .collect();
    let tree = story.objects().map_err(|e| e.to_string())?;
    (symbols.tables, symbols.pointers) =
        data::tables(story, &symbols, &tree, grammar.as_ref().map(|g| g.base))
            .map_err(|e| e.to_string())?;
    let objects = tree.iter().map(data::object_name).collect();
    let writer = Writer {
        story,
        found: &symbols,
        words,
        objects,
        grammar,
    };
    let mut out = format!(
        "<VERSION {}>\n<CONSTANT RELEASEID {}>\n",
        found.version,
        u16::from_be_bytes([story.bytes()[2], story.bytes()[3]])
    );
    out.push_str(
        &data::emit(
            story,
            &symbols,
            writer.grammar.as_ref().map(|g| g.base),
            writer.grammar.as_ref().is_some_and(|g| g.compact),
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
                    write!(out, " (L{} {})", i + 1, n as i16).unwrap();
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
    let instructions: usize = rows.iter().map(|r| r.instructions).sum();
    let decoded: usize = found.routines.iter().map(|r| r.code.len()).sum();
    report["coverage"] = serde_json::json!({"emitted":instructions,"decoded":decoded,"excluded_candidates":found.routines.len()-symbols.code.len(),"share":instructions as f64/decoded as f64});
    Ok((out, report))
}
