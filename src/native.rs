//! Machine code for hot parts of a story, and the state that it shares with machines.
//!
//! All `unsafe` code of the crate is here. It relies on what `translate` makes:
//!
//! * Code reads and writes only a `Core`, below `WINDOW` bytes of memory and `STACK` words after
//!   checks, and the tables of its `Native`, which live as long as the code. What else it writes is
//!   its frame, of which it touches each page in order, so that a stack that ends stops the process.
//! * It is entered with a call that has as many locals as its addresses are claimed for. A call that it
//!   makes has those of the routine header, and a return goes on only where `Return::expected` has
//!   those of the caller.
//! * The place of the locals and the top have 16 bits. The check of room covers what is pushed, and a
//!   call writes fewer than `2 * LOCALS` words from the top.
//! * It pops a call only if its last word is that of a call that compiled code has made or could
//!   have made. The outermost call has no such word.
//!
//! The fields that this depends on are private, so that no other code can break it.
//!
//! A thread of its own makes the code. It shares only atomic values with the threads that run
//! stories, so that none of them waits for it, also in a process that was forked while it worked and
//! does not have it. A request for code is a bit for its address, and the count of the address goes on
//! until the code is there.
mod translate;

use crate::{
    Story,
    program::{Header, Known, Lazy, WINDOW},
    snapshot::PAGE,
};
use cranelift::{
    codegen::Context,
    jit::{ArenaMemoryProvider, JITBuilder, JITModule},
    module::{Linkage, Module, default_libcall_names},
    prelude::*,
};
use std::{
    collections::HashSet,
    mem::{MaybeUninit, offset_of},
    ops::Deref,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, OnceLock,
        atomic::{
            AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering::*, fence,
        },
    },
    thread::{self, Thread},
};
use translate::{ADDRESS, RECORD, Ran, Region, Tables, signature};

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
#[derive(serde::Serialize, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// Whether printed text has an effect, which only the interpreter changes.
    pub heard: u64,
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
            (&raw mut (*place).heard).write(0);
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
                    _ => word((defaults + 2 * number).wrapping_sub(2)),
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
    /// Has the form of `Places::entries`
    entry: AtomicU64,
    /// `Resume::expected`, or 0 if there is no code.
    expected: AtomicU32,
}

const _: () = assert!(size_of::<Return>() == 16 && offset_of!(Return, expected) == 8);

/// Runs a region: the core, the entry, and the middle parameters of `signature` from the place of the
/// locals to that of the call.
type Enter = extern "C" fn(&mut Core, u64, u64, u64, u64, u64);

/// The times that the interpreter comes to an instruction before it is hot, unless the program says
/// otherwise: the time that it takes to translate an instruction, by the time that machine code then
/// saves each time that it runs. So no more is spent on code than the interpreter has spent on it,
/// whatever comes after. Both times are those of the processor, and their ratio is of this order.
pub(crate) const HOT: u16 = 10_000;

/// The samples until an instruction is hot, which are enough to tell it from others.
const SAMPLES: u16 = 32;

/// The memory for machine code. When it is used up, no more is made.
const ROOM: usize = 128 << 20;

/// Where the code is. The thread makes these large tables, so that opening a program does not wait
/// for their memory and a program without hot code has none.
struct Places {
    /// The address of an `Enter`.
    enter: u64,
    /// The address of a region and the number of the entry above `ADDRESS` bits, or 0, by address in
    /// the story up to and including its length.
    entries: Box<[AtomicU64]>,
    returns: Box<[Return]>,
}

/// The machine code of a program, which is over when this is dropped.
pub(crate) struct Native(Arc<Shared>);

