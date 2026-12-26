//! Cranelift code for regions of Z-code.
//!
//! A region is the code of a routine, as far as the interpreter has seen it run and no other region
//! has an entry for it. It is one function with an entry for the start, for the address that made it
//! hot, for each place where paths join, for the return of each call and for what follows an
//! instruction that is left to the interpreter. Regions go on to each other by tail calls through a
//! table of entries, so the native stack does not grow with that of the story.
//!
//! Locals and memory are written as the instructions say. Values on the evaluation stack, the
//! place of its top and the count of steps are kept apart until control leaves a tree of blocks or
//! the region. An exit restores what the interpreter needs before the instruction that it is for.
//!
//! No instruction is translated more than twice. All ways to one count, also the two of a branch and
//! that of a return, and one that has more than one way is a join. So a region has each instruction
//! once. One that another region has becomes a join, and then has an entry.
use super::{Call, Core, FULL, Find, Finder, Reply};
use crate::{
    Layout, Op, Story,
    program::{Code, Known, Lazy, RETURN, WINDOW, kind},
    snapshot::PAGE,
};
use cranelift::{
    codegen::ir::{BlockArg, SigRef},
    frontend::Switch,
    prelude::*,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    mem::{offset_of, take},
};

/// The most instructions of a region.
const LARGEST: usize = 1000;

/// The bytes of the header, to which only the interpreter writes.
const HEADER: i64 = crate::layout::HEADER as i64;

const CALLS: i32 = (offset_of!(Core, calls) + super::ITEMS) as i32;
const STACK: i32 = offset_of!(Core, stack) as i32;
const CHANGED: i32 = offset_of!(Core, changed) as i32;
pub(crate) const RECORD: i64 = size_of::<Call>() as i64;

/// The addresses that code has as constants.
#[derive(Clone, Copy)]
pub(crate) struct Tables {
    /// The entries by address in the story, `u64` each.
    pub entries: i64,
    /// `native::Return` by address in the story.
    pub returns: i64,
    /// `Header::pack` by packed address, `u32` each.
    pub routines: i64,
    pub find: Find,
}

/// What code after a call relies on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Resume {
    /// The last word of the `Call`.
    pub expected: u32,
    store: Option<u8>,
}

/// The bits of an address in a word of `Tables::entries`. The number of the entry is above them.
pub(crate) const ADDRESS: u32 = 48;

/// The parameters of all regions: the core, the place of the locals in the stack in bytes, that of
/// the top, the steps that are left, the place of the last call in bytes, and the number of the
/// entry above the 16 bits of the value of a routine that has returned.
pub(crate) fn signature() -> Signature {
    let mut signature = Signature::new(isa::CallConv::Tail);
    signature.params = vec![AbiParam::new(types::I64); 6];
    signature
}

/// What is known where an instruction starts.
#[derive(Clone)]
struct State {
    /// The top at the start of the tree.
    top: Value,
    /// The words below it that have been taken.
    sunk: i64,
    /// The values above them.
    values: Vec<Value>,
    /// The steps that were left at the start of the tree.
    steps: Value,
    done: i64,
    locals: [Option<Value>; 15],
    globals: Vec<(u16, Value)>,
    /// Pages that are marked as changed.
    marked: Vec<u8>,
}

impl State {
    fn new(top: Value, steps: Value) -> State {
        State {
            top,
            sunk: 0,
            values: Vec::new(),
            steps,
            done: 0,
            locals: [None; 15],
            globals: Vec::new(),
            marked: Vec::new(),
        }
    }
}

/// The parts of a story that do not change while it runs.
pub(crate) struct Region<'a> {
    story: &'a Story,
    known: &'a Lazy<Known>,
    layout: Layout,
    tables: Tables,
    /// The number of locals.
    locals: u8,
    /// The end of the story in the window, and that of dynamic memory.
    limit: i64,
    dynamic: i64,
    insns: BTreeMap<u32, Code>,
    /// The instructions that start with nothing in registers but the top and the steps.
    joins: Vec<u32>,
    /// Where calls come back to.
    pub resumes: Vec<(u32, Resume)>,
    pushes: bool,
}

