//! Text (S 3).
use crate::decode::text_end;
use crate::{
    Story,
    layout::{Error, ErrorKind, Layout, Memory},
};
use retrochipmap::zmachine;

/// The Z-characters of the longest dictionary word of any version (S 3.7).
const WORD: usize = zmachine::VERSIONS[zmachine::VERSIONS.len() - 1].word_zchars as usize;

/// The letters of an alphabet, of which there are three (S 3.5.3).
const LETTERS: u32 = 26;

/// The places of the escape and of what follows it in the alphabets of a version, which no table
/// of a story replaces (S 3.5.5.1).
const ESCAPE: u32 = 2 * LETTERS;
const AFTER_ESCAPE: u32 = ESCAPE + 1;

const NOWHERE: u8 = u8::MAX;

/// The place of each ZSCII code in the alphabets of each version, apart from the escape and the
/// newline.
static PLACES: [[u8; 256]; zmachine::VERSIONS.len()] = {
    let mut places = [[NOWHERE; 256]; zmachine::VERSIONS.len()];
    let mut version = 0;
    while version < places.len() {
        let alphabet = zmachine::VERSIONS[version].alphabet;
        let mut n = alphabet.len();
        while n > 0 {
            n -= 1;
            if n != ESCAPE as usize && alphabet[n] != zmachine::ZSCII_NEWLINE {
                places[version][alphabet[n] as usize] = n as u8;
            }
        }
        version += 1;
    }
    places
};

/// The alphabet that a shift leads to from another (S 3.2.2, S 3.2.3).
fn shifted(from: u32, c: u8) -> u32 {
    (from + u32::from(c & 1) + 1) % 3
}

/// The characters of ZSCII from 155 when the story has no table of its own (S 3.8.5.3).
pub(crate) const EXTRA: &str = zmachine::UNICODE;

/// What the next Z-character continues.
enum Pending {
    Nothing,
    Abbreviation(u32),
    High,
    Low(u16),
}

/// Text in the bytes of a memory.
#[derive(Clone, Copy)]
pub(crate) struct Text<'a> {
    pub memory: Memory<'a>,
    pub layout: &'a Layout,
}

impl Story {
    pub(crate) fn texts(&self) -> Text<'_> {
        Text {
            memory: self.memory(),
            layout: &self.layout,
        }
    }

    /// The text at an address and the address after it.
    pub fn text(&self, address: u32) -> Result<(String, u32), Error> {
        let mut out = String::new();
        let end = self
            .texts()
            .expand(self.memory(), address, u32::MAX, &mut out)?;
        Ok((out, end))
    }

    /// The words of the text at an address as the file has them, to the one that ends it.
    pub fn words(&self, address: u32) -> Result<Vec<u16>, Error> {
        let memory = self.memory();
        let end = text_end(memory, address)?;
        (address..end)
            .step_by(2)
            .map(|at| memory.word(at))
            .collect()
    }

    /// The text of a dictionary word, which ends at an address even if no bit says so (S 13.3).
    pub(crate) fn word_text(&self, address: u32, end: u32) -> Result<String, Error> {
        let mut out = String::new();
        self.texts().expand(self.memory(), address, end, &mut out)?;
        Ok(out)
    }

    /// The text of each entry of the abbreviations table.
    pub fn abbreviations(&self) -> Vec<Result<String, Error>> {
        let texts = self.texts();
        let text = |n| {
            let mut out = String::new();
            let mut room = texts.room();
            texts.abbreviation(n, 0, &mut room, &mut out).map(|_| out)
        };
        (0..texts.abbreviations()).map(text).collect()
    }
}

