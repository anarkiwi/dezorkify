//! The instructions that run less often.
use crate::{
    FaultKind, Machine, Observer, Op, Program,
    events::Events,
    machine::{Halt, Interrupted, Pending, Status, Step},
    native::Reply,
    object::Relative,
    program::{Cache, Code, RETURN, SHAPES},
    screen::{keep_cursor, property::*},
};
use std::{
    fmt::Write,
    mem::{replace, take},
    sync::Arc,
};

/// The levels of undo.
const LEVELS: usize = 16;

/// The number that means the current window.
const CURRENT: u16 = -3_i16 as u16;

impl Machine {
    /// An address in the window.
    #[inline(always)]
    pub(crate) fn address(&mut self, at: u32) -> Step<u16> {
        self.check(at.try_into().ok(), FaultKind::Read)
    }

    /// Print the text at an address.
    fn print_at(&mut self, o: &mut Events, program: &Program, address: u32) -> Step<()> {
        if !self.listens() {
            return Ok(());
        }
        let story = program.story();
        // Text means what it means in the story while the tables that it uses are the same.
        let same = |cache: &&Cache| {
            let mut tables = cache.tables.iter().cloned();
            tables.all(|t| self.core.memory[t.clone()] == story.bytes()[t])
        };
        let cache = program.cache.as_ref();
        let cache = cache.filter(|c| c.texts.covers(address)).filter(same);
        let known = cache.and_then(|cache| {
            cache.texts.get(address).or_else(|| {
                let (text, _) = story.text(address).ok()?;
                cache.texts.or_make(address, || text.into())
            })
        });
        if let Some(text) = known {
            return self.print(o, text);
        }
        self.print_with(o, |m, text| match m.texts().append(address, text) {
            Ok(_) => Ok(()),
            Err(e) => Err(m.fault(FaultKind::Text(e.kind))),
        })
    }

    /// Print what a function makes.
    fn print_with(
        &mut self,
        o: &mut Events,
        make: impl FnOnce(&mut Self, &mut String) -> Step<()>,
    ) -> Step<()> {
        let mut text = take(&mut self.scratch);
        text.clear();
        let result = make(self, &mut text).and_then(|()| self.print(o, &text));
        self.scratch = text;
        result
    }

    fn print_code(&mut self, o: &mut Events, code: u16) -> Step<()> {
        let c = self.texts().char(code).ok();
        match self.check(c, FaultKind::Read)? {
            Some(c) => self.print(o, c.encode_utf8(&mut [0; 4])),
            None => Ok(()),
        }
    }

    /// Print rows of characters, each below the start of the first in the upper window.
    fn print_table(&mut self, o: &mut Events, table: [u16; 4]) -> Step<()> {
        let [text, width, height, skip] = table;
        let (row, column) = self.cursor();
        let upper = self.state.screen.window == 1 && self.state.tables.is_empty();
        let mut at = u32::from(text);
        for n in 0..height {
            if n > 0 && upper {
                self.set_cursor(row.saturating_add(n), column, 1);
            } else if n > 0 {
                self.print(o, "\n")?;
            }
            for _ in 0..width {
                let place = self.address(at)?;
                let c = self.byte(o, place)?;
                self.print_code(o, c.into())?;
                at += 1;
            }
            at += u32::from(skip);
        }
        Ok(())
    }

    /// Print a formatted table: lines after their sizes, and 0 at the end.
    fn print_form(&mut self, o: &mut Events, table: u16) -> Step<()> {
        let mut at = table;
        loop {
            let size = self.word(o, at)?;
            if size == 0 {
                return Ok(());
            }
            self.print_table(o, [at.wrapping_add(2), size, 1, 0])?;
            self.print(o, "\n")?;
            at = self.address(u32::from(at) + 2 + u32::from(size))?;
        }
    }

    fn copy_table(&mut self, o: &mut Events, from: u16, to: u16, size: i16) -> Step<()> {
        let count = size.unsigned_abs();
        // Forwards, a copy would overwrite what it has yet to read if `to` is inside `from`.
        let backwards = size > 0 && to.wrapping_sub(from) < count;
        for n in 0..count {
            let n = if backwards { count - 1 - n } else { n };
            let (to, value) = match to {
                0 => (from, 0),
                _ => (to, self.byte(o, from.wrapping_add(n))?),
            };
            self.set_byte(o, to.wrapping_add(n), value)?;
        }
        Ok(())
    }

    /// The address of the first field of a table that starts with a value, or 0.
    fn scan_table(&mut self, o: &mut Events, x: u16, table: [u16; 3]) -> Step<u16> {
        let [mut at, count, form] = table;
        for _ in 0..count {
            let value = match form & 0x80 {
                0 => self.byte(o, at)?.into(),
                _ => self.word(o, at)?,
            };
            if value == x {
                return Ok(at);
            }
            at = at.wrapping_add(form & 0x7f);
        }
        Ok(0)
    }