/// What the threads that run a program share with the one that makes its code.
pub(crate) struct Shared {
    story: Arc<Story>,
    /// The instructions that have run.
    known: Arc<Lazy<Known>>,
    /// None until the thread is ready to make code.
    places: OnceLock<Places>,
    /// The number of locals plus 1 with which an address runs, or 0 if it is open. By address in the
    /// story up to and including its length.
    locals: Box<[AtomicU8]>,
    /// The times that the interpreter came to each address, as far as samples tell. They are not with
    /// the instructions, as a thread that writes would take those from the caches of all others.
    counts: Box<[AtomicU16]>,
    /// The addresses that wait for code, a bit each.
    asked: Box<[AtomicU64]>,
    /// The routine that an address was hot in.
    owners: Box<[AtomicU32]>,
    /// `pack` of the routines that calls by a variable have found, by packed address.
    routines: Box<[AtomicU32]>,
    /// The count from which an instruction is hot, and the visits that one stands for.
    hot: u16,
    stride: u16,
    /// The bytes of code.
    size: AtomicUsize,
    /// Whether the thread has been started, or tried to.
    started: AtomicBool,
    /// The thread, which sets it itself.
    thread: OnceLock<Thread>,
    /// Whether the thread makes nothing more.
    over: AtomicBool,
    /// Whether the program is gone.
    closed: AtomicBool,
}

struct Maker {
    module: JITModule,
    context: Context,
    builder: FunctionBuilderContext,
    count: usize,
    /// The addresses of the instructions that some region has.
    made: HashSet<u32>,
}

fn zeroed<T>(count: usize) -> Box<[T]> {
    // SAFETY: only used for atomic integers and structures of them, for which 0 is a value.
    unsafe { Box::new_zeroed_slice(count).assume_init() }
}

impl Deref for Native {
    type Target = Shared;
    #[inline(always)]
    fn deref(&self) -> &Shared {
        &self.0
    }
}

impl Native {
    pub fn new(story: &Arc<Story>, known: &Arc<Lazy<Known>>, hot: u16) -> Native {
        let count = story.layout().length as usize + 1;
        let hot = hot.max(1);
        Native(Arc::new(Shared {
            story: story.clone(),
            known: known.clone(),
            places: OnceLock::new(),
            locals: zeroed(count),
            counts: zeroed(count),
            asked: zeroed(count.div_ceil(64)),
            owners: zeroed(count),
            routines: zeroed(WINDOW),
            hot,
            // Odd, so that a loop does not keep in step with it.
            stride: (hot / SAMPLES) | 1,
            size: AtomicUsize::new(0),
            started: AtomicBool::new(false),
            thread: OnceLock::new(),
            over: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }))
    }

    /// Count the instruction at an address for all since the last sample. Threads that wrote counts
    /// for each instruction would wait for each other's caches. Returns how many to run until the
    /// next sample.
    #[cold]
    pub fn sample(&self, known: bool, core: &Core, pc: u32) -> u64 {
        if known && !self.has_entry(pc) {
            let old = self.ran().count(pc);
            let new = old.saturating_add(self.stride);
            if new != old {
                self.counts[pc as usize].store(new, Relaxed);
            }
            if old < self.hot && new >= self.hot {
                self.ask(core, pc);
            }
        }
        self.stride.into()
    }

    fn ask(&self, core: &Core, pc: u32) {
        let Some(call) = core.calls.last() else {
            return;
        };
        if !self.claim(pc, call.base.wrapping_sub(call.locals) as u8) {
            return;
        }
        self.owners[pc as usize].store(call.routine, Relaxed);
        self.asked[pc as usize / 64].fetch_or(1 << (pc % 64), Release);
        self.wake();
        if !self.started.load(Relaxed) && !self.started.swap(true, Relaxed) {
            let shared = self.0.clone();
            let thread = thread::Builder::new().name("translator".into());
            // Without a thread the program is interpreted.
            self.over
                .fetch_or(thread.spawn(move || shared.work()).is_err(), Relaxed);
        }
    }

    /// Wait until the thread has done all requests. For tests.
    pub fn settle(&self) {
        while self.started.load(Relaxed) && !self.over.load(Relaxed) && self.hottest().is_some() {
            self.wake();
            thread::yield_now();
        }
    }
}

/// Give this thread the priority that `nice` gives by default, about a tenth of a processor that a
/// player wants too. Then the players keep most of it, and code still gets made.
fn yield_to_players() {
    // SAFETY: this only changes the priority, which on Linux is that of the thread. If it fails,
    // the priority stays.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::nice(10);
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.closed.store(true, Release);
        self.wake();
    }
}

