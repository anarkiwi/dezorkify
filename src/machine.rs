//! The machine: its state, the loop and the instructions that run most.
use crate::{
    ErrorKind, Layout, Observer, Program,
    events::Event,
    handlers::{HANDLERS, Handlers},
    layout::Memory,
    native::{Call, Core, FULL, LOCALS, Reply},
    program::{Code, Header, Known, NONE, RETURN, Recent, SHAPES, WINDOW, global, kind},
    screen::{Cells, Screen},
    snapshot::{Levels, PAGE, Page, Pages},
};
use serde::Serialize;
use std::{borrow::Cow, mem::take, sync::Arc};
use thiserror::Error as ThisError;

#[derive(Clone, Debug)]
pub struct Config {
    /// The seed of random numbers. 0 is taken as 1.
    pub seed: u32,
    pub columns: u8,
    pub rows: u8,
    /// The interpreter number (S 11.1.3).
    pub interpreter: u8,
    pub interpreter_version: u8,
    /// False drops the text of the screen.
    pub text: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            seed: 1,
            columns: 80,
            rows: 24,
            interpreter: 6,
            interpreter_version: b'F',
            text: true,
        }
    }
}

/// What the player does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    /// A line that the return key ends.
    Line(String),
    /// A line that the key with a ZSCII code ends.
    Ended(String, u8),
    /// A key by its ZSCII code.
    Key(u8),
    /// The time of the timer is over.
    Timeout,
}

/// Why an input, a snapshot or a change of memory is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ThisError)]
pub enum InputError {
    #[error("the story does not wait for such an input")]
    Unexpected,
    #[error("the snapshot is of another story")]
    Story,
    /// See `room` of `Stop::Line`.
    #[error("the line has more letters than there is room for")]
    Long,
    #[error("the address is not in dynamic memory")]
    Address,
}

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The story waits for a line.
    Line {
        timer: Option<Timer>,
        /// The number of letters that can be added.
        room: u8,
        /// The number of letters that are in the text buffer and precede the new ones.
        typed: u8,
    },
    /// The story waits for a key.
    Key {
        timer: Option<Timer>,
    },
    /// The story ended itself.
    Quit,
    /// The budget is used up.
    Budget,
    /// The observer stopped the run.
    Observer,
    Fault(Fault),
}

/// A routine that wants to run each time that so many tenths of a second pass without input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    pub tenths: u16,
    /// The address of the routine header.
    pub routine: u32,
}

/// The rule that a story broke, and the instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, ThisError)]
#[error("address {pc:x}: {kind}")]
pub struct Fault {
    pub pc: u32,
    pub kind: FaultKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, ThisError)]
pub enum FaultKind {
    #[error("division by zero")]
    DivisionByZero,
    #[error("the stack of the routine is empty")]
    StackEmpty,
    #[error("the stack is full")]
    StackFull,
    #[error("the routine has no such local variable")]
    Local,
    #[error("a call to an address that holds no routine")]
    NoRoutine,
    #[error("a return from the main routine")]
    Return,
    #[error("no such stack frame")]
    Frame,
    #[error("a read outside the story")]
    Read,
    #[error("a write outside dynamic memory")]
    Write,
    #[error("the object has no such property")]
    Property,
    #[error("the objects form a loop")]
    Tree,
    #[error("too many tables of output stream 3")]
    Streams,
    #[error("{0}")]
    Text(ErrorKind),
    #[error("{0}")]
    Instruction(ErrorKind),
}

/// What a story printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The text of the lower window.
    pub text: String,
    /// The rows of the upper window without trailing spaces.
    pub upper: Vec<String>,
    /// The text of output stream 2.
    pub transcript: String,
    /// In version 6 the text of all windows with their numbers, in the order of printing.
    pub windows: Vec<(u8, String)>,
}

/// A routine that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The address of the routine header, 0 for the outermost before version 6.
    pub routine: u32,
    /// Where the caller goes on, 0 for the outermost.
    pub resume: u32,
    /// The variable of the caller that gets the result.
    pub store: Option<u8>,
    /// The number of arguments.
    pub arguments: u8,
    pub locals: Vec<u16>,
    pub stack: Vec<u16>,
}