impl Text<'_> {
    /// Append the text at an address, and return the address after it.
    pub fn append(&self, address: u32, out: &mut String) -> Result<u32, Error> {
        self.expand(self.memory, address, u32::MAX, out)
    }

    /// The number of abbreviations that the story has (S 3.3).
    pub fn abbreviations(&self) -> u32 {
        match self.layout.abbreviations {
            0 => 0,
            _ => self.layout.format().abbreviations.into(),
        }
    }

    /// The most abbreviations that one text expands: a text that is not in an abbreviation names
    /// at most 3 in 2 words.
    fn room(&self) -> u32 {
        self.layout.length / 4 * 3
    }

    /// The addresses of the abbreviations and of what else gives text its meaning, with sizes.
    pub fn tables(&self) -> impl Iterator<Item = (u32, u32)> {
        let layout = *self.layout;
        let size = |at| match at {
            0 => 0,
            at => 1 + 2 * self.memory.byte(at).map_or(0, u32::from),
        };
        let count = self.abbreviations();
        let letters = match layout.alphabet {
            0 => 0,
            _ => layout.format().alphabet.len() as u32,
        };
        let fixed = [
            (layout.abbreviations, 2 * count),
            (layout.alphabet, letters),
            (layout.unicode, size(layout.unicode)),
        ];
        let entry = move |n| {
            let at = 2 * u32::from(self.memory.word(layout.abbreviations + 2 * n).ok()?);
            Some((at, text_end(self.memory, at).ok()? - at))
        };
        fixed.into_iter().chain((0..count).filter_map(entry))
    }

    /// Append an abbreviation that `depth` others contain. One that contains one is against S 3.3.1
    /// and in published stories, and a chain of more than there are contains one twice.
    fn abbreviation(
        &self,
        number: u32,
        depth: u32,
        room: &mut u32,
        out: &mut String,
    ) -> Result<u32, Error> {
        let table = self.layout.abbreviations;
        let address = 2 * u32::from(self.memory.word(table + 2 * number)?);
        if depth >= self.layout.format().abbreviations.into() {
            return Err(ErrorKind::Abbreviation.at(address));
        }
        *room = room.checked_sub(1).ok_or(ErrorKind::Text.at(address))?;
        self.walk(self.memory, address, u32::MAX, depth + 1, room, out)
    }

    /// Append the text at an address, and return the address after it. It ends with the word that
    /// says so, or at `end`.
    pub(crate) fn expand(
        &self,
        bound: Memory,
        at: u32,
        end: u32,
        out: &mut String,
    ) -> Result<u32, Error> {
        self.walk(bound, at, end, 0, &mut self.room(), out)
    }

    fn walk(
        &self,
        bound: Memory,
        mut at: u32,
        end: u32,
        depth: u32,
        room: &mut u32,
        out: &mut String,
    ) -> Result<u32, Error> {
        let form = self.layout.format();
        let banks = form.abbreviations / 32;
        let mut pending = Pending::Nothing;
        let mut locked = 0;
        let mut alphabet = 0;
        loop {
            let word = bound.word(at)?;
            for shift in [10, 5, 0] {
                let c = (word >> shift & 31) as u8;
                let current = std::mem::replace(&mut alphabet, locked);
                pending = match (pending, c) {
                    (Pending::Abbreviation(z), x) => {
                        self.abbreviation(32 * (z - 1) + u32::from(x), depth, room, out)?;
                        // Text without abbreviations has at most 3 characters of 3 bytes in a word.
                        if out.len() as u64 > u64::from(self.layout.length) / 2 * 9 {
                            return Err(ErrorKind::Text.at(at));
                        }
                        Pending::Nothing
                    }
                    (Pending::High, high) => Pending::Low(u16::from(high) << 5),
                    // Infocom embedded tabs in early texts before V6 defined tab output.
                    (Pending::Low(0), 9) if self.layout.version <= 4 => {
                        out.push('\t');
                        Pending::Nothing
                    }
                    (Pending::Low(high), low) => {
                        self.push(high | u16::from(low), out)?;
                        Pending::Nothing
                    }
                    (Pending::Nothing, zmachine::ZCHAR_SPACE) => {
                        out.push(' ');
                        Pending::Nothing
                    }
                    (Pending::Nothing, zmachine::ZCHAR_NEWLINE_V1) if form.number == 1 => {
                        out.push('\n');
                        Pending::Nothing
                    }
                    (Pending::Nothing, _) if c <= banks => Pending::Abbreviation(c.into()),
                    (Pending::Nothing, ..zmachine::ZCHAR_LETTER) => {
                        alphabet = shifted(locked, c);
                        if form.shift_lock && c >= zmachine::ZCHAR_SHIFT {
                            locked = alphabet;
                        }
                        Pending::Nothing
                    }
                    (Pending::Nothing, zmachine::ZCHAR_ESCAPE) if current == 2 => Pending::High,
                    (Pending::Nothing, _) => {
                        let index = LETTERS * current + u32::from(c - zmachine::ZCHAR_LETTER);
                        let zscii = match self.layout.alphabet {
                            table if table != 0 && index != AFTER_ESCAPE => {
                                self.memory.byte(table + index)?
                            }
                            _ => form.alphabet[index as usize],
                        };
                        self.push(zscii.into(), out)?;
                        Pending::Nothing
                    }
                };
            }
            at += 2;
            if word & zmachine::TEXT_END != 0 || at >= end {
                return Ok(at);
            }
        }
    }

    /// Append a ZSCII character (S 3.8). One that is not defined for output becomes U+FFFD.
    fn push(&self, zscii: u16, out: &mut String) -> Result<(), Error> {
        out.extend(self.char(zscii)?);
        Ok(())
    }

    /// The character that a ZSCII code prints, if any.
    pub fn char(&self, zscii: u16) -> Result<Option<char>, Error> {
        let extra = u32::from(zscii).wrapping_sub(155);
        Ok(Some(match zscii {
            0 => return Ok(None),
            13 => '\n',
            9 if self.layout.version == 6 => '\t',
            11 if self.layout.version == 6 => ' ',
            32..=126 => char::from(zscii as u8),
            155..=251 => self.extra(extra)?.unwrap_or(char::REPLACEMENT_CHARACTER),
            _ => char::REPLACEMENT_CHARACTER,
        }))
    }

    /// The ZSCII code that prints a character.
    pub fn zscii(&self, c: char) -> Option<u8> {
        match c {
            '\n' => Some(13),
            '\t' if self.layout.version == 6 => Some(9),
            ' '..='~' => Some(c as u8),
            _ if c.is_ascii() => None,
            _ => (155..=251).find(|&z| self.extra(u32::from(z) - 155) == Ok(Some(c))),
        }
    }

    fn extra(&self, index: u32) -> Result<Option<char>, Error> {
        let table = self.layout.unicode;
        if table == 0 {
            return Ok(EXTRA.chars().nth(index as usize));
        }
        if index >= u32::from(self.memory.byte(table)?) {
            return Ok(None);
        }
        let code = self.memory.word(table + 1 + 2 * index)?;
        Ok(char::from_u32(code.into()))
    }

    /// The Z-character of a ZSCII code and its alphabet, unless it needs an escape. The first two
    /// of the last alphabet are the escape and the newline.
    fn place(&self, zscii: u8) -> Option<(u8, u8)> {
        let index = match self.layout.alphabet {
            0 => Some(PLACES[usize::from(self.layout.version) - 1][usize::from(zscii)])
                .filter(|&n| n != NOWHERE),
            table => {
                let entry = |n: &u8| self.memory.byte(table + u32::from(*n)) == Ok(zscii);
                (0..ESCAPE as u8)
                    .chain(AFTER_ESCAPE as u8 + 1..78)
                    .find(entry)
            }
        }?;
        Some((
            index / LETTERS as u8,
            index % LETTERS as u8 + zmachine::ZCHAR_LETTER,
        ))
    }

    /// The alphabet of a ZSCII code, its Z-characters there and how many they are. A space is in
    /// all alphabets, and what is in none is an escape in the last.
    fn letter(&self, zscii: u8) -> (Option<u8>, [u8; 3], usize) {
        match (zscii, self.place(zscii)) {
            (b' ', _) => (None, [zmachine::ZCHAR_SPACE; 3], 1),
            (_, Some((alphabet, c))) => (Some(alphabet), [c, 0, 0], 1),
            (_, None) => {
                let escape = zmachine::ZCHAR_ESCAPE;
                (Some(2), [escape, zscii >> 5, zscii & 31], 3)
            }
        }
    }

    /// Text as dictionaries hold it (S 3.7), in the first 4 bytes to version 3 and in 6 later. A
    /// shift locks where the version has locks and the next character is of the same alphabet
    /// (S 3.7.1).
    pub fn encode(&self, text: &[u8]) -> [u8; WORD / 3 * 2] {
        let mut codes = [zmachine::ZCHAR_PAD; WORD];
        let form = self.layout.format();
        let size = usize::from(form.word_zchars);
        let mut at = 0;
        let mut push = |c: u8| {
            if at < size {
                codes[at] = c;
                at += 1;
            }
        };
        let mut locked = 0;
        for (n, &zscii) in text.iter().enumerate() {
            let (alphabet, code, count) = self.letter(zscii);
            if let Some(alphabet) = alphabet.filter(|&a| a != locked) {
                let next = text.get(n + 1).and_then(|&next| self.letter(next).0);
                let locks = form.shift_lock && next == Some(alphabet);
                let first = match form.shift_lock && !locks {
                    true => zmachine::ZCHAR_SHIFT_V1,
                    false => zmachine::ZCHAR_SHIFT,
                };
                push(first + (3 + alphabet - locked) % 3 - 1);
                if locks {
                    locked = alphabet;
                }
            }
            code[..count].iter().for_each(|&c| push(c));
        }
        let mut out = [0; WORD / 3 * 2];
        for (word, codes) in out.chunks_mut(2).zip(codes[..size].chunks(3)) {
            let packed = codes.iter().fold(0, |w, &c| w << 5 | u16::from(c));
            word.copy_from_slice(&packed.to_be_bytes());
        }
        out[size / 3 * 2 - 2] |= 0x80;
        out
    }
}
