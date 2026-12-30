//! Where the values of a routine come from: reaching definitions through locals, globals and the
//! stack, and the branches that every way to an instruction takes.
use crate::{Branch, Insn, Op, Operand, Target, opcode::flag};
use std::collections::{BTreeMap, BTreeSet};

/// The number of the first global variable.
pub const GLOBAL: u8 = 16;

/// Where a value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    Constant(u16),
    /// What a local holds when the routine starts, or a global before the routine changes it.
    Variable(u8),
    /// The result of the instruction at an address.
    Result(u32),
    /// What the word of memory at an address holds, for values that were followed through it.
    Cell(u32),
}

pub type Origins = BTreeSet<Origin>;

/// The values and the past of all runs that come to an instruction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Absent variables still hold `Origin::Variable` unless invalidated.
    variables: BTreeMap<u8, Origins>,
    unknown_from: Option<u8>,
    stack: Vec<Origins>,
    /// The branches that all runs have taken in the same way, without those that are decided.
    pub taken: BTreeSet<(u32, bool)>,
    /// Whether a constant of two bytes is the `Origin::Cell` where the code has it.
    located: bool,
}

impl State {
    /// One in which constants of two bytes have an address.
    pub fn located() -> State {
        State {
            located: true,
            ..State::default()
        }
    }

    pub fn get(&self, variable: u8) -> Origins {
        match self.variables.get(&variable) {
            Some(known) => known.clone(),
            None if self.unknown_from.is_some_and(|first| variable >= first) => Origins::new(),
            None => Origins::from([Origin::Variable(variable)]),
        }
    }

    fn set(&mut self, variable: u8, origins: Origins) {
        match variable {
            0 => self.stack.push(origins),
            _ => drop(self.variables.insert(variable, origins)),
        }
    }

    fn pop(&mut self) -> Origins {
        self.stack.pop().unwrap_or_default()
    }

    /// The values of the operands, which it takes from the stack.
    pub fn operands(&mut self, insn: &Insn) -> Vec<Origins> {
        let value = |(at, operand)| match operand {
            Operand::Variable(0) => self.pop(),
            Operand::Variable(n) => self.get(n),
            Operand::Large(_) if self.located => Origins::from([Origin::Cell(at)]),
            Operand::Large(n) => constant(n),
            Operand::Small(n) => constant(n.into()),
        };
        insn.places().map(value).collect()
    }

    /// The values of the operands of an instruction, and the state after it.
    pub fn through(mut self, insn: &Insn) -> (Vec<Origins>, State) {
        let operands = self.operands(insn);
        apply(insn, &operands, &mut self);
        (operands, self)
    }

    /// Follow a single path, forgetting aliases instead of accumulating candidates.
    pub fn step(&mut self, insn: &Insn, clobber: bool) -> Vec<Origins> {
        let operands = self.operands(insn);
        let indirect = (matches!(
            insn.op,
            Op::Store | Op::Inc | Op::IncChk | Op::Dec | Op::DecChk
        ) || (insn.op == Op::Pull && insn.store.is_none()))
            && insn.operands()[0].constant().is_none();
        if indirect {
            self.variables.clear();
            self.unknown_from = Some(0);
            self.stack.clear();
        } else if clobber {
            self.variables.retain(|&n, _| n < GLOBAL);
            self.unknown_from.get_or_insert(GLOBAL);
        }
        if insn.op == Op::PopStack && operands.len() == 1 {
            self.stack.clear();
        }
        apply(insn, &operands, self);
        operands
    }

    /// Entry for constant propagation. Missing values are unknown.
    pub(crate) fn arguments(locals: &[u16], args: &[Option<u16>]) -> Self {
        let mut state = Self {
            unknown_from: Some(1),
            ..Self::default()
        };
        for (i, &default) in locals.iter().enumerate() {
            if let Some(n) = args.get(i).copied().unwrap_or(Some(default)) {
                state.set(i as u8 + 1, constant(n));
            }
        }
        state
    }

    /// Keep only definitions agreed upon by every predecessor.
    pub(crate) fn meet(&mut self, other: &Self) -> bool {
        let len = self.variables.len();
        self.variables
            .retain(|n, v| other.variables.get(n) == Some(v));
        let mut changed = self.variables.len() != len;
        if self.stack.len() != other.stack.len() {
            changed |= !self.stack.is_empty();
            self.stack.clear();
        } else {
            for (v, w) in self.stack.iter_mut().zip(&other.stack) {
                if !v.is_empty() && v != w {
                    v.clear();
                    changed = true;
                }
            }
        }
        changed
    }

