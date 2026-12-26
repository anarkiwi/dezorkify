//! What machine code and machines share. All `unsafe` code is here.
use crate::{
    Program,
    program::{Header, WINDOW},
    snapshot::PAGE,
    translate::{Entry, RECORD, Region, Resume, Tables, signature},
};
use cranelift::{
    codegen::Context,
    jit::{ArenaMemoryProvider, JITBuilder, JITModule},
    module::{Linkage, Module, default_libcall_names},
    prelude::*,
};
use std::{
    collections::HashMap,
    mem::offset_of,
    ops::Deref,
    sync::{
        Mutex,
        atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering::*},
    },
};

/// More than the locals of a routine.
pub(crate) const LOCALS: usize = 16;

/// The words of the stack. As many as 16 bits count can be used, and a call can write more
/// than the most locals beyond them.
const STACK: usize = WINDOW + 2 * LOCALS;

/// What becomes of the value of a routine.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Store(u8),
    Drop,
    /// It goes to what the interpreter was doing, the last of `State::interrupted`.
    Interrupt,
}

impl From<Option<u8>> for Reply {
    fn from(store: Option<u8>) -> Reply {
        store.map_or(Reply::Drop, Reply::Store)
    }
}

impl Reply {
    pub fn pack(self) -> u16 {
        match self {
            Reply::Store(variable) => variable.into(),
            Reply::Drop => 0x100,
            Reply::Interrupt => 0x200,
        }
    }

    pub fn unpack(from: u16) -> Reply {
        match from {
            0..0x100 => Reply::Store(from as u8),
            0x100 => Reply::Drop,
            _ => Reply::Interrupt,
        }
    }
}

/// A routine that runs. Its locals start at `locals` in the stack and its own values at `base`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub(crate) struct Call {
    pub routine: u32,
    pub resume: u32,
    pub locals: u16,
    pub base: u16,
    pub arguments: u8,
    /// The locals of the caller plus 1, and `FULL` if the caller cannot push the value.
    pub caller: u8,
    /// `Reply::pack`
    pub reply: u16,
}

/// See `Call::caller`.
pub(crate) const FULL: u8 = 0x80;

/// The routines that run, outermost first.
#[repr(C)]
pub(crate) struct Calls {
    count: u64,
    items: [Call; WINDOW],
}

/// The place of `Calls::items`.
pub(crate) const ITEMS: usize = offset_of!(Calls, items);

impl Calls {
    pub fn push(&mut self, call: Call) {
        self.items[self.count as usize] = call;
        self.count += 1;
    }

    pub fn pop(&mut self) -> Option<Call> {
        let call = self.last().copied();
        self.truncate(self.len().saturating_sub(1));
        call
    }

    pub fn truncate(&mut self, count: usize) {
        self.count = self.count.min(count as u64);
    }

    pub fn replace(&mut self, calls: &[Call]) {
        self.items[..calls.len()].copy_from_slice(calls);
        self.count = calls.len() as u64;
    }
}

impl Deref for Calls {
    type Target = [Call];
    #[inline(always)]
    fn deref(&self) -> &[Call] {
        &self.items[..self.count as usize]
    }
}

/// The state that instructions change most.
#[repr(C)]
pub(crate) struct Core {
    /// The window and a byte that makes a word at any address fit.
    pub memory: [u8; WINDOW + 1],
    /// The pages that differ from `Machine::pages`.
    pub changed: [bool; WINDOW / PAGE],
    /// Locals and values of all routines that run.
    pub stack: [u16; STACK],
    pub calls: Calls,
    /// Where compiled code left: the top of the stack in bytes, the steps that were left, the
    /// place of the last call in bytes, and the address of the next instruction.
    pub top: u64,
    pub steps: u64,
    pub call: u64,
    pub pc: u64,
}

impl Core {
    pub fn new() -> Box<Core> {
        // SAFETY: 0 is a value of each field. The system gives the memory page by page as it is
        // touched.
        unsafe { Box::new_zeroed().assume_init() }
    }
}