    /// Return from the routine of a frame (S 6.5).
    fn throw(&mut self, o: &mut Events, value: u16, frame: u16) -> Step<u32> {
        let frame = usize::from(frame);
        if !(1..=self.core.calls.len()).contains(&frame) {
            return Err(self.fault(FaultKind::Frame));
        }
        while self.core.calls.len() > frame {
            let Some(call) = self.core.calls.pop() else {
                break;
            };
            if Reply::unpack(call.reply) == Reply::Interrupt {
                self.state.interrupted.pop();
            }
            o.leave(self.pc, call.resume, None);
        }
        self.enter_frame();
        self.leave(o, value)
    }

    fn random(&mut self, o: &mut Events, range: i16) -> u16 {
        let random = &mut self.random;
        let mut value = 0;
        match range {
            1.. => {
                self.counts.draws = self.counts.draws.wrapping_add(1);
                value = random.draw(range as u16)
            }
            0 => random.reset(),
            _ => random.seed(range.unsigned_abs()),
        }
        o.random(self.pc, range, value);
        value
    }

    /// Start again. The low bits of Flags 2 survive (S 6.1.3), as they do an undo.
    fn restart(&mut self, o: &mut Events) -> u32 {
        self.counts.restarts = self.counts.restarts.wrapping_add(1);
        let (pc, flags) = (self.pc, self.core.memory[0x11]);
        let mut play = self.play(0);
        play.pages = play.pages.iter().map(|_| None).collect();
        self.set_play(&play);
        self.start();
        self.keep_flags(flags);
        self.state.tables.clear();
        self.state.interrupted.clear();
        self.state.screen.on = true;
        self.erase_window(-1_i16 as u16);
        o.reset(pc);
        self.pc
    }

    fn keep_flags(&mut self, flags: u8) {
        if self.dynamic > 0x11 {
            self.core.memory[0x11] = self.core.memory[0x11] & !3 | flags & 3;
            self.core.changed[0] = true;
        }
    }

    fn save_undo(&mut self, o: &mut Events, code: &Code) -> Step<u32> {
        // S 6.1.1.3
        if !self.state.interrupted.is_empty() {
            return self.result(o, code, 0);
        }
        let play = self.play(code.next);
        let undo = Arc::make_mut(self.undo.get_or_insert_default());
        if undo.len() == LEVELS {
            undo.pop_front();
        }
        undo.push_back(Arc::new((play, code.store)));
        self.result(o, code, 1)
    }

    fn restore_undo(&mut self, o: &mut Events, code: &Code) -> Step<u32> {
        self.counts.undone = self.counts.undone.wrapping_add(1);
        let levels = self.undo.as_mut();
        let Some(undo) = levels.and_then(|levels| Arc::make_mut(levels).pop_back()) else {
            return self.result(o, code, 0);
        };
        let (pc, flags) = (self.pc, self.core.memory[0x11]);
        self.set_play(&undo.0);
        self.pc = pc;
        self.state.interrupted.clear();
        self.set_header();
        self.keep_flags(flags);
        o.reset(pc);
        if let Some(variable) = undo.1 {
            self.store(o, variable, 2)?;
        }
        Ok(undo.0.pc)
    }

    /// Wait for input. A timer needs both a time and a routine.
    fn read(&mut self, code: &Code, line: Option<(u16, u16)>, timer: (u16, u16)) -> Step<u32> {
        self.wait(Pending {
            line,
            timer: Some(timer).filter(|t| t.0 != 0 && t.1 != 0),
            store: code.store,
            next: code.next,
        })
    }

    /// Go to an address, or return a value that stands in `RETURN`. A new line that calls a routine
    /// comes first.
    pub(crate) fn finish(&mut self, o: &mut Events, next: u32) -> Step<u32> {
        match self.held.take() {
            Some((routine, text)) => {
                let print = Interrupted::Print { text, next };
                self.state.interrupted.push(print);
                self.enter(o, routine, (&[0; 7], 0), Reply::Interrupt, self.pc)
            }
            None if next >= RETURN.start => self.leave(o, (next - RETURN.start) as u16),
            None => Ok(next),
        }
    }