/// The run of instructions ends. The status says why.
pub(crate) struct Halt;

pub(crate) type Step<T> = Result<T, Halt>;

/// Random numbers as Frotz makes them.
#[derive(serde::Serialize, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Random {
    seed: u32,
    state: u32,
    /// The length of a sequence that counts, and the next of it.
    sequence: Option<(u16, u16)>,
    /// What the next draws give instead, the last first.
    chosen: Vec<u16>,
}

impl Random {
    pub fn new(seed: u32) -> Random {
        let seed = seed.max(1);
        Random {
            seed,
            state: seed,
            sequence: None,
            chosen: Vec::new(),
        }
    }

    /// Start again from the seed.
    pub fn reset(&mut self) {
        (self.state, self.sequence) = (self.seed, None);
    }

    /// Seed by a number, of which a small one starts a sequence that counts to it.
    pub fn seed(&mut self, number: u16) {
        match number {
            ..1000 => self.sequence = Some((number, 0)),
            _ => (self.state, self.sequence) = (number.into(), None),
        }
    }

    pub fn draw(&mut self, range: u16) -> u16 {
        if let Some(chosen) = self.chosen.pop() {
            return chosen.wrapping_sub(1) % range + 1;
        }
        let value = match &mut self.sequence {
            Some((length, next)) => {
                let value = *next;
                *next = (value + 1) % *length;
                value
            }
            None => {
                self.state = self.state.wrapping_mul(22695477).wrapping_add(1);
                (self.state >> 16) as u16 & 0x7fff
            }
        };
        value % range + 1
    }
}

/// An input instruction that is not complete.
#[derive(serde::Serialize, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Pending {
    /// The text buffer and the parse buffer, for a line.
    pub line: Option<(u16, u16)>,
    /// Tenths of a second and the packed address of a routine.
    pub timer: Option<(u16, u16)>,
    pub store: Option<u8>,
    pub next: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Answer {
    /// The text is in `State::line`. The key ended it.
    Line(u8),
    Key(u8),
    Timeout,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Status {
    Ready,
    /// For the input that is pending.
    Waiting,
    Answered(Answer),
    Quit,
    Fault(Fault),
}

/// A table that output stream 3 writes.
#[derive(serde::Serialize, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Table {
    pub address: u16,
    pub count: u16,
    /// The width of a line of formatted text, in version 6.
    pub width: Option<u16>,
}

/// What the interpreter goes on with when a routine that it called has returned.
#[derive(serde::Serialize, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Interrupted {
    /// The value of the routine tells whether to end the input.
    Input(Pending),
    /// The rest of a text, and what follows as `Machine::finish` takes it.
    Print { text: String, next: u32 },
}

/// What a run depends on besides the state of play and random numbers.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct State {
    pub status: Status,
    pub pending: Option<Pending>,
    pub interrupted: Vec<Interrupted>,
    /// A line in ZSCII that the next run takes.
    pub line: Vec<u8>,
    pub tables: Vec<Table>,
    pub screen: Screen,
}

/// What happened since `new`. No run depends on it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Counts {
    /// The results of `random` with a positive range.
    pub draws: u64,
    pub restarts: u32,
    /// The attempts of `restore_undo`, also those that found no level.
    pub undone: u32,
}

/// Runs a program.
pub struct Machine {
    /// Counted by this machine alone, as all threads read the program all the time.
    #[expect(clippy::redundant_allocation, reason = "for a count of its own")]
    pub(crate) program: Arc<Arc<Program>>,
    /// The pages of the story, with a count of this machine's own.
    pub(crate) first: Arc<Arc<[Page]>>,
    pub(crate) config: Config,
    pub(crate) layout: Layout,
    pub(crate) core: Box<Core>,
    /// The end of the story in the window.
    pub(crate) limit: usize,
    /// The end of dynamic memory.
    pub(crate) dynamic: usize,
    /// Dynamic memory at the last snapshot or restore.
    pub(crate) pages: Pages,
    pub(crate) top: u16,
    /// Of the innermost call.
    locals: u16,
    base: u16,
    pub(crate) pc: u32,
    pub(crate) random: Random,
    pub(crate) state: State,
    pub(crate) undo: Levels,
    pub(crate) upper: Cells,
    pub(crate) output: Output,
    steps: u64,
    /// The instructions that the interpreter is to run until the next sample for `Native`.
    unsampled: u64,
    pub(crate) counts: Counts,
    /// Whether the observer has been asked about the next instruction.
    pub(crate) asked: bool,
    /// The routine that a new line calls and the text that waits for it. None between
    /// instructions.
    pub(crate) held: Option<(u16, String)>,
    /// Room for `Events`.
    pub(crate) events: Vec<Event>,
    pub(crate) scratch: String,
    pub(crate) recent: Box<Recent>,
}

