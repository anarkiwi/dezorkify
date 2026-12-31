//! Editable ZIL for ZILF.
mod data;
mod evidence;
mod flow;
mod grammar;
mod inform;
pub mod ir;
mod lalr;
pub(crate) mod metrics;
pub(crate) mod packing;
mod planner;
mod recovery;
mod types;
mod v6;
use types::Kind;

use crate::{Disassembly, Line, Op, Operand, Routine, Story, Target, opcode::flag};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

// ZILF elides a bare POP in statement position.
const DISCARD_TOP: &str = "<ZERO? <POP>>";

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
    string_bounds: BTreeSet<u32>,
    parser: Option<v6::Parser>,
    inform: Option<inform::Parser>,
    lalr: Option<[u32; 2]>,
    types: types::Types,
    global_names: BTreeMap<u8, &'static str>,
    actions: grammar::Actions,
    tables: BTreeSet<u32>,
    pointers: BTreeSet<u32>,
    forms: BTreeSet<u32>,
    shuffled: BTreeSet<u16>,
    text_tables: BTreeSet<u32>,
    byte_vectors: BTreeSet<u32>,
    rulebooks: BTreeSet<u32>,
    experimental_inform: bool,
}

pub(crate) fn packed_code(
    story: &Story,
    found: &Disassembly,
) -> Result<std::ops::Range<usize>, String> {
    let all = &found.routines;
    let root = |r: &Routine| r.basis == crate::Basis::Decoded && !r.code.is_empty();
    let mut first = all.iter().position(root).ok_or("no entry routine")?;
    let mut end = all.iter().rposition(root).unwrap() + 1;
    let layout = story.layout();
    if layout.version == 3
        && let Some(handlers) = grammar::handler_range(story, all)
    {
        first = first.min(handlers.start);
        end = end.max(handlers.end);
    }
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
                && !all[i].code.is_empty()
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
    fn field_routine(&self, story: &Story, field: &crate::Property) -> Option<&Routine> {
        let word = u16::from_be_bytes(field.data.as_slice().try_into().ok()?);
        if word == 0 {
            return None;
        }
        let at = story.layout().routine(word);
        let index = self.code.binary_search_by_key(&at, Routine::start).ok()?;
        Some(&self.code[index])
    }

    fn name_callbacks(&mut self, story: &Story, tree: &[crate::Object]) {
        let Some(property) = self.actions.property else {
            return;
        };
        let mut owners = BTreeMap::new();
        for object in tree {
            for field in &object.properties {
                if u16::from(field.id) != property {
                    continue;
                }
                if field.data == [0, 0] {
                    continue;
                }
                let Some(target) = self.field_routine(story, field).filter(|r| {
                    r.entry != self.found.initial_pc && !self.pointers.contains(&field.address)
                }) else {
                    self.actions.unresolved_callbacks += 1;
                    continue;
                };
                owners
                    .entry(target.start())
                    .and_modify(|owner| *owner = None)
                    .or_insert(Some(object));
            }
        }
        for (at, owner) in owners {
            if let Some(object) = owner
                && !self.actions.parser_targets.contains(&at)
                && let std::collections::btree_map::Entry::Vacant(entry) =
                    self.actions.handlers.entry(at)
            {
                entry.insert(format!(
                    "F-{}",
                    data::object_name(object, self.actions.player)
                ));
                self.actions.named_callbacks += 1;
            }
        }
    }

    fn property_name(&self, n: u16) -> String {
        if self.actions.property == Some(n) {
            ",P?ACTION".into()
        } else {
            format!(",P?PROP{n}")
        }
    }

    fn routine_name(&self, at: u32) -> String {
        self.actions
            .handlers
            .get(&at)
            .cloned()
            .unwrap_or_else(|| format!("R{at:X}"))
    }

    fn variable(&self, v: u8) -> String {
        match v {
            0 => "<POP>".into(),
            1..=15 => format!(".L{v}"),
            _ => format!(",{}", self.global(v)),
        }
    }

    fn assign(&self, v: u8, value: &str) -> String {
        match v {
            0 => format!("<PUSH {value}>"),
            1..=15 => format!("<SET L{v} {value}>"),
            _ => format!("<SETG {} {value}>", self.global(v)),
        }
    }

    /// Variable zero as a destination replaces the top word. A result
    /// stored to zero instead pushes a new word.
    fn named_variable(
        &self,
        ins: crate::Insn,
        args: &[String],
        pop: impl FnOnce() -> String,
    ) -> String {
        use Op::*;
        let selector = ins.operands()[0];
        let direct = selector.constant().map(|n| n as u8);
        let mut bindings = String::new();
        // SETG evaluates its value first. Capture a stack selector before
        // another pop or a read-modify-write can consume it.
        let target = match direct {
            Some(0) => "0",
            None if selector == Operand::Variable(0)
                && ins.op != Load
                && args[0].starts_with('<') =>
            {
                write!(bindings, "(DEST {})", args[0]).unwrap();
                ".DEST"
            }
            _ => &args[0],
        };
        let assign = |value: &str| match direct {
            Some(v @ 1..) => self.assign(v, value),
            _ => format!("<SETG {target} {value}>"),
        };
        let read = || match direct {
            Some(v @ 1..) => self.variable(v),
            _ => format!("<VALUE {target}>"),
        };
        let expr = match ins.op {
            Load => read(),
            Store => assign(&args[1]),
            Pull => assign(&pop()),
            Inc | Dec if direct == Some(0) => {
                let sign = if ins.op == Inc { "+" } else { "-" };
                self.assign(0, &format!("<{sign} {} 1>", pop()))
            }
            _ => {
                let (sign, cmp) = if matches!(ins.op, Inc | IncChk) {
                    ("+", "G?")
                } else {
                    ("-", "L?")
                };
                let change = assign(&format!("<{sign} {} 1>", read()));
                if ins.branch.is_none() {
                    change
                } else {
                    let limit = match ins.operands()[1] {
                        Operand::Variable(v) if direct.is_none() || direct == Some(v) => {
                            write!(bindings, "(LIMIT {})", args[1]).unwrap();
                            ".LIMIT"
                        }
                        _ => &args[1],
                    };
                    format!("<{cmp} {change} {limit}>")
                }
            }
        };
        if bindings.is_empty() {
            expr
        } else {
            format!("<BIND ({bindings}) {expr}>")
        }
    }

    fn global(&self, v: u8) -> String {
        self.global_names
            .get(&v)
            .map_or_else(|| format!("G{}", v - 16), |&name| name.into())
    }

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
            string_bounds: BTreeSet::new(),
            strings,
            parser: None,
            inform: None,
            lalr: None,
            types: types::Types::default(),
            global_names: BTreeMap::new(),
            actions: grammar::Actions::default(),
            tables: BTreeSet::new(),
            pointers: BTreeSet::new(),
            forms: BTreeSet::new(),
            shuffled: BTreeSet::new(),
            text_tables: BTreeSet::new(),
            byte_vectors: BTreeSet::new(),
            rulebooks: BTreeSet::new(),
            experimental_inform: false,
        })
    }
}

