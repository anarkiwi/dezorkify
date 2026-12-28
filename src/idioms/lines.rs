//! Runs of the code that reads the lines of a table in the story, over all ways that it can take.
//! Only what comes from the table and from constants has a value.
use super::{
    flow::{Code, GLOBAL, Origin, ways},
    whole::{Place, Whole},
};
use crate::{Insn, Op, Operand, Target, opcode::flag};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How a value depends on the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum From {
    Else,
    /// An address in it.
    Table,
    /// What is at an address in it, as it is or after arithmetic with constants.
    Read(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Value {
    number: Option<u16>,
    from: From,
}

const OPEN: Value = Value {
    number: None,
    from: From::Else,
};

fn plain(number: u16) -> Value {
    Value {
        number: Some(number),
        from: From::Else,
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Frame {
    routine: usize,
    pc: u32,
    locals: Vec<Value>,
    stack: Vec<Value>,
    /// Where the caller wants the result.
    store: Option<u8>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct State {
    frames: Vec<Frame>,
    /// Those with a value.
    globals: BTreeMap<u8, Value>,
}

/// An instruction that reads the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Read {
    pub routine: usize,
    pub pc: u32,
    /// The address that it adds an offset to.
    pub base: u16,
    pub at: u32,
    pub value: u16,
}

/// A comparison of what was read with a value that the table does not give.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Test {
    pub at: u32,
    pub value: u16,
    pub routine: usize,
    pub pc: u32,
    /// The operand with the other value.
    pub other: usize,
}

/// The routine, instruction and operand of a value that is compared.
pub type Compared = (usize, u32, usize);

impl Read {
    pub fn place(&self) -> Place {
        (self.routine, Origin::Result(self.pc))
    }
}

impl Test {
    pub fn compared(&self) -> Compared {
        (self.routine, self.pc, self.other)
    }
}

/// What the runs did.
#[derive(Debug, Default)]
pub struct Seen {
    pub reads: BTreeSet<Read>,
    /// The line addresses saved at each word of a parser record.
    pub saved: BTreeMap<u32, BTreeSet<u16>>,
    /// How far the reader advances from a table address.
    pub strides: BTreeMap<u16, BTreeSet<u16>>,
    pub tests: BTreeSet<Test>,
    /// The calls that got what was read, with its addresses.
    pub calls: BTreeSet<((usize, u32), Vec<u32>)>,
    /// Whether all ways came to their ends.
    pub whole: bool,
}

/// More states than the code for one entry of a table has.
const STATES: usize = 1 << 20;

/// Run from after an instruction, whose result is an address in the table.
pub fn run(whole: &Whole, routine: usize, insn: &Insn, address: u16) -> Seen {
    let locals = vec![OPEN; usize::from(GLOBAL) - 1];
    let frame = Frame {
        routine,
        pc: insn.next,
        locals,
        stack: Vec::new(),
        store: None,
    };
    let mut state = State {
        frames: vec![frame],
        globals: BTreeMap::new(),
    };
    let table = Value {
        number: Some(address),
        from: From::Table,
    };
    state.give(insn.store, table);
    let mut live = HashMap::new();
    let mut seen = Seen::default();
    let mut known = HashSet::from([state.clone()]);
    let mut work = vec![state];
    while let Some(state) = work.pop() {
        if known.len() > STATES {
            return seen;
        }
        for mut next in step(whole, state, &mut seen) {
            next.forget(whole, &mut live);
            if next.reads() && known.insert(next.clone()) {
                work.push(next);
            }
        }
    }
    seen.whole = true;
    seen
}

impl State {
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("a run has a frame")
    }

    fn get(&mut self, variable: u8) -> Value {
        match variable {
            0 => self.frame().stack.pop().unwrap_or(OPEN),
            1..GLOBAL => self.frame().locals[usize::from(variable) - 1],
            _ => self.globals.get(&variable).copied().unwrap_or(OPEN),
        }
    }

    fn set(&mut self, variable: u8, value: Value) {
        match variable {
            0 => self.frame().stack.push(value),
            1..GLOBAL => self.frame().locals[usize::from(variable) - 1] = value,
            _ if value == OPEN => drop(self.globals.remove(&variable)),
            _ => drop(self.globals.insert(variable, value)),
        }
    }

    fn give(&mut self, store: Option<u8>, value: Value) {
        if let Some(variable) = store {
            self.set(variable, value);
        }
    }

    /// Drop the locals that no way from here on uses.
    fn forget(&mut self, whole: &Whole, live: &mut HashMap<usize, BTreeMap<u32, u16>>) {
        for frame in &mut self.frames {
            let code = &whole.bodies[frame.routine].code;
            let live = live.entry(frame.routine).or_insert_with(|| uses(code));
            let used = live.get(&frame.pc).copied().unwrap_or(0);
            for (n, local) in frame.locals.iter_mut().enumerate() {
                if used >> n & 1 == 0 {
                    *local = OPEN;
                }
            }
        }
    }

    /// Whether anything is left that comes from the table.
    fn reads(&self) -> bool {
        let of = |frame: &Frame| frame.locals.iter().chain(&frame.stack).copied().collect();
        let kept = self
            .frames
            .iter()
            .flat_map(|frame| -> Vec<Value> { of(frame) });
        let mut all = kept.chain(self.globals.values().copied());
        all.any(|value| value.from != From::Else)
    }

    /// End a routine. There is no state after the one that the run started in.
    fn end(mut self, value: Value) -> Option<State> {
        let ended = self.frames.pop()?;
        (!self.frames.is_empty()).then(|| {
            self.give(ended.store, value);
            self
        })
    }
}

/// The locals, as bits from the first one, whose values can be used from each instruction on.
fn uses(code: &Code) -> BTreeMap<u32, u16> {
    let bit = |variable: u8| match variable {
        1..GLOBAL => 1 << (variable - 1),
        _ => 0,
    };
    let mut live: BTreeMap<u32, u16> = code.keys().map(|&pc| (pc, 0)).collect();
    loop {
        let mut changed = false;
        for (pc, insn) in code.iter().rev() {
            let after = ways(insn).into_iter().filter_map(|(to, _)| match to {
                Target::Address(to) => live.get(&to),
                Target::Return(_) => None,
            });
            let after = after.fold(0, |all, one| all | one);
            let (mut read, mut written) = (0, insn.store.map_or(0, bit));
            for operand in insn.operands() {
                if let Operand::Variable(n) = *operand {
                    read |= bit(n);
                }
            }
            if insn.has(flag::G | flag::P) {
                let named = insn.operands().first().and_then(|o| o.constant());
                match named.map(|n| bit(n as u8)) {
                    None => read = u16::MAX,
                    Some(bit) if matches!(insn.op, Op::Store | Op::Pull) => written |= bit,
                    Some(bit) => read |= bit,
                }
            }
            let now = read | after & !written;
            changed |= live.insert(*pc, now) != Some(now);
        }
        if !changed {
            return live;
        }
    }
}

/// The states after the next instruction.
fn step(whole: &Whole, mut state: State, seen: &mut Seen) -> Vec<State> {
    let &mut Frame { routine, pc, .. } = state.frame();
    let Some(&insn) = whole.bodies[routine].code.get(&pc) else {
        return Vec::new();
    };
    let value = |operand: &Operand| match *operand {
        Operand::Variable(n) => state.get(n),
        Operand::Large(n) => plain(n),
        Operand::Small(n) => plain(n.into()),
    };
    let operands: Vec<Value> = insn.operands().iter().map(value).collect();
    let mut result = OPEN;
    let mut holds = None;
    if insn.has(flag::G | flag::P) {
        let named = operands.first().and_then(|o| o.number);
        let Some(named) = named.and_then(|n| u8::try_from(n).ok()) else {
            return Vec::new();
        };
        let old = match insn.op {
            Op::Store => OPEN,
            Op::Pull => state.get(0),
            _ => state.get(named),
        };
        let changed = match insn.op {
            Op::Store => operands[1],
            Op::Inc | Op::IncChk => calculate(Op::Add, old, plain(1)),
            Op::Dec | Op::DecChk => calculate(Op::Sub, old, plain(1)),
            _ => old,
        };
        // An instruction that names the stack changes its top in place.
        if named == 0 && matches!(insn.op, Op::Store | Op::Pull) {
            state.get(0);
        }
        state.set(named, changed);
        result = changed;
        holds = match insn.op {
            Op::IncChk => decide(Op::Jg, &[changed, operands[1]]),
            Op::DecChk => decide(Op::Jl, &[changed, operands[1]]),
            _ => None,
        };
    } else if insn.branch.is_some() {
        holds = decide(insn.op, &operands);
        if holds.is_none() {
            test(seen, routine, insn, &operands);
        }
    } else {
        match (insn.op, &operands[..]) {
            (Op::Storew, &[base, index, value]) if value.from == From::Table => {
                if let (Some(at), Some(index), Some(line)) =
                    (base.number, index.number, value.number)
                {
                    let cell = at.wrapping_add(index.wrapping_mul(2));
                    seen.saved.entry(cell.into()).or_default().insert(line);
                }
            }
            (Op::Add, &[a, b]) => {
                let (base, step) = if a.from == From::Table {
                    (a, b)
                } else {
                    (b, a)
                };
                if base.from == From::Table
                    && step.from == From::Else
                    && let (Some(at), Some(width)) = (base.number, step.number)
                {
                    seen.strides.entry(at).or_default().insert(width);
                }
                result = calculate(insn.op, a, b);
            }
            (Op::Loadb | Op::Loadw, &[base, index]) => {
                result = load(whole, seen, (routine, insn), base, index);
            }
            (Op::Not, &[a]) => result = calculate(Op::Sub, plain(u16::MAX), a),
            (Op::Push, &[a]) => state.set(0, a),
            (Op::Pop, _) => drop(state.get(0)),
            (Op::Pull, _) => result = state.get(0),
            (_, &[a, b]) => result = calculate(insn.op, a, b),
            _ => {}
        }
    }
    if insn.has(flag::E) && insn.op != Op::Jump {
        let value = match insn.op {
            Op::Ret => operands[0],
            Op::RetPopped => state.get(0),
            Op::PrintRet | Op::Rtrue => plain(1),
            Op::Rfalse => plain(0),
            _ => return Vec::new(),
        };
        return state.end(value).into_iter().collect();
    }
    if insn.routine().is_some() {
        let given = operands.iter().filter_map(|value| match value.from {
            From::Read(at) => Some(at),
            _ => None,
        });
        let given: Vec<u32> = given.collect();
        if !given.is_empty() {
            seen.calls.insert(((routine, pc), given));
        }
        state.frame().pc = insn.next;
        let callee = whole.callees(insn);
        let in_table = operands.iter().any(|value| value.from == From::Table);
        if let ([callee], true) = (&callee[..], in_table) {
            let body = &whole.bodies[*callee];
            let given = operands[1..].iter().copied();
            let rest = body.defaults.iter().skip(given.len()).map(|&n| plain(n));
            let mut locals: Vec<Value> = given.chain(rest).collect();
            locals.resize(usize::from(GLOBAL) - 1, OPEN);
            state.frames.push(Frame {
                routine: *callee,
                pc: body.entry,
                locals,
                stack: Vec::new(),
                store: insn.store,
            });
            return vec![state];
        }
        state.globals.clear();
    }
    state.give(insn.store, result);
    let mut next = Vec::new();
    for (to, side) in ways(insn) {
        if side.is_some() && holds.is_some() && side != holds {
            continue;
        }
        let mut state = state.clone();
        match to {
            Target::Address(to) => {
                state.frame().pc = to;
                next.push(state);
            }
            Target::Return(value) => next.extend(state.end(plain(value.into()))),
        }
    }
    next
}

fn load(
    whole: &Whole,
    seen: &mut Seen,
    (routine, insn): (usize, &Insn),
    base: Value,
    index: Value,
) -> Value {
    let (Some(start), Some(offset)) = (base.number, index.number) else {
        return OPEN;
    };
    if base.from == From::Else {
        return OPEN;
    }
    let memory = whole.memory();
    let (at, value) = match insn.op {
        Op::Loadb => {
            let at = start.wrapping_add(offset).into();
            (at, memory.byte(at).map(u16::from))
        }
        _ => {
            let at = start.wrapping_add(offset.wrapping_mul(2)).into();
            (at, memory.word(at))
        }
    };
    let Ok(value) = value else { return OPEN };
    seen.reads.insert(Read {
        routine,
        pc: insn.pc,
        base: start,
        at,
        value,
    });
    Value {
        number: Some(value),
        from: From::Read(at),
    }
}

fn test(seen: &mut Seen, routine: usize, insn: &Insn, operands: &[Value]) {
    if !matches!(insn.op, Op::Je | Op::Jl | Op::Jg) {
        return;
    }
    // Only the first operand of `je` is compared with each of the others.
    let (first, others) = operands.split_first().unwrap_or((&OPEN, &[]));
    for (n, value) in others.iter().enumerate() {
        let (known, other) = match (first.number, value.number) {
            (Some(_), None) => (first, n + 1),
            (None, Some(_)) => (value, 0),
            _ => continue,
        };
        if let (From::Read(at), Some(value)) = (known.from, known.number) {
            let pc = insn.pc;
            seen.tests.insert(Test {
                at,
                value,
                routine,
                pc,
                other,
            });
        }
    }
}

/// The result of arithmetic. An address and a number that was read stay what they are with a
/// constant.
fn calculate(op: Op, a: Value, b: Value) -> Value {
    let (Some(x), Some(y)) = (a.number, b.number) else {
        return OPEN;
    };
    let Some(number) = arithmetic(op, x, y) else {
        return OPEN;
    };
    let from = match (a.from, b.from) {
        (from, From::Else) | (From::Else, from) => from,
        (From::Table, _) | (_, From::Table) => From::Table,
        _ => From::Else,
    };
    Value {
        number: Some(number),
        from,
    }
}

pub fn arithmetic(op: Op, a: u16, b: u16) -> Option<u16> {
    let (left, right) = (a as i16, b as i16);
    let shift = |right: i16| (-15..=15).contains(&right).then_some(right);
    Some(match op {
        Op::Add => a.wrapping_add(b),
        Op::Sub => a.wrapping_sub(b),
        Op::Mul => a.wrapping_mul(b),
        Op::Div if b != 0 => left.wrapping_div(right) as u16,
        Op::Mod if b != 0 => left.wrapping_rem(right) as u16,
        Op::And => a & b,
        Op::Or => a | b,
        Op::LogShift => match shift(right)? {
            n @ 0.. => a << n,
            n => a >> -n,
        },
        Op::ArtShift => match shift(right)? {
            n @ 0.. => a << n,
            n => (left >> -n) as u16,
        },
        _ => return None,
    })
}

/// How a comparison ends.
fn decide(op: Op, operands: &[Value]) -> Option<bool> {
    let numbers: Option<Vec<u16>> = operands.iter().map(|o| o.number).collect();
    match (op, &numbers?[..]) {
        (Op::Jz, [a]) => Some(*a == 0),
        (Op::Je, [a, rest @ ..]) => Some(rest.contains(a)),
        (Op::Jl, &[a, b]) => Some((a as i16) < b as i16),
        (Op::Jg, &[a, b]) => Some(a as i16 > b as i16),
        (Op::Test, &[a, b]) => Some(a & b == b),
        _ => None,
    }
}
