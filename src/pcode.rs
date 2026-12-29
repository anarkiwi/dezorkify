//! P-code: the meaning of each routine as MLIR text (docs/pcode.md).
mod show;

use crate::{Disassembly, Insn, Layout, Op, Operand, Routine, Story, Target, program::WINDOW};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};

pub(crate) fn instructions(found: &Disassembly) -> BTreeMap<u32, Insn> {
    let code = found.routines.iter().flat_map(|r| &r.code);
    code.map(|line| (line.insn.pc, line.insn)).collect()
}

/// A branch may continue in the shared tail of another routine.
pub(crate) fn reachable(code: &BTreeMap<u32, Insn>, entry: u32) -> BTreeSet<u32> {
    let mut paths = vec![entry];
    let mut reached = BTreeSet::new();
    while let Some(pc) = paths.pop() {
        if reached.insert(pc) {
            paths.extend(code.get(&pc).into_iter().flat_map(Insn::successors));
        }
    }
    reached
}

/// Write a module with a function for each routine of the listing.
pub fn lift(story: &Story, found: &Disassembly, out: &mut impl Write) -> io::Result<()> {
    module(story, found, out, false)
}

pub(crate) fn module(
    story: &Story,
    found: &Disassembly,
    out: &mut impl Write,
    source: bool,
) -> io::Result<()> {
    let layout = story.layout();
    let code = instructions(found);
    let named = found.routines.iter().filter_map(|r| Some((r.address?, r)));
    let routines: BTreeMap<u32, &Routine> = named.collect();
    let entry = found.routines.iter().find(|r| r.entry == layout.initial_pc);
    write!(
        out,
        "module attributes {{z.version = {} : i32, z.dynamic_end = {} : i32, z.static_end = {} : i32",
        layout.version,
        layout.static_base,
        layout.length.min(WINDOW as u32),
    )?;
    if let Some(entry) = entry {
        write!(out, ", z.entry = @{}", name(entry))?;
    }
    let (dezorkify, sha256) = (env!("CARGO_PKG_VERSION"), story.sha256());
    write!(
        out,
        ", z.dezorkify = \"{dezorkify}\", z.sha256 = \"{sha256}\""
    )?;
    write!(out, ", z.bytes = dense<\"0x")?;
    for byte in &story.bytes()[..layout.length as usize] {
        write!(out, "{byte:02X}")?;
    }
    writeln!(out, "\"> : tensor<{}xi8>}} {{", layout.length)?;
    for routine in &found.routines {
        let lifter = Lifter::new(layout, &code, &routines, routine.entry, source);
        out.write_all(lifter.function(routine, source.then_some(&code)).as_bytes())?;
    }
    writeln!(out, "}}")
}

fn name(routine: &Routine) -> String {
    match routine.address {
        Some(address) => format!("r{address:x}"),
        None => "start".into(),
    }
}

/// The values of the locals that a call can set, if it does not.
fn parameters<'a>(layout: &Layout, routine: &'a Routine) -> &'a [u16] {
    let most = if layout.version == 3 { 3 } else { 7 };
    &routine.locals[..routine.locals.len().min(most)]
}

type Value = usize;

#[derive(Clone, Copy, PartialEq)]
enum Arg {
    Const(u16),
    Literal(u16, usize),
    Value(Value),
}
use Arg::Const;

impl Arg {
    fn raw(self) -> Self {
        match self {
            Self::Literal(n, _) => Const(n),
            other => other,
        }
    }
}

/// What a block does in order. The stack has no other use than by these.
enum Item {
    Text(String),
    /// Read a local variable, or for 0 the top of the stack, which stays.
    Get(Value, u8),
    Put(u8, Value),
    Push(Value),
    Pop(Value),
    Drop(u16),
}

struct Edge {
    to: usize,
    argument: Option<Value>,
}

enum End {
    Go(Edge),
    Fork(Value, [Edge; 2]),
    Leave(String),
}

impl End {
    fn edges(&self) -> &[Edge] {
        match self {
            End::Go(edge) => std::slice::from_ref(edge),
            End::Fork(_, edges) => edges,
            End::Leave(_) => &[],
        }
    }
}