impl<'a> Region<'a> {
    pub fn new(
        story: &'a Story,
        known: &'a Lazy<Known>,
        tables: Tables,
        starts: [u32; 2],
        locals: u8,
        wanted: impl Fn(u32) -> bool,
        made: impl Fn(u32) -> bool,
    ) -> Region<'a> {
        let layout = *story.layout();
        let limit = i64::from(layout.length).min(WINDOW as i64);
        let mut region = Region {
            story,
            known,
            layout,
            tables,
            locals,
            limit,
            dynamic: limit.min(layout.static_base.into()),
            insns: BTreeMap::new(),
            joins: Vec::new(),
            resumes: Vec::new(),
            pushes: false,
        };
        region.find(starts, wanted, made);
        region
    }

    /// The entries by number.
    pub fn entries(&self) -> impl Iterator<Item = (u32, Option<Resume>)> {
        let joins = self.joins.iter().map(|&pc| (pc, None));
        joins.chain(self.resumes.iter().map(|&(pc, resume)| (pc, Some(resume))))
    }

    /// The instructions that the region has.
    pub fn addresses(&self) -> impl Iterator<Item = u32> {
        self.insns.keys().copied()
    }

    /// Follow the code, breadth first, to what is wanted. What is made already becomes a join.
    fn find(&mut self, starts: [u32; 2], wanted: impl Fn(u32) -> bool, made: impl Fn(u32) -> bool) {
        let mut joins = BTreeSet::from(starts);
        let mut queue: VecDeque<_> = joins.iter().copied().filter(|&pc| wanted(pc)).collect();
        let mut seen: HashSet<_> = queue.iter().copied().collect();
        while let Some(pc) = queue.pop_front() {
            let Some(code) = self.known.get(pc).map(|known| known.code) else {
                continue;
            };
            let plain = self.plain(&code);
            for to in self.follows(&code) {
                if !plain {
                    joins.insert(to);
                }
                if !seen.insert(to) {
                    joins.insert(to);
                } else if wanted(to) && seen.len() < LARGEST {
                    queue.push_back(to);
                }
            }
            if !plain {
                continue;
            }
            if code.calls() && !self.resumes.iter().any(|(pc, _)| *pc == code.next) {
                self.resumes.push((code.next, self.resume(&code)));
            }
            self.pushes |= code.store == Some(0) || code.op == Op::Push;
            if made(pc) {
                joins.insert(pc);
            }
            self.insns.insert(pc, code);
        }
        joins.retain(|pc| self.insns.contains_key(pc));
        self.joins = joins.into_iter().collect();
    }

    fn resume(&self, code: &Code) -> Resume {
        let reply = u32::from(Reply::from(code.store).pack());
        Resume {
            expected: u32::from(code.count - 1) | u32::from(self.locals + 1) << 8 | reply << 16,
            store: code.store,
        }
    }

    /// The ways on in the routine after an instruction and what it calls. An address with two ways to
    /// it is there twice.
    fn follows(&self, code: &Code) -> Vec<u32> {
        match code.op {
            Op::Jump => vec![jump(code)],
            Op::Ret | Op::Rtrue | Op::Rfalse | Op::RetPopped => vec![],
            _ if branches(code.op) => {
                let mut to = vec![code.next];
                to.extend(Some(code.target).filter(|&t| t < RETURN.start));
                to
            }
            // After a return, and after a call of routine 0.
            _ if code.calls() && code.callee().is_none() => vec![code.next; 2],
            _ => vec![code.next],
        }
    }

    /// Where the code for an instruction goes on by itself.
    fn successors(&self, code: &Code) -> Vec<u32> {
        match code.callee() {
            Some(_) => vec![],
            None => self.follows(code),
        }
    }

    /// Whether there is code for an instruction. Without, the interpreter always runs it.
    pub fn has(&self, pc: u32) -> bool {
        self.insns.contains_key(&pc)
    }

    /// Whether the code for an instruction can be made: all operands and places are legal.
    fn plain(&self, code: &Code) -> bool {
        let operands = (0..usize::from(code.count)).all(|n| match code.kinds >> (2 * n) & 3 {
            kind::LOCAL => code.operands[n] < self.locals.into(),
            kind::GLOBAL => i64::from(code.operands[n]) + 1 < self.limit,
            _ => true,
        });
        let store = code.store.is_none_or(|v| self.writable(v));
        let constant = code.kinds & 3 == kind::CONSTANT;
        let known = match code.op {
            Op::Je | Op::Jl | Op::Jg | Op::Jz | Op::Test | Op::Jin | Op::TestAttr => true,
            // The interpreter takes all operands from the stack, also those without a use.
            Op::Not => code.count == 1,
            Op::Or | Op::And | Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => true,
            Op::Loadw | Op::Loadb | Op::Storew | Op::Storeb | Op::Push | Op::Pop => true,
            Op::GetProp | Op::GetPropAddr | Op::GetPropLen => true,
            Op::GetParent | Op::GetSibling | Op::GetChild | Op::CheckArgCount => true,
            Op::Ret | Op::Rtrue | Op::Rfalse | Op::RetPopped => true,
            Op::SetAttr | Op::ClearAttr => true,
            Op::Jump => constant,
            Op::Inc | Op::Dec | Op::IncChk | Op::DecChk | Op::Store | Op::Load => {
                constant && self.writable(code.operands[0] as u8)
            }
            Op::Pull => constant && code.store.is_none() && self.writable(code.operands[0] as u8),
            Op::ScanTable => true,
            _ => code.calls() && (!constant || code.callee().is_some()),
        };
        operands && store && known
    }

    fn writable(&self, variable: u8) -> bool {
        match variable {
            0 => true,
            1..16 => variable <= self.locals,
            _ => {
                let at = i64::from(crate::program::global(&self.layout, variable));
                (HEADER..self.dynamic - 1).contains(&at)
            }
        }
    }

    /// The most instructions from one to the end of its tree.
    fn longest(&self, pc: u32, known: &mut HashMap<u32, i64>) -> i64 {
        if let Some(&length) = known.get(&pc) {
            return length;
        }
        let Some(code) = self.insns.get(&pc) else {
            return 0;
        };
        let next = self.successors(code).into_iter();
        let next = next.filter(|to| !self.joins.contains(to));
        let length = 1 + next.map(|to| self.longest(to, known)).max().unwrap_or(0);
        known.insert(pc, length);
        length
    }

    /// Fill a function. `claim` tells whether an address is only used with a number of locals.
    pub fn build(
        &self,
        mut b: FunctionBuilder,
        target: isa::TargetFrontendConfig,
        claim: &dyn Fn(u32, u8) -> bool,
    ) {
        let first = b.create_block();
        b.append_block_params_for_function_params(first);
        b.switch_to_block(first);
        let &[core, frame, top, steps, call, entry] = b.block_params(first) else {
            unreachable!()
        };
        let regions = b.import_signature(signature());
        let leave = b.create_block();
        for _ in 0..3 {
            b.append_block_param(leave, types::I64);
        }
        b.set_cold_block(leave);
        let joins = self.joins.iter().map(|&pc| {
            let block = b.create_block();
            b.append_block_param(block, types::I64);
            b.append_block_param(block, types::I64);
            (pc, block)
        });
        let joins = joins.collect();
        let mut build = Build {
            region: self,
            b,
            regions,
            native: target.default_call_conv,
            core,
            frame,
            call,
            leave,
            joins,
            work: Vec::new(),
            exits: Vec::new(),
            before: (0, State::new(top, steps)),
            exit: None,
            lengths: HashMap::new(),
            claim,
        };
        build.all(entry, State::new(top, steps));
        build.b.seal_all_blocks();
        build.b.finalize(target);
    }
}