impl Machine {
    pub fn new(program: Arc<Program>, config: Config) -> Machine {
        let story = program.story();
        let layout = *story.layout();
        let limit = WINDOW.min(layout.length as usize);
        let mut core = Core::new();
        core.memory[..limit].copy_from_slice(&story.bytes()[..limit]);
        let mut machine = Machine {
            limit,
            dynamic: limit.min(layout.static_base as usize),
            core,
            pages: program.pages.iter().map(|_| None).collect(),
            top: 0,
            locals: 0,
            base: 0,
            pc: 0,
            random: Random::new(config.seed),
            state: State {
                status: Status::Ready,
                pending: None,
                interrupted: Vec::new(),
                line: Vec::new(),
                tables: Vec::new(),
                screen: Screen::new(&config),
            },
            undo: None,
            upper: Cells::new(&config),
            output: Output::default(),
            steps: 0,
            unsampled: 0,
            counts: Counts::default(),
            asked: false,
            held: None,
            events: Vec::new(),
            scratch: String::new(),
            recent: Recent::new(),
            layout,
            first: Arc::new(program.pages.clone()),
            program: Arc::new(program),
            config,
        };
        machine.start();
        machine
    }

    /// Set the header, the stack and the program counter for the first instruction.
    pub(crate) fn start(&mut self) {
        self.set_header();
        self.top = 0;
        self.core.calls.truncate(0);
        self.pc = self.layout.initial_pc;
        let main = match self.layout.version {
            6 => self.pc - 1,
            _ => 0,
        };
        let locals = match self.layout.version {
            6 => self.view().byte(main).unwrap_or(0),
            _ => 0,
        };
        self.core.stack[..usize::from(locals)].fill(0);
        self.top = locals.into();
        self.core.calls.push(Call {
            routine: main,
            resume: 0,
            locals: 0,
            base: self.top,
            reply: Reply::Drop.pack(),
            arguments: 0,
            caller: 0,
        });
        self.enter_frame();
        self.state.status = match locals {
            0..=15 => Status::Ready,
            _ => Status::Fault(Fault {
                pc: self.pc,
                kind: FaultKind::NoRoutine,
            }),
        };
    }