    pub(crate) fn operate(&mut self, o: &mut Events, program: &Program, code: &Code) -> Step<u32> {
        let mut values = [0; 8];
        for (n, value) in values.iter_mut().enumerate().take(code.count.into()) {
            *value = self.operand::<Events, SHAPES>(o, code, n)?;
        }
        let [a, b, c, d, ..] = values;
        let given = |n: u8, value: u16, default: u16| if code.count > n { value } else { default };
        match code.op {
            // These come here if they can return after they have written.
            Op::IncChk | Op::DecChk => return self.count(o, code, a, b),
            Op::GetSibling | Op::GetChild => return self.visit(o, code, a),
            Op::Div | Op::Mod => {
                let (a, b) = (a as i16, b as i16);
                if b == 0 {
                    return Err(self.fault(FaultKind::DivisionByZero));
                }
                let value = match code.op {
                    Op::Div => a.wrapping_div(b),
                    _ => a.wrapping_rem(b),
                };
                return self.result(o, code, value as u16);
            }
            Op::Not => return self.result(o, code, !a),
            Op::LogShift | Op::ArtShift => {
                let places = u32::from((b as i16).unsigned_abs());
                let value = match (b as i16, code.op) {
                    (0.., _) => a.checked_shl(places).unwrap_or(0),
                    (_, Op::LogShift) => a.checked_shr(places).unwrap_or(0),
                    _ => (a as i16 >> places.min(15)) as u16,
                };
                return self.result(o, code, value);
            }
            Op::Random => {
                let value = self.random(o, a as i16);
                return self.result(o, code, value);
            }
            Op::SetAttr | Op::ClearAttr => {
                self.set_attribute(o, a, b, code.op == Op::SetAttr)?;
            }
            Op::InsertObj if a != 0 && b != 0 => {
                self.remove(o, a)?;
                let next = self.relative(o, b, Relative::Child)?;
                self.relate(o, a, Relative::Sibling, next)?;
                self.relate(o, a, Relative::Parent, b)?;
                self.relate(o, b, Relative::Child, a)?;
            }
            Op::RemoveObj => self.remove(o, a)?,
            Op::PutProp if a != 0 => match self.property(o, a, b)? {
                Some((at, 1)) => self.set_byte(o, at, c as u8)?,
                Some((at, _)) => self.set_word(o, at, c)?,
                None => return Err(self.fault(FaultKind::Property)),
            },
            Op::GetNextProp => {
                let next = self.next_property(o, a, b)?;
                return self.result(o, code, next);
            }
            Op::GetPropLen => {
                let size = self.property_size(o, a)?;
                return self.result(o, code, size);
            }
            Op::Print => self.print_at(o, program, code.target)?,
            Op::PrintRet => {
                self.print_at(o, program, code.target)?;
                self.print(o, "\n")?;
                return Ok(RETURN.start + 1);
            }
            Op::PrintAddr => self.print_at(o, program, a.into())?,
            Op::PrintPaddr => self.print_at(o, program, self.layout.string(a))?,
            Op::PrintObj if a != 0 => {
                let table = self.properties_of(o, a)?;
                if self.byte(o, table)? != 0 {
                    self.print_at(o, program, u32::from(table) + 1)?;
                }
            }
            Op::PrintChar => self.print_code(o, a)?,
            Op::PrintUnicode => {
                let c = char::from_u32(a.into()).unwrap_or(char::REPLACEMENT_CHARACTER);
                self.print(o, c.encode_utf8(&mut [0; 4]))?;
            }
            Op::PrintNum => self.print_with(o, |_, text| {
                let _ = write!(text, "{}", a as i16);
                Ok(())
            })?,
            Op::NewLine => self.print(o, "\n")?,
            Op::PrintTable => self.print_table(o, [a, b, given(2, c, 1), d])?,
            Op::PrintForm => self.print_form(o, a)?,
            Op::CheckUnicode => {
                let c = char::from_u32(a.into()).filter(|c| !c.is_control());
                let typed = c.is_some_and(|c| self.texts().zscii(c).is_some());
                let value = u16::from(c.is_some()) | u16::from(typed) << 1;
                return self.result(o, code, value);
            }
            Op::Sread | Op::Aread => return self.read(code, Some((a, b)), (c, d)),
            Op::ReadChar => return self.read(code, None, (b, c)),
            Op::Tokenise => self.tokenise(o, a, b, c, d != 0)?,
            Op::EncodeText => {
                let start = usize::from(a.wrapping_add(c)).min(self.limit);
                let text = self.memory()[start..].get(..b.into());
                let encoded = text.map(|text| self.texts().encode(text));
                let encoded = self.check(encoded, FaultKind::Read)?;
                self.reads(o, start as u32, b.into());
                for (n, byte) in (0..).zip(encoded) {
                    self.set_byte(o, d.wrapping_add(n), byte)?;
                }
            }
            Op::CopyTable => self.copy_table(o, a, b, c as i16)?,
            Op::ScanTable => {
                let found = self.scan_table(o, a, [b, c, given(3, d, 0x82)])?;
                self.result(o, code, found)?;
                return self.branch(o, code, found != 0);
            }
            Op::Pop => drop(self.pop()?),
            // In version 6 a table can serve as a stack. Its first word counts the free places.
            Op::Pull if a == 0 => {
                let value = self.pop()?;
                return self.result(o, code, value);
            }
            Op::Pull => {
                let free = self.word(o, a)?.wrapping_add(1);
                self.set_word(o, a, free)?;
                let value = self.word(o, a.wrapping_add(free.wrapping_mul(2)))?;
                return self.result(o, code, value);
            }
            Op::PushStack => {
                let free = self.word(o, b)?;
                if free != 0 {
                    self.set_word(o, b.wrapping_add(free.wrapping_mul(2)), a)?;
                    self.set_word(o, b, free - 1)?;
                }
                return self.branch(o, code, free != 0);
            }
            Op::PopStack if b == 0 => {
                for _ in 0..a {
                    self.pop()?;
                }
            }
            Op::PopStack => {
                let free = self.word(o, b)?.wrapping_add(a);
                self.set_word(o, b, free)?;
            }
            Op::Catch => return self.result(o, code, self.core.calls.len() as u16),
            Op::Throw => return self.throw(o, a, b),
            Op::Quit => {
                self.state.status = Status::Quit;
                return Err(Halt);
            }
            Op::Restart => return Ok(self.restart(o)),
            Op::SaveUndo => return self.save_undo(o, code),
            Op::RestoreUndo => return self.restore_undo(o, code),
            // Files are not there. Version 3 has a branch instead of a result.
            Op::Save | Op::Restore if code.store.is_none() => return self.branch(o, code, false),
            Op::Save | Op::Restore | Op::BufferScreen => return self.result(o, code, 0),
            Op::Verify => return self.branch(o, code, program.genuine),
            Op::Piracy => return self.branch(o, code, true),
            Op::PictureData | Op::MakeMenu => return self.branch(o, code, false),
            Op::OutputStream => {
                let width = (code.count > 2).then_some(c);
                self.output_stream(o, a as i16, b, width)?;
            }
            Op::SplitWindow => self.split_window(a),
            Op::SetWindow => self.set_window(a),
            Op::EraseWindow => self.erase_window(a),
            Op::EraseLine if a == 1 => self.erase_line(),
            Op::SetCursor => self.set_cursor(a, b, given(2, c, CURRENT)),
            Op::GetCursor => {
                let (row, column) = self.cursor();
                self.set_word(o, a, row)?;
                self.set_word(o, a.wrapping_add(2), column)?;
            }
            Op::SetFont => {
                let window = self.state.screen.find(given(1, b, CURRENT));
                let old = window.map_or(0, |window| match a {
                    0 => window[FONT],
                    1 | 4 => replace(&mut window[FONT], a),
                    _ => 0,
                });
                return self.result(o, code, old);
            }
            _ if self.layout.version == 6 => return self.operate_window(o, code, [a, b, c]),
            _ => {}
        }
        Ok(code.next)
    }

