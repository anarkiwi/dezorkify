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
    object::Shape,
    program::{Code, Header, Known, Lazy, RETURN, WINDOW, kind},
    snapshot::PAGE,
};
use cranelift::{
    codegen::ir::{BlockArg, JumpTableData, SigRef},
    prelude::*,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque},
    iter::successors,
    mem::{offset_of, take},
    sync::atomic::{AtomicU16, Ordering::Relaxed},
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

/// The instructions that have run, and how often as far as samples tell.
#[derive(Clone, Copy)]
pub(crate) struct Ran<'a> {
    pub known: &'a Lazy<Known>,
    /// By address.
    pub counts: &'a [AtomicU16],
}

impl Ran<'_> {
    pub fn count(&self, pc: u32) -> u16 {
        let count = self.counts.get(pc as usize);
        count.map_or(0, |count| count.load(Relaxed))
    }

    /// An instruction, if it has run.
    pub fn code(&self, pc: u32) -> Option<Code> {
        self.known.get(pc).map(|known| known.code)
    }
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

/// The instructions for which a value waits for its place in memory at most. Each way out writes those
/// that wait, and the translator moves there all that only leads to them. So this limits both the
/// length of code and the frame.
const WAIT: i64 = 16;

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
    /// `done` when `values` was last empty.
    waits: i64,
    locals: [Option<Value>; 15],
    globals: Vec<(u16, Value)>,
    /// Pages that are marked as changed.
    marked: Vec<u8>,
    /// The most that a value is, where that is known.
    bounds: Vec<(Value, i64)>,
    /// Whether it is known that printed text has no effect.
    silent: bool,
}

impl State {
    fn new(top: Value, steps: Value) -> State {
        State {
            top,
            sunk: 0,
            values: Vec::new(),
            steps,
            done: 0,
            waits: 0,
            locals: [None; 15],
            globals: Vec::new(),
            marked: Vec::new(),
            bounds: Vec::new(),
            silent: false,
        }
    }
}

/// An instruction and the frame that it runs in. Frame 0 is that of the region, and each other one that
/// of a call that the region does itself.
type At = (usize, u32);

/// A frame of a region.
struct Frame {
    /// The caller, and what the call needs when it comes back.
    parent: Option<usize>,
    next: u32,
    store: Option<u8>,
    /// The first instruction and the number of locals.
    entry: u32,
    locals: u8,
    arguments: u8,
}

/// What the instructions from one on can need, along any way to the next check.
#[derive(Clone, Copy, Default)]
struct Need {
    steps: i64,
    /// Words of the stack.
    words: i64,
    calls: i64,
}

struct Node {
    code: Code,
    need: Need,
    /// Locals of the frame that can be read before they are written, a bit each.
    live: u16,
    /// Locals of the frame that some way here has in a register.
    held: u16,
}

/// The parts of a story that do not change while it runs.
pub(crate) struct Region<'a> {
    story: &'a Story,
    ran: Ran<'a>,
    layout: Layout,
    tables: Tables,
    /// The end of the story in the window, and that of dynamic memory.
    limit: i64,
    dynamic: i64,
    frames: Vec<Frame>,
    /// The frames of the calls that the region does itself.
    inside: HashMap<At, usize>,
    nodes: BTreeMap<At, Node>,
    /// The instructions that have more than one way to them. Those of frame 0 have an entry.
    joins: BTreeSet<At>,
    /// The joins that end a loop, which check what the next round needs.
    loops: HashSet<At>,
    /// Where calls come back to.
    resumes: Vec<(u32, Resume)>,
}

/// The search for the instructions of a region.
struct Search {
    queue: VecDeque<At>,
    seen: HashSet<At>,
    /// Calls by how often they run for each instruction that doing them in the region would add.
    calls: BinaryHeap<(u32, Reverse<At>)>,
    sizes: HashMap<u32, usize>,
}

