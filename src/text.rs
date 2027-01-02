//! Text (S 3).
use crate::{
    Story,
    layout::{Error, ErrorKind, Layout, Memory},
};
use retrochipmap::zmachine;

/// The number of abbreviations (S 3.3).
pub(crate) const ABBREVIATIONS: u32 = zmachine::VERSIONS[2].abbreviations as u32;

/// The alphabets (S 3.5.3). The first two characters of the last have their own rules.
const ALPHABETS: &[u8; 78] = &zmachine::ALPHABET_V2;

/// The Z-characters of a dictionary word from version 4 (S 3.7).
const WORD: usize = zmachine::VERSIONS[3].word_zchars as usize;

const NOWHERE: u8 = u8::MAX;

/// The place of each ZSCII code in `ALPHABETS`, apart from the escape and the newline.
const PLACES: [u8; 256] = {
    let mut places = [NOWHERE; 256];
    let mut n = ALPHABETS.len();
    while n > 0 {
        n -= 1;
        if n != 52 && n != 53 {
            places[ALPHABETS[n] as usize] = n as u8;
        }
    }
    places
};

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
            .expand(self.memory(), address, u32::MAX, true, &mut out)?;
        Ok((out, end))
    }

    /// The text of a dictionary word, which ends at an address even if no bit says so (S 13.3).
    pub(crate) fn word_text(&self, address: u32, end: u32) -> Result<String, Error> {
        let mut out = String::new();
        self.texts()
            .expand(self.memory(), address, end, true, &mut out)?;
        Ok(out)
    }

    /// The texts of the abbreviations table.
    pub fn abbreviations(&self) -> Result<Vec<String>, Error> {
        let count = if self.layout.abbreviations == 0 {
            0
        } else {
            ABBREVIATIONS
        };
        let text = |n| {
            let mut out = String::new();
            self.texts().abbreviation(n, &mut out).map(|_| out)
        };
        (0..count).map(text).collect()
    }
}

impl Text<'_> {
    /// Append the text at an address, and return the address after it.
    pub fn append(&self, address: u32, out: &mut String) -> Result<u32, Error> {
        self.expand(self.memory, address, u32::MAX, true, out)
    }

    /// The addresses of the abbreviations and of what else gives text its meaning, with sizes.
    pub fn tables(&self) -> impl Iterator<Item = (u32, u32)> {
        let layout = *self.layout;
        let size = |at| match at {
            0 => 0,
            at => 1 + 2 * self.memory.byte(at).map_or(0, u32::from),
        };
        let fixed = [
            (layout.abbreviations, 2 * ABBREVIATIONS),
            (
                layout.alphabet,
                if layout.alphabet == 0 {
                    0
                } else {
                    ALPHABETS.len() as u32
                },
            ),
            (layout.unicode, size(layout.unicode)),
        ];
        let entry = move |n| {
            let at = 2 * u32::from(self.memory.word(layout.abbreviations + 2 * n).ok()?);
            let end = self.expand(self.memory, at, u32::MAX, false, &mut String::new());
            Some((at, end.ok()? - at))
        };
        fixed
            .into_iter()
            .chain((0..ABBREVIATIONS).filter_map(entry))
    }

    fn abbreviation(&self, number: u32, out: &mut String) -> Result<u32, Error> {
        let table = self.layout.abbreviations;
        let address = self.memory.word(table + 2 * number)?;
        self.expand(self.memory, 2 * u32::from(address), u32::MAX, false, out)
    }

    /// Append the text at an address, and return the address after it. It ends with the word that
    /// says so, or at `end`.
    pub(crate) fn expand(
        &self,
        bound: Memory,
        mut at: u32,
        end: u32,
        abbreviations: bool,
        out: &mut String,
    ) -> Result<u32, Error> {
        let mut pending = Pending::Nothing;
        let mut alphabet = 0;
        loop {
            let word = bound.word(at)?;
            for shift in [10, 5, 0] {
                let c = word >> shift & 31;
                let current = std::mem::take(&mut alphabet);
                pending = match (pending, c) {
                    (Pending::Abbreviation(z), x) => {
                        self.abbreviation(32 * (z - 1) + u32::from(x), out)?;
                        // Text without abbreviations has at most 3 characters of 3 bytes in a word.
                        if out.len() as u64 > u64::from(self.layout.length) / 2 * 9 {
                            return Err(ErrorKind::Text.at(at));
                        }
                        Pending::Nothing
                    }
                    (Pending::High, high) => Pending::Low(high << 5),
                    // Infocom embedded tabs in early texts before V6 defined tab output.
                    (Pending::Low(0), 9) if self.layout.version <= 4 => {
                        out.push('\t');
                        Pending::Nothing
                    }
                    (Pending::Low(high), low) => {
                        self.push(high | low, out)?;
                        Pending::Nothing
                    }
                    (Pending::Nothing, 0) => {
                        out.push(' ');
                        Pending::Nothing
                    }
                    (Pending::Nothing, 1..=3) if !abbreviations => {
                        return Err(ErrorKind::Abbreviation.at(at));
                    }
                    (Pending::Nothing, 1..=3) => Pending::Abbreviation(c.into()),
                    (Pending::Nothing, 4 | 5) => {
                        alphabet = u32::from(c - 3);
                        Pending::Nothing
                    }
                    (Pending::Nothing, 6) if current == 2 => Pending::High,
                    (Pending::Nothing, 7) if current == 2 => {
                        out.push('\n');
                        Pending::Nothing
                    }
                    (Pending::Nothing, _) => {
                        let index = 26 * current + u32::from(c) - 6;
                        let zscii = match self.layout.alphabet {
                            0 => ALPHABETS[index as usize],
                            table => self.memory.byte(table + index)?,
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
            0 => Some(PLACES[usize::from(zscii)]).filter(|&n| n != NOWHERE),
            table => {
                let entry = |n: &u8| self.memory.byte(table + u32::from(*n)) == Ok(zscii);
                (0..52).chain(54..78).find(entry)
            }
        }?;
        Some((index / 26, index % 26 + 6))
    }

    /// Text as dictionaries hold it (S 3.7), in the first 4 bytes in version 3 and in 6 later.
    pub fn encode(&self, text: &[u8]) -> [u8; WORD / 3 * 2] {
        let mut codes = [zmachine::ZCHAR_PAD; WORD];
        let size = usize::from(self.layout.format().word_zchars);
        let mut at = 0;
        for &zscii in text {
            let (code, count) = match (zscii, self.place(zscii)) {
                (b' ', _) => ([0; 4], 1),
                (_, Some((0, c))) => ([c, 0, 0, 0], 1),
                (_, Some((alphabet, c))) => ([3 + alphabet, c, 0, 0], 2),
                (_, None) => ([5, 6, zscii >> 5, zscii & 31], 4),
            };
            for &c in &code[..count] {
                if at < size {
                    codes[at] = c;
                    at += 1;
                }
            }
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
