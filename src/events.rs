//! Instructions that do more than one thing, all of it or nothing.
use crate::{
    Machine, Observer,
    machine::{Status, Step},
};
use std::mem::take;

#[derive(Clone, Copy)]
pub(crate) enum Event {
    Read(u32, u32, u8, u16),
    Write(u32, u32, u8, u16, u16),
    Reset(u32),
    Call(u32, u32, [u16; 7], u8),
    Leave(u32, u32, Option<u16>),
    Branch(u32, bool),
    Random(u32, i16, u16),
}

/// Keeps what an instruction does until it is certain that it breaks no rule. Writes are always
/// kept, because they also tell how to take them back.
pub(crate) struct Events {
    list: Vec<Event>,
    memory: bool,
    flow: bool,
}

impl Events {
    /// Whether nobody hears of reads.
    #[inline(always)]
    pub fn blind(&self) -> bool {
        !self.memory
    }
}

impl Observer for Events {
    const MEMORY: bool = true;
    const FLOW: bool = true;
    fn read(&mut self, pc: u32, address: u32, size: u8, value: u16) {
        if self.memory {
            self.list.push(Event::Read(pc, address, size, value));
        }
    }
    fn write(&mut self, pc: u32, address: u32, size: u8, old: u16, new: u16) {
        self.list.push(Event::Write(pc, address, size, old, new));
    }
    fn reset(&mut self, pc: u32) {
        self.list.push(Event::Reset(pc));
    }
    fn call(&mut self, pc: u32, routine: u32, arguments: &[u16]) {
        if self.flow {
            let mut values = [0; 7];
            values[..arguments.len()].copy_from_slice(arguments);
            let count = arguments.len() as u8;
            self.list.push(Event::Call(pc, routine, values, count));
        }
    }
    fn leave(&mut self, pc: u32, resume: u32, value: Option<u16>) {
        if self.flow {
            self.list.push(Event::Leave(pc, resume, value));
        }
    }
    fn branch(&mut self, pc: u32, taken: bool) {
        if self.flow {
            self.list.push(Event::Branch(pc, taken));
        }
    }
    fn random(&mut self, pc: u32, range: i16, value: u16) {
        if self.flow {
            self.list.push(Event::Random(pc, range, value));
        }
    }
}

impl Event {
    fn tell<O: Observer>(self, o: &mut O) {
        match self {
            Event::Read(pc, address, size, value) if O::MEMORY => o.read(pc, address, size, value),
            Event::Write(pc, address, size, old, new) if O::MEMORY => {
                o.write(pc, address, size, old, new);
            }
            Event::Reset(pc) if O::MEMORY => o.reset(pc),
            Event::Call(pc, routine, values, count) if O::FLOW => {
                o.call(pc, routine, &values[..count.into()]);
            }
            Event::Leave(pc, resume, value) if O::FLOW => o.leave(pc, resume, value),
            Event::Branch(pc, taken) if O::FLOW => o.branch(pc, taken),
            Event::Random(pc, range, value) if O::FLOW => o.random(pc, range, value),
            _ => {}
        }
    }
}

impl Machine {
    /// Tell of bytes of dynamic memory that a result depends on and that were read together.
    pub(crate) fn reads(&self, o: &mut Events, at: u32, size: u32) {
        if o.memory {
            let bytes = self.core.memory[..self.dynamic].iter().enumerate();
            for (at, &byte) in bytes.skip(at as usize).take(size as usize) {
                o.read(self.pc, at as u32, 1, byte.into());
            }
        }
    }

    /// Run what can write more than once. If it breaks a rule, dynamic memory is as before and the
    /// observer hears nothing.
    #[inline(never)]
    pub(crate) fn atomically<O: Observer>(
        &mut self,
        o: &mut O,
        run: impl FnOnce(&mut Self, &mut Events) -> Step<u32>,
    ) -> Step<u32> {
        let mut events = Events {
            list: take(&mut self.events),
            memory: O::MEMORY,
            flow: O::FLOW,
        };
        let result = run(self, &mut events);
        if matches!(self.state.status, Status::Fault(_)) {
            for event in events.list.drain(..).rev() {
                if let Event::Write(_, address, size, old, _) = event {
                    let at = address as usize;
                    match size {
                        1 => self.core.memory[at] = old as u8,
                        _ => [self.core.memory[at], self.core.memory[at + 1]] = old.to_be_bytes(),
                    }
                }
            }
        } else if O::MEMORY || O::FLOW {
            events.list.iter().for_each(|event| event.tell(o));
        }
        events.list.clear();
        self.events = events.list;
        result
    }
}