fn jump(code: &Code) -> u32 {
    let offset = i32::from(code.operands[0] as i16);
    code.next.wrapping_add_signed(offset - 2)
}

fn branches(op: Op) -> bool {
    matches!(
        op,
        Op::Je
            | Op::Jl
            | Op::Jg
            | Op::Jz
            | Op::Test
            | Op::Jin
            | Op::TestAttr
            | Op::IncChk
            | Op::DecChk
            | Op::GetSibling
            | Op::GetChild
            | Op::ScanTable
            | Op::CheckArgCount
    )
}

/// What a return needs, found before the instruction changes anything.
struct Leaving {
    entry: Value,
}

struct Build<'a, 'b> {
    region: &'a Region<'a>,
    b: FunctionBuilder<'b>,
    regions: SigRef,
    /// The calling convention of the interpreter.
    native: isa::CallConv,
    core: Value,
    frame: Value,
    call: Value,
    /// Takes the top, the steps and the address, and goes to the interpreter.
    leave: Block,
    joins: HashMap<u32, Block>,
    work: Vec<(Block, u32, State)>,
    exits: Vec<(Block, u32, State)>,
    /// The instruction that is being translated.
    before: (u32, State),
    /// Its exit.
    exit: Option<Block>,
    lengths: HashMap<u32, i64>,
    claim: &'a dyn Fn(u32, u8) -> bool,
}

/// Places that are always there. They need not be aligned.
const TRUSTED: MemFlagsData = MemFlagsData::new().with_notrap();

impl Build<'_, '_> {
    fn all(&mut self, entry: Value, state: State) {
        let mut entries = Switch::new();
        let mut last = self.b.create_block();
        let mut blocks = Vec::new();
        for (n, (pc, resume)) in self.region.entries().enumerate() {
            last = self.b.create_block();
            entries.set_entry(n as u128, last);
            blocks.push((last, pc, resume));
        }
        let number = self.b.ins().ushr_imm_s(entry, 16);
        entries.emit(&mut self.b, number, last);
        for (block, pc, resume) in blocks {
            self.b.switch_to_block(block);
            let mut state = state.clone();
            if let Some(Resume {
                store: Some(variable),
                ..
            }) = resume
            {
                let value = self.cut(entry);
                self.store(&mut state, variable, value);
            }
            match self.joins.get(&pc) {
                Some(&join) => self.join(join, &mut state),
                None => self.tree(pc, state),
            }
        }
        for &pc in &self.region.joins {
            let block = self.joins[&pc];
            self.b.switch_to_block(block);
            let &[top, steps] = self.b.block_params(block) else {
                unreachable!()
            };
            self.tree(pc, State::new(top, steps));
        }
        for (block, pc, mut state) in take(&mut self.exits) {
            self.b.switch_to_block(block);
            self.flush(&mut state);
            let steps = self.steps(&state);
            let pc = self.b.ins().iconst(types::I64, i64::from(pc));
            let arguments = [state.top, steps, pc].map(BlockArg::Value);
            self.b.ins().jump(self.leave, &arguments);
        }
        self.b.switch_to_block(self.leave);
        let &[top, steps, pc] = self.b.block_params(self.leave) else {
            unreachable!()
        };
        for (value, place) in [
            (top, offset_of!(Core, top)),
            (steps, offset_of!(Core, steps)),
            (pc, offset_of!(Core, pc)),
            (self.call, offset_of!(Core, call)),
        ] {
            self.b.ins().store(TRUSTED, value, self.core, place as i32);
        }
        self.b.ins().return_(&[]);
    }