/// What finds a property: the core, the table of the object, the number, the end of the story in
/// the window and the table of defaults. The result is negative if the interpreter has to do it.
pub(crate) type Finder = extern "C" fn(&Core, u64, u64, u64, u64) -> i64;

pub(crate) struct Find {
    pub address: Finder,
    pub value: Finder,
    pub scan: Finder,
}

extern "C" fn find<const SMALL: bool, const VALUE: bool>(
    core: &Core,
    table: u64,
    number: u64,
    limit: u64,
    defaults: u64,
) -> i64 {
    let found = || {
        let byte = |at: u64| match at < limit {
            true => core.memory.get(at as usize).map(|&b| u64::from(b)),
            false => None,
        };
        let word = |at: u64| Some(byte(at)? << 8 | byte(at + 1)?);
        let mut at = table + 1 + 2 * byte(table)?;
        loop {
            let first = byte(at)?;
            let (id, data, size) = match (SMALL, first & 0x80) {
                (true, _) => (first & 31, at + 1, (first >> 5) + 1),
                (_, 0) => (first & 63, at + 1, (first >> 6) + 1),
                _ => (first & 63, at + 2, (byte(at + 1)?.wrapping_sub(1) & 63) + 1),
            };
            // Numbers descend and 0 ends the list.
            if id <= number {
                let there = id == number && id != 0;
                return match (VALUE, there, size) {
                    (false, true, _) => Some(data).filter(|&at| at < WINDOW as u64),
                    (false, false, _) => Some(0),
                    (_, true, 1) => byte(data),
                    (_, true, _) => word(data),
                    _ => word(defaults + 2 * number - 2),
                };
            }
            at = data + size;
        }
    };
    found().map_or(-1, |value| value as i64)
}

/// The `Finder` for `scan_table`: the core, the value, the address of the table, the count, and the
/// form in the low byte with the end of the story in the window above it.
extern "C" fn scan(core: &Core, value: u64, table: u64, count: u64, limits: u64) -> i64 {
    let (form, limit) = (limits & 0xff, (limits >> 8) as usize);
    let memory = &core.memory[..limit];
    let mut at = table as u16;
    for _ in 0..count {
        let place = usize::from(at);
        let found = match form & 0x80 {
            0 => memory.get(place).map(|&b| u64::from(b)),
            _ => (memory.get(place..place + 2)).map(|w| u64::from(w[0]) << 8 | u64::from(w[1])),
        };
        match found {
            None => return -1,
            Some(found) if found == value => return at.into(),
            _ => at = at.wrapping_add(form as u16 & 0x7f),
        }
    }
    0
}

/// The code that a return goes on with. Machine code reads `expected` first.
#[repr(C)]
struct Return {
    code: AtomicU64,
    /// `Resume::expected`, or 0 if there is no code.
    expected: AtomicU32,
}

const _: () = assert!(size_of::<Return>() == 16 && offset_of!(Return, expected) == 8);

/// Runs a region: the core, the code, and the parameters of `signature` without the core.
type Enter = extern "C" fn(&mut Core, u64, u64, u64, u64, u64);

/// The times that the interpreter comes to an address before a region starts there.
const HOT: u16 = 200;

/// A count for an address where no region can start.
const NEVER: u16 = u16::MAX;

/// The memory for machine code. When it is used up, no more is made.
const ROOM: usize = 32 << 20;

/// The machine code of a program.
pub(crate) struct Native {
    /// By address in the story, up to and including its length.
    entries: Box<[AtomicU64]>,
    returns: Box<[Return]>,
    counts: Box<[AtomicU16]>,
    /// The number of locals plus 1 with which an address runs, or 0 if it is open.
    locals: Box<[AtomicU8]>,
    /// `pack` of the routines that calls by a variable have found, by packed address.
    routines: Box<[AtomicU32]>,
    enter: Enter,
    maker: Mutex<Maker>,
}

struct Maker {
    module: Option<JITModule>,
    context: Context,
    builder: FunctionBuilderContext,
    tables: Tables,
    resumes: HashMap<u32, Resume>,
    count: usize,
}

