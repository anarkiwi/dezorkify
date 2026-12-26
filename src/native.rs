//! Machine code for hot parts of a story, and the state that it shares with machines.
//!
//! All `unsafe` code of the crate is here. It relies on what `translate` makes:
//!
//! * Code reads and writes only a `Core`, below `WINDOW` bytes of memory and `STACK` words after
//!   checks, and the tables of its `Native`, which live as long as the code.
//! * It runs with a call that has as many locals as its addresses are claimed for. The place of the
//!   locals and the top have 16 bits, and what is written above the top is within `LOCALS` words.
//! * It pops a call only if its last word is that of a call that compiled code has made or could
//!   have made. The outermost call has no such word.
//!
//! The fields that this depends on are private, so that no other code can break it.
mod translate;

use crate::{
    Program,
    program::{Header, WINDOW},
    snapshot::PAGE,
};
use cranelift::{
    codegen::Context,
    jit::{ArenaMemoryProvider, JITBuilder, JITModule},
    module::{Linkage, Module, default_libcall_names},
    prelude::*,
};
use std::{
    mem::{MaybeUninit, offset_of},
    ops::Deref,
    sync::{
        Mutex,
        atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
    },
};
use translate::{ADDRESS, RECORD, Region, Tables, signature};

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
    /// The first `count` have a value.
    items: [MaybeUninit<Call>; WINDOW],
}

/// The place of `Calls::items`.
pub(crate) const ITEMS: usize = offset_of!(Calls, items);

impl Calls {
    pub fn push(&mut self, call: Call) {
        self.items[self.count as usize].write(call);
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
        self.items[..calls.len()].write_copy_of_slice(calls);
        self.count = calls.len() as u64;
    }
}

impl Deref for Calls {
    type Target = [Call];
    #[inline(always)]
    fn deref(&self) -> &[Call] {
        // SAFETY: only `push` and `replace` raise the count, after they write the items, and
        // compiled code, which writes a whole record before it goes on to one.
        unsafe { self.items[..self.count as usize].assume_init_ref() }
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
        let mut core = Box::<Core>::new_uninit();
        let place = core.as_mut_ptr();
        // SAFETY: 0 is a value of the bytes before the items and of the fields after them, and the
        // items need none. All writes are within the allocation.
        unsafe {
            place
                .cast::<u8>()
                .write_bytes(0, offset_of!(Core, calls) + ITEMS);
            (&raw mut (*place).top).write(0);
            (&raw mut (*place).steps).write(0);
            (&raw mut (*place).call).write(0);
            (&raw mut (*place).pc).write(0);
            core.assume_init()
        }
    }
}

/// What finds a property: the core, the table of the object, the number, the end of the story in
/// the window and the table of defaults. The result is negative if the interpreter has to do it.
pub(crate) type Finder = extern "C" fn(&Core, u64, u64, u64, u64) -> i64;

#[derive(Clone, Copy)]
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

/// Where a return goes on. Machine code reads `expected` first.
#[repr(C)]
struct Return {
    /// Has the form of `Native::entries`
    entry: AtomicU64,
    /// `Resume::expected`, or 0 if there is no code.
    expected: AtomicU32,
}

const _: () = assert!(size_of::<Return>() == 16 && offset_of!(Return, expected) == 8);

/// Runs a region: the core, the entry, and the middle parameters of `signature` from the place of the
/// locals to that of the call.
type Enter = extern "C" fn(&mut Core, u64, u64, u64, u64, u64);

/// The times that the interpreter comes to an address before a region starts there, unless the
/// program says otherwise. A region should have cost about as much time in the interpreter as it
/// takes to make.
pub(crate) const HOT: u16 = 1000;

/// A count for an address where no region can start.
const NEVER: u16 = u16::MAX;

/// The memory for machine code. When it is used up, no more is made.
const ROOM: usize = 128 << 20;

/// The machine code of a program.
pub(crate) struct Native {
    /// The address of a region and the number of the entry above `ADDRESS` bits, or 0, by address in
    /// the story up to and including its length.
    entries: Box<[AtomicU64]>,
    returns: Box<[Return]>,
    /// The times that the interpreter came to an address, up to `hot`, or `NEVER`.
    counts: Box<[AtomicU16]>,
    /// The number of locals plus 1 with which an address runs, or 0 if it is open.
    locals: Box<[AtomicU8]>,
    /// `pack` of the routines that calls by a variable have found, by packed address.
    routines: Box<[AtomicU32]>,
    enter: Enter,
    hot: u16,
    /// The bytes of code.
    size: AtomicUsize,
    maker: Mutex<Maker>,
}

struct Maker {
    module: Option<JITModule>,
    context: Context,
    builder: FunctionBuilderContext,
    tables: Tables,
    count: usize,
    /// Whether there is no room for more, or the translator has failed.
    full: bool,
    /// The bytes of code.
    size: usize,
}

fn zeroed<T>(count: usize) -> Box<[T]> {
    // SAFETY: only used for atomic integers and structures of them, for which 0 is a value.
    unsafe { Box::new_zeroed_slice(count).assume_init() }
}