    /// Run until the story waits, ends or breaks a rule, the observer stops it, or `budget`
    /// instructions have run.
    pub fn run<O: Observer>(&mut self, observer: &mut O, budget: u64) -> Stop {
        let program = self.program.clone();
        let end = self.steps.saturating_add(budget);
        match self.resume(observer) {
            Ok(pc) => self.pc = pc,
            Err(Halt) => return self.stop(),
        }
        let mut asked = take(&mut self.asked);
        let handlers = &Handlers::<O>::TABLE;
        let known = program.cache.as_ref().map_or(&NONE, |c| &c.code);
        let native = program.native.as_ref();
        let native = native.filter(|_| !(O::STEPS || O::MEMORY || O::FLOW));
        let mut steps = self.steps;
        // Where the next sample of what runs is due.
        let mut sample = native.map_or(u64::MAX, |_| steps + self.unsampled);
        let mut pause = end.min(sample);
        let stop = loop {
            if steps >= pause {
                if steps >= end {
                    self.asked = asked;
                    break Stop::Budget;
                }
                if let Some(native) = native {
                    let known = known.get(self.pc).is_some();
                    sample = steps + native.sample(known, &self.core, self.pc);
                }
                pause = end.min(sample);
            }
            let mut place = known.get(self.pc);
            if let Some(native) = native
                && place.is_some_and(Known::has_code)
            {
                let most = (end - steps).min(i64::MAX as u64);
                self.core.heard = self.listens().into();
                if native.run(&mut self.core, self.pc, self.top, most) {
                    let ran = most - self.core.steps;
                    steps += ran;
                    sample += ran;
                    pause = end.min(sample);
                    self.pc = self.core.pc as u32;
                    self.top = (self.core.top / 2) as u16;
                    self.enter_frame();
                    if steps >= end {
                        continue;
                    }
                    // The interpreter runs what machine code leaves.
                    place = known.get(self.pc);
                }
            }
            let pc = self.pc;
            if O::STEPS {
                self.steps = steps;
                if !asked && !observer.step(self, pc) {
                    self.asked = true;
                    break Stop::Observer;
                }
                asked = false;
            }
            let decoded;
            let code = match place {
                Some(known) => &known.code,
                None => match self.decode(&program, pc) {
                    Ok(code) => {
                        decoded = code;
                        &*decoded
                    }
                    Err(Halt) => break self.stop(),
                },
            };
            steps += 1;
            match handlers[usize::from(code.handler) % HANDLERS](self, observer, &program, code) {
                Ok(next) => self.pc = next,
                Err(Halt) => break self.stop(),
            }
        };
        self.steps = steps;
        self.unsampled = native.map_or(self.unsampled, |_| sample - steps);
        stop
    }