fn routine_symbol(story: &Story, symbols: &Symbols<'_>, n: u16) -> Option<String> {
    symbol(story, symbols, n).filter(|s| !s.starts_with('"') && s != "GO")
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
            symbols.routine_name(at)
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
    soft_globals: bool,
    pool: packing::Pool<'a>,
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
                    .map_or_else(|| self.found.variable(v), |name| format!(",{name}"));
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
                return if self.found.inform.is_some() {
                    ",IF-DICT".into()
                } else {
                    "<GET 0 4>".into()
                };
            }
            (GetProp | GetPropAddr | PutProp | GetNextProp, 1) if n != 0 => {
                return self.found.property_name(n);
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

    fn literal(
        &self,
        plan: &mut planner::Plan,
        line: &Line,
        i: usize,
        x: Operand,
    ) -> Option<String> {
        let n = x.constant()?;
        if line.insn.op == Op::Store
            && i == 1
            && let Some(v) = line.insn.operands()[0]
                .constant()
                .and_then(|v| u8::try_from(v).ok())
            && self.found.types.arithmetic.contains(&v)
            && !matches!(
                self.found.types.globals[usize::from(v)],
                Kind::Table | Kind::Routine | Kind::Text
            )
        {
            return Some((n as i16).to_string());
        }
        // ZILF sorts the string pool, so the empty string is its lower bound.
        if i == 2 && self.found.string_bounds.contains(&line.insn.pc) {
            return Some(quote(""));
        }
        if i == 2
            && self
                .found
                .inform
                .as_ref()
                .is_some_and(|parser| parser.readable.contains(&line.insn.pc))
        {
            return Some("<GET 0 2>".into());
        }
        let actions = &self.found.actions;
        let key = (line.insn.pc, i);
        if line.call.is_some() && line.call == actions.perform {
            if i == 1 {
                plan.dispatcher.action_arguments += 1;
                if let Some(name) = actions.action(n) {
                    return Some(plan.literal(
                        line.insn,
                        i,
                        Kind::Action,
                        n,
                        format!(",ACT-{name}"),
                    ));
                }
                plan.dispatcher.unresolved_actions += 1;
            }
            if (2..=3).contains(&i) && n != 0 {
                plan.dispatcher.object_arguments += 1;
                let types = &self.found.types;
                let last = if self.story.layout().version == 3 {
                    31
                } else {
                    63
                };
                let action = line.insn.operands()[1].constant();
                if (types.literals.get(&key) == Some(&Kind::Object)
                    || (types.object_or_property.contains(&key)
                        && actions.object_slot(n, last, action, i - 1)))
                    && let Some(name) = self.objects.get(usize::from(n - 1))
                {
                    return Some(plan.literal(line.insn, i, Kind::Object, n, format!(",{name}")));
                }
                plan.dispatcher.unresolved_objects += 1;
            }
        }
        if line.insn.op == Op::Je
            && let Some(name) = actions.action_name(line.insn.operands(), i, n)
        {
            return Some(plan.literal(line.insn, i, Kind::Action, n, format!(",ACT-{name}")));
        }
        if line.insn.op == Op::Je
            && self.found.shuffled.contains(&n)
            && let Ok((text, _)) = self.story.text(self.story.layout().string(n))
        {
            return Some(quote(&text));
        }
        let kind = self.found.types.literals.get(&key)?;
        let v3 = self.story.layout().version == 3;
        let name = match kind {
            Kind::Object => self
                .objects
                .get(usize::from(n.checked_sub(1)?))
                .map(|s| format!(",{s}")),
            Kind::Property if n > 0 && n <= if v3 { 31 } else { 63 } => {
                Some(self.found.property_name(n))
            }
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
        }?;
        Some(plan.literal(line.insn, i, *kind, n, name))
    }

    fn form(
        &self,
        plan: &mut planner::Plan,
        line: &Line,
        mut stack: Vec<String>,
        alternatives: u8,
    ) -> Result<Form, String> {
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
                } else if let Some(s) = self.literal(plan, line, i, x) {
                    s
                } else {
                    self.operand(op, i, x)
                }
            })
            .collect();
        // The original sign of a fixed scan base can select the direction
        // of address subtraction even when relocation changes its high bit.
        if matches!(op, Jl | Jg)
            && let [Operand::Variable(v), zero] = ins.operands()
            && zero.constant() == Some(0)
            && self.found.types.fixed_scans.contains(v)
            && let Ok(n) = self
                .story
                .memory()
                .word(self.story.layout().globals + 2 * u32::from(*v - 16))
            && self.found.tables.contains(&u32::from(n))
        {
            args[0] = (n as i16).to_string();
        }
        if alternatives != 0 && matches!(op, Add | Sub | And | Or | Mul) && args.len() == 2 {
            // Dropping a physical POP would change subsequent stack accesses.
            let keep = (0..2)
                .filter(|&i| {
                    alternatives & (1 << i) != 0
                        && match ins.operands()[1 - i] {
                            Operand::Variable(v) => v != 0,
                            literal => {
                                args[1 - i] == (literal.constant().unwrap() as i16).to_string()
                            }
                        }
                })
                .min_by_key(|&i| args[i].len());
            if let Some(i) = keep
                && plan.choose(
                    ins.pc,
                    "expression",
                    serde_json::json!({"mask":alternatives, "operand":i}),
                    [
                        ("operation", [1, args[0].len() + args[1].len()]),
                        ("operand", [0, args[i].len()]),
                    ],
                )
            {
                return Ok(Form::Expr(args.swap_remove(i)));
            }
        }
        if let Some(g) = &self.grammar
            && g.action_table(ins)
            && let Some(index) = args.get_mut(1)
        {
            *index = format!("<GETB ,ID-TO-ACTION {index}>");
        }
        if let Some(parser) = &self.found.inform
            && let Some(form) = parser.expression(ins, &args)
        {
            return Ok(Form::Expr(form));
        }
        // Surplus constants have no evaluation side effects. Version 6
        // accepts an explicit cursor window and single-operand visibility controls.
        let arity = match op {
            EraseWindow | SetWindow => 1,
            ReadChar => 3,
            SetCursor
                if self.story.layout().version != 6
                    && ins.operands().get(2).and_then(|v| v.constant()) == Some(1) =>
            {
                2
            }
            _ => args.len(),
        };
        if args.len() > arity
            && ins.operands()[arity..]
                .iter()
                .all(|x| x.constant().is_some())
        {
            args.truncate(arity);
        }
        let arg = || args.first().map(String::as_str).unwrap_or("");
        let text = || {
            self.pool
                .reference(line.text.as_deref().unwrap_or_default())
        };
        let expr = match op {
            // ZAPF writes its own compiler signature in the final eight header bytes.
            Loadb
                if ins.operands()[0].constant() == Some(0)
                    && let Some(offset @ 56..=63) = ins.operands()[1].constant() =>
            {
                self.story.bytes()[usize::from(offset)].to_string()
            }
            CheckArgCount => match ins.operands()[0].constant() {
                Some(0) => "<EQUAL? 0 0>".into(),
                Some(n @ 1..=7) => format!("<ASSIGNED? L{n}>"),
                Some(_) => "<EQUAL? 0 1>".into(),
                None => {
                    // Signed comparison after biasing both unsigned operands.
                    let mut test = format!("<NOT <G? <+ {} -32768> <COND", arg());
                    for n in (1..=7).rev() {
                        write!(test, " (<ASSIGNED? L{n}> {})", n - 32768).unwrap();
                    }
                    test.push_str(" (T -32768)>>>");
                    test
                }
            },
            ReadChar if args.is_empty() => "<INPUT 1>".into(),
            SetCursor if self.story.layout().version != 6 && args.len() == 1 => {
                format!("<CURSET {} 0>", arg())
            }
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
            Pop => DISCARD_TOP.into(),
            Pull if ins.store.is_some() => {
                if args.is_empty() {
                    pop()
                } else {
                    format!("<POP {}>", arg())
                }
            }
            Push => args.remove(0),
            Store | Pull | Inc | Dec | IncChk | DecChk | Load => {
                self.found.named_variable(ins, &args, pop)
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
                        if let Some(at) = line.call
                            && self
                                .found
                                .code
                                .binary_search_by_key(&at, Routine::start)
                                .is_err()
                        {
                            args[0] = ins.operands()[0].constant().unwrap().to_string();
                            return Ok(Form::Expr(format!("<APPLY{}>", arguments(&args))));
                        }
                        if let Some(at) = line.call {
                            args.remove(0);
                            return Ok(Form::Expr(format!(
                                "<{}{}>",
                                self.found.routine_name(at),
                                arguments(&args)
                            )));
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

    fn forms(
        &self,
        plan: &mut planner::Plan,
        r: &Routine,
        frame: &crate::facts::Frame,
    ) -> Result<Vec<String>, String> {
        let mut targets = BTreeSet::new();
        for l in &r.code {
            if l.insn.op == Op::Jump {
                targets.extend(&l.successors)
            }
            if let Some(Target::Address(to)) = l.insn.branch.map(|b| b.to) {
                targets.insert(to);
            }
        }
        let mut selects = BTreeMap::new();
        let mut arms = BTreeSet::new();
        if !frame.irreducible {
            for &[join, test, yes, no] in &frame.selects {
                let [consumer, condition, a, b] = [join, test, yes, no]
                    .map(|pc| r.code.binary_search_by_key(&pc, |l| l.insn.pc).unwrap());
                let guard = r.code[condition].insn;
                if !matches!(
                    guard.op,
                    Op::Jz | Op::Je | Op::Jl | Op::Jg | Op::Test | Op::TestAttr
                ) || !matches!(
                    guard.branch.map(|branch| branch.to),
                    Some(Target::Address(_))
                ) || ![a, b]
                    .iter()
                    .all(|&i| matches!(r.code[i].insn.op, Op::Push | Op::Loadb | Op::Loadw))
                    || !r.code[consumer]
                        .insn
                        .operands()
                        .contains(&Operand::Variable(0))
                {
                    continue;
                }
                if !plan.choose(test,"select",serde_json::json!({"opcode":guard.op.name(),"yes":r.code[a].insn.op.name(),"no":r.code[b].insn.op.name()}),[("retain",[3]),("conditional",[0])]) {continue;}
                selects.insert(join, [condition, a, b]);
                arms.extend([yes, no]);
                plan.selections.insert((r.entry, test), join);
            }
        }
        let mut forms: Vec<String> = Vec::new();
        let mut tell: Option<usize> = None;
        let mut expressions = BTreeMap::<u32, (usize, String, bool)>::new();

        let mut next = r.entry;
        for l in &r.code {
            let ins = l.insn;
            if targets.contains(&ins.pc) || next != ins.pc {
                tell = None;
                expressions.clear();
            }
            if ins.op == Op::Pop
                && let Some((pc, (i, call, _))) = expressions.pop_last()
                && r.code[i].insn.next == ins.pc
                && r.code[i].insn.routine().is_some()
            {
                // V3 and V4 calls always return a word.
                forms[i] = format!("<ZERO? {call}>");
                plan.fold(pc, ins.pc);
                plan.discard(pc);
                forms.push(String::new());
                expressions.clear();
                next = ins.next;
                continue;
            }
            next = ins.next;
            let mut stack = Vec::new();
            let mut prefix = String::new();
            let site = &frame.sites[&ins.pc];
            let mut pure = !site.ordered;
            let reads = site.pops;
            if let Some(&[condition, a, b]) = selects.get(&ins.pc) {
                for i in [condition, a, b] {
                    plan.fold(ins.pc, r.code[i].insn.pc);
                }
                let [test, yes, no] = [condition, a, b].map(|i| std::mem::take(&mut forms[i]));
                stack.push(format!("<COND ({test} {yes}) (T {no})>"));
                plan.stack_inputs(1, 1);
            } else if reads > 0 {
                let sources = &site.inputs;
                let connected =
                    reads == sources.len() && sources.iter().all(|pc| expressions.contains_key(pc));
                let strategy = if connected {
                    plan.stack(
                        ins,
                        reads,
                        sources.iter().all(|pc| expressions[pc].2),
                        r.locals.len(),
                    )
                } else {
                    planner::Stack::Constrained
                };
                if strategy == planner::Stack::Inline {
                    plan.stack_inputs(reads, reads);
                    for pc in sources {
                        let (i, value, safe) = expressions.remove(pc).unwrap();
                        plan.fold(ins.pc, *pc);
                        forms[i].clear();
                        stack.push(value);
                        pure &= safe;
                    }
                } else {
                    let mut linked = 0;
                    if reads > 1 {
                        let mut first = forms.len();
                        for pc in sources
                            .iter()
                            .rev()
                            .take_while(|_| strategy != planner::Stack::Materialize)
                        {
                            let Some(&(i, _, _)) = expressions.get(pc) else {
                                break;
                            };
                            let source = r.code[i].insn;
                            if source.op != Op::Push || source.operands()[0] == Operand::Variable(0)
                            {
                                break;
                            }
                            first = i;
                            plan.fold(ins.pc, *pc);
                            forms[i].clear();
                            stack.push(expressions.remove(pc).unwrap().1);
                        }
                        // ZILF preserves each POP preceding another POP in a
                        // temporary. Reuse slots dead on every outgoing path.
                        linked = stack.len();
                        let pops = reads - linked;
                        if pops > 1 && r.locals.len() + (pops - 1) > 15 {
                            let mask = frame.sites[&r.code[first].insn.pc].live;
                            for slot in (1..=r.locals.len())
                                .filter(|s| mask & (1 << s) == 0)
                                .take(pops - 1)
                            {
                                write!(prefix, " <SET L{slot} <POP>>").unwrap();
                                stack.push(format!(".L{slot}"));
                            }
                        }
                        stack.reverse();
                    }
                    let reason = if strategy == planner::Stack::Materialize {
                        "selected"
                    } else if connected {
                        "effect_order"
                    } else if site.explicit_stack {
                        "explicit_frame"
                    } else if targets.contains(&ins.pc) {
                        "join"
                    } else {
                        "unlinked"
                    };
                    if linked < reads {
                        plan.block(ins, site, "pop", reason, reads - linked);
                    }
                    let spills = stack.len() - linked;
                    if spills > 0 {
                        plan.block(ins, site, "temporary", "operand_order", spills);
                        plan.spills += spills;
                    }
                    plan.stack_inputs(reads, linked);
                    expressions.clear();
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
                self.form(plan, l, stack, site.alternatives)?
            };
            let value = match value {
                Form::Tell(part) => {
                    expressions.clear();
                    let index = *tell.get_or_insert(forms.len());
                    if index == forms.len() {
                        forms.push("<TELL".into());
                    } else {
                        plan.fold(r.code[index].insn.pc, ins.pc);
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
            let value = if prefix.is_empty() {
                value
            } else {
                format!("<PROG (){prefix} {value}>")
            };
            tell = None;
            let dst = ins.store.or((ins.op == Op::Push).then_some(0));
            let form = if arms.contains(&ins.pc) {
                expressions.clear();
                value
            } else if dst == Some(0)
                && ins.branch.is_some()
                && site.unused_result
                && matches!(ins.op, Op::GetChild | Op::GetSibling)
                && plan.choose(
                    ins.pc,
                    "test",
                    serde_json::json!({"opcode":ins.op.name()}),
                    [("retain", [1]), ("predicate", [0])],
                )
            {
                expressions.clear();
                plan.tests.push((r.entry, ins.pc));
                value
            } else if dst == Some(0)
                && ins.branch.is_none()
                && site.unused_result
                && (ins.routine().is_some() || ins.op == Op::Random)
                && plan.choose(
                    ins.pc,
                    if ins.op == Op::Random {
                        "effect"
                    } else {
                        "call"
                    },
                    serde_json::json!({"opcode":ins.op.name()}),
                    [("retain", [1]), ("discard", [0])],
                )
            {
                expressions.clear();
                if ins.routine().is_some() {
                    plan.discard(ins.pc);
                }
                value
            } else if dst == Some(0) && ins.branch.is_none() {
                let result = self.found.assign(0, &value);
                expressions.insert(ins.pc, (forms.len(), value, pure));
                result
            } else {
                expressions.clear();
                if dst == Some(0) {
                    // Only a real split needs a predicate. In statement position
                    // VALUE 0 would push a second copy of the result.
                    if ins
                        .branch
                        .is_some_and(|b| b.to == Target::Address(ins.next))
                    {
                        self.found.assign(0, &value)
                    } else {
                        format!("<PROG () <PUSH {value}> <VALUE 0>>")
                    }
                } else if let Some(v @ 16..) = dst
                    && ins.branch.is_some()
                    && self.soft_globals
                {
                    // ZILF's predicate form of SETG cannot write a table-backed global.
                    format!(
                        "<PROG () {} {}>",
                        self.found.assign(v, &value),
                        self.found.variable(v)
                    )
                } else if let Some(v) = dst {
                    self.found.assign(v, &value)
                } else {
                    value
                }
            };
            forms.push(form)
        }
        for (line, form) in r.code.iter().zip(&forms) {
            let ins = line.insn;
            if (ins.store == Some(0) || ins.op == Op::Push)
                && (form.starts_with("<PUSH ") || form.starts_with("<PROG () <PUSH "))
            {
                let site = &frame.sites[&ins.pc];
                let kind = if ins.routine().is_some() {
                    "call"
                } else if ins.op == Op::Random {
                    "effect"
                } else if ins.branch.is_some() {
                    "test"
                } else {
                    "push"
                };
                let reason = if site.unused_result {
                    "selected"
                } else if site.required {
                    "stack_demand"
                } else if site.explicit_stack {
                    "explicit_frame"
                } else if !site.users.is_empty() {
                    "ssa_use"
                } else {
                    "no_rule"
                };
                plan.block(ins, site, kind, reason, 1);
            }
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
    Ok(write(story, found, false)?.0)
}

fn analyze(story: &Story, found: &Disassembly) -> Result<crate::Facts, String> {
    if !matches!(found.version, 3..=6 | 8) {
        return Err(format!("unsupported ZIL version {}", found.version));
    }
    if story.sha256() != found.sha256 {
        return Err("disassembly belongs to another story".into());
    }
    crate::mlir::recover(story, found)
}

pub(crate) fn write(
    story: &Story,
    found: &Disassembly,
    experimental_inform: bool,
) -> Result<(String, serde_json::Value), String> {
    let facts = analyze(story, found)?;
    emit(
        story,
        found,
        experimental_inform,
        &facts,
        &BTreeMap::new(),
        &BTreeMap::new(),
        false,
    )
}

pub(crate) fn emit(
    story: &Story,
    found: &Disassembly,
    experimental_inform: bool,
    facts: &crate::Facts,
    overrides: &BTreeMap<u32, String>,
    expressions: &BTreeMap<String, String>,
    retain: bool,
) -> Result<(String, serde_json::Value), String> {
    render(
        story,
        found,
        experimental_inform,
        facts,
        overrides,
        planner::Plan::new(expressions, retain),
        None,
    )
}

fn render(
    story: &Story,
    found: &Disassembly,
    experimental_inform: bool,
    facts: &crate::Facts,
    overrides: &BTreeMap<u32, String>,
    mut plan: planner::Plan,
    mut capture: Option<&mut ir::Builder>,
) -> Result<(String, serde_json::Value), String> {
    let mut rows = Vec::new();
    let mut evidence = evidence::Evidence::new(facts, found, overrides)?;
    let mut dictionary = story.dictionary().map_err(|e| e.to_string())?;
    let mut symbols = Symbols::new(story, found)?;
    symbols.string_bounds = recovery::string_bounds(story, facts, &symbols.strings);
    symbols.types = types::Types::read(symbols.code, facts)?;
    if let Some((mut parser, actions, table)) = v6::parser(story, symbols.code, &dictionary) {
        actions.bind(&mut symbols, (true, table), &mut parser.source);
        symbols.parser = Some(parser);
    }
    symbols.experimental_inform = experimental_inform;
    symbols.inform = inform::Parser::find(story, &symbols, &dictionary, facts);
    let grammar = if symbols.parser.is_none() && symbols.inform.is_none() {
        grammar::find(story, &mut symbols, &mut dictionary, facts)
    } else {
        None
    };
    let words = if let Some(parser) = &symbols.inform {
        parser.names.clone()
    } else {
        dictionary
            .iter()
            .filter_map(|w| Some((w.address, data::word_name(w)?)))
            .collect()
    };
    let tree = story.objects().map_err(|e| e.to_string())?;
    if symbols.inform.is_some() {
        for p in tree.iter().flat_map(|o| &o.properties) {
            if let Some(sites) = symbols.types.guarded_selectors.get(&u16::from(p.id))
                && let [hi, lo] = p.data.as_slice()
            {
                let selector = u16::from_be_bytes([*hi, *lo]);
                if (2..=63).contains(&selector) {
                    symbols
                        .types
                        .guarded_methods
                        .entry(selector)
                        .or_default()
                        .extend(sites);
                }
            }
        }
    }
    let tables = data::tables(
        story,
        &symbols,
        &tree,
        &dictionary,
        grammar.as_ref().and_then(|g| g.base),
    )
    .map_err(|e| e.to_string())?;
    symbols.rulebooks = tables.rulebooks;
    symbols.tables = tables.bounds;
    symbols.pointers = tables.pointers;
    symbols.forms = tables.forms;
    symbols.shuffled = tables.shuffled;
    symbols.text_tables = tables.text_tables;
    symbols.byte_vectors = tables.byte_vectors;
    symbols
        .types
        .callback_arguments(symbols.code, story.layout(), |n| {
            words.contains_key(&n) || symbols.tables.contains(&n)
        });
    symbols.name_callbacks(story, &tree);
    if symbols.parser.is_some()
        && let Some((source, addresses)) = lalr::emit(story, &symbols, &dictionary)
    {
        symbols.lalr = Some(addresses);
        symbols.parser.as_mut().unwrap().source.push_str(&source);
    }
    let objects = tree
        .iter()
        .map(|o| data::object_name(o, symbols.actions.player))
        .collect();
    let writer = Writer {
        story,
        found: &symbols,
        words,
        objects,
        grammar,
        soft_globals: data::soft_globals(&symbols, None, 0),
        pool: if experimental_inform {
            packing::Pool::new(story, symbols.code)
        } else {
            packing::Pool::default()
        },
    };
    let mut out = format!(
        "<VERSION {}>\n<CONSTANT RELEASEID {}>\n<SETG PRESERVE-SPACES? T>\n",
        found.version,
        u16::from_be_bytes([story.bytes()[2], story.bytes()[3]])
    );
    let dict = story.layout().dictionary as usize;
    if let Some(&len) = story.bytes().get(dict)
        && let Some(chars) = story.bytes().get(dict + 1..dict + 1 + usize::from(len))
        && chars != b",.\""
        && chars.iter().all(u8::is_ascii_graphic)
    {
        writeln!(
            out,
            "<SETG SIBREAKS {}>",
            quote(&String::from_utf8_lossy(chars))
        )
        .unwrap();
    }
    if found.version >= 5 {
        out.push_str("<SETG DO-FUNNY-RETURN? <>>\n");
    }
    writer.pool.declare(&mut out);
    let mut data_map = ir::DataMap::new(capture.is_some().then_some(out.len()));
    out.push_str(
        &data::emit(
            &mut evidence,
            story,
            &symbols,
            &dictionary,
            writer.grammar.as_ref().and_then(|g| g.base),
            &mut data_map,
        )
        .map_err(|e| e.to_string())?,
    );
    if let Some(builder) = &mut capture {
        builder.declarations(story, &writer, &tree, data_map, out.len());
        plan.source = Some(ir::SourceMap::default());
    }
    if let Some(g) = &writer.grammar {
        out.push_str(&g.syntax);
    }
    let mut shared = 0;
    let lines: BTreeMap<_, _> = symbols
        .code
        .iter()
        .flat_map(|r| r.code.iter().map(move |l| (l.insn.pc, (l, r.locals.len()))))
        .collect();
    for original in symbols.code {
        let graph = &facts.flow[&original.address];
        let r = &flow::routine(original, graph, &lines, &mut shared)?;
        let entry = r.entry == found.initial_pc;
        let frame = facts
            .frames
            .get(&r.address)
            .ok_or("missing MLIR source frame")?;
        let (slots, called) = plan.signature(r, &facts.arities, &evidence.arity, frame.checked);
        let callable = entry && called;
        let wrapper = out.len() + 1;
        if callable {
            writeln!(
                out,
                "\n<ROUTINE GO ()\n{}  <R{:X}>\n  <QUIT>\n>",
                data::reorder(&tree, symbols.actions.player),
                r.address.unwrap()
            )
            .unwrap();
        }
        let name = if entry && !callable {
            "GO".to_string()
        } else {
            symbols.routine_name(r.address.unwrap_or(r.entry))
        };
        let start = out.len() + 1;
        if callable && let Some(builder) = &mut capture {
            builder.synthetic.push(wrapper..out.len() - 1);
        }
        write!(out, "\n<ROUTINE {name} (").unwrap();
        if slots != 0 {
            out.push_str("\"OPT\"");
            for i in 0..slots {
                let n = r.locals.get(i).copied().unwrap_or_default();
                if n == 0 {
                    write!(out, " L{}", i + 1).unwrap();
                } else if symbols.tables.contains(&u32::from(n)) {
                    write!(out, " (L{} ,T{n:X})", i + 1).unwrap();
                } else {
                    write!(out, " (L{} {})", i + 1, n as i16).unwrap();
                }
            }
        }
        let (body, mut row) = flow::measure(
            r,
            &writer.forms(&mut plan, r, frame)?,
            graph,
            frame.irreducible,
            !inform::recognizes(story),
            &mut plan,
        )
        .map_err(|e| format!("{name}: {e}"))?;
        if row.added_variables > 0 {
            plan.block(
                r.code[0].insn,
                &frame.sites[&r.entry],
                "temporary",
                "dispatch",
                row.added_variables,
            );
            plan.spills += row.added_variables;
        }
        row.variables = r.locals.len();
        row.added_variables += slots - r.locals.len();
        for l in &r.code {
            let ins = l.insn;
            row.operands += ins.operands().len();
            if matches!(ins.routine(), Some(Operand::Variable(_)))
                || l.call.is_some_and(|at| {
                    symbols
                        .code
                        .binary_search_by_key(&at, Routine::start)
                        .is_err()
                })
            {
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
        if entry && !callable {
            let reorder = out.len();
            out.push_str(&data::reorder(&tree, symbols.actions.player));
            if reorder != out.len()
                && let Some(builder) = &mut capture
            {
                builder.synthetic.push(reorder..out.len());
            }
        }
        let base = out.len();
        for line in body.lines() {
            writeln!(out, "  {line}").unwrap();
        }
        out.push_str(">\n");
        if let Some(builder) = &mut capture {
            let map = std::mem::take(plan.source.as_mut().unwrap());
            let forms = map.finish(r, base, &body);
            builder.routine(r, facts, story.layout(), name, start..out.len() - 1, forms);
        }
    }
    let mut report = metrics::report(&rows);
    let mut counts = BTreeMap::<_, usize>::new();
    for kind in symbols.types.literals.values() {
        *counts.entry(*kind).or_default() += 1;
    }
    plan.dispatcher.named_globals = symbols
        .global_names
        .values()
        .filter(|&&name| matches!(name, "PRSA" | "PRSO" | "PRSI"))
        .count();
    plan.dispatcher.named_routines = usize::from(symbols.actions.perform.is_some());
    report["types"] = serde_json::json!({
        "dispatcher":plan.dispatcher,
        "literals":counts.into_iter().map(|(k,v)|(format!("{k:?}"),v)).collect::<BTreeMap<_,_>>(),
        "named_globals":symbols.global_names,
        "player":symbols.actions.player,
        "action_property":symbols.actions.property,
        "named_handlers":symbols.actions.handlers,
        "named_callbacks":symbols.actions.named_callbacks,
        "unresolved_callbacks":symbols.actions.unresolved_callbacks,
        "comparison_contexts":symbols.types.comparisons.len(),
        "parameters":symbols.types.parameters.len(),
        "table_parameters":symbols.types.table_parameters.len(),
        "computed_bases":symbols.types.computed_bases.len(),
        "string_bounds":symbols.string_bounds.len(),
        "object_vectors":symbols.types.vectors.values().filter(|&&kind|kind==Kind::Object).count(),
    });
    let instructions: usize = rows.iter().map(|r| r.instructions).sum();
    report["coverage"] = metrics::coverage(story, &symbols, &tree, instructions - shared);
    report["coverage"]["shared_instructions"] = serde_json::json!(shared);
    report["roles"] = evidence.report(story, &symbols)?;
    report["quality_cost"] = serde_json::json!({"stack":rows.iter().map(|r| r.stack_ops).sum::<usize>(), "temporaries":plan.spills,"forms":rows.iter().map(|r|r.forms).sum::<usize>(),"subtrees":null});
    report["planner"] = plan.report()?;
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