impl<'a> Region<'a> {
    pub fn new(
        story: &'a Story,
        ran: Ran<'a>,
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
            ran,
            layout,
            tables,
            limit,
            dynamic: limit.min(layout.static_base.into()),
            frames: vec![Frame {
                parent: None,
                next: 0,
                store: None,
                entry: starts[0],
                locals,
                arguments: 0,
            }],
            inside: HashMap::new(),
            nodes: BTreeMap::new(),
            joins: starts.map(|pc| (0, pc)).into(),
            loops: HashSet::new(),
            resumes: Vec::new(),
        };
        region.find(wanted, made);
        region.measure();
        region.trace_locals();
        region
    }

    /// The entries by number.
    pub fn entries(&self) -> impl Iterator<Item = (u32, Option<Resume>)> {
        let joins = self.joins.range(..(1, 0)).map(|&(_, pc)| (pc, None));
        joins.chain(self.resumes.iter().map(|&(pc, resume)| (pc, Some(resume))))
    }

    /// The instructions of the routine that the region has.
    pub fn addresses(&self) -> impl Iterator<Item = u32> {
        self.nodes.range(..(1, 0)).map(|(&(_, pc), _)| pc)
    }

    /// Follow the code, breadth first, to what is wanted. What is made already becomes a join. Then
    /// follow calls, until the region is twice as long.
    fn find(&mut self, wanted: impl Fn(u32) -> bool, made: impl Fn(u32) -> bool) {
        let mut search = Search {
            queue: VecDeque::new(),
            seen: HashSet::new(),
            calls: BinaryHeap::new(),
            sizes: HashMap::new(),
        };
        for at in self.joins.clone() {
            if wanted(at.1) && search.seen.insert(at) {
                search.queue.push_back(at);
            }
        }
        self.follow(&mut search, &|_, pc| wanted(pc), LARGEST);
        for pc in self.addresses().filter(|&pc| made(pc)).collect::<Vec<_>>() {
            self.joins.insert((0, pc));
        }
        let most = 2 * self.nodes.len();
        while let Some((_, Reverse(site))) = search.calls.pop() {
            let code = self.nodes[&site].code;
            let Some(header) = code.callee() else {
                continue;
            };
            let size = search.sizes[&header.entry];
            if self.nodes.len() + size > most || self.runs(site.0, header.entry) {
                continue;
            }
            let child = self.frames.len();
            self.frames.push(Frame {
                parent: Some(site.0),
                next: code.next,
                store: code.store,
                entry: header.entry,
                locals: header.locals,
                arguments: code.count - 1,
            });
            self.inside.insert(site, child);
            let ran = self.ran;
            let known = |_, pc| ran.code(pc).is_some();
            let first = (child, header.entry);
            search.seen.insert(first);
            search.queue.push_back(first);
            self.follow(&mut search, &known, most);
        }
        self.joins.retain(|at| self.nodes.contains_key(at));
    }

    /// Whether a routine runs in a frame or its callers.
    fn runs(&self, frame: usize, entry: u32) -> bool {
        let up = |&frame: &usize| self.frames[frame].parent;
        successors(Some(frame), up).any(|frame| self.frames[frame].entry == entry)
    }

    /// Take in what is in the queue and all that is wanted after it, up to a number of instructions.
    fn follow(&mut self, search: &mut Search, wanted: &dyn Fn(usize, u32) -> bool, most: usize) {
        while let Some(at) = search.queue.pop_front() {
            let (frame, pc) = at;
            let Some(code) = self.ran.code(pc) else {
                continue;
            };
            let plain = self.plain(&code, self.frames[frame].locals);
            if !plain && frame > 0 {
                continue;
            }
            let mut ways = self.ways(at, &code);
            if plain && code.calls() && frame == 0 {
                ways.push((0, code.next));
                if !self.resumes.iter().any(|(pc, _)| *pc == code.next) {
                    self.resumes
                        .push((code.next, self.resume(&code, self.frames[0].locals)));
                }
            }
            for to in ways {
                // The interpreter comes back here, also after text that has an effect.
                if !plain || frame == 0 && prints(code.op) {
                    self.joins.insert(to);
                }
                if !search.seen.insert(to) {
                    self.joins.insert(to);
                } else if wanted(to.0, to.1) && self.nodes.len() + search.queue.len() < most {
                    search.queue.push_back(to);
                }
            }
            if !plain {
                continue;
            }
            if let Some(header) = code.callee() {
                let size = (search.sizes.entry(header.entry)).or_insert_with(|| self.size(&header));
                let count = u32::from(self.ran.count(pc));
                if *size > 0 && count > 0 {
                    let gain = (count << 8) / *size as u32;
                    search.calls.push((gain, Reverse(at)));
                }
            }
            let node = Node {
                code,
                need: Need::default(),
                live: 0,
                held: 0,
            };
            self.nodes.insert(at, node);
        }
    }

    /// The instructions that a call of a routine would add, as far as they have run. 0 if there are none.
    fn size(&self, header: &Header) -> usize {
        let mut queue = vec![header.entry];
        let mut seen = HashSet::from([header.entry]);
        let mut count = 0;
        while let Some(pc) = queue.pop() {
            let Some(code) = self.ran.code(pc) else {
                continue;
            };
            if !self.plain(&code, header.locals) {
                continue;
            }
            count += 1;
            if count > LARGEST {
                break;
            }
            let ways = self.ways((0, pc), &code);
            let ways = ways
                .into_iter()
                .chain(code.callee().map(|_| (0, code.next)));
            queue.extend(ways.map(|(_, pc)| pc).filter(|&pc| seen.insert(pc)));
        }
        count
    }

    fn resume(&self, code: &Code, locals: u8) -> Resume {
        let reply = u32::from(Reply::from(code.store).pack());
        Resume {
            expected: u32::from(code.count - 1) | u32::from(locals + 1) << 8 | reply << 16,
            store: code.store,
        }
    }

    /// The ways on from an instruction, apart from those through another region or the interpreter. An
    /// address with two ways to it is there twice.
    fn ways(&self, at: At, code: &Code) -> Vec<At> {
        let (frame, _) = at;
        let own = |pc| (frame, pc);
        let Frame { parent, next, .. } = self.frames[frame];
        let back = parent.map(|parent| (parent, next));
        match code.op {
            Op::Jump => vec![own(jump(code))],
            Op::Ret | Op::Rtrue | Op::Rfalse | Op::RetPopped | Op::PrintRet => {
                back.into_iter().collect()
            }
            _ if branches(code.op) => {
                let taken = match code.target {
                    to if to >= RETURN.start => back,
                    to => Some(own(to)),
                };
                [own(code.next)].into_iter().chain(taken).collect()
            }
            _ if code.calls() => match (self.inside.get(&at), code.callee()) {
                (Some(&child), _) => vec![(child, self.frames[child].entry)],
                (_, Some(_)) => vec![],
                // After a call of routine 0.
                _ => vec![own(code.next)],
            },
            _ => vec![own(code.next)],
        }
    }

    /// Whether there is code for an instruction of the routine. Without, the interpreter always runs it.
    pub fn has(&self, pc: u32) -> bool {
        self.nodes.contains_key(&(0, pc))
    }

    /// Whether the code for an instruction can be made: all operands and places are legal.
    fn plain(&self, code: &Code, locals: u8) -> bool {
        let operands = (0..usize::from(code.count)).all(|n| match code.kinds >> (2 * n) & 3 {
            kind::LOCAL => code.operands[n] < locals.into(),
            kind::GLOBAL => i64::from(code.operands[n]) + 1 < self.limit,
            _ => true,
        });
        let writable = |variable| self.writable(variable, locals);
        let store = code.store.is_none_or(writable);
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
                constant && writable(code.operands[0] as u8)
            }
            Op::Pull => constant && code.store.is_none() && writable(code.operands[0] as u8),
            Op::ScanTable => true,
            _ if prints(code.op) => true,
            Op::SetTextStyle | Op::BufferMode => self.layout.version != 6,
            _ => code.calls() && (!constant || code.callee().is_some()),
        };
        operands && store && known
    }

    fn writable(&self, variable: u8, locals: u8) -> bool {
        match variable {
            0 => true,
            1..16 => variable <= locals,
            _ => {
                let at = i64::from(crate::program::global(&self.layout, variable));
                (HEADER..self.dynamic - 1).contains(&at)
            }
        }
    }

    /// Find the loops, and what each instruction needs until the next check, which is at the start of
    /// a round of a loop or at an entry.
    fn measure(&mut self) {
        let mut done = HashSet::new();
        let mut open = HashSet::new();
        let entries = self.entries().map(|(pc, _)| (0, pc)).collect::<Vec<_>>();
        for entry in entries {
            let mut stack = vec![(entry, false)];
            while let Some((at, all)) = stack.pop() {
                let Some(node) = self.nodes.get(&at) else {
                    continue;
                };
                let ways = self.ways(at, &node.code);
                if !all {
                    if done.contains(&at) {
                        continue;
                    }
                    if !open.insert(at) {
                        self.loops.insert(at);
                        continue;
                    }
                    stack.push((at, true));
                    stack.extend(ways.into_iter().map(|to| (to, false)));
                    continue;
                }
                open.remove(&at);
                done.insert(at);
                let mut need = Need::default();
                for to in ways.iter().filter(|to| !self.loops.contains(to)) {
                    let more = self.nodes.get(to).map_or(need, |node| node.need);
                    need.steps = need.steps.max(more.steps);
                    need.words = need.words.max(more.words);
                    need.calls = need.calls.max(more.calls);
                }
                need.steps += 1;
                need.words += i64::from(node.code.store == Some(0) || node.code.op == Op::Push);
                if let Some(&child) = self.inside.get(&at) {
                    need.words += i64::from(self.frames[child].locals);
                    need.calls += 1;
                }
                if let Some(node) = self.nodes.get_mut(&at) {
                    node.need = need;
                }
            }
        }
    }

    /// Find for all instructions which locals they and what comes after them read, and which are in
    /// registers on some way to them.
    fn trace_locals(&mut self) {
        // Within a frame a call goes on to what comes after it.
        let ways = |region: &Region, at: At, code: &Code| match region.inside.get(&at) {
            Some(_) => vec![(at.0, code.next)],
            None => {
                let mut ways = region.ways(at, code);
                ways.retain(|to| to.0 == at.0);
                ways
            }
        };
        let order: Vec<At> = self.nodes.keys().copied().collect();
        let mut again = true;
        while again {
            again = false;
            for &at in order.iter().rev() {
                let node = &self.nodes[&at];
                let (reads, writes) = locals(&node.code);
                let after = ways(self, at, &node.code).into_iter();
                let after = after.filter_map(|to| self.nodes.get(&to));
                let live = reads | after.fold(0, |all, to| all | to.live) & !writes;
                again |= live != node.live;
                if let Some(node) = self.nodes.get_mut(&at) {
                    node.live = live;
                }
            }
        }
        for frame in 1..self.frames.len() {
            let Frame { entry, locals, .. } = self.frames[frame];
            if let Some(node) = self.nodes.get_mut(&(frame, entry)) {
                node.held = ((1 << locals) - 1) as u16;
            }
        }
        again = true;
        while again {
            again = false;
            for &at in &order {
                let node = &self.nodes[&at];
                let (reads, writes) = locals(&node.code);
                let held = node.held | reads | writes;
                for to in ways(self, at, &node.code) {
                    if let Some(node) = self.nodes.get_mut(&to) {
                        again |= held & !node.held != 0;
                        node.held |= held;
                    }
                }
            }
        }
    }

    /// The locals that a join gets in registers: those that it needs and that some way to it has.
    fn carried(&self, at: At) -> impl Iterator<Item = usize> + use<> {
        let node = &self.nodes[&at];
        let carried = node.live & node.held;
        (0..15).filter(move |n| carried >> n & 1 != 0)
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
        for _ in 0..4 {
            b.append_block_param(leave, types::I64);
        }
        b.set_cold_block(leave);
        let mut places = vec![None; self.frames.len()];
        places[0] = Some(Place {
            frame,
            call,
            caller: State::new(top, steps),
        });
        let mut build = Build {
            region: self,
            b,
            regions,
            native: target.default_call_conv,
            core,
            frame,
            call,
            locals: self.frames[0].locals,
            here: 0,
            places,
            leave,
            joins: HashMap::new(),
            open: Vec::new(),
            work: Vec::new(),
            exits: Vec::new(),
            before: ((0, 0), State::new(top, steps)),
            exit: None,
            claim,
        };
        build.all(entry, State::new(top, steps));
        build.b.seal_all_blocks();
        build.b.finalize(target);
    }
}