    /// Operations on the windows of version 6.
    fn operate_window(&mut self, o: &mut Events, code: &Code, values: [u16; 3]) -> Step<u32> {
        let [a, b, c] = values;
        let number = match code.op {
            Op::SetMargins if code.count > 2 => c,
            Op::SetMargins | Op::SetTextStyle => CURRENT,
            _ => a,
        };
        let mut value = 0;
        if let Some(window) = self.state.screen.find(number) {
            match code.op {
                Op::SetTextStyle => window[STYLE] = a,
                Op::SetMargins => {
                    (window[LEFT], window[RIGHT]) = (a, b);
                    let (first, end) = (a.saturating_add(1), window[WIDTH].saturating_sub(b));
                    if !(first..=end).contains(&window[COLUMN]) {
                        window[COLUMN] = first;
                    }
                }
                Op::MoveWindow => (window[Y], window[X]) = (b, c),
                Op::WindowSize => {
                    (window[HEIGHT], window[WIDTH]) = (b, c);
                    keep_cursor(window);
                }
                Op::WindowStyle => {
                    let old = &mut window[ATTRIBUTES];
                    *old = match c {
                        0 => b,
                        1 => *old | b,
                        2 => *old & !b,
                        _ => *old ^ b,
                    };
                }
                Op::PutWindProp => {
                    if let Some(property) = window[..FOREGROUND].get_mut(usize::from(b)) {
                        *property = c;
                    }
                }
                Op::GetWindProp => value = window.get(usize::from(b)).copied().unwrap_or(0),
                _ => {}
            }
        }
        self.result(o, code, value)
    }
}