/// A part of one instruction.
struct Block {
    pc: u32,
    parameter: Option<(Value, &'static str)>,
    items: Vec<Item>,
    end: End,
}

struct Lifter<'a> {
    source: bool,
    layout: &'a Layout,
    routines: &'a BTreeMap<u32, &'a Routine>,
    blocks: Vec<Block>,
    /// The first block of each instruction. They come before the others, in order of address.
    starts: BTreeMap<u32, usize>,
    /// The block that is being filled.
    at: usize,
    values: usize,
    /// Whether an instruction names a variable by a value.
    by_value: bool,
}

/// Add an operation with a result. Each `%{}` is an argument.
macro_rules! give {
    ($to:ident, $text:literal $(, $argument:expr)*) => {{
        let text = format!($text $(, $to.value($argument))*);
        $to.give(text)
    }};
}

/// Add an operation without a result.
macro_rules! act {
    ($to:ident, $text:literal $(, $argument:expr)*) => {{
        let text = format!($text $(, $to.value($argument))*);
        $to.act(text)
    }};
}

impl<'a> Lifter<'a> {
    /// All instructions that a path from the entry leads to.
    fn new(
        layout: &'a Layout,
        code: &BTreeMap<u32, Insn>,
        routines: &'a BTreeMap<u32, &'a Routine>,
        entry: u32,
        source: bool,
    ) -> Self {
        let reached = reachable(code, entry);
        let mut lifter = Lifter {
            source,
            layout,
            routines,
            blocks: Vec::new(),
            starts: BTreeMap::new(),
            at: 0,
            values: 0,
            by_value: false,
        };
        for &pc in &reached {
            let block = lifter.block(pc);
            lifter.starts.insert(pc, block);
        }
        for (&pc, at) in reached.iter().zip(0..) {
            lifter.at = at;
            if let Some(insn) = code.get(&pc) {
                lifter.instruction(insn);
            }
        }
        lifter
    }

    fn block(&mut self, pc: u32) -> usize {
        self.blocks.push(Block {
            pc,
            parameter: None,
            items: Vec::new(),
            // What stays so is an address that holds no instruction.
            end: End::Leave("z.stop fault".into()),
        });
        self.blocks.len() - 1
    }

    /// A block for more of the instruction.
    fn part(&mut self) -> usize {
        self.block(self.blocks[self.at].pc)
    }

    fn parameter(&mut self, block: usize, kind: &'static str) -> Arg {
        let value = self.fresh();
        self.blocks[block].parameter = Some((value, kind));
        Arg::Value(value)
    }

    fn fresh(&mut self) -> Value {
        self.values += 1;
        self.values - 1
    }

    fn add(&mut self, item: Item) {
        self.blocks[self.at].items.push(item);
    }

    fn act(&mut self, text: String) {
        self.add(Item::Text(text));
    }

    fn give(&mut self, text: String) -> Arg {
        let value = self.fresh();
        self.act(format!("%{value} = {text}"));
        Arg::Value(value)
    }

    fn value(&mut self, argument: Arg) -> Value {
        let made = match argument {
            Arg::Literal(n, i) => self.give(format!(
                "arith.constant {{z.operand = {i} : i32}} {} : i16",
                n as i16
            )),
            Const(n) => self.give(format!("arith.constant {} : i16", n as i16)),
            value => value,
        };
        match made {
            Arg::Value(value) => value,
            Const(_) | Arg::Literal(..) => unreachable!("a constant is a value now"),
        }
    }

    /// Values with commas between.
    fn list(&mut self, arguments: &[Arg]) -> String {
        let values = arguments.iter().map(|&a| format!("%{}", self.value(a)));
        values.collect::<Vec<_>>().join(", ")
    }

    fn end(&mut self, end: End) {
        self.blocks[self.at].end = end;
    }

    /// End the block, and fill the next one.
    fn go(&mut self, to: usize, argument: Option<Arg>) {
        let argument = argument.map(|a| self.value(a));
        self.end(End::Go(Edge { to, argument }));
        self.at = to;
    }

