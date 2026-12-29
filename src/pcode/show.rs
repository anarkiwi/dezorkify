//! The text of a function, with places of the stack as slots where their number has a bound.
use super::{Block, Edge, End, Item, Lifter, name, parameters};
use crate::{Basis, Op, Operand, Routine};
use std::{
    collections::{BTreeSet, VecDeque},
    fmt::Write,
    mem::take,
};

impl Item {
    /// The places of the stack that have to be there for this and what follows it.
    fn needs(&self, after: usize) -> usize {
        match self {
            Item::Text(_) | Item::Get(_, 1..) | Item::Put(1.., _) => after,
            Item::Get(_, 0) | Item::Put(0, _) => after.max(1),
            Item::Push(_) => after.saturating_sub(1),
            Item::Pop(_) => after + 1,
            Item::Drop(count) => after + usize::from(*count),
        }
    }

    /// The places that are there after this.
    fn leaves(&self, before: usize) -> usize {
        match self {
            Item::Text(_) | Item::Get(..) | Item::Put(..) => before,
            Item::Push(_) => before + 1,
            Item::Pop(_) => before - 1,
            Item::Drop(count) => before - usize::from(*count),
        }
    }
}

impl Block {
    /// The places that are there at its end.
    fn leaves(&self, before: usize) -> usize {
        self.items.iter().fold(before, |n, item| item.leaves(n))
    }
}

