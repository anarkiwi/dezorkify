//! Input (S 10) and its division into words (S 13.6).
use crate::{
    FaultKind, Machine, Observer,
    events::Events,
    machine::{Answer, Halt, Interrupted, Pending, Status, Step},
    native::Reply,
    program::{Entries, Words},
    text::Text,
};
use std::mem::take;

impl Machine {
    /// Whether a key ends a line (S 10.5.2.1).
    pub(crate) fn ends_line(&self, key: u8) -> bool {
        let at = retrochipmap::zmachine::HEADER_TERMINATORS as usize;
        let table = u16::from_be_bytes([self.core.memory[at], self.core.memory[at + 1]]);
        let mut keys = self.core.memory[usize::from(table)..].iter();
        key == 13
            || self.layout.version >= 5
                && table != 0
                && matches!(key, 129..=154 | 252..=254)
                && keys
                    .by_ref()
                    .take_while(|&&k| k != 0)
                    .any(|k| [key, 255].contains(k))
    }

    /// The letters that a text buffer has room for and those that it has. From version 5 a count
    /// precedes the text, and new text follows what is there. Before, a 0 ends the text and has to
    /// fit.
    pub(crate) fn room(&self, text: u16) -> (u8, u8) {
        let byte = |at: u16| self.memory().get(usize::from(at)).copied().unwrap_or(0);
        match (self.layout.version, byte(text)) {
            (..5, size) => (size.saturating_sub(1), 0),
            (_, size) => {
                let typed = byte(text.wrapping_add(1));
                (size.saturating_sub(typed), typed)
            }
        }
    }

    /// Keep a line in lower case for the next run.
    pub(crate) fn set_line(&mut self, text: &str) {
        let mut line = take(&mut self.state.line);
        line.clear();
        let texts = self.texts();
        line.extend(text.chars().map(|c| {
            if let ' '..='~' = c {
                return c.to_ascii_lowercase() as u8;
            }
            let mut lower = c.to_lowercase();
            let single = lower.next().filter(|_| lower.next().is_none());
            let code = texts.zscii(single.unwrap_or(c));
            code.filter(|&code| code >= b' ').unwrap_or(b'?')
        }));
        self.state.line = line;
    }

    /// The next instruction, after an answer to the input that is pending. The run stops at once
    /// if there is none.
    #[inline(always)]
    pub(crate) fn resume<O: Observer>(&mut self, o: &mut O) -> Step<u32> {
        match self.state.status {
            Status::Ready => Ok(self.pc),
            Status::Answered(answer) => self.atomically(o, |m, o| m.answer(o, answer)),
            Status::Waiting | Status::Quit | Status::Fault(_) => Err(Halt),
        }
    }

    fn answer(&mut self, o: &mut Events, answer: Answer) -> Step<u32> {
        self.state.status = Status::Ready;
        let Some(pending) = self.state.pending.take() else {
            return Ok(self.pc);
        };
        if let (Answer::Timeout, Some((_, routine))) = (answer, pending.timer) {
            self.state.interrupted.push(Interrupted::Input(pending));
            return self.enter(o, routine, (&[0; 7], 0), Reply::Interrupt, self.pc);
        }
        self.complete(o, pending, answer)
    }

    /// Return from a routine that the interpreter called, and go on with what it interrupted. A
    /// rule that this breaks is broken by the instruction that returns.
    #[inline(never)]
    pub(crate) fn resume_interrupted<O: Observer>(&mut self, o: &mut O, value: u16) -> Step<u32> {
        self.atomically(o, |m, o| {
            let (Some(call), Some(interrupted)) = (m.core.calls.pop(), m.state.interrupted.pop())
            else {
                return Err(m.fault(FaultKind::Return));
            };
            m.top = call.locals;
            m.enter_frame();
            o.leave(m.pc, call.resume, Some(value));
            m.pc = call.resume;
            match interrupted {
                Interrupted::Input(pending) if value != 0 => {
                    m.complete(o, pending, Answer::Timeout)
                }
                Interrupted::Input(pending) => m.wait(pending),
                Interrupted::Print { text, next } => {
                    m.print(o, &text)?;
                    m.finish(o, next)
                }
            }
        })
    }

    pub(crate) fn wait(&mut self, pending: Pending) -> Step<u32> {
        self.state.pending = Some(pending);
        self.state.status = Status::Waiting;
        Err(Halt)
    }

    /// Finish an input instruction.
    fn complete(&mut self, o: &mut Events, pending: Pending, answer: Answer) -> Step<u32> {
        let key = match answer {
            Answer::Line(key) | Answer::Key(key) => key,
            Answer::Timeout => 0,
        };
        if let Some((text, parse)) = pending.line {
            let mut line = take(&mut self.state.line);
            let written = self.write_line(o, text, (answer != Answer::Timeout).then_some(&line));
            line.clear();
            self.state.line = line;
            written?;
            if parse != 0 {
                self.tokenise(o, text, parse, 0, false)?;
            }
        }
        if let Some(variable) = pending.store {
            self.store(o, variable, key.into())?;
        }
        Ok(pending.next)
    }