    fn fork(&mut self, test: Arg, yes: usize, no: usize) {
        let test = self.value(test);
        let edge = |to| Edge { to, argument: None };
        self.end(End::Fork(test, [edge(yes), edge(no)]));
    }

    fn leave(&mut self, value: Arg) {
        let value = self.value(value);
        self.end(End::Leave(format!("return %{value} : i16")));
    }

    fn compare(&mut self, how: &str, a: Arg, b: Arg) -> Arg {
        let (a, b) = (self.value(a), self.value(b));
        self.give(format!("arith.cmpi {how}, %{a}, %{b} : i16"))
    }

    /// The value of an operand, which takes that of the stack.
    fn operand(&mut self, i: usize, operand: Operand) -> Arg {
        if self.source
            && let Some(n) = operand.constant()
        {
            return Arg::Literal(n, i);
        }
        match operand {
            Operand::Large(n) => Const(n),
            Operand::Small(n) => Const(n.into()),
            Operand::Variable(0) => self.pop(),
            Operand::Variable(n) => self.load(Const(n.into())),
        }
    }

    fn pop(&mut self) -> Arg {
        let value = self.fresh();
        self.add(Item::Pop(value));
        Arg::Value(value)
    }

    /// Store a result, which goes onto the stack for variable 0.
    fn store(&mut self, variable: u8, value: Arg) {
        match variable {
            0 => {
                let value = self.value(value);
                self.add(Item::Push(value));
            }
            _ => self.assign(Const(variable.into()), value),
        }
    }

    /// Read a variable that is named by its number (S 6.3.4).
    fn load(&mut self, variable: Arg) -> Arg {
        match variable.raw() {
            Const(n) if n as u8 >= 16 => self.give(format!("z.get {}", n as u8)),
            Const(n) => {
                let value = self.fresh();
                self.add(Item::Get(value, n as u8));
                Arg::Value(value)
            }
            _ => {
                self.by_value = true;
                give!(self, "z.getvar %{}", variable)
            }
        }
    }

    /// Write a variable that is named by its number.
    fn assign(&mut self, variable: Arg, value: Arg) {
        let value = self.value(value);
        match variable.raw() {
            Const(n) if n as u8 >= 16 => self.act(format!("z.set {}, %{value}", n as u8)),
            Const(n) => self.add(Item::Put(n as u8, value)),
            _ => {
                self.by_value = true;
                act!(self, "z.setvar %{}, %{}", variable, Arg::Value(value));
            }
        }
    }

    /// Call the routine at a packed address.
    fn call(&mut self, address: Arg, arguments: &[Arg]) -> Arg {
        let known = match address.raw() {
            Const(0) => return Const(0),
            Const(packed) => self.routines.get(&self.layout.routine(packed)).copied(),
            _ => None,
        };
        let Some(routine) = known else {
            let address = self.value(address);
            let list = self.list(arguments);
            return self.give(format!("z.dispatch %{address}({list}) []"));
        };
        let initial = parameters(self.layout, routine);
        let given = arguments.len();
        let mut all: Vec<_> = initial.iter().map(|&n| Const(n)).collect();
        all.iter_mut().zip(arguments).for_each(|(a, b)| *a = *b);
        let note = match given == all.len() {
            true => String::new(),
            false => format!(" {{z.given = {given} : i32}}"),
        };
        let (list, kinds) = (self.list(&all), vec!["i16"; all.len()].join(", "));
        let name = name(routine);
        self.give(format!(
            "func.call @{name}({list}){note} : ({kinds}) -> i16"
        ))
    }

    /// Do one thing if a value is 0 and another one if not, of which both or none have a result.
    fn either(
        &mut self,
        on: Arg,
        zero: impl FnOnce(&mut Self) -> Option<Arg>,
        other: impl FnOnce(&mut Self) -> Option<Arg>,
    ) -> Option<Arg> {
        match on.raw() {
            Const(0) => return zero(self),
            Const(_) => return other(self),
            _ => {}
        }
        let test = self.compare("eq", on, Const(0));
        let [yes, no, end] = [(); 3].map(|()| self.part());
        self.fork(test, yes, no);
        self.at = yes;
        let result = zero(self);
        self.go(end, result);
        self.at = no;
        let result = other(self);
        self.go(end, result);
        result.map(|_| self.parameter(end, "i16"))
    }