    /// Decode an instruction that has not been decoded, or that can change.
    #[cold]
    fn decode<'a>(&mut self, program: &'a Program, pc: u32) -> Step<Cow<'a, Code>> {
        let insn = crate::decode::decode_in(self.view(), &self.layout, pc);
        let insn = match insn {
            Ok(insn) => insn,
            Err(e) => return Err(self.fault(FaultKind::Instruction(e.kind))),
        };
        let code = Code::new(&insn, self.view(), &self.layout);
        let cache = program.cache.as_ref();
        let kept = cache.and_then(|c| c.code.or_make(pc, || Known::new(code)));
        Ok(kept.map_or(Cow::Owned(code), |known| Cow::Borrowed(&known.code)))
    }

    /// End the run because the instruction breaks a rule.
    #[cold]
    pub(crate) fn fault(&mut self, kind: FaultKind) -> Halt {
        self.state.status = Status::Fault(Fault { pc: self.pc, kind });
        Halt
    }

    /// A value that a rule demands.
    #[inline(always)]
    pub(crate) fn check<T>(&mut self, value: Option<T>, kind: FaultKind) -> Step<T> {
        match value {
            Some(value) => Ok(value),
            None => Err(self.fault(kind)),
        }
    }

    /// Why the run ended.
    fn stop(&self) -> Stop {
        match (self.state.status, self.state.pending) {
            (Status::Quit, _) => Stop::Quit,
            (Status::Fault(fault), _) => Stop::Fault(fault),
            (_, pending) => {
                let timer = pending.and_then(|p| p.timer);
                let timer = timer.map(|(tenths, routine)| Timer {
                    tenths,
                    routine: self.layout.routine(routine),
                });
                match pending.and_then(|p| p.line) {
                    Some((text, _)) => {
                        let (room, typed) = self.room(text);
                        Stop::Line { timer, room, typed }
                    }
                    None => Stop::Key { timer },
                }
            }
        }
    }

    /// Answer the input for which the story waits. The next run goes on with it.
    pub fn give(&mut self, input: &Input) -> Result<(), InputError> {
        let pending = match (self.state.status, self.state.pending) {
            (Status::Waiting, Some(pending)) => pending,
            _ => return Err(InputError::Unexpected),
        };
        let answer = match (input, pending) {
            (Input::Line(_), Pending { line: Some(_), .. }) => Answer::Line(13),
            (Input::Ended(_, key), Pending { line: Some(_), .. }) => {
                if !self.ends_line(*key) {
                    return Err(InputError::Unexpected);
                }
                Answer::Line(*key)
            }
            (Input::Key(key), Pending { line: None, .. }) => Answer::Key(*key),
            (Input::Timeout, Pending { timer: Some(_), .. }) => Answer::Timeout,
            _ => return Err(InputError::Unexpected),
        };
        if let (Input::Line(line) | Input::Ended(line, _), Some((text, _))) = (input, pending.line)
        {
            if line.chars().count() > self.room(text).0.into() {
                return Err(InputError::Long);
            }
            self.set_line(line);
        }
        self.state.status = Status::Answered(answer);
        Ok(())
    }

    /// Draw random numbers as if this seed had been given at the start.
    pub fn reseed(&mut self, seed: u32) {
        self.random.seed = seed.max(1);
        self.random.reset();
    }

    /// Give the results of the next draws, which leave the generator as it is. Draws that are left
    /// from an earlier call are dropped. A result out of range is taken modulo the range.
    pub fn choose(&mut self, draws: &[u16]) {
        self.random.chosen.clear();
        self.random.chosen.extend(draws.iter().rev());
    }

    /// Change dynamic memory. Nothing changes if any of it is outside.
    pub fn poke(&mut self, address: u32, bytes: &[u8]) -> Result<(), InputError> {
        let at = address as usize;
        let place = self.core.memory[..self.dynamic].get_mut(at..at.saturating_add(bytes.len()));
        place.ok_or(InputError::Address)?.copy_from_slice(bytes);
        if !bytes.is_empty() {
            self.core.changed[at / PAGE..=(at + bytes.len() - 1) / PAGE].fill(true);
        }
        Ok(())
    }

    /// What was printed since the last call, and the upper window.
    pub fn take_output(&mut self) -> Output {
        let shown = self.config.text;
        let output = Output {
            // The copy is as long as the text, and the buffer keeps its room.
            text: self.output.text.clone(),
            upper: match shown {
                true => self.upper.rows(self.rows()),
                false => Vec::new(),
            },
            transcript: take(&mut self.output.transcript),
            windows: take(&mut self.output.windows),
        };
        self.output.text.clear();
        output
    }

    /// The address of the next instruction, or of the input instruction that is pending.
    pub fn pc(&self) -> u32 {
        self.pc
    }

    /// The number of instructions that ran since `new`.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// The number of results of `random` with a positive range since `new`.
    pub fn draws(&self) -> u64 {
        self.counts.draws
    }

    /// Dynamic and static memory, as far as 16-bit addresses reach.
    pub fn memory(&self) -> &[u8] {
        &self.core.memory[..self.limit]
    }

    /// The value of a global variable, 16 to 255. It is 0 outside the story.
    ///
    /// # Panics
    ///
    /// If the number is that of the stack or of a local variable.
    pub fn global(&self, variable: u8) -> u16 {
        assert!(variable >= 16, "variable {variable} is not global");
        self.word_at(global(&self.layout, variable)).unwrap_or(0)
    }

    pub(crate) fn return_pc(&self) -> Option<u32> {
        self.core.calls.last().map(|c| c.resume)
    }

    pub(crate) fn set_data_variable(&mut self, v: u8, value: u16) -> Option<()> {
        self.peek_variable(v)?;
        match v {
            0 => self.core.stack[usize::from(self.top - 1)] = value,
            1..16 => self.core.stack[usize::from(self.locals + u16::from(v) - 1)] = value,
            _ => self
                .poke(global(&self.layout, v).into(), &value.to_be_bytes())
                .ok()?,
        }
        Some(())
    }

    /// Read an operand without popping the stack or invoking memory hooks.
    pub(crate) fn peek_variable(&self, variable: u8) -> Option<u16> {
        match variable {
            0 => (self.top > self.base).then(|| self.core.stack[usize::from(self.top - 1)]),
            1..16 => {
                let at = self.locals.checked_add(u16::from(variable) - 1)?;
                (at < self.base).then(|| self.core.stack[usize::from(at)])
            }
            _ => self.word_at(global(&self.layout, variable)),
        }
    }

    /// The score that the status line shows, in a version 3 story that keeps score (S 8.2.3.1).
    pub fn score(&self) -> Option<i16> {
        let time = self.program.story().bytes()[1] & 2 != 0;
        (self.layout.version == 3 && !time).then(|| self.global(17) as i16)
    }

    /// The routines that run, outermost first.
    pub fn frames(&self) -> Vec<Frame> {
        let ends = self.core.calls.iter().skip(1).map(|c| c.locals);
        let ends = ends.chain([self.top]);
        let words = |from: u16, to: u16| self.core.stack[from.into()..to.into()].to_vec();
        let frame = |(call, end): (&Call, u16)| Frame {
            routine: call.routine,
            resume: call.resume,
            store: match Reply::unpack(call.reply) {
                Reply::Store(variable) => Some(variable),
                Reply::Drop | Reply::Interrupt => None,
            },
            arguments: call.arguments,
            locals: words(call.locals, call.base),
            stack: words(call.base, end),
        };
        self.core.calls.iter().zip(ends).map(frame).collect()
    }

    /// The whole story as it is now.
    pub(crate) fn view(&self) -> Memory<'_> {
        self.program.story().memory().with(self.memory())
    }

    /// Take the places of locals and values from the innermost call.
    #[inline(always)]
    pub(crate) fn enter_frame(&mut self) {
        if let Some(call) = self.core.calls.last() {
            (self.locals, self.base) = (call.locals, call.base);
        }
    }

    #[inline(always)]
    fn word_at(&self, address: u16) -> Option<u16> {
        let at = usize::from(address);
        let word = u16::from_be_bytes([self.core.memory[at], self.core.memory[at + 1]]);
        (at + 1 < self.limit).then_some(word)
    }

    #[inline(always)]
    pub(crate) fn word<O: Observer>(&mut self, o: &mut O, address: u16) -> Step<u16> {
        let value = self.check(self.word_at(address), FaultKind::Read)?;
        if O::MEMORY {
            o.read(self.pc, address.into(), 2, value);
        }
        Ok(value)
    }

    #[inline(always)]
    pub(crate) fn byte<O: Observer>(&mut self, o: &mut O, address: u16) -> Step<u8> {
        let at = usize::from(address);
        if at >= self.limit {
            return Err(self.fault(FaultKind::Read));
        }
        let value = self.core.memory[at];
        if O::MEMORY {
            o.read(self.pc, address.into(), 1, value.into());
        }
        Ok(value)
    }

    #[inline(always)]
    pub(crate) fn set_word<O: Observer>(&mut self, o: &mut O, address: u16, new: u16) -> Step<()> {
        let at = usize::from(address);
        if at + 1 >= self.dynamic {
            return Err(self.fault(FaultKind::Write));
        }
        if O::MEMORY {
            let old = u16::from_be_bytes([self.core.memory[at], self.core.memory[at + 1]]);
            o.write(self.pc, address.into(), 2, old, new);
        }
        self.core.changed[at / PAGE] = true;
        self.core.changed[(at + 1) / PAGE % (WINDOW / PAGE)] = true;
        [self.core.memory[at], self.core.memory[at + 1]] = new.to_be_bytes();
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn set_byte<O: Observer>(&mut self, o: &mut O, address: u16, new: u8) -> Step<()> {
        let at = usize::from(address);
        if at >= self.dynamic {
            return Err(self.fault(FaultKind::Write));
        }
        if O::MEMORY {
            let old = self.core.memory[at];
            o.write(self.pc, address.into(), 1, old.into(), new.into());
        }
        self.core.changed[at / PAGE] = true;
        self.core.memory[at] = new;
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn push(&mut self, value: u16) -> Step<()> {
        if self.top == u16::MAX {
            return Err(self.fault(FaultKind::StackFull));
        }
        self.core.stack[usize::from(self.top)] = value;
        self.top += 1;
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn pop(&mut self) -> Step<u16> {
        if self.top == self.base {
            return Err(self.fault(FaultKind::StackEmpty));
        }
        self.top -= 1;
        Ok(self.core.stack[usize::from(self.top)])
    }

    /// The place of a local variable, counted from 0.
    #[inline(always)]
    fn local(&mut self, number: u16) -> Step<&mut u16> {
        let at = self.locals.wrapping_add(number);
        if at >= self.base {
            return Err(self.fault(FaultKind::Local));
        }
        Ok(&mut self.core.stack[usize::from(at)])
    }

    #[inline(always)]
    pub(crate) fn operand<O: Observer, const SHAPE: usize>(
        &mut self,
        o: &mut O,
        code: &Code,
        n: usize,
    ) -> Step<u16> {
        let value = code.operands[n];
        let kind = match n {
            0 | 1 if SHAPE < SHAPES => (SHAPE >> (2 * n)) as u16 & 3,
            _ => code.kinds >> (2 * n) & 3,
        };
        if kind <= kind::LOCAL {
            // Without a branch, which would be hard to predict. A mask is all ones for a local.
            let mask = kind.wrapping_neg();
            let at = self.locals.wrapping_add(value & mask);
            if kind & u16::from(at >= self.base) != 0 {
                return Err(self.fault(FaultKind::Local));
            }
            return Ok(value ^ (value ^ self.core.stack[usize::from(at)]) & mask);
        }
        match kind {
            kind::GLOBAL => self.word(o, value),
            _ => self.pop(),
        }
    }

    /// Store a result, which pushes it if the variable is the stack.
    #[inline(always)]
    pub(crate) fn store<O: Observer>(&mut self, o: &mut O, variable: u8, value: u16) -> Step<()> {
        match variable {
            0 => self.push(value)?,
            1..16 => *self.local(u16::from(variable) - 1)? = value,
            _ => self.set_word(o, global(&self.layout, variable), value)?,
        }
        Ok(())
    }

    /// The place in the stack that a variable named by its number has, unless it is global. The
    /// stack itself stands for its top, which stays (S 6.3.4).
    #[inline(always)]
    fn place(&mut self, variable: u16) -> Step<&mut u16> {
        match variable {
            0 if self.top == self.base => Err(self.fault(FaultKind::StackEmpty)),
            0 => Ok(&mut self.core.stack[usize::from(self.top - 1)]),
            _ => self.local(variable - 1),
        }
    }

    #[inline(always)]
    pub(crate) fn load<O: Observer>(&mut self, o: &mut O, variable: u16) -> Step<u16> {
        match variable & 0xff {
            v @ 0..16 => self.place(v).copied(),
            v => self.word(o, global(&self.layout, v as u8)),
        }
    }

    #[inline(always)]
    pub(crate) fn assign<O: Observer>(&mut self, o: &mut O, variable: u16, value: u16) -> Step<()> {
        match variable & 0xff {
            v @ 0..16 => *self.place(v)? = value,
            v => self.set_word(o, global(&self.layout, v as u8), value)?,
        }
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn add<O: Observer>(&mut self, o: &mut O, variable: u16, more: i16) -> Step<i16> {
        let value = (self.load(o, variable)? as i16).wrapping_add(more);
        self.assign(o, variable, value as u16)?;
        Ok(value)
    }

    /// Store the result of an instruction.
    #[inline(always)]
    pub(crate) fn result<O: Observer>(&mut self, o: &mut O, code: &Code, value: u16) -> Step<u32> {
        if let Some(variable) = code.store {
            self.store(o, variable, value)?;
        }
        Ok(code.next)
    }

    #[inline(always)]
    pub(crate) fn branch<O: Observer>(&mut self, o: &mut O, code: &Code, on: bool) -> Step<u32> {
        let taken = on == code.when;
        if O::FLOW {
            o.branch(self.pc, taken);
        }
        match taken {
            false => Ok(code.next),
            true if code.target >= RETURN.start => self.leave_by_branch(o, code),
            true => Ok(code.target),
        }
    }

    /// Apart from `branch`, whose callers are smaller and faster without it.
    #[inline(never)]
    fn leave_by_branch<O: Observer>(&mut self, o: &mut O, code: &Code) -> Step<u32> {
        self.leave(o, (code.target - RETURN.start) as u16)
    }

    /// Call a routine by its packed address. Its first instruction is next.
    #[inline(always)]
    pub(crate) fn call<O: Observer, const SHAPE: usize>(
        &mut self,
        o: &mut O,
        code: &Code,
    ) -> Step<u32> {
        // An operand that is absent counts as the constant 0.
        let routine = self.operand::<O, SHAPE>(o, code, 0)?;
        let mut arguments = [0; 7];
        arguments[0] = self.operand::<O, SHAPE>(o, code, 1)?;
        let count = code.count.saturating_sub(1);
        for (n, argument) in (2..=count.into()).zip(&mut arguments[1..]) {
            *argument = self.operand::<O, SHAPE>(o, code, n)?;
        }
        if let Some(header) = code.header() {
            let routine = self.layout.routine(routine);
            let reply = code.store.into();
            return self.open(o, routine, header, (&arguments, count), reply, code.next);
        }
        if routine == 0 {
            return self.result(o, code, 0);
        }
        self.enter(
            o,
            routine,
            (&arguments, count),
            code.store.into(),
            code.next,
        )
    }

    /// Call a routine whose header is not known.
    #[inline(never)]
    pub(crate) fn enter<O: Observer>(
        &mut self,
        o: &mut O,
        routine: u16,
        arguments: (&[u16; 7], u8),
        reply: Reply,
        resume: u32,
    ) -> Step<u32> {
        let packed = routine;
        let routine = self.layout.routine(routine);
        let header = Header::new(self.view(), &self.layout, routine);
        let header = self.check(header, FaultKind::NoRoutine)?;
        if let Some(native) = &self.program.native
            && routine >= self.layout.static_base
        {
            native.know(packed, header);
        }
        self.open(o, routine, header, arguments, reply, resume)
    }

    /// Make the frame of a routine. `arguments` are followed by zeros and have their number.
    #[inline(always)]
    fn open<O: Observer>(
        &mut self,
        o: &mut O,
        routine: u32,
        header: Header,
        (arguments, count): (&[u16; 7], u8),
        reply: Reply,
        resume: u32,
    ) -> Step<u32> {
        let base = self.top.checked_add(header.locals.into());
        let base = base.filter(|_| self.core.calls.len() < WINDOW);
        let base = self.check(base, FaultKind::StackFull)?;
        // Writing all places is faster than counting. Those that are no locals are free.
        let top = usize::from(self.top);
        let mut locals = [0; LOCALS];
        locals[..7].copy_from_slice(arguments);
        if !header.zero {
            self.initial_values(header, count, &mut locals);
        }
        self.core.stack[top..top + LOCALS].copy_from_slice(&locals);
        let full = if self.top == u16::MAX { FULL } else { 0 };
        self.core.calls.push(Call {
            routine,
            resume,
            locals: self.top,
            base,
            arguments: count,
            caller: (self.base - self.locals + 1) as u8 | full,
            reply: reply.pack(),
        });
        (self.locals, self.base, self.top) = (self.top, base, base);
        if O::FLOW {
            o.call(self.pc, routine, &arguments[..count.into()]);
        }
        Ok(header.entry)
    }

    /// The values before the first instruction, for the locals that have no argument.
    #[inline(never)]
    fn initial_values(&self, header: Header, arguments: u8, locals: &mut [u16; LOCALS]) {
        let all = u32::from(header.locals);
        let memory = self.view();
        for n in arguments.into()..all {
            let value = memory.word(header.entry - 2 * (all - n));
            locals[n as usize] = value.unwrap_or(0);
        }
    }

    /// Return from the innermost routine.
    #[inline(always)]
    pub(crate) fn leave<O: Observer>(&mut self, o: &mut O, value: u16) -> Step<u32> {
        let [.., caller, call] = self.core.calls[..] else {
            return Err(self.fault(FaultKind::Return));
        };
        let reply = Reply::unpack(call.reply);
        if reply == Reply::Interrupt {
            return self.resume_interrupted(o, value);
        }
        self.core.calls.truncate(self.core.calls.len() - 1);
        self.top = call.locals;
        (self.locals, self.base) = (caller.locals, caller.base);
        // The store can break a rule, and then the observer hears of no return.
        if let Reply::Store(variable) = reply {
            self.store(o, variable, value)?;
        }
        if O::FLOW {
            o.leave(self.pc, call.resume, Some(value));
        }
        Ok(call.resume)
    }
}