    /// Translate from an instruction to all ends of its tree.
    fn tree(&mut self, start: u32, state: State) {
        let length = self.region.longest(start, &mut self.lengths);
        if length == 0 {
            return self.link(start, state);
        }
        self.before = (start, state.clone());
        self.exit = None;
        let short = (self.b.ins()).icmp_imm_s(IntCC::UnsignedLessThan, state.steps, length);
        self.fail(short);
        if self.region.pushes {
            let most = 2 * (i64::from(u16::MAX) - length - state.values.len() as i64);
            let full = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, state.top, most);
            self.fail(full);
        }
        self.straight(start, state);
        while let Some((block, pc, state)) = self.work.pop() {
            self.b.switch_to_block(block);
            self.straight(pc, state);
        }
    }

    fn straight(&mut self, mut pc: u32, mut state: State) {
        loop {
            let Some(&code) = self.region.insns.get(&pc) else {
                return self.link(pc, state);
            };
            self.before = (pc, state.clone());
            self.exit = None;
            if !self.instruction(&code, &mut state) {
                return;
            }
            pc = if code.op == Op::Jump {
                jump(&code)
            } else {
                code.next
            };
            if let Some(&join) = self.joins.get(&pc) {
                return self.join(join, &mut state);
            }
        }
    }

    fn join(&mut self, join: Block, state: &mut State) {
        self.flush(state);
        let steps = self.steps(state);
        self.b
            .ins()
            .jump(join, &[state.top, steps].map(BlockArg::Value));
    }

    fn number(&mut self, value: i64) -> Value {
        self.b.ins().iconst(types::I64, value)
    }

    fn constant(&self, value: Value) -> Option<i64> {
        let instruction = self.b.func.dfg.value_def(value).inst()?;
        match self.b.func.dfg.insts[instruction] {
            codegen::ir::InstructionData::UnaryImm { imm, .. } => Some(imm.bits()),
            _ => None,
        }
    }

    fn steps(&mut self, state: &State) -> Value {
        self.b.ins().iadd_imm_s(state.steps, -state.done)
    }

    /// Write the values of the evaluation stack.
    fn flush(&mut self, state: &mut State) {
        if state.sunk == 0 && state.values.is_empty() {
            return;
        }
        let place = self.b.ins().iadd(self.core, state.top);
        for (n, value) in (0..).zip(&state.values) {
            let offset = STACK + 2 * (n - state.sunk) as i32;
            self.b.ins().istore16(TRUSTED, *value, place, offset);
        }
        let more = 2 * (state.values.len() as i64 - state.sunk);
        state.top = self.b.ins().iadd_imm_s(state.top, more);
        state.sunk = 0;
        state.values.clear();
    }

    /// The block that leaves the region before the instruction.
    fn exit(&mut self) -> Block {
        if let Some(block) = self.exit {
            return block;
        }
        let block = self.b.create_block();
        self.b.set_cold_block(block);
        let (pc, state) = self.before.clone();
        self.exits.push((block, pc, state));
        self.exit = Some(block);
        block
    }

    fn fail(&mut self, condition: Value) {
        let exit = self.exit();
        let rest = self.b.create_block();
        self.b.ins().brif(condition, exit, &[], rest, &[]);
        self.b.switch_to_block(rest);
    }

    /// Go on with another region.
    fn link(&mut self, pc: u32, mut state: State) {
        self.before = (pc, state.clone());
        self.exit = None;
        if pc > self.region.layout.length || !(self.claim)(pc, self.region.locals) {
            let exit = self.exit();
            self.b.ins().jump(exit, &[]);
            return;
        }
        self.flush(&mut state);
        let steps = self.steps(&state);
        let entry = self.entry(pc);
        self.go(entry, [self.frame, state.top, steps, self.call], None);
    }

    /// The entry of a region for an address.
    fn entry(&mut self, pc: u32) -> Value {
        let slot = self.number(self.region.tables.entries + 8 * i64::from(pc));
        let code = self.b.ins().load(types::I64, TRUSTED, slot, 0);
        let none = self.b.ins().icmp_imm_s(IntCC::Equal, code, 0);
        self.fail(none);
        code
    }

    /// Go to an entry, with the value of a routine if it is for a return.
    fn go(&mut self, entry: Value, state: [Value; 4], value: Option<Value>) {
        let [frame, top, steps, call] = state;
        let code = self.b.ins().band_imm_s(entry, (1 << ADDRESS) - 1);
        let number = self.b.ins().ushr_imm_s(entry, i64::from(ADDRESS));
        let mut last = self.b.ins().ishl_imm_s(number, 16);
        if let Some(value) = value {
            last = self.b.ins().bor(last, value);
        }
        let arguments = [self.core, frame, top, steps, call, last];
        (self.b.ins()).return_call_indirect(self.regions, code, &arguments);
    }

    fn pop(&mut self, state: &mut State) -> Value {
        if let Some(value) = state.values.pop() {
            return value;
        }
        let base = self
            .b
            .ins()
            .iadd_imm_s(self.frame, 2 * i64::from(self.region.locals));
        let top = self.b.ins().iadd_imm_s(state.top, -2 * state.sunk);
        let empty = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, top, base);
        self.fail(empty);
        state.sunk += 1;
        let place = self.b.ins().iadd(self.core, state.top);
        let offset = STACK - 2 * state.sunk as i32;
        self.b.ins().uload16(types::I64, TRUSTED, place, offset)
    }

    fn local(&mut self, state: &mut State, number: usize) -> Value {
        if let Some(value) = state.locals[number] {
            return value;
        }
        let place = self.b.ins().iadd(self.core, self.frame);
        let offset = STACK + 2 * number as i32;
        let value = self.b.ins().uload16(types::I64, TRUSTED, place, offset);
        state.locals[number] = Some(value);
        value
    }

    fn global(&mut self, state: &mut State, address: u16) -> Value {
        if let Some(&(_, value)) = state.globals.iter().find(|(at, _)| *at == address) {
            return value;
        }
        let value = self
            .b
            .ins()
            .load(types::I16, TRUSTED, self.core, i32::from(address));
        let value = self.b.ins().bswap(value);
        let value = self.b.ins().uextend(types::I64, value);
        state.globals.push((address, value));
        value
    }

    fn operand(&mut self, state: &mut State, code: &Code, n: usize) -> Value {
        let value = code.operands[n];
        match code.kinds >> (2 * n) & 3 {
            _ if n >= code.count.into() => self.number(0),
            kind::CONSTANT => self.number(value.into()),
            kind::LOCAL => self.local(state, value.into()),
            kind::GLOBAL => self.global(state, value),
            _ => self.pop(state),
        }
    }

    /// Store a result. Nothing can fail.
    fn store(&mut self, state: &mut State, variable: u8, value: Value) {
        match variable {
            0 => state.values.push(value),
            1..16 => {
                let number = usize::from(variable) - 1;
                let place = self.b.ins().iadd(self.core, self.frame);
                let offset = STACK + 2 * number as i32;
                self.b.ins().istore16(TRUSTED, value, place, offset);
                state.locals[number] = Some(value);
            }
            _ => {
                let address = crate::program::global(&self.region.layout, variable);
                self.mark(state, address);
                self.mark(state, address + 1);
                let big = self.b.ins().ireduce(types::I16, value);
                let big = self.b.ins().bswap(big);
                self.b
                    .ins()
                    .store(TRUSTED, big, self.core, i32::from(address));
                state.globals.retain(|(at, _)| at.abs_diff(address) > 1);
                state.globals.push((address, value));
            }
        }
    }

    /// Mark the page of a constant address as changed.
    fn mark(&mut self, state: &mut State, address: u16) {
        let page = (usize::from(address) / PAGE) as u8;
        if !state.marked.contains(&page) {
            let one = self.b.ins().iconst(types::I8, 1);
            let place = CHANGED + i32::from(page);
            self.b.ins().store(TRUSTED, one, self.core, place);
            state.marked.push(page);
        }
    }

    /// Replace the value of a variable, where the stack stands for its top.
    fn assign(&mut self, state: &mut State, variable: u8, value: Value) {
        if variable == 0 {
            self.pop(state);
        }
        self.store(state, variable, value);
    }

    fn load(&mut self, state: &mut State, variable: u8) -> Value {
        match variable {
            0 => {
                let value = self.pop(state);
                state.values.push(value);
                value
            }
            1..16 => self.local(state, usize::from(variable) - 1),
            _ => self.global(state, crate::program::global(&self.region.layout, variable)),
        }
    }

    fn cut(&mut self, value: Value) -> Value {
        self.b.ins().band_imm_s(value, 0xffff)
    }

    fn signed(&mut self, value: Value) -> Value {
        let value = self.b.ins().ireduce(types::I16, value);
        self.b.ins().sextend(types::I64, value)
    }

    /// The host address of a byte of memory after a check.
    fn readable(&mut self, address: Value, size: i64) -> Value {
        let last = self.region.limit - size;
        match self.constant(address) {
            Some(at) if at <= last => {}
            _ => {
                let over = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, address, last);
                self.fail(over);
            }
        }
        self.b.ins().iadd(self.core, address)
    }

    fn word(&mut self, address: Value) -> Value {
        let place = self.readable(address, 2);
        let value = self.b.ins().load(types::I16, TRUSTED, place, 0);
        let value = self.b.ins().bswap(value);
        self.b.ins().uextend(types::I64, value)
    }

    fn byte(&mut self, address: Value) -> Value {
        let place = self.readable(address, 1);
        self.b.ins().uload8(types::I64, TRUSTED, place, 0)
    }

    /// A byte at an address of 16 bits.
    fn near_byte(&mut self, address: Value) -> Value {
        if self.region.limit < WINDOW as i64 {
            return self.byte(address);
        }
        let place = self.b.ins().iadd(self.core, address);
        self.b.ins().uload8(types::I64, TRUSTED, place, 0)
    }

    /// Write 1 or 2 bytes after a check.
    fn write(&mut self, state: &mut State, address: Value, size: i64, value: Value) {
        let from = self.b.ins().iadd_imm_s(address, -HEADER);
        // The addresses that the interpreter writes to without a fault, beyond the header.
        let count = (self.region.dynamic - size + 1 - HEADER).max(0);
        let outside = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, from, count);
        self.fail(outside);
        let one = self.b.ins().iconst(types::I8, 1);
        for n in 0..size {
            let last = self.b.ins().iadd_imm_s(address, n);
            let page = self.b.ins().ushr_imm_s(last, PAGE.ilog2() as i64);
            let place = self.b.ins().iadd(self.core, page);
            self.b.ins().store(TRUSTED, one, place, CHANGED);
        }
        let place = self.b.ins().iadd(self.core, address);
        if size == 1 {
            self.b.ins().istore8(TRUSTED, value, place, 0);
        } else {
            let value = self.b.ins().ireduce(types::I16, value);
            let value = self.b.ins().bswap(value);
            self.b.ins().store(TRUSTED, value, place, 0);
        }
        state.globals.clear();
    }

    /// The address of a byte or a word in the entry of an object. That of object 0 is before the
    /// first entry.
    fn object(&mut self, object: Value, place: i64) -> Value {
        let (defaults, size) = match self.region.layout.version {
            3 => (62, 9),
            _ => (126, 14),
        };
        let first = i64::from(self.region.layout.objects) + defaults - size + place;
        let entry = self.b.ins().imul_imm_s(object, size);
        self.b.ins().iadd_imm_s(entry, first)
    }

    /// 0 for object 0, or else the value.
    fn unless_none(&mut self, object: Value, value: Value) -> Value {
        let zero = self.number(0);
        let none = self.b.ins().icmp_imm_s(IntCC::Equal, object, 0);
        self.b.ins().select(none, zero, value)
    }

    /// The parent, the sibling or the child, by number.
    fn relative(&mut self, object: Value, which: i64) -> Value {
        let value = match self.region.layout.version {
            3 => {
                let at = self.object(object, 4 + which);
                self.byte(at)
            }
            _ => {
                let at = self.object(object, 6 + 2 * which);
                self.word(at)
            }
        };
        self.unless_none(object, value)
    }

    /// The address of the byte with an attribute and its bit. An attribute out of range and object
    /// 0 are left to the interpreter.
    fn attribute(&mut self, object: Value, number: Value) -> (Value, Value) {
        let count = if self.region.layout.version == 3 {
            32
        } else {
            48
        };
        let over = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, number, count);
        self.fail(over);
        let byte = self.b.ins().ushr_imm_s(number, 3);
        let at = self.object(object, 0);
        let at = self.b.ins().iadd(at, byte);
        let bit = self.b.ins().band_imm_s(number, 7);
        let first = self.number(0x80);
        (at, self.b.ins().ushr(first, bit))
    }

    fn property(&mut self, object: Value, number: Value, value: bool) -> Value {
        let none = self.b.ins().icmp_imm_s(IntCC::Equal, object, 0);
        self.fail(none);
        let version = self.region.layout.version;
        let at = self.object(object, if version == 3 { 7 } else { 12 });
        let table = self.word(at);
        let find = &self.region.tables.find;
        let find = if value { find.value } else { find.address };
        let limit = self.number(self.region.limit);
        let defaults = self.number(self.region.layout.objects.into());
        self.ask(find, [table, number, limit, defaults])
    }

    /// Call a function of the interpreter, which can leave the instruction to it.
    fn ask(&mut self, find: Finder, [a, b, c, d]: [Value; 4]) -> Value {
        let mut signature = Signature::new(self.native);
        signature.params = vec![AbiParam::new(types::I64); 5];
        signature.returns = vec![AbiParam::new(types::I64)];
        let signature = self.b.import_signature(signature);
        let find = self.number(find as usize as i64);
        let arguments = [self.core, a, b, c, d];
        let call = self.b.ins().call_indirect(signature, find, &arguments);
        let found = self.b.inst_results(call)[0];
        let failed = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, found, 0);
        self.fail(failed);
        found
    }

    /// Check that the return from the routine goes to code that is there.
    fn leaving(&mut self) -> Leaving {
        let record = self.b.ins().iadd(self.core, self.call);
        let resume = CALLS + offset_of!(Call, resume) as i32;
        let resume = self.b.ins().uload32(TRUSTED, record, resume);
        let length = i64::from(self.region.layout.length);
        let beyond = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, resume, length);
        self.fail(beyond);
        let word = CALLS + offset_of!(Call, arguments) as i32;
        let word = self.b.ins().load(types::I32, TRUSTED, record, word);
        let slot = self.b.ins().ishl_imm_s(resume, 4);
        let slot = self.b.ins().iadd_imm_s(slot, self.region.tables.returns);
        let expected = self.b.ins().iadd_imm_s(slot, 8);
        let expected = self.b.ins().atomic_load(types::I32, TRUSTED, expected);
        let other = self.b.ins().icmp(IntCC::NotEqual, expected, word);
        self.fail(other);
        let entry = self.b.ins().load(types::I64, TRUSTED, slot, 0);
        Leaving { entry }
    }

    fn give_back(&mut self, state: &State, leaving: Leaving, value: Value) {
        let mut state = state.clone();
        state.done += 1;
        let steps = self.steps(&state);
        let call = self.b.ins().iadd_imm_s(self.call, -RECORD);
        let record = self.b.ins().iadd(self.core, call);
        let place = CALLS + offset_of!(Call, locals) as i32;
        let locals = self.b.ins().uload16(types::I64, TRUSTED, record, place);
        let frame = self.b.ins().ishl_imm_s(locals, 1);
        self.go(leaving.entry, [frame, self.frame, steps, call], Some(value));
    }

    fn branch(&mut self, state: &State, code: &Code, on: Value, leaving: Option<Leaving>) {
        let (taken, other) = (self.b.create_block(), self.b.create_block());
        let (yes, no) = match code.when {
            true => (taken, other),
            false => (other, taken),
        };
        self.b.ins().brif(on, yes, &[], no, &[]);
        if code.target >= RETURN.start {
            self.b.switch_to_block(taken);
            let leaving = match leaving {
                Some(leaving) => leaving,
                None => {
                    self.exit = None;
                    self.leaving()
                }
            };
            let value = self.number((code.target - RETURN.start).into());
            self.give_back(state, leaving, value);
        } else {
            self.follow(taken, code.target, state);
        }
        self.follow(other, code.next, state);
    }

    fn follow(&mut self, block: Block, pc: u32, state: &State) {
        self.b.switch_to_block(block);
        self.next(pc, state.clone());
    }

    /// Go on after an instruction in the block that is being filled, now or later.
    fn next(&mut self, pc: u32, mut state: State) {
        state.done += 1;
        match self.joins.get(&pc) {
            Some(&join) => self.join(join, &mut state),
            None => {
                let block = self.b.create_block();
                self.b.ins().jump(block, &[]);
                self.work.push((block, pc, state));
            }
        }
    }

    /// Translate an instruction. False if it has gone on by itself.
    fn instruction(&mut self, code: &Code, state: &mut State) -> bool {
        let returns = code.target >= RETURN.start && branches(code.op);
        macro_rules! operand {
            ($n:literal) => {
                self.operand(state, code, $n)
            };
        }
        let value = match code.op {
            Op::Je => {
                let first = operand!(0);
                let mut on = None;
                for n in 1..usize::from(code.count) {
                    let other = self.operand(state, code, n);
                    let same = self.b.ins().icmp(IntCC::Equal, first, other);
                    on = Some(match on {
                        Some(on) => self.b.ins().bor(on, same),
                        None => same,
                    });
                }
                let on = on.unwrap_or_else(|| self.b.ins().iconst(types::I8, 0));
                self.branch(state, code, on, None);
                return false;
            }
            Op::Jz => {
                let value = operand!(0);
                let on = self.b.ins().icmp_imm_s(IntCC::Equal, value, 0);
                self.branch(state, code, on, None);
                return false;
            }
            Op::Jl | Op::Jg => {
                let (a, b) = (operand!(0), operand!(1));
                let (a, b) = (self.signed(a), self.signed(b));
                let condition = match code.op {
                    Op::Jl => IntCC::SignedLessThan,
                    _ => IntCC::SignedGreaterThan,
                };
                let on = self.b.ins().icmp(condition, a, b);
                self.branch(state, code, on, None);
                return false;
            }
            Op::Test => {
                let (a, b) = (operand!(0), operand!(1));
                let both = self.b.ins().band(a, b);
                let on = self.b.ins().icmp(IntCC::Equal, both, b);
                self.branch(state, code, on, None);
                return false;
            }
            Op::Jin => {
                let (a, b) = (operand!(0), operand!(1));
                let parent = self.relative(a, 0);
                let on = self.b.ins().icmp(IntCC::Equal, parent, b);
                self.branch(state, code, on, None);
                return false;
            }
            Op::TestAttr => {
                let (object, number) = (operand!(0), operand!(1));
                let (at, bit) = self.attribute(object, number);
                let byte = self.byte(at);
                let on = self.b.ins().band(byte, bit);
                let on = self.unless_none(object, on);
                self.branch(state, code, on, None);
                return false;
            }
            Op::CheckArgCount => {
                let number = operand!(0);
                let record = self.b.ins().iadd(self.core, self.call);
                let place = CALLS + offset_of!(Call, arguments) as i32;
                let count = self.b.ins().uload8(types::I64, TRUSTED, record, place);
                let on = (self.b.ins()).icmp(IntCC::UnsignedLessThanOrEqual, number, count);
                self.branch(state, code, on, None);
                return false;
            }
            Op::GetSibling | Op::GetChild | Op::ScanTable => {
                let first = operand!(0);
                let found = match code.op {
                    Op::GetSibling => self.relative(first, 1),
                    Op::GetChild => self.relative(first, 2),
                    _ => {
                        let (table, count) = (operand!(1), operand!(2));
                        let form = match code.count {
                            4.. => operand!(3),
                            _ => self.number(0x82),
                        };
                        let form = self.b.ins().band_imm_s(form, 0xff);
                        let limits = self.region.limit << 8;
                        let limits = self.b.ins().iadd_imm_s(form, limits);
                        let find = self.region.tables.find.scan;
                        self.ask(find, [first, table, count, limits])
                    }
                };
                let leaving = returns.then(|| self.leaving());
                if let Some(variable) = code.store {
                    self.store(state, variable, found);
                }
                self.branch(state, code, found, leaving);
                return false;
            }
            Op::Inc | Op::Dec | Op::IncChk | Op::DecChk => {
                let variable = code.operands[0] as u8;
                let check = branches(code.op);
                let up = matches!(code.op, Op::Inc | Op::IncChk);
                let limit = check.then(|| operand!(1));
                let old = self.load(state, variable);
                let new = self.b.ins().iadd_imm_s(old, if up { 1 } else { -1 });
                let new = self.cut(new);
                let leaving = returns.then(|| self.leaving());
                self.assign(state, variable, new);
                let Some(limit) = limit else {
                    state.done += 1;
                    return true;
                };
                let (new, limit) = (self.signed(new), self.signed(limit));
                let condition = match up {
                    true => IntCC::SignedGreaterThan,
                    false => IntCC::SignedLessThan,
                };
                let on = self.b.ins().icmp(condition, new, limit);
                self.branch(state, code, on, leaving);
                return false;
            }
            Op::Ret | Op::Rtrue | Op::Rfalse | Op::RetPopped => {
                let value = match code.op {
                    Op::Ret => operand!(0),
                    Op::Rtrue => self.number(1),
                    Op::Rfalse => self.number(0),
                    _ => self.pop(state),
                };
                let leaving = self.leaving();
                self.give_back(state, leaving, value);
                return false;
            }
            Op::Jump => {
                state.done += 1;
                return true;
            }
            Op::Or => {
                let (a, b) = (operand!(0), operand!(1));
                self.b.ins().bor(a, b)
            }
            Op::And => {
                let (a, b) = (operand!(0), operand!(1));
                self.b.ins().band(a, b)
            }
            Op::Not => {
                let value = operand!(0);
                self.b.ins().bxor_imm_s(value, 0xffff)
            }
            Op::Add => {
                let (a, b) = (operand!(0), operand!(1));
                let sum = self.b.ins().iadd(a, b);
                self.cut(sum)
            }
            Op::Sub => {
                let (a, b) = (operand!(0), operand!(1));
                let difference = self.b.ins().isub(a, b);
                self.cut(difference)
            }
            Op::Mul => {
                let (a, b) = (operand!(0), operand!(1));
                let product = self.b.ins().imul(a, b);
                self.cut(product)
            }
            Op::Div | Op::Mod => {
                let (a, b) = (operand!(0), operand!(1));
                let zero = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.fail(zero);
                let [a, b] = [a, b].map(|value| {
                    let value = self.b.ins().ireduce(types::I16, value);
                    self.b.ins().sextend(types::I32, value)
                });
                let value = match code.op {
                    Op::Div => self.b.ins().sdiv(a, b),
                    _ => self.b.ins().srem(a, b),
                };
                let value = self.b.ins().uextend(types::I64, value);
                self.cut(value)
            }
            Op::Loadw => {
                let (a, b) = (operand!(0), operand!(1));
                let at = self.element(a, b, 1);
                self.word(at)
            }
            Op::Loadb => {
                let (a, b) = (operand!(0), operand!(1));
                let at = self.element(a, b, 0);
                self.near_byte(at)
            }
            Op::Storew | Op::Storeb => {
                let (a, b, value) = (operand!(0), operand!(1), operand!(2));
                let scale = i64::from(code.op == Op::Storew);
                let at = self.element(a, b, scale);
                self.write(state, at, 1 + scale, value);
                state.done += 1;
                return true;
            }
            Op::SetAttr | Op::ClearAttr => {
                let (object, number) = (operand!(0), operand!(1));
                let none = self.b.ins().icmp_imm_s(IntCC::Equal, object, 0);
                self.fail(none);
                let (at, bit) = self.attribute(object, number);
                let old = self.byte(at);
                let new = match code.op {
                    Op::SetAttr => self.b.ins().bor(old, bit),
                    _ => self.b.ins().band_not(old, bit),
                };
                self.write(state, at, 1, new);
                state.done += 1;
                return true;
            }
            Op::GetParent => {
                let object = operand!(0);
                self.relative(object, 0)
            }
            Op::GetPropAddr | Op::GetProp => {
                let (object, number) = (operand!(0), operand!(1));
                self.property(object, number, code.op == Op::GetProp)
            }
            Op::GetPropLen => {
                let data = operand!(0);
                let before = self.b.ins().iadd_imm_s(data, -1);
                let before = self.cut(before);
                let byte = self.near_byte(before);
                let size = match self.region.layout.version {
                    3 => self.b.ins().ushr_imm_s(byte, 5),
                    _ => {
                        let long = self.b.ins().band_imm_s(byte, 0x80);
                        let short = self.b.ins().ushr_imm_s(byte, 6);
                        // 0 stands for 64.
                        let size = self.b.ins().iadd_imm_s(byte, -1);
                        let size = self.b.ins().band_imm_s(size, 63);
                        self.b.ins().select(long, size, short)
                    }
                };
                let size = self.b.ins().iadd_imm_s(size, 1);
                self.unless_none(data, size)
            }
            Op::Load => self.load(state, code.operands[0] as u8),
            Op::Store => {
                let value = operand!(1);
                self.assign(state, code.operands[0] as u8, value);
                state.done += 1;
                return true;
            }
            Op::Push => {
                let value = operand!(0);
                state.values.push(value);
                state.done += 1;
                return true;
            }
            Op::Pop => {
                self.pop(state);
                state.done += 1;
                return true;
            }
            Op::Pull => {
                let value = self.pop(state);
                self.assign(state, code.operands[0] as u8, value);
                state.done += 1;
                return true;
            }
            _ => {
                self.enter(code, state);
                return false;
            }
        };
        if let Some(variable) = code.store {
            self.store(state, variable, value);
        }
        state.done += 1;
        true
    }

    /// The address of an element of an array.
    fn element(&mut self, array: Value, index: Value, scale: i64) -> Value {
        let offset = self.b.ins().ishl_imm_s(index, scale);
        match (self.constant(array), self.constant(index)) {
            (Some(array), Some(index)) => self.number((array + (index << scale)) & 0xffff),
            _ => {
                let at = self.b.ins().iadd(array, offset);
                self.cut(at)
            }
        }
    }

    /// Call a routine.
    fn enter(&mut self, code: &Code, state: &mut State) {
        let count = code.count - 1;
        let mut values = Vec::new();
        for n in 0..usize::from(code.count) {
            values.push(self.operand(state, code, n));
        }
        let header = code.callee();
        let (target, locals, routine) = match header {
            Some(header) => {
                if !(self.claim)(header.entry, header.locals) {
                    let exit = self.exit();
                    self.b.ins().jump(exit, &[]);
                    return;
                }
                let routine = self.region.layout.routine(code.operands[0]);
                let target = self.entry(header.entry);
                let locals = self.number(header.locals.into());
                (target, locals, self.number(routine.into()))
            }
            None => {
                // A call of routine 0 gives 0.
                let (none, some) = (self.b.create_block(), self.b.create_block());
                self.b.ins().brif(values[0], some, &[], none, &[]);
                self.b.switch_to_block(none);
                let mut other = state.clone();
                if let Some(variable) = code.store {
                    let zero = self.number(0);
                    self.store(&mut other, variable, zero);
                }
                self.next(code.next, other);
                self.b.switch_to_block(some);
                let slot = self.b.ins().ishl_imm_s(values[0], 2);
                let slot = (self.b.ins()).iadd_imm_s(slot, self.region.tables.routines);
                // What `Header::pack` makes is never 0.
                let known = self.b.ins().uload32(TRUSTED, slot, 0);
                let unknown = self.b.ins().icmp_imm_s(IntCC::Equal, known, 0);
                self.fail(unknown);
                let entry = self.b.ins().band_imm_s(known, 0xff_ffff);
                let slot = self.b.ins().ishl_imm_s(entry, 3);
                let slot = (self.b.ins()).iadd_imm_s(slot, self.region.tables.entries);
                let target = self.b.ins().load(types::I64, TRUSTED, slot, 0);
                let none = self.b.ins().icmp_imm_s(IntCC::Equal, target, 0);
                self.fail(none);
                let locals = self.b.ins().ushr_imm_s(known, 24);
                let locals = self.b.ins().band_imm_s(locals, 15);
                let (scale, first) = self.region.layout.routine_terms();
                let routine = self.b.ins().imul_imm_s(values[0], i64::from(scale));
                (
                    target,
                    locals,
                    self.b.ins().iadd_imm_s(routine, i64::from(first)),
                )
            }
        };
        let last = RECORD * (WINDOW as i64 - 1);
        let many = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, self.call, last);
        self.fail(many);
        let more = 2 * (state.values.len() as i64 - state.sunk);
        let base = self.b.ins().iadd_imm_s(state.top, more);
        let size = self.b.ins().ishl_imm_s(locals, 1);
        let base = self.b.ins().iadd(base, size);
        let most = 2 * i64::from(u16::MAX);
        let full = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, base, most);
        self.fail(full);
        self.flush(state);
        // The locals: arguments, then initial values. What is written beyond them is free.
        let place = self.b.ins().iadd(self.core, state.top);
        let most = header.map_or(15, |h| usize::from(h.locals));
        let given = usize::from(count).min(most);
        let mut at = 0;
        for &value in &values[1..=given] {
            let offset = STACK + 2 * at as i32;
            self.b.ins().istore16(TRUSTED, value, place, offset);
            at += 1;
        }
        while at < most {
            let initial = |n| match header {
                Some(h) if n < most && !h.zero => self.region.initial(h.entry, h.locals, n),
                _ => 0,
            };
            let four = (at..at + 4)
                .rev()
                .fold(0, |all, n| all << 16 | u64::from(initial(n)));
            let four = self.number(four as i64);
            let offset = STACK + 2 * at as i32;
            self.b.ins().store(TRUSTED, four, place, offset);
            at += 4;
        }
        let resume = self.region.resume(code);
        let call = self.b.ins().iadd_imm_s(self.call, RECORD);
        let record = self.b.ins().iadd(self.core, call);
        let word = self.number(i64::from(code.next) << 32);
        let word = self.b.ins().iadd(word, routine);
        self.b.ins().store(TRUSTED, word, record, CALLS);
        // The place of the locals and that of the values, and the constant half.
        let first = self.b.ins().ushr_imm_s(state.top, 1);
        let both = self.b.ins().imul_imm_s(first, 0x1_0001);
        let rest = self.number(i64::from(resume.expected) << 32);
        let locals = self.b.ins().ishl_imm_s(locals, 16);
        let rest = self.b.ins().iadd(rest, locals);
        let word = self.b.ins().iadd(both, rest);
        self.b.ins().store(TRUSTED, word, record, CALLS + 8);
        state.done += 1;
        let steps = self.steps(state);
        self.go(target, [state.top, base, steps, call], None);
    }
}

impl Region<'_> {
    /// The initial value of a local variable.
    fn initial(&self, entry: u32, locals: u8, n: usize) -> u16 {
        let at = entry - 2 * (u32::from(locals) - n as u32);
        self.story.memory().word(at).unwrap_or(0)
    }
}

const _: () = assert!(
    offset_of!(Call, routine) == 0
        && offset_of!(Call, resume) == 4
        && offset_of!(Call, locals) == 8
        && offset_of!(Call, base) == 10
        && offset_of!(Call, arguments) == 12
        && offset_of!(Call, caller) == 13
        && offset_of!(Call, reply) == 14
        && RECORD == 16
        && FULL > 16
);