    /// A missing definition on any incoming edge makes the value unknown.
    pub(crate) fn merge_symbolic(&mut self, other: &Self) -> bool {
        fn merge(a: &mut Origins, b: &Origins) {
            if b.is_empty() {
                a.clear();
            } else if !a.is_empty() {
                a.extend(b);
            }
        }
        let old = self.clone();
        for (&name, values) in &mut self.variables {
            merge(values, &other.get(name));
        }
        for (&name, values) in &other.variables {
            self.variables.entry(name).or_insert_with(|| {
                let mut incoming = old.get(name);
                merge(&mut incoming, values);
                incoming
            });
        }
        self.unknown_from = self
            .unknown_from
            .into_iter()
            .chain(other.unknown_from)
            .min();
        if self.stack.len() != other.stack.len() {
            self.stack.clear();
        } else {
            for (a, b) in self.stack.iter_mut().zip(&other.stack) {
                merge(a, b);
            }
        }
        *self != old
    }

    /// Also allow what another state allows. Returns whether that changes anything.
    fn join(&mut self, other: &State) -> bool {
        let old = self.clone();
        let names: BTreeSet<u8> = self
            .variables
            .keys()
            .chain(other.variables.keys())
            .copied()
            .collect();
        for name in names {
            let mut both = self.get(name);
            both.extend(other.get(name));
            self.variables.insert(name, both);
        }
        for (mine, theirs) in self.stack.iter_mut().zip(&other.stack) {
            mine.extend(theirs);
        }
        self.taken.retain(|branch| other.taken.contains(branch));
        *self != old
    }
}

/// The address of the data of a property, and its size.
#[derive(Clone, Copy, Debug)]
pub struct Data {
    /// The `get_prop_addr` that gives the address.
    pub at: u32,
    pub size: u16,
}

/// What runs can hold at each instruction that they come to.
#[derive(Debug, Default)]
pub struct Flow {
    pub before: BTreeMap<u32, State>,
    /// The values that the routine can return, by the address of the instruction.
    pub returns: BTreeMap<u32, Origins>,
}

/// The instructions of a routine by address.
pub type Code<'a> = BTreeMap<u32, &'a Insn>;

/// Follow a routine from an instruction. With data, that is after its address was taken, and only
/// the sides of branches count that its size allows.
pub fn follow(code: &Code, start: u32, state: State, data: Option<Data>) -> Flow {
    let mut flow = Flow::default();
    flow.before.insert(start, state);
    let mut work = BTreeSet::from([start]);
    // The lengths that were read of nothing but the data.
    let mut sizes = BTreeSet::new();
    while let Some(pc) = work.pop_first() {
        let insn = code[&pc];
        let mut state = flow.before[&pc].clone();
        let mut operands = state.operands(insn);
        if let Some(data) = data.filter(|_| insn.op == Op::GetPropLen) {
            let of_data = operands[0] == Origins::from([Origin::Result(data.at)]);
            let changed = match of_data {
                true => sizes.insert(pc),
                false => sizes.remove(&pc),
            };
            if changed {
                work.extend(flow.before.keys());
            }
        }
        apply(insn, &operands, &mut state);
        if insn.has(flag::E) {
            let value = match insn.op {
                Op::Ret => operands.swap_remove(0),
                Op::RetPopped => state.pop(),
                Op::PrintRet | Op::Rtrue => constant(1),
                Op::Rfalse => constant(0),
                _ => Origins::new(),
            };
            if insn.op != Op::Jump {
                flow.returns.entry(pc).or_default().extend(value);
                continue;
            }
        }
        let number = |origins: &Origins| {
            let mut all = origins.iter();
            match (all.next()?, all.next(), data) {
                (&Origin::Constant(n), None, _) => Some(Number::Is(n)),
                (Origin::Result(at), None, Some(data)) if sizes.contains(at) => {
                    Some(Number::Is(data.size))
                }
                (&Origin::Result(at), None, Some(data)) if at == data.at => Some(Number::NotZero),
                _ => None,
            }
        };
        let decided = insn.branch.and_then(|_| {
            let known: Vec<_> = operands.iter().map(number).collect();
            decide(insn.op, &known)
        });
        for (to, side) in ways(insn) {
            if side.is_some() && decided.is_some() && side != decided {
                continue;
            }
            let mut next = state.clone();
            let open = side.filter(|_| decided.is_none());
            next.taken.extend(open.map(|side| (pc, side)));
            match to {
                Target::Return(value) => {
                    let known = flow.returns.entry(pc).or_default();
                    known.extend(constant(value.into()));
                }
                // The data are other ones after that, and no run comes to what is not in the code.
                Target::Address(to)
                    if data.is_some_and(|data| data.at == to) || !code.contains_key(&to) => {}
                Target::Address(to) => match flow.before.get_mut(&to) {
                    Some(known) => {
                        if known.join(&next) {
                            work.insert(to);
                        }
                    }
                    None => {
                        flow.before.insert(to, next);
                        work.insert(to);
                    }
                },
            }
        }
    }
    flow
}