    /// Take values from the stack.
    fn drop(&mut self, count: Arg) {
        if let Const(count) = count.raw() {
            return self.add(Item::Drop(count));
        }
        let [head, body, end] = [(); 3].map(|()| self.part());
        self.go(head, Some(count));
        let left = self.parameter(head, "i16");
        let done = self.compare("eq", left, Const(0));
        self.fork(done, end, body);
        self.at = body;
        self.add(Item::Drop(1));
        let left = give!(self, "arith.subi %{}, %{} : i16", left, Const(1));
        self.go(head, Some(left));
        self.at = end;
    }

    /// Wait for a line with its buffers, or for a key. With a timer this is a loop. The routine of
    /// the timer runs each time that the input is late, and its value ends the input unless it is 0.
    fn input(&mut self, line: Option<[Arg; 2]>, time: Arg, routine: Arg) -> Arg {
        let timed = time.raw() != Const(0) && routine.raw() != Const(0);
        let head = match line {
            Some(buffers) => format!("z.line {}, ", self.list(&buffers)),
            None => "z.key ".into(),
        };
        let time = self.value(if timed { time } else { Const(0) });
        let mut stop = self.give("arith.constant false".into());
        let wait = timed.then(|| {
            let wait = self.part();
            self.go(wait, Some(stop));
            stop = self.parameter(wait, "i1");
            wait
        });
        let (key, late, stop) = (self.fresh(), self.fresh(), self.value(stop));
        self.act(format!("%{key}, %{late} = {head}%{time}, %{stop}"));
        if let Some(wait) = wait {
            let [call, end] = [(); 2].map(|()| self.part());
            self.fork(Arg::Value(late), call, end);
            self.at = call;
            let value = self.call(routine, &[]);
            let ended = self.compare("ne", value, Const(0));
            self.go(wait, Some(ended));
            self.at = end;
        }
        Arg::Value(key)
    }

    /// What the interpreter does for an instruction, and whether it does so to memory.
    fn system(&mut self, insn: &Insn, arguments: &[Arg]) -> Option<Arg> {
        use Op::*;
        let memory = match insn.op {
            Save | Restore | SaveUndo | RestoreUndo | Tokenise | EncodeText | OutputStream => {
                " reads writes"
            }
            GetCursor | PictureData | ReadMouse => " writes",
            ShowStatus | PictureTable | MakeMenu => " reads",
            _ => "",
        };
        let list = self.list(arguments);
        let text = format!("z.sys \"{}\"({list}){memory}", insn.op.name());
        if insn.store.is_some() || insn.branch.is_some() {
            return Some(self.give(format!("{text} -> i16")));
        }
        self.act(text);
        None
    }

