//! Text (S 3).
use crate::{
    Story,
    layout::{Error, ErrorKind, Memory},
};

/// The number of abbreviations (S 3.3).
const ABBREVIATIONS: u32 = 96;

/// The alphabets (S 3.5.3). The first two characters of the last have their own rules.
const ALPHABETS: &[u8; 78] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ  0123456789.,!?_#'\"/\\-:()";

/// The characters of ZSCII from 155 when the story has no table of its own (S 3.8.5.3).
const EXTRA: &str = "äöüÄÖÜß»«ëïÿËÏáéíóúýÁÉÍÓÚÝàèìòùÀÈÌÒÙâêîôûÂÊÎÔÛåÅøØãñõÃÑÕæÆçÇþðÞÐ£œŒ¡¿";

/// What the next Z-character continues.
enum Pending {
    Nothing,
    Abbreviation(u32),
    High,
    Low(u16),
}

impl Story {
    /// The text at an address and the address after it.
    pub fn text(&self, address: u32) -> Result<(String, u32), Error> {
        self.text_in(self.memory(), address)
    }

    /// The text at an address of a memory with an earlier end.
    pub(crate) fn text_in(&self, bound: Memory, address: u32) -> Result<(String, u32), Error> {
        let mut out = String::new();
        let end = self.expand(bound, address, true, &mut out)?;
        Ok((out, end))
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
            self.abbreviation(n, &mut out).map(|_| out)
        };
        (0..count).map(text).collect()
    }

    fn abbreviation(&self, number: u32, out: &mut String) -> Result<u32, Error> {
        let memory = self.memory();
        let address = memory.word(self.layout.abbreviations + 2 * number)?;
        self.expand(memory, 2 * u32::from(address), false, out)
    }

    /// Append the text at an address, and return the address after it.
    fn expand(
        &self,
        bound: Memory,
        mut at: u32,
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
                            table => self.memory().byte(table + index)?,
                        };
                        self.push(zscii.into(), out)?;
                        Pending::Nothing
                    }
                };
            }
            at += 2;
            if word & 0x8000 != 0 {
                return Ok(at);
            }
        }
    }

    /// Append a ZSCII character (S 3.8). One that is not defined for output becomes U+FFFD.
    fn push(&self, zscii: u16, out: &mut String) -> Result<(), Error> {
        let extra = u32::from(zscii).wrapping_sub(155);
        out.push(match zscii {
            0 => return Ok(()),
            13 => '\n',
            9 if self.layout.version == 6 => '\t',
            11 if self.layout.version == 6 => ' ',
            32..=126 => char::from(zscii as u8),
            155..=251 => self.extra(extra)?.unwrap_or(char::REPLACEMENT_CHARACTER),
            _ => char::REPLACEMENT_CHARACTER,
        });
        Ok(())
    }

    fn extra(&self, index: u32) -> Result<Option<char>, Error> {
        let table = self.layout.unicode;
        if table == 0 {
            return Ok(EXTRA.chars().nth(index as usize));
        }
        if index >= u32::from(self.memory().byte(table)?) {
            return Ok(None);
        }
        let code = self.memory().word(table + 1 + 2 * index)?;
        Ok(char::from_u32(code.into()))
    }
}