/// The locals that an instruction reads and those that it writes, a bit each.
fn locals(code: &Code) -> (u16, u16) {
    let bit = |variable: u16| match variable {
        1..16 => 1 << (variable - 1),
        _ => 0,
    };
    let operands = (0..usize::from(code.count))
        .filter(|n| code.kinds >> (2 * n) & 3 == kind::LOCAL)
        .fold(0, |all, n| all | bit(code.operands[n] + 1));
    let named = bit(code.operands[0]);
    let (reads, writes) = match code.op {
        Op::Inc | Op::Dec | Op::IncChk | Op::DecChk => (named, named),
        Op::Load => (named, 0),
        Op::Store | Op::Pull => (0, named),
        _ => (0, 0),
    };
    let stored = code.store.map_or(0, |variable| bit(variable.into()));
    (operands | reads, writes | stored)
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

/// Whether an instruction only prints, and at most returns then.
fn prints(op: Op) -> bool {
    matches!(
        op,
        Op::Print
            | Op::PrintRet
            | Op::PrintAddr
            | Op::PrintPaddr
            | Op::PrintObj
            | Op::PrintChar
            | Op::PrintNum
            | Op::NewLine
    )
}

/// What a return needs, found before the instruction changes anything.
#[derive(Clone, Copy)]
enum Leaving {
    /// The caller is in the region.
    Inside,
    Entry(Value),
}

/// Where the locals of a frame and its `Call` are, and the state that its caller goes on with.
#[derive(Clone)]
struct Place {
    frame: Value,
    call: Value,
    caller: State,
}

struct Build<'a, 'b> {
    region: &'a Region<'a>,
    b: FunctionBuilder<'b>,
    regions: SigRef,
    /// The calling convention of the interpreter.
    native: isa::CallConv,
    core: Value,
    /// The frame that is being translated: the places of its locals and its call, the number of its
    /// locals, and which it is.
    frame: Value,
    call: Value,
    locals: u8,
    here: usize,
    /// Those of all frames whose call has been translated.
    places: Vec<Option<Place>>,
    /// Takes the top, the steps, the place of the call and the address, and goes to the interpreter.
    leave: Block,
    joins: HashMap<At, Block>,
    /// The joins that some code goes to and that have none yet.
    open: Vec<At>,
    work: Vec<(Block, At, State)>,
    exits: Vec<(Block, At, State)>,
    /// The instruction that is being translated.
    before: (At, State),
    /// Its exit.
    exit: Option<Block>,
    claim: &'a dyn Fn(u32, u8) -> bool,
}

/// Places that are always there. They need not be aligned.
const TRUSTED: MemFlagsData = MemFlagsData::new().with_notrap();

/// The most that a value of the story can be.
const MOST: i64 = 0xffff;

impl Build<'_, '_> {
    fn all(&mut self, entry: Value, state: State) {
        let entries: Vec<_> = self.region.entries().collect();
        let blocks: Vec<_> = entries.iter().map(|_| self.b.create_block()).collect();
        let number = self.b.ins().ushr_imm_s(entry, 16);
        let number = self.b.ins().ireduce(types::I32, number);
        // Most come to the start of the routine, which is the first of them.
        let others = self.b.create_block();
        self.b.ins().brif(number, others, &[], blocks[0], &[]);
        self.b.switch_to_block(others);
        let calls: Vec<_> = blocks
            .iter()
            .map(|&block| self.b.func.dfg.block_call(block, &[]))
            .collect();
        let table = JumpTableData::new(calls[0], &calls);
        let table = self.b.create_jump_table(table);
        self.b.ins().br_table(number, table);
        for (block, (pc, resume)) in blocks.into_iter().zip(entries) {
            self.b.switch_to_block(block);
            self.turn(0);
            let mut state = state.clone();
            if let Some(Resume {
                store: Some(variable),
                ..
            }) = resume
            {
                let value = self.cut(entry);
                self.store(&mut state, variable, value);
            }
            let at = (0, pc);
            if !self.region.loops.contains(&at) {
                self.check(at, &state);
            }
            self.reach(at, state);
            self.finish();
        }
        while let Some(at) = self.open.pop() {
            let block = self.joins[&at];
            self.b.switch_to_block(block);
            self.turn(at.0);
            let mut values = self.b.block_params(block).to_vec().into_iter();
            let (Some(top), Some(steps)) = (values.next(), values.next()) else {
                unreachable!()
            };
            let mut state = State::new(top, steps);
            for (number, value) in self.region.carried(at).zip(values) {
                state.locals[number] = Some(value);
            }
            if self.region.loops.contains(&at) {
                self.check(at, &state);
            }
            self.straight(at.1, state);
            self.finish();
        }
        for (block, (frame, pc), mut state) in take(&mut self.exits) {
            self.b.switch_to_block(block);
            self.turn(frame);
            self.flush(&mut state);
            let steps = self.steps(&state);
            let pc = self.b.ins().iconst(types::I64, i64::from(pc));
            let arguments = [state.top, steps, self.call, pc].map(BlockArg::Value);
            self.b.ins().jump(self.leave, &arguments);
        }
        self.b.switch_to_block(self.leave);
        let places = [
            offset_of!(Core, top),
            offset_of!(Core, steps),
            offset_of!(Core, call),
            offset_of!(Core, pc),
        ];
        let values = self.b.block_params(self.leave).to_vec();
        for (value, place) in values.into_iter().zip(places) {
            self.b.ins().store(TRUSTED, value, self.core, place as i32);
        }
        self.b.ins().return_(&[]);
    }

    /// Go on in another frame.
    fn turn(&mut self, frame: usize) {
        if let Some(place) = &self.places[frame] {
            (self.frame, self.call) = (place.frame, place.call);
        }
        self.locals = self.region.frames[frame].locals;
        self.here = frame;
    }

    /// Translate all that the code so far goes to on its own.
    fn finish(&mut self) {
        while let Some((block, at, state)) = self.work.pop() {
            self.b.switch_to_block(block);
            self.turn(at.0);
            self.straight(at.1, state);
        }
    }

    /// Check that there is enough of all that the instructions from one to the next check need.
    fn check(&mut self, at: At, state: &State) {
        let Some(Node { need, .. }) = self.region.nodes.get(&at) else {
            return;
        };
        self.before = (at, state.clone());
        self.exit = None;
        let short = (self.b.ins()).icmp_imm_s(IntCC::UnsignedLessThan, state.steps, need.steps);
        self.fail(short);
        if need.words + need.calls > 0 {
            // A call needs room for one word more, which its value can take.
            let more = need.words + state.values.len() as i64 + need.calls.min(1);
            let most = 2 * (i64::from(u16::MAX) - more);
            let full = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, state.top, most);
            self.fail(full);
        }
        if need.calls > 0 {
            let last = RECORD * (WINDOW as i64 - 1 - need.calls);
            let many = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, self.call, last);
            self.fail(many);
        }
    }

    fn straight(&mut self, mut pc: u32, mut state: State) {
        loop {
            let at = (self.here, pc);
            let Some(&Node { code, .. }) = self.region.nodes.get(&at) else {
                return self.link(pc, state);
            };
            if state.values.is_empty() {
                state.waits = state.done;
            } else if state.done - state.waits >= WAIT {
                self.flush(&mut state);
            }
            self.before = (at, state.clone());
            self.exit = None;
            if !self.instruction(&code, &mut state) {
                return;
            }
            pc = if code.op == Op::Jump {
                jump(&code)
            } else {
                code.next
            };
            if self.region.joins.contains(&(self.here, pc)) {
                return self.join((self.here, pc), &mut state);
            }
        }
    }

    /// Go on at an instruction, in the block that is being filled or in that of a join.
    fn reach(&mut self, at: At, mut state: State) {
        if self.region.joins.contains(&at) {
            return self.join(at, &mut state);
        }
        let block = self.b.create_block();
        self.b.ins().jump(block, &[]);
        self.work.push((block, at, state));
    }

    /// Go to a join. What it has in registers is loaded here if it is in none.
    fn join(&mut self, at: At, state: &mut State) {
        self.flush(state);
        let steps = self.steps(state);
        let mut arguments = vec![state.top, steps];
        for number in self.region.carried(at) {
            arguments.push(self.local(state, number));
        }
        let block = match self.joins.get(&at) {
            Some(&block) => block,
            None => {
                let block = self.b.create_block();
                for _ in &arguments {
                    self.b.append_block_param(block, types::I64);
                }
                self.joins.insert(at, block);
                self.open.push(at);
                block
            }
        };
        let arguments: Vec<_> = arguments.into_iter().map(BlockArg::Value).collect();
        self.b.ins().jump(block, &arguments);
    }

    fn number(&mut self, value: i64) -> Value {
        self.b.ins().iconst(types::I64, value)
    }

    fn truth(&mut self, value: bool) -> Value {
        self.b.ins().iconst(types::I8, i64::from(value))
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
        state.waits = state.done;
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
        self.before = ((self.here, pc), state.clone());
        self.exit = None;
        if pc > self.region.layout.length || !(self.claim)(pc, self.locals) {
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
            .iadd_imm_s(self.frame, 2 * i64::from(self.locals));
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
                state.globals.retain(|(at, _)| *at != address);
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

    /// The most that a value of the story is, as far as it is known.
    fn most(&self, state: &State, value: Value) -> i64 {
        let known = state.bounds.iter().rev().find(|(of, _)| *of == value);
        let known = known.map(|&(_, most)| most);
        known.or_else(|| self.constant(value)).unwrap_or(MOST)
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
        self.word_at(place)
    }

    /// The word at a place in the core.
    fn word_at(&mut self, place: Value) -> Value {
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

    /// The address of a byte or a word in the entry of an object, after a check that all of it is in
    /// the window. That of object 0 is before the first entry.
    fn object(&mut self, state: &mut State, object: Value, place: i64) -> Value {
        let shape = Shape::of(self.region.layout.version);
        let (defaults, size) = (i64::from(shape.defaults), i64::from(shape.entry));
        let first = i64::from(self.region.layout.objects) + defaults - size;
        let last = ((self.region.limit - first) / size - 1).max(-1);
        if self.most(state, object) > last {
            let beyond =
                (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, object, last + 1);
            self.fail(beyond);
            state.bounds.push((object, last));
        }
        let entry = self.b.ins().imul_imm_s(object, size);
        let entry = self.b.ins().iadd(self.core, entry);
        self.b.ins().iadd_imm_s(entry, first + place)
    }

    /// 0 for object 0, or else the value.
    fn unless_none(&mut self, object: Value, value: Value) -> Value {
        let none = self.b.ins().icmp_imm_s(IntCC::Equal, object, 0);
        self.b.ins().select(none, object, value)
    }

    /// The parent, the sibling or the child, by number.
    fn relative(&mut self, state: &mut State, object: Value, which: i64) -> Value {
        let value = match self.region.layout.version {
            ..=3 => {
                let place = self.object(state, object, 4 + which);
                let value = self.b.ins().uload8(types::I64, TRUSTED, place, 0);
                state.bounds.push((value, 0xff));
                value
            }
            _ => {
                let place = self.object(state, object, 6 + 2 * which);
                self.word_at(place)
            }
        };
        let value = self.unless_none(object, value);
        if self.region.layout.version <= 3 {
            state.bounds.push((value, 0xff));
        }
        value
    }

    /// The place of the byte with an attribute and its bit. An attribute out of range is left to the
    /// interpreter.
    fn attribute(&mut self, state: &mut State, object: Value, number: Value) -> (Value, Value) {
        let count = if self.region.layout.version <= 3 {
            32
        } else {
            48
        };
        if self.most(state, number) >= count {
            let over = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, number, count);
            self.fail(over);
        }
        let place = self.object(state, object, 0);
        let byte = self.b.ins().ushr_imm_s(number, 3);
        let place = self.b.ins().iadd(place, byte);
        let bit = self.b.ins().band_imm_s(number, 7);
        let first = self.number(0x80);
        (place, self.b.ins().ushr(first, bit))
    }

    fn property(&mut self, state: &mut State, object: Value, number: Value, value: bool) -> Value {
        let none = self.b.ins().icmp_imm_s(IntCC::Equal, object, 0);
        self.fail(none);
        let version = self.region.layout.version;
        let place = self.object(state, object, if version <= 3 { 7 } else { 12 });
        let table = self.word_at(place);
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
        if self.region.frames[self.here].parent.is_some() {
            return Leaving::Inside;
        }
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
        Leaving::Entry(entry)
    }

    fn give_back(&mut self, mut state: State, leaving: Leaving, value: Value) {
        state.done += 1;
        let entry = match (leaving, &self.places[self.here]) {
            (Leaving::Entry(entry), _) => entry,
            (Leaving::Inside, Some(place)) => {
                let here = self.here;
                let Frame {
                    parent,
                    next,
                    store,
                    ..
                } = self.region.frames[here];
                let mut after = State {
                    top: place.frame,
                    sunk: 0,
                    values: Vec::new(),
                    locals: place.caller.locals,
                    ..state
                };
                let parent = parent.unwrap_or(0);
                self.turn(parent);
                if let Some(variable) = store {
                    self.store(&mut after, variable, value);
                }
                self.reach((parent, next), after);
                return self.turn(here);
            }
            (Leaving::Inside, None) => unreachable!(),
        };
        let steps = self.steps(&state);
        let call = self.b.ins().iadd_imm_s(self.call, -RECORD);
        let record = self.b.ins().iadd(self.core, call);
        let place = CALLS + offset_of!(Call, locals) as i32;
        let locals = self.b.ins().uload16(types::I64, TRUSTED, record, place);
        let frame = self.b.ins().ishl_imm_s(locals, 1);
        self.go(entry, [frame, self.frame, steps, call], Some(value));
    }

    fn branch(&mut self, state: &State, code: &Code, on: Value, leaving: Option<Leaving>) {
        if let Some(on) = self.constant(on) {
            return self.follow(code, (on != 0) == code.when, state, leaving);
        }
        let (taken, other) = (self.b.create_block(), self.b.create_block());
        let (yes, no) = match code.when {
            true => (taken, other),
            false => (other, taken),
        };
        self.b.ins().brif(on, yes, &[], no, &[]);
        for (block, taken) in [(taken, true), (other, false)] {
            self.b.switch_to_block(block);
            self.follow(code, taken, state, leaving);
        }
    }

    /// Go on after a branch that is taken or not.
    fn follow(&mut self, code: &Code, taken: bool, state: &State, leaving: Option<Leaving>) {
        match code.target {
            _ if !taken => self.next(code.next, state.clone()),
            to if to >= RETURN.start => {
                let leaving = leaving.unwrap_or_else(|| {
                    self.exit = None;
                    self.leaving()
                });
                let value = self.number((to - RETURN.start).into());
                self.give_back(state.clone(), leaving, value);
            }
            to => self.next(to, state.clone()),
        }
    }

    /// Go on after an instruction.
    fn next(&mut self, pc: u32, mut state: State) {
        state.done += 1;
        self.reach((self.here, pc), state);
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
                let on = match self.constant(value) {
                    Some(value) => self.truth(value == 0),
                    None => self.b.ins().icmp_imm_s(IntCC::Equal, value, 0),
                };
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
                let parent = self.relative(state, a, 0);
                let on = self.b.ins().icmp(IntCC::Equal, parent, b);
                self.branch(state, code, on, None);
                return false;
            }
            Op::TestAttr => {
                let (object, number) = (operand!(0), operand!(1));
                let (place, bit) = self.attribute(state, object, number);
                let byte = self.b.ins().uload8(types::I64, TRUSTED, place, 0);
                let on = self.b.ins().band(byte, bit);
                let on = self.unless_none(object, on);
                self.branch(state, code, on, None);
                return false;
            }
            Op::CheckArgCount => {
                let number = operand!(0);
                let on = if self.here > 0 {
                    let count = self.region.frames[self.here].arguments.into();
                    match self.constant(number) {
                        Some(number) => self.truth(number <= count),
                        None => {
                            self.b
                                .ins()
                                .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, number, count)
                        }
                    }
                } else {
                    let record = self.b.ins().iadd(self.core, self.call);
                    let place = CALLS + offset_of!(Call, arguments) as i32;
                    let count = self.b.ins().uload8(types::I64, TRUSTED, record, place);
                    (self.b.ins()).icmp(IntCC::UnsignedLessThanOrEqual, number, count)
                };
                self.branch(state, code, on, None);
                return false;
            }
            Op::GetSibling | Op::GetChild | Op::ScanTable => {
                let first = operand!(0);
                let found = match code.op {
                    Op::GetSibling => self.relative(state, first, 1),
                    Op::GetChild => self.relative(state, first, 2),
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
                self.give_back(state.clone(), leaving, value);
                return false;
            }
            Op::Jump => {
                state.done += 1;
                return true;
            }
            _ if prints(code.op) => {
                self.print(state, code);
                if code.op == Op::PrintRet {
                    let leaving = self.leaving();
                    let value = self.number(1);
                    self.give_back(state.clone(), leaving, value);
                    return false;
                }
                state.done += 1;
                return true;
            }
            // They only change how text looks.
            Op::SetTextStyle | Op::BufferMode => {
                for n in 0..usize::from(code.count) {
                    self.operand(state, code, n);
                }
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
                let value = self.near_byte(at);
                state.bounds.push((value, 0xff));
                value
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
                let (place, bit) = self.attribute(state, object, number);
                let old = self.b.ins().uload8(types::I64, TRUSTED, place, 0);
                let new = match code.op {
                    Op::SetAttr => self.b.ins().bor(old, bit),
                    _ => self.b.ins().band_not(old, bit),
                };
                let at = self.b.ins().isub(place, self.core);
                self.write(state, at, 1, new);
                state.done += 1;
                return true;
            }
            Op::GetParent => {
                let object = operand!(0);
                self.relative(state, object, 0)
            }
            Op::GetPropAddr | Op::GetProp => {
                let (object, number) = (operand!(0), operand!(1));
                self.property(state, object, number, code.op == Op::GetProp)
            }
            Op::GetPropLen => {
                let data = operand!(0);
                let before = self.b.ins().iadd_imm_s(data, -1);
                let before = self.cut(before);
                let byte = self.near_byte(before);
                let size = match self.region.layout.version {
                    ..=3 => self.b.ins().ushr_imm_s(byte, 5),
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

    /// Take the operands of an instruction that prints, if nothing comes of the text and it breaks no
    /// rule.
    fn print(&mut self, state: &mut State, code: &Code) {
        let mut values = [None; 8];
        for (n, value) in values.iter_mut().enumerate().take(code.count.into()) {
            *value = Some(self.operand(state, code, n));
        }
        if !state.silent {
            let heard = offset_of!(Core, heard) as i32;
            let heard = (self.b.ins()).load(types::I64, TRUSTED, self.core, heard);
            self.fail(heard);
            state.silent = true;
        }
        let value = values[0].unwrap_or(self.core);
        match code.op {
            // The table of a story for characters beyond ASCII can be broken.
            Op::PrintChar if self.constant(value).is_none_or(|c| c > 126) => {
                let ascii = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThan, value, 126);
                self.fail(ascii);
            }
            // For object 0 this reads what is before the first, and nothing comes of it.
            Op::PrintObj => {
                let place = if self.region.layout.version <= 3 {
                    7
                } else {
                    12
                };
                let place = self.object(state, value, place);
                let table = self.word_at(place);
                self.near_byte(table);
            }
            _ => {}
        }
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
        let child = self.region.inside.get(&self.before.0).copied();
        let (target, locals, routine) = match header {
            Some(header) if child.is_some() => {
                let routine = self.region.layout.routine(code.operands[0]);
                let locals = self.number(header.locals.into());
                (None, locals, self.number(routine.into()))
            }
            Some(header) => {
                if !(self.claim)(header.entry, header.locals) {
                    let exit = self.exit();
                    self.b.ins().jump(exit, &[]);
                    return;
                }
                let routine = self.region.layout.routine(code.operands[0]);
                let target = self.entry(header.entry);
                let locals = self.number(header.locals.into());
                (Some(target), locals, self.number(routine.into()))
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
                    Some(target),
                    locals,
                    self.b.ins().iadd_imm_s(routine, i64::from(first)),
                )
            }
        };
        let more = 2 * (state.values.len() as i64 - state.sunk);
        let base = self.b.ins().iadd_imm_s(state.top, more);
        let size = self.b.ins().ishl_imm_s(locals, 1);
        let base = self.b.ins().iadd(base, size);
        // The last check has made sure of the room for a call in the region.
        if target.is_some() {
            let last = RECORD * (WINDOW as i64 - 1);
            let many =
                (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, self.call, last);
            self.fail(many);
            let most = 2 * i64::from(u16::MAX);
            let full = (self.b.ins()).icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, base, most);
            self.fail(full);
        }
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
        let initial = |n| match header {
            Some(h) if n < most && !h.zero => self.region.initial(h.entry, h.locals, n),
            _ => 0,
        };
        while at < most {
            let four = (at..at + 4)
                .rev()
                .fold(0, |all, n| all << 16 | u64::from(initial(n)));
            let four = self.number(four as i64);
            let offset = STACK + 2 * at as i32;
            self.b.ins().store(TRUSTED, four, place, offset);
            at += 4;
        }
        let resume = self.region.resume(code, self.locals);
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
        if let (Some(child), Some(header)) = (child, header) {
            let mut inner = State {
                top: base,
                locals: [None; 15],
                ..state.clone()
            };
            for (n, local) in inner.locals[..most].iter_mut().enumerate() {
                *local = Some(match n < given {
                    true => values[1 + n],
                    false => self.b.ins().iconst(types::I64, i64::from(initial(n))),
                });
            }
            self.places[child] = Some(Place {
                frame: state.top,
                call,
                caller: state.clone(),
            });
            return self.reach((child, header.entry), inner);
        }
        let Some(target) = target else { unreachable!() };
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