fn zeroed<T>(count: usize) -> Box<[T]> {
    // SAFETY: only used for atomic integers and structures of them, for which 0 is a value.
    unsafe { Box::new_zeroed_slice(count).assume_init() }
}

impl Native {
    /// None if there is no translator for this platform.
    pub fn new(program: &crate::Story) -> Option<Native> {
        if cfg!(target_endian = "big") || cfg!(not(target_pointer_width = "64")) {
            return None;
        }
        let mut flags = settings::builder();
        for (name, value) in [
            ("use_colocated_libcalls", "false"),
            ("is_pic", "false"),
            ("opt_level", "speed"),
            (
                "enable_verifier",
                if cfg!(debug_assertions) {
                    "true"
                } else {
                    "false"
                },
            ),
            ("enable_probestack", "false"),
            ("unwind_info", "false"),
            // Tail calls rely on them.
            ("preserve_frame_pointers", "true"),
        ] {
            flags.set(name, value).ok()?;
        }
        let isa = cranelift::native::builder().ok()?;
        let isa = isa.finish(settings::Flags::new(flags)).ok()?;
        let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
        let room = ArenaMemoryProvider::new_with_size(ROOM).ok()?;
        builder.memory_provider(Box::new(room));
        let module = JITModule::new(builder);
        let count = program.layout().length as usize + 1;
        let (entries, returns) = (zeroed::<AtomicU64>(count), zeroed::<Return>(count));
        let routines = zeroed::<AtomicU32>(WINDOW);
        let find = match program.layout().version {
            3 => Find {
                address: find::<true, false>,
                value: find::<true, true>,
                scan,
            },
            _ => Find {
                address: find::<false, false>,
                value: find::<false, true>,
                scan,
            },
        };
        let mut maker = Maker {
            context: module.make_context(),
            module: Some(module),
            builder: FunctionBuilderContext::new(),
            tables: Tables {
                entries: entries.as_ptr() as i64,
                returns: returns.as_ptr() as i64,
                routines: routines.as_ptr() as i64,
                find,
            },
            resumes: HashMap::new(),
            count: 0,
        };
        let enter = maker.enter()?;
        Some(Native {
            // SAFETY: `Maker::enter` makes a function with these parameters.
            enter: unsafe { std::mem::transmute::<u64, Enter>(enter) },
            entries,
            returns,
            routines,
            counts: zeroed(count),
            locals: zeroed(count),
            maker: Mutex::new(maker),
        })
    }

    /// The code for an address and a number of locals.
    #[inline(always)]
    pub fn entry(&self, pc: u32, locals: u16) -> Option<u64> {
        let pc = pc as usize;
        let code = self.entries.get(pc)?.load(Acquire);
        (code != 0 && u16::from(self.locals[pc].load(Relaxed)) == locals + 1).then_some(code)
    }

    /// Run a region and those that follow it. The top is that of the stack.
    #[inline(always)]
    pub fn run(&self, code: u64, core: &mut Core, top: u16, steps: u64) {
        let last = core.calls.len() - 1;
        let frame = 2 * u64::from(core.calls[last].locals);
        let call = last as u64 * RECORD as u64;
        (self.enter)(core, code, frame, 2 * u64::from(top), steps, call);
        core.calls.count = core.call / RECORD as u64 + 1;
    }

    /// Count that the interpreter comes to an address, and make a region when that is often.
    #[inline(always)]
    pub fn visit(&self, program: &Program, pc: u32, locals: u16) {
        let Some(place) = self.counts.get(pc as usize) else {
            return;
        };
        let count = place.load(Relaxed);
        if count < HOT {
            place.store(count + 1, Relaxed);
        } else if count == HOT {
            self.make(program, pc, locals as u8);
        }
    }

    /// Let calls by a variable go to a routine.
    pub fn know(&self, routine: u16, header: Header) {
        let there = (header.entry as usize) < self.entries.len();
        if there && header.zero && self.claim(header.entry, header.locals) {
            self.routines[usize::from(routine)].store(header.pack(), Relaxed);
        }
    }