impl Lifter<'_> {
    /// How many places of the stack each block starts with, unless a path takes any number.
    ///
    /// These are the fewest that a path to the block leaves, but not fewer than a path from it takes.
    /// So every edge comes with enough of them.
    fn depths(&self, entry: usize) -> Option<(Vec<usize>, Vec<usize>)> {
        let mut before = vec![Vec::new(); self.blocks.len()];
        for (at, block) in self.blocks.iter().enumerate() {
            for edge in block.end.edges() {
                before[edge.to].push(at);
            }
        }
        // A path can take more than all instructions together only in a loop that takes more than
        // it adds.
        let items = self.blocks.iter().flat_map(|b| &b.items);
        let most = items.map(|item| item.needs(0)).sum::<usize>();
        let mut needs = vec![0; self.blocks.len()];
        let mut work: VecDeque<usize> = (0..self.blocks.len()).rev().collect();
        while let Some(at) = work.pop_front() {
            let block = &self.blocks[at];
            let after = block.end.edges().iter().map(|e| needs[e.to]).max();
            let items = block.items.iter().rev();
            let need = items.fold(after.unwrap_or(0), |n, item| item.needs(n));
            if need > most {
                return None;
            }
            if need > needs[at] {
                needs[at] = need;
                work.extend(&before[at]);
            }
        }
        let mut depths = vec![usize::MAX; self.blocks.len()];
        depths[entry] = needs[entry];
        work.push_back(entry);
        while let Some(at) = work.pop_front() {
            let after = self.blocks[at].leaves(depths[at]);
            for &Edge { to, .. } in self.blocks[at].end.edges() {
                let depth = after.max(needs[to]);
                if depth < depths[to] {
                    depths[to] = depth;
                    work.push_back(to);
                }
            }
        }
        Some((depths, needs))
    }

    pub(super) fn function(
        &self,
        routine: &Routine,
        source: Option<&std::collections::BTreeMap<u32, crate::Insn>>,
    ) -> String {
        let entry = self.starts[&routine.entry];
        let (depths, needs) = self.depths(entry).filter(|_| !self.by_value).unzip();
        let explicit = match (self.by_value, &depths) {
            (true, _) => ", z.explicit = \"name\"",
            (_, None) => ", z.explicit = \"depth\"",
            _ => "",
        };
        let mut ways = vec![0; self.blocks.len()];
        ways[entry] = 1;
        let ends = self.blocks.iter().map(|b| &b.end);
        ends.clone()
            .flat_map(End::edges)
            .for_each(|e| ways[e.to] += 1);
        let mut joined = vec![false; self.blocks.len()];
        joined[entry] = ways[entry] == 1;
        for end in ends {
            if let End::Go(Edge { to, argument: None }) = *end {
                joined[to] = ways[to] == 1;
            }
        }
        // Keep a distinct MLIR block at each source instruction boundary.
        if source.is_some() {
            for &at in self.starts.values() {
                joined[at] = false;
            }
        }
        let mut text = Text {
            lifter: self,
            depths,
            joined,
            depth: 0,
            values: self.values,
            slots: BTreeSet::new(),
            location: format!("loc(\"story\":{}:0)", routine.address.unwrap_or(0)),
            out: String::new(),
            moves: String::new(),
        };
        let parameters = parameters(self.layout, routine).len();
        for (number, &value) in (1..).zip(&routine.locals) {
            let value = match number <= parameters {
                true => format!("a{number}"),
                false => text.constant(value),
            };
            text.put(number as u8, &value);
        }
        match text.joined[entry] {
            true => text.chain(entry),
            false => text.branch(&Edge {
                to: entry,
                argument: None,
            }),
        }
        let mut order: Vec<usize> = (0..self.blocks.len()).collect();
        order.retain(|&at| !text.joined[at]);
        order.sort_by_key(|&at| self.blocks[at].pc);
        for at in order {
            let label = text.label(at);
            let _ = match self.blocks[at].parameter {
                Some((value, kind)) => writeln!(text.out, "{label}(%{value}: {kind}):"),
                None => writeln!(text.out, "{label}:"),
            };
            text.chain(at);
        }

        let arguments = (1..=parameters).map(|n| format!("%a{n}: i16"));
        let arguments = arguments.collect::<Vec<_>>().join(", ");
        let address = routine.address.map(|a| format!("z.address = {a} : i32, "));
        let basis = match routine.basis {
            Basis::Decoded => "decoded",
            Basis::Candidate => "candidate",
        };
        let mut attrs = explicit.to_owned();
        if let Some(code) = source {
            let next = self
                .starts
                .keys()
                .map(|pc| code.get(pc).map_or(0, |i| i.next).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            write!(attrs, ", z.source = array<i32: {next}>").unwrap();
            // Preserve frame accesses erased by slot promotion. A dropped stack
            // value can still be required by a later POP without an SSA use.
            let mut frame = vec![(0u16, 0u16); self.starts.len()];
            for (index, block) in self.blocks.iter().enumerate() {
                let (reads, writes) = &mut frame[self.starts[&block.pc]];
                for item in &block.items {
                    match item {
                        Item::Get(_, n @ 1..=15) => *reads |= 1 << n,
                        Item::Put(n @ 1..=15, _) if self.starts[&block.pc] == index => {
                            *writes |= 1 << n
                        }
                        _ => {}
                    }
                }
            }
            let slots = self
                .starts
                .iter()
                .map(|(pc, &at)| {
                    let (reads, writes) = frame[at];
                    let demand = needs.as_ref().map_or(1, |n| usize::from(n[at] != 0));
                    let Some(ins) = code.get(pc) else {
                        return format!("{reads}, {writes}, {demand}, 0, 0");
                    };
                    let args = ins.operands();
                    let pops = args.iter().filter(|&&v| v == Operand::Variable(0)).count()
                        + usize::from(
                            ins.op == Op::RetPopped
                                || (ins.op == Op::Pull && (ins.store.is_none() || args.is_empty()))
                                || (matches!(ins.op, Op::Inc | Op::Dec)
                                    && args.first().and_then(|v| v.constant()) == Some(0)),
                        );
                    let pushes = usize::from(
                        ins.branch.is_none() && (ins.store == Some(0) || ins.op == Op::Push),
                    );
                    format!("{reads}, {writes}, {demand}, {pops}, {pushes}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            write!(attrs, ", z.frame = array<i32: {slots}>").unwrap();
        }
        let mut head = format!(
            "func.func @{}({arguments}) -> i16 attributes {{{}z.basis = \"{basis}\"{attrs}}} {{\n",
            name(routine),
            address.unwrap_or_default(),
        );
        for (kind, number) in &text.slots {
            let _ = writeln!(head, "  %{kind}{number} = memref.alloca() : memref<i16>");
        }
        head + &text.out + "}\n"
    }
}

/// The body of a function as it is written.
struct Text<'a> {
    lifter: &'a Lifter<'a>,
    /// The places of the stack at each block, if they are slots.
    depths: Option<Vec<usize>>,
    /// The blocks that go on where the only way to them ends.
    joined: Vec<bool>,
    /// The places of the stack now.
    depth: usize,
    values: usize,
    /// The slots of locals `l1`, `l2` and so on, and those of the stack `s0`, `s1` and so on.
    slots: BTreeSet<(char, usize)>,
    location: String,
    out: String,
    /// Blocks on edges, which move places of the stack.
    moves: String,
}

impl Text<'_> {
    fn depth_of(&self, block: usize) -> usize {
        self.depths.as_ref().map_or(0, |depths| depths[block])
    }

    fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "  {text} {}", self.location);
    }

    fn fresh(&mut self) -> String {
        self.values += 1;
        (self.values - 1).to_string()
    }

    fn constant(&mut self, value: u16) -> String {
        let name = self.fresh();
        self.line(&format!("%{name} = arith.constant {} : i16", value as i16));
        name
    }

    fn slot(&mut self, kind: char, number: usize) -> String {
        self.slots.insert((kind, number));
        format!("%{kind}{number}[] : memref<i16>")
    }

    /// The slot of a local variable, or of the top of the stack for 0. None if the routine keeps
    /// variables by their numbers.
    fn variable(&mut self, variable: u8) -> Option<String> {
        match variable {
            _ if self.lifter.by_value => None,
            0 if self.depths.is_none() => None,
            0 => Some(self.slot('s', self.depth - 1)),
            _ => Some(self.slot('l', variable.into())),
        }
    }

    fn get(&mut self, value: &str, variable: u8) {
        match self.variable(variable) {
            Some(slot) => self.line(&format!("%{value} = memref.load {slot}")),
            None => {
                let number = self.constant(variable.into());
                self.line(&format!("%{value} = z.getvar %{number}"));
            }
        }
    }

    fn put(&mut self, variable: u8, value: &str) {
        match self.variable(variable) {
            Some(slot) => self.line(&format!("memref.store %{value}, {slot}")),
            None => {
                let number = self.constant(variable.into());
                self.line(&format!("z.setvar %{number}, %{value}"));
            }
        }
    }

    fn item(&mut self, item: &Item) {
        let (slots, before) = (self.depths.is_some(), self.depth);
        if slots {
            self.depth = item.leaves(before);
        }
        match item {
            Item::Text(text) => self.line(text),
            Item::Get(value, variable) => self.get(&value.to_string(), *variable),
            Item::Put(variable, value) => self.put(*variable, &value.to_string()),
            Item::Push(value) if slots => self.put(0, &value.to_string()),
            Item::Push(value) => self.line(&format!("z.push %{value}")),
            Item::Pop(value) if slots => {
                let slot = self.slot('s', before - 1);
                self.line(&format!("%{value} = memref.load {slot}"));
            }
            Item::Pop(value) => self.line(&format!("%{value} = z.pop")),
            Item::Drop(_) if slots => {}
            Item::Drop(count) => {
                for _ in 0..*count {
                    let value = self.fresh();
                    self.line(&format!("%{value} = z.pop"));
                }
            }
        }
    }

    /// Bring the places at the top to where a block has them.
    fn shift(&mut self, to: usize) {
        let depth = self.depth_of(to);
        let by = self.depth.saturating_sub(depth);
        for number in (0..depth).filter(|_| by > 0) {
            let (value, from) = (self.fresh(), self.slot('s', number + by));
            self.line(&format!("%{value} = memref.load {from}"));
            let slot = self.slot('s', number);
            self.line(&format!("memref.store %{value}, {slot}"));
        }
    }

    /// The label of a block, which has the address if an instruction starts there.
    fn label(&self, block: usize) -> String {
        let pc = self.lifter.blocks[block].pc;
        match self.lifter.starts[&pc] == block {
            true => format!("^i{pc:x}"),
            false => format!("^b{block}"),
        }
    }

    fn branch(&mut self, edge: &Edge) {
        let label = self.label(edge.to);
        let parameter = self.lifter.blocks[edge.to].parameter;
        self.line(&match (edge.argument, parameter) {
            (Some(value), Some((_, kind))) => format!("cf.br {label}(%{value} : {kind})"),
            _ => format!("cf.br {label}"),
        });
    }

    /// Write a block and those that are joined to it.
    fn chain(&mut self, mut at: usize) {
        let blocks = &self.lifter.blocks;
        loop {
            let block = &blocks[at];
            let start = self.lifter.starts[&block.pc];
            self.location = format!("loc(\"story\":{}:{})", block.pc, self.depth_of(start));
            self.depth = self.depth_of(at);
            block.items.iter().for_each(|item| self.item(item));
            match &block.end {
                End::Leave(text) => self.line(text),
                End::Go(edge) => {
                    self.shift(edge.to);
                    if self.joined[edge.to] {
                        at = edge.to;
                        continue;
                    }
                    self.branch(edge);
                }
                End::Fork(test, edges) => {
                    let [yes, no] = [0, 1].map(|n| self.way(&edges[n]));
                    self.line(&format!("cf.cond_br %{test}, {yes}, {no}"));
                }
            }
            break;
        }
        let moves = take(&mut self.moves);
        self.out += &moves;
    }

    /// The label of a block, or of one before it that moves places of the stack.
    fn way(&mut self, edge: &Edge) -> String {
        if self.depth <= self.depth_of(edge.to) {
            return self.label(edge.to);
        }
        let label = format!("^m{}", self.fresh());
        let out = take(&mut self.out);
        let _ = writeln!(self.out, "{label}:");
        self.shift(edge.to);
        self.branch(edge);
        self.moves += &std::mem::replace(&mut self.out, out);
        label
    }
}