    /// Fill the block of an instruction with its meaning (S 15).
    fn instruction(&mut self, insn: &Insn) {
        use Op::*;
        let given = insn.operands().iter();
        let given: Vec<Arg> = given
            .enumerate()
            .map(|(i, &o)| self.operand(i, o))
            .collect();
        let or = |n: usize, default| given.get(n).copied().unwrap_or(Const(default));
        let [a, b, c, d] = [0, 1, 2, 3].map(|n| or(n, 0));
        let mut result = None;
        let mut test = None;
        match insn.op {
            Je => {
                for &other in &given[1..] {
                    let same = self.compare("eq", a, other);
                    test = Some(match test {
                        Some(before) => give!(self, "arith.ori %{}, %{} : i1", before, same),
                        None => same,
                    });
                }
            }
            Jl => test = Some(self.compare("slt", a, b)),
            Jg => test = Some(self.compare("sgt", a, b)),
            Jz => test = Some(self.compare("eq", a, Const(0))),
            Test => {
                let both = give!(self, "arith.andi %{}, %{} : i16", a, b);
                test = Some(self.compare("eq", both, b));
            }
            Jin => {
                let parent = give!(self, "z.parent %{}", a);
                test = Some(self.compare("eq", parent, b));
            }
            TestAttr => test = Some(give!(self, "z.attr %{}[%{}]", a, b)),
            CheckArgCount => {
                let count = self.give("z.arguments".into());
                test = Some(self.compare("ule", a, count));
            }
            Inc | Dec | IncChk | DecChk => {
                let (step, how) = match insn.op {
                    Inc | IncChk => (1, "sgt"),
                    _ => (u16::MAX, "slt"),
                };
                let old = self.load(a);
                let new = give!(self, "arith.addi %{}, %{} : i16", old, Const(step));
                self.assign(a, new);
                test = insn.branch.map(|_| self.compare(how, new, b));
            }
            Store => self.assign(a, b),
            Load => result = Some(self.load(a)),
            Push => {
                let value = self.value(a);
                self.add(Item::Push(value));
            }
            Pop => self.add(Item::Drop(1)),
            Pull if insn.store.is_none() => {
                let value = self.pop();
                self.assign(a, value);
            }
            // The first word of a table that serves as a stack counts its free places.
            Pull => {
                let own = |s: &mut Self| Some(s.pop());
                result = self.either(a, own, |s| {
                    let free = give!(s, "z.loadw %{}[%{}]", a, Const(0));
                    let free = give!(s, "arith.addi %{}, %{} : i16", free, Const(1));
                    act!(s, "z.storew %{}, %{}[%{}]", free, a, Const(0));
                    Some(give!(s, "z.loadw %{}[%{}]", a, free))
                });
            }
            PushStack => {
                let free = give!(self, "z.loadw %{}[%{}]", b, Const(0));
                test = Some(self.compare("ne", free, Const(0)));
                self.either(
                    free,
                    |_| None,
                    |s| {
                        act!(s, "z.storew %{}, %{}[%{}]", a, b, free);
                        let free = give!(s, "arith.subi %{}, %{} : i16", free, Const(1));
                        act!(s, "z.storew %{}, %{}[%{}]", free, b, Const(0));
                        None
                    },
                );
            }
            PopStack => {
                let own = |s: &mut Self| {
                    s.drop(a);
                    None
                };
                self.either(b, own, |s| {
                    let free = give!(s, "z.loadw %{}[%{}]", b, Const(0));
                    let free = give!(s, "arith.addi %{}, %{} : i16", free, a);
                    act!(s, "z.storew %{}, %{}[%{}]", free, b, Const(0));
                    None
                });
            }
            Or => result = Some(give!(self, "arith.ori %{}, %{} : i16", a, b)),
            And => result = Some(give!(self, "arith.andi %{}, %{} : i16", a, b)),
            Not => result = Some(give!(self, "arith.xori %{}, %{} : i16", a, Const(u16::MAX))),
            Add => result = Some(give!(self, "arith.addi %{}, %{} : i16", a, b)),
            Sub => result = Some(give!(self, "arith.subi %{}, %{} : i16", a, b)),
            Mul => result = Some(give!(self, "arith.muli %{}, %{} : i16", a, b)),
            Div => result = Some(give!(self, "z.div %{}, %{}", a, b)),
            Mod => result = Some(give!(self, "z.rem %{}, %{}", a, b)),
            LogShift => result = Some(give!(self, "z.lsh %{}, %{}", a, b)),
            ArtShift => result = Some(give!(self, "z.ash %{}, %{}", a, b)),
            Random => result = Some(give!(self, "z.random %{}", a)),
            Loadw => result = Some(give!(self, "z.loadw %{}[%{}]", a, b)),
            Loadb => result = Some(give!(self, "z.loadb %{}[%{}]", a, b)),
            Storew => act!(self, "z.storew %{}, %{}[%{}]", c, a, b),
            Storeb => act!(self, "z.storeb %{}, %{}[%{}]", c, a, b),
            CopyTable => act!(self, "z.copy %{}, %{}, %{}", a, b, c),
            ScanTable => {
                let form = or(3, 0x82);
                let found = give!(self, "z.scan %{}, %{}, %{}, %{}", a, b, c, form);
                (result, test) = (Some(found), Some(self.compare("ne", found, Const(0))));
            }
            GetSibling | GetChild => {
                let found = match insn.op {
                    GetSibling => give!(self, "z.sibling %{}", a),
                    _ => give!(self, "z.child %{}", a),
                };
                (result, test) = (Some(found), Some(self.compare("ne", found, Const(0))));
            }
            GetParent => result = Some(give!(self, "z.parent %{}", a)),
            SetAttr => act!(self, "z.setattr %{}[%{}], true", a, b),
            ClearAttr => act!(self, "z.setattr %{}[%{}], false", a, b),
            InsertObj => act!(self, "z.insert %{}, %{}", a, b),
            RemoveObj => act!(self, "z.remove %{}", a),
            GetProp => result = Some(give!(self, "z.prop %{}[%{}]", a, b)),
            GetPropAddr => result = Some(give!(self, "z.propaddr %{}[%{}]", a, b)),
            GetNextProp => result = Some(give!(self, "z.propnext %{}[%{}]", a, b)),
            GetPropLen => result = Some(give!(self, "z.proplen %{}", a)),
            PutProp => act!(self, "z.setprop %{}[%{}], %{}", a, b, c),
            Call | CallVs | CallVs2 | Call1s | Call2s | CallVn | CallVn2 | Call1n | Call2n => {
                let arguments = given.get(1..).unwrap_or(&[]);
                result = Some(self.call(a, arguments));
            }
            Catch => result = Some(self.give("z.catch".into())),
            Sread | Aread => result = Some(self.input(Some([a, b]), c, d)),
            ReadChar => result = Some(self.input(None, b, c)),
            Print | PrintRet => {
                let at = insn.text.unwrap_or(insn.next);
                self.act(format!("z.print text() at {at}"));
                if insn.op == PrintRet {
                    self.act("z.print line()".into());
                    return self.leave(Const(1));
                }
            }
            NewLine => self.act("z.print line()".into()),
            PrintChar => act!(self, "z.print char(%{})", a),
            PrintNum => act!(self, "z.print num(%{})", a),
            PrintUnicode => act!(self, "z.print unicode(%{})", a),
            PrintAddr => act!(self, "z.print address(%{})", a),
            PrintPaddr => act!(self, "z.print string(%{})", a),
            PrintObj => act!(self, "z.print object(%{})", a),
            PrintTable => {
                let height = or(2, 1);
                act!(self, "z.print table(%{}, %{}, %{}, %{})", a, b, height, d);
            }
            PrintForm => act!(self, "z.print form(%{})", a),
            Ret => return self.leave(a),
            Rtrue => return self.leave(Const(1)),
            Rfalse => return self.leave(Const(0)),
            RetPopped => {
                let value = self.pop();
                return self.leave(value);
            }
            Jump => {
                let end = match (a.raw(), insn.successors().next()) {
                    (Const(_), Some(to)) => End::Go(Edge {
                        to: self.starts[&to],
                        argument: None,
                    }),
                    _ => End::Leave(format!("z.jump {}[%{}]", insn.next - 2, self.value(a))),
                };
                return self.end(end);
            }
            Throw => {
                let list = self.list(&[a, b]);
                return self.end(End::Leave(format!("z.throw {list}")));
            }
            Quit => return self.end(End::Leave("z.stop quit".into())),
            Restart => return self.end(End::Leave("z.stop restart".into())),
            Nop => {}
            _ => {
                result = self.system(insn, &given);
                if insn.branch.is_some() {
                    test = result.map(|value| self.compare("ne", value, Const(0)));
                }
            }
        }
        if let (Some(variable), Some(value)) = (insn.store, result) {
            self.store(variable, value);
        }
        let next = self.starts[&insn.next];
        let (Some(branch), Some(test)) = (insn.branch, test) else {
            return self.go(next, None);
        };
        let to = match branch.to {
            Target::Address(to) => self.starts[&to],
            Target::Return(value) => {
                let (at, to) = (self.at, self.part());
                self.at = to;
                self.leave(Const(value.into()));
                self.at = at;
                to
            }
        };
        match branch.when {
            true => self.fork(test, to, next),
            false => self.fork(test, next, to),
        }
    }
}