impl Native {
    /// None if there is no translator for this platform.
    pub fn new(story: &crate::Story, hot: u16) -> Option<Native> {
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
        let count = story.layout().length as usize + 1;
        let (entries, returns) = (zeroed::<AtomicU64>(count), zeroed::<Return>(count));
        let routines = zeroed::<AtomicU32>(WINDOW);
        let find = match story.layout().version {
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
            count: 0,
            full: false,
            size: 0,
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
            hot: hot.min(NEVER - 1),
            size: AtomicUsize::new(0),
            maker: Mutex::new(maker),
        })
    }

    /// Run compiled code from an address, if there is any, for the last call. The top is that of the
    /// stack. False if there is none.
    #[inline(always)]
    pub fn run(&self, core: &mut Core, pc: u32, top: u16, steps: u64) -> bool {
        let Some(entry) = self.entries.get(pc as usize).map(|e| e.load(Acquire)) else {
            return false;
        };
        let [first, ..] = core.calls[..] else {
            return false;
        };
        let last = core.calls.len() - 1;
        let Call { locals, base, .. } = core.calls[last];
        let claim = u16::from(self.locals[pc as usize].load(Relaxed));
        // Code returns from each call but one that has no caller.
        if entry == 0 || claim != base.wrapping_sub(locals).wrapping_add(1) || first.caller != 0 {
            return false;
        }
        let place = last as u64 * RECORD as u64;
        let (frame, top) = (2 * u64::from(locals), 2 * u64::from(top));
        (self.enter)(core, entry, frame, top, steps, place);
        core.calls.count = core.call / RECORD as u64 + 1;
        true
    }

    /// Count that the interpreter comes to an address, and make a region when that is often.
    #[inline(always)]
    pub fn visit(&self, program: &Program, pc: u32, call: &Call) {
        let Some(place) = self.counts.get(pc as usize) else {
            return;
        };
        let count = place.load(Relaxed);
        if count < self.hot {
            place.store(count + 1, Relaxed);
        } else if count == self.hot {
            self.make(program, pc, call);
        }
    }

    pub fn size(&self) -> usize {
        self.size.load(Relaxed)
    }

    /// Let calls by a variable go to a routine.
    pub fn know(&self, routine: u16, header: Header) {
        let there = (header.entry as usize) < self.entries.len();
        if there && header.zero && self.claim(header.entry, header.locals) {
            self.routines[usize::from(routine)].store(header.pack(), Relaxed);
        }
    }

    /// Whether an address is only used with this number of locals.
    fn claim(&self, pc: u32, locals: u8) -> bool {
        self.locals.get(pc as usize).is_some_and(|place| {
            let old = place.compare_exchange(0, locals + 1, Relaxed, Relaxed);
            old.is_ok() || old == Err(locals + 1)
        })
    }

    #[cold]
    fn make(&self, program: &Program, pc: u32, call: &Call) {
        let locals = call.base.wrapping_sub(call.locals) as u8;
        // Another thread makes a region, and this one goes on without.
        let Ok(mut maker) = self.maker.try_lock() else {
            return;
        };
        self.counts[pc as usize].store(NEVER, Relaxed);
        if maker.full || !self.claim(pc, locals) || self.entries[pc as usize].load(Relaxed) != 0 {
            return;
        }
        // Code that has not run is not worth the time, and some of it is not code.
        let wanted = |pc: u32| {
            let place = pc as usize;
            let run = self.counts.get(place).is_some_and(|c| c.load(Relaxed) > 0);
            run && self.entries[place].load(Relaxed) == 0 && self.claim(pc, locals)
        };
        let values = match program.story().layout().version {
            ..5 => 2 * u32::from(locals),
            _ => 0,
        };
        let starts = [call.routine + 1 + values, pc];
        let region = Region::new(program, maker.tables, starts, locals, wanted);
        if !region.has(pc) {
            return;
        }
        let Some(code) = maker.region(&region, &|pc, locals| self.claim(pc, locals)) else {
            maker.full = true;
            return;
        };
        self.size.store(maker.size, Relaxed);
        for (number, (pc, resume)) in (0..1 << (64 - ADDRESS)).zip(region.entries()) {
            let entry = code | number << ADDRESS;
            match resume {
                None => self.entries[pc as usize].store(entry, Release),
                Some(resume) => {
                    let place = &self.returns[pc as usize];
                    if place.expected.load(Relaxed) == 0 {
                        place.entry.store(entry, Release);
                        place.expected.store(resume.expected, Release);
                    }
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
        let code = self.context.compiled_code();
        self.size += code.map_or(0, |code| code.code_buffer().len());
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
        let &[core, entry, frame, top, steps, call] = b.block_params(block) else {
            return None;
        };
        let regions = b.import_signature(signature());
        let code = b.ins().band_imm_s(entry, (1 << ADDRESS) - 1);
        let number = b.ins().ushr_imm_s(entry, i64::from(ADDRESS));
        let number = b.ins().ishl_imm_s(number, 16);
        let arguments = [core, frame, top, steps, call, number];
        b.ins().call_indirect(regions, code, &arguments);
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize(target);
        self.finish()
    }

    fn region(&mut self, region: &Region, claim: &dyn Fn(u32, u8) -> bool) -> Option<u64> {
        region.entries().next()?;
        let target = self.module.as_ref()?.target_config();
        self.context.func.signature = signature();
        let b = FunctionBuilder::new(&mut self.context.func, &mut self.builder);
        region.build(b, target, claim);
        self.finish()
    }
}