    /// Write a line to the text buffer, or erase what is there.
    fn write_line(&mut self, o: &mut Events, text: u16, line: Option<&Vec<u8>>) -> Step<()> {
        self.byte(o, text)?;
        let counted = self.layout.version >= 5;
        let (start, first) = match (counted, line) {
            (false, _) => (1, 0),
            (true, None) => (2, 0),
            (true, _) => (2, self.byte(o, text.wrapping_add(1))?.into()),
        };
        // A change of memory since the line was given can have left less room.
        let room = self.room(text).0.into();
        let new = line.map_or(&[][..], |line| &line[..line.len().min(room)]);
        let start = text.wrapping_add(start);
        for (n, &c) in (first..).zip(new) {
            self.set_byte(o, start.wrapping_add(n), c)?;
        }
        let end = first + new.len() as u16;
        match counted {
            true => self.set_byte(o, text.wrapping_add(1), end as u8)?,
            false => self.set_byte(o, start.wrapping_add(end), 0)?,
        }
        // S 7.1.1.1
        if self.layout.version != 6 && self.core.memory[0x11] & 1 != 0 && line.is_some() {
            let texts = self.texts();
            let shown = new.iter().filter_map(|&c| texts.char(c.into()).ok()?);
            let shown: String = shown.chain(['\n']).collect();
            self.output.transcript.push_str(&shown);
        }
        Ok(())
    }

    /// Divide the text buffer into words and look them up. `dictionary` 0 is that of the header.
    /// `keep` leaves the entries of unknown words as they are.
    pub(crate) fn tokenise(
        &mut self,
        o: &mut Events,
        text: u16,
        parse: u16,
        dictionary: u16,
        keep: bool,
    ) -> Step<()> {
        let dictionary = match dictionary {
            0 => self.layout.dictionary,
            own => own.into(),
        };
        let (mut at, end) = if self.layout.version >= 5 {
            (2, 2 + u16::from(self.byte(o, text.wrapping_add(1))?))
        } else {
            let mut end: u16 = 1;
            while self.byte(o, text.wrapping_add(end))? != 0 {
                end = self.check(end.checked_add(1), FaultKind::Read)?;
            }
            (1, end)
        };
        let most = self.byte(o, parse)?;
        let mut count = 0;
        while at < end && count < most {
            let start = at;
            let c = self.byte(o, text.wrapping_add(at))?;
            at += 1;
            if c == b' ' {
                continue;
            }
            let mut alone = self.separates(o, dictionary, c)?;
            while !alone && at < end {
                let c = self.byte(o, text.wrapping_add(at))?;
                alone = c == b' ' || self.separates(o, dictionary, c)?;
                at += u16::from(!alone);
            }
            let word = self.find_word(o, dictionary, text.wrapping_add(start), at - start)?;
            if word != 0 || !keep {
                let entry = parse.wrapping_add(2 + 4 * u16::from(count));
                self.set_word(o, entry, word)?;
                self.set_byte(o, entry.wrapping_add(2), (at - start) as u8)?;
                self.set_byte(o, entry.wrapping_add(3), start as u8)?;
            }
            count += 1;
        }
        self.set_byte(o, parse.wrapping_add(1), count)
    }

    /// Whether a character is a word separator of a dictionary.
    fn separates(&mut self, o: &mut Events, dictionary: u32, c: u8) -> Step<bool> {
        if o.blind()
            && let Some(words) = self.words(dictionary)
        {
            return Ok(words.separators[usize::from(c)]);
        }
        let memory = self.view();
        let count = memory.byte(dictionary).map(u32::from);
        let separators = count.and_then(|n| memory.slice(dictionary + 1, n));
        let found = separators.map(|s| s.contains(&c));
        let found = self.check(found.ok(), FaultKind::Read)?;
        self.reads(o, dictionary, 1);
        self.reads(
            o,
            dictionary + 1,
            self.view().byte(dictionary).map_or(0, u32::from),
        );
        Ok(found)
    }

    /// The dictionary at an address, if it is that of the header and cannot change.
    #[inline(always)]
    fn words(&self, dictionary: u32) -> Option<&Words> {
        let words = self.program.cache.as_ref()?.words.as_ref();
        words.filter(|_| dictionary == self.layout.dictionary)
    }

    /// The address of the entry for a word in the window, or 0.
    fn find_word(&mut self, o: &mut Events, dictionary: u32, at: u16, size: u16) -> Step<u16> {
        let encoded_size = u32::from(self.layout.format().word_bytes());
        let encode = |texts: Text, word: &[u8]| {
            let encoded = texts.encode(word);
            let encoded = encoded[..encoded_size as usize].iter();
            encoded.fold(0, |n, &b| n << 8 | u64::from(b))
        };
        let place = usize::from(at)..usize::from(at) + usize::from(size);
        if place.end > self.limit {
            return Err(self.fault(FaultKind::Read));
        }
        let encoded = match self.words(dictionary).map(|words| words.fixed) {
            Some(true) => {
                let Machine {
                    program,
                    core,
                    recent,
                    ..
                } = self;
                let words = program.cache.as_ref().and_then(|c| c.words.as_ref());
                let word = &core.memory[place];
                return Ok(recent.find(word, || {
                    let encoded = encode(program.story().texts(), word);
                    let found = words.and_then(|words| words.index.get(&encoded));
                    found.copied().unwrap_or(0)
                }));
            }
            _ => encode(self.texts(), &self.core.memory[place]),
        };
        if let Some(words) = self.words(dictionary) {
            return Ok(words.index.get(&encoded).copied().unwrap_or(0));
        }
        let entries = Entries::new(self.view(), &self.layout, dictionary);
        let found = entries.and_then(|e| Ok((e.find(encoded)?, e.parts())));
        let (found, (first, size, count)) = self.check(found.ok(), FaultKind::Read)?;
        self.reads(o, first - 3, 3);
        let texts = (0..count).map(|n| first + n * size);
        for text in texts.take_while(|&at| at < self.dynamic as u32) {
            self.reads(o, text, encoded_size);
            if text == u32::from(found) {
                break;
            }
        }
        Ok(found)
    }
}