fn constant(value: u16) -> Origins {
    Origins::from([Origin::Constant(value)])
}

/// What an instruction does to variables and the stack after it took its operands.
fn apply(insn: &Insn, operands: &[Origins], state: &mut State) {
    let result = Origins::from([Origin::Result(insn.pc)]);
    let named = insn.operands().first().and_then(|o| o.constant());
    let named = named.and_then(|n| u8::try_from(n).ok());
    // An instruction that names a variable by its number changes the top of the stack in place.
    let change = |state: &mut State, value: Origins| match named {
        Some(0) => {
            state.pop();
            state.stack.push(value);
        }
        Some(n) => state.set(n, value),
        None => {}
    };
    match insn.op {
        Op::Store => change(state, operands[1].clone()),
        Op::Inc | Op::Dec | Op::IncChk | Op::DecChk => change(state, result.clone()),
        Op::Pull if insn.store.is_none() => {
            let value = state.pop();
            change(state, value);
        }
        Op::Push => state.stack.push(operands[0].clone()),
        Op::Pop => drop(state.pop()),
        _ => {}
    }
    if insn.routine().is_some() {
        for (&variable, origins) in state.variables.range_mut(GLOBAL..) {
            origins.insert(Origin::Variable(variable));
        }
    }
    if let Some(to) = insn.store {
        let value = match (insn.op, named) {
            (Op::Load, Some(0)) => state.stack.last().cloned().unwrap_or_default(),
            (Op::Load, Some(n)) => state.get(n),
            (Op::Pull, _) if operands.is_empty() => state.pop(),
            _ => result,
        };
        state.set(to, value);
    }
}

#[derive(Clone, Copy)]
enum Number {
    Is(u16),
    NotZero,
}

/// How a comparison of known numbers ends.
pub(crate) fn predicate(op: Op, values: &[Option<u16>]) -> Option<bool> {
    decide(
        op,
        &values.iter().map(|n| n.map(Number::Is)).collect::<Vec<_>>(),
    )
}

fn decide(op: Op, operands: &[Option<Number>]) -> Option<bool> {
    use Number::{Is, NotZero};
    match (op, operands) {
        (Op::Jz, [Some(Is(n))]) => Some(*n == 0),
        (Op::Jz, [Some(NotZero)]) => Some(false),
        (Op::Jl, [Some(Is(a)), Some(Is(b))]) => Some((*a as i16) < *b as i16),
        (Op::Jg, [Some(Is(a)), Some(Is(b))]) => Some(*a as i16 > *b as i16),
        (Op::Je, [Some(Is(a)), rest @ ..]) => {
            let same = |b: &Option<Number>| match b {
                Some(Is(b)) => Some(b == a),
                _ => None,
            };
            let same: Option<Vec<bool>> = rest.iter().map(same).collect();
            Some(same?.contains(&true))
        }
        _ => None,
    }
}

/// Where an instruction goes on, and for a conditional branch whether its condition holds then.
pub fn ways(insn: &Insn) -> Vec<(Target, Option<bool>)> {
    match insn.branch {
        Some(Branch { when, to }) => {
            vec![(to, Some(when)), (Target::Address(insn.next), Some(!when))]
        }
        None => insn
            .successors()
            .map(|to| (Target::Address(to), None))
            .collect(),
    }
}