impl Shared {
    fn ran(&self) -> Ran<'_> {
        Ran {
            known: &self.known,
            counts: &self.counts,
        }
    }

    fn has_entry(&self, pc: u32) -> bool {
        let places = self.places.get();
        places.is_some_and(|places| places.entries[pc as usize].load(Relaxed) != 0)
    }

    /// Tell the thread about what was stored before. It sees that when it looks next, or it is not
    /// there yet and sees it when it starts.
    fn wake(&self) {
        fence(SeqCst);
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    /// The request for the address that the interpreter came to most often, for which it has done
    /// most and is likely to do most.
    fn hottest(&self) -> Option<u32> {
        let bits = (0..)
            .step_by(64)
            .zip(&self.asked)
            .flat_map(|(first, word)| {
                let word = word.load(Acquire);
                (0..64 * u32::from(word != 0))
                    .filter_map(move |n| (word >> n & 1 != 0).then_some(first + n))
            });
        bits.max_by_key(|&pc| self.ran().count(pc))
    }

    /// Make code for all requests until the program is gone.
    fn work(&self) {
        yield_to_players();
        let _ = self.thread.set(thread::current());
        fence(SeqCst);
        let mut maker = None;
        let run = AssertUnwindSafe(|| {
            maker = Maker::new();
            let maker = maker.as_mut()?;
            let enter = maker.enter()?;
            let count = self.locals.len();
            let places = self.places.get_or_init(|| Places {
                enter,
                entries: zeroed(count),
                returns: zeroed(count),
            });
            while !self.closed.load(Acquire) {
                match self.hottest() {
                    Some(pc) => {
                        self.make(maker, places, pc)?;
                        self.asked[pc as usize / 64].fetch_and(!(1 << (pc % 64)), Release);
                    }
                    None => thread::park(),
                }
            }
            Some(())
        });
        if !matches!(catch_unwind(run), Ok(Some(()))) {
            self.over.store(true, Relaxed);
        }
        while !self.closed.load(Acquire) {
            thread::park();
        }
        if let Some(maker) = maker {
            // SAFETY: the drop of `Native` has set `closed`, and code only runs in a call that
            // borrows it. This thread, which alone makes code, makes none now. The tables still
            // have addresses of code, but nothing reads them without `Native`.
            unsafe { maker.module.free_memory() };
        }
    }

    /// Run compiled code from an address, if there is any, for the last call. The top is that of the
    /// stack. False if there is none.
    #[inline(always)]
    pub fn run(&self, core: &mut Core, pc: u32, top: u16, steps: u64) -> bool {
        let Some(places) = self.places.get() else {
            return false;
        };
        let Some(entry) = places.entries.get(pc as usize).map(|e| e.load(Acquire)) else {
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
        // SAFETY: `Maker::enter` made a function with these parameters. It is not freed before
        // `Native` is dropped, which this borrows.
        let enter = unsafe { std::mem::transmute::<u64, Enter>(places.enter) };
        enter(core, entry, frame, top, steps, place);
        core.calls.count = core.call / RECORD as u64 + 1;
        true
    }

    pub fn size(&self) -> usize {
        self.size.load(Relaxed)
    }

    /// Let calls by a variable go to a routine.
    pub fn know(&self, routine: u16, header: Header) {
        let there = (header.entry as usize) < self.locals.len();
        let (place, packed) = (&self.routines[usize::from(routine)], header.pack());
        if there
            && header.zero
            && place.load(Relaxed) != packed
            && self.claim(header.entry, header.locals)
        {
            place.store(packed, Relaxed);
        }
    }

    /// Whether an address is only used with this number of locals.
    fn claim(&self, pc: u32, locals: u8) -> bool {
        self.locals.get(pc as usize).is_some_and(|place| {
            let old = place.compare_exchange(0, locals + 1, Relaxed, Relaxed);
            old.is_ok() || old == Err(locals + 1)
        })
    }

    /// Make the code for a request. None if no more can be made.
    fn make(&self, maker: &mut Maker, places: &Places, pc: u32) -> Option<()> {
        let locals = self.locals[pc as usize].load(Relaxed).wrapping_sub(1);
        if self.has_entry(pc) {
            return Some(());
        }
        // Code that has not run is not worth the time, and some of it is not code.
        let wanted = |pc: u32| {
            self.ran().code(pc).is_some() && !self.has_entry(pc) && self.claim(pc, locals)
        };
        let values = match self.story.layout().format().local_values {
            true => 2 * u32::from(locals),
            false => 0,
        };
        let starts = [self.owners[pc as usize].load(Relaxed) + 1 + values, pc];
        let region = Region::new(
            &self.story,
            self.ran(),
            self.tables(places),
            starts,
            locals,
            wanted,
            |pc| maker.made.contains(&pc),
        );
        if !region.has(pc) {
            return Some(());
        }
        let (code, size) = maker.region(&region, &|pc, locals| self.claim(pc, locals))?;
        maker.made.extend(region.addresses());
        for (number, (pc, resume)) in (0..1 << (64 - ADDRESS)).zip(region.entries()) {
            let entry = code | number << ADDRESS;
            match resume {
                None => {
                    places.entries[pc as usize].store(entry, Release);
                    let known = self.known.get(pc);
                    known.inspect(|known| known.ready.store(true, Relaxed));
                }
                Some(resume) => {
                    let place = &places.returns[pc as usize];
                    if place.expected.load(Relaxed) == 0 {
                        place.entry.store(entry, Release);
                        place.expected.store(resume.expected, Release);
                    }
                }
            }
        }
        self.size.fetch_add(size, Relaxed);
        Some(())
    }

    /// The addresses in this are good as long as `Native` is there, without which no code runs.
    fn tables(&self, places: &Places) -> Tables {
        let find = match self.story.layout().version {
            ..=3 => Find {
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
        Tables {
            entries: places.entries.as_ptr() as i64,
            returns: places.returns.as_ptr() as i64,
            routines: self.routines.as_ptr() as i64,
            find,
        }
    }
}

impl Maker {
    /// None if there is no translator for this platform. It is tested on this one alone.
    fn new() -> Option<Maker> {
        if cfg!(not(target_arch = "x86_64")) {
            return None;
        }
        let mut flags = settings::builder();
        let verify = cfg!(debug_assertions).to_string();
        for (name, value) in [
            ("use_colocated_libcalls", "false"),
            ("is_pic", "false"),
            ("opt_level", "speed"),
            ("enable_verifier", &verify),
            // A frame can be larger than the page that guards the stack of a thread.
            ("enable_probestack", "true"),
            ("probestack_strategy", "inline"),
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
        Some(Maker {
            context: module.make_context(),
            module,
            builder: FunctionBuilderContext::new(),
            count: 0,
            made: HashSet::new(),
        })
    }

    /// The address and the size of the function in `context`.
    fn finish(&mut self) -> Option<(u64, usize)> {
        let module = &mut self.module;
        let signature = &self.context.func.signature;
        let name = format!("{}", self.count);
        self.count += 1;
        let id = module
            .declare_function(&name, Linkage::Local, signature)
            .ok()?;
        module.define_function(id, &mut self.context).ok()?;
        let size = self.context.compiled_code()?.code_buffer().len();
        module.clear_context(&mut self.context);
        module.finalize_definitions().ok()?;
        Some((module.get_finalized_function(id) as u64, size))
    }

    /// The function that takes the native calling convention to that of regions.
    fn enter(&mut self) -> Option<u64> {
        let target = self.module.target_config();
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
        self.finish().map(|(address, _)| address)
    }

    fn region(&mut self, region: &Region, claim: &dyn Fn(u32, u8) -> bool) -> Option<(u64, usize)> {
        region.entries().next()?;
        let target = self.module.target_config();
        self.context.func.signature = signature();
        let b = FunctionBuilder::new(&mut self.context.func, &mut self.builder);
        region.build(b, target, claim);
        self.finish()
    }
}