    fn claim(&self, pc: u32, locals: u8) -> bool {
        let place = &self.locals[pc as usize];
        let old = place.compare_exchange(0, locals + 1, Relaxed, Relaxed);
        old.is_ok() || old == Err(locals + 1)
    }

    #[cold]
    fn make(&self, program: &Program, pc: u32, locals: u8) {
        // Another thread makes a region, and this one goes on without.
        let Ok(mut maker) = self.maker.try_lock() else {
            return;
        };
        self.counts[pc as usize].store(NEVER, Relaxed);
        if !self.claim(pc, locals) || self.entries[pc as usize].load(Relaxed) != 0 {
            return;
        }
        let Some((code, resumes)) = maker.region(self, program, Entry::Plain, pc, locals) else {
            return;
        };
        let mut found = Vec::new();
        for (next, resume) in resumes {
            if let std::collections::hash_map::Entry::Vacant(place) = maker.resumes.entry(next) {
                place.insert(resume);
                found.push((next, resume));
            }
        }
        self.entries[pc as usize].store(code, Release);
        while let Some((next, resume)) = found.pop() {
            let entry = Entry::Return(resume);
            let made = maker.region(self, program, entry, next, resume.locals);
            let Some((code, resumes)) = made else { break };
            let place = &self.returns[next as usize];
            place.code.store(code, Release);
            place.expected.store(resume.expected, Release);
            for (next, resume) in resumes {
                if let std::collections::hash_map::Entry::Vacant(place) = maker.resumes.entry(next)
                {
                    place.insert(resume);
                    found.push((next, resume));
                }
            }
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let maker = self.maker.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(module) = maker.module.take() {
            // SAFETY: `self` has the only addresses of the code, and nobody runs it now.
            unsafe { module.free_memory() };
        }
    }
}

impl Maker {
    fn finish(&mut self) -> Option<u64> {
        let module = self.module.as_mut()?;
        let signature = &self.context.func.signature;
        let name = format!("{}", self.count);
        self.count += 1;
        let id = module
            .declare_function(&name, Linkage::Local, signature)
            .ok()?;
        let made = module.define_function(id, &mut self.context);
        module.clear_context(&mut self.context);
        made.ok()?;
        module.finalize_definitions().ok()?;
        Some(module.get_finalized_function(id) as u64)
    }

    /// The function that takes the native calling convention to that of regions.
    fn enter(&mut self) -> Option<u64> {
        let target = self.module.as_ref()?.target_config();
        let mut own = Signature::new(target.default_call_conv);
        own.params = vec![AbiParam::new(types::I64); 6];
        self.context.func.signature = own;
        let mut b = FunctionBuilder::new(&mut self.context.func, &mut self.builder);
        let block = b.create_block();
        b.append_block_params_for_function_params(block);
        b.switch_to_block(block);
        let &[core, code, frame, top, steps, call] = b.block_params(block) else {
            return None;
        };
        let regions = b.import_signature(signature());
        let arguments = [core, frame, top, steps, call];
        b.ins().call_indirect(regions, code, &arguments);
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize(target);
        self.finish()
    }

    fn region(
        &mut self,
        native: &Native,
        program: &Program,
        entry: Entry,
        pc: u32,
        locals: u8,
    ) -> Option<(u64, Vec<(u32, Resume)>)> {
        let known = |pc: u32| native.entry(pc, locals.into()).is_some();
        let region = Region::new(program, &self.tables, pc, locals, known);
        if region.is_empty() && matches!(entry, Entry::Plain) {
            return None;
        }
        let target = self.module.as_ref()?.target_config();
        self.context.func.signature = signature();
        let b = FunctionBuilder::new(&mut self.context.func, &mut self.builder);
        let claim = |pc, locals| native.claim(pc, locals);
        let resumes = region.build(entry, pc, b, target, &claim);
        Some((self.finish()?, resumes))
    }
}
