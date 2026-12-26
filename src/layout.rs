//! The header, packed addresses and checked reads.
use thiserror::Error as ThisError;

/// What is wrong, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ThisError)]
#[error("address {address:x}: {kind}")]
pub struct Error {
    pub address: u32,
    pub kind: ErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, ThisError)]
pub enum ErrorKind {
    #[error("the story ends here")]
    End,
    #[error("version {0} is not supported")]
    Version(u8),
    #[error("the length in the header does not fit the file")]
    Length,
    #[error("the version has no such opcode")]
    Opcode,
    #[error("an operand follows an omitted one")]
    Omitted,
    #[error("wrong number of operands")]
    Operands,
    #[error("the target is not an address")]
    Target,
    #[error("a routine has at most 15 locals")]
    Locals,
    #[error("an abbreviation is inside an abbreviation")]
    Abbreviation,
    #[error("the text is longer than the story can hold")]
    Text,
    #[error("a dictionary entry is shorter than its text")]
    Entry,
}

impl ErrorKind {
    pub(crate) fn at(self, address: u32) -> Error {
        Error {
            address,
            kind: self,
        }
    }
}

/// Bytes that every read checks. The first of them can have a copy that is read in their place.
#[derive(Clone, Copy)]
pub(crate) struct Memory<'a> {
    copy: &'a [u8],
    bytes: &'a [u8],
}

impl<'a> Memory<'a> {
    pub fn new(bytes: &'a [u8], layout: &Layout) -> Self {
        Memory { copy: &[], bytes }.until(layout.length)
    }

    /// The same bytes with a copy of the first.
    pub fn with(self, copy: &'a [u8]) -> Self {
        Memory { copy, ..self }
    }

    /// The same addresses with an earlier end.
    pub fn until(self, end: u32) -> Self {
        let until = |part: &'a [u8]| part.get(..end as usize).unwrap_or(part);
        Memory {
            copy: until(self.copy),
            bytes: until(self.bytes),
        }
    }

    #[inline]
    pub fn byte(self, at: u32) -> Result<u8, Error> {
        let byte = self.copy.get(at as usize);
        let byte = byte.or_else(|| self.bytes.get(at as usize));
        byte.copied().ok_or(ErrorKind::End.at(at))
    }

    #[inline]
    pub fn word(self, at: u32) -> Result<u16, Error> {
        Ok(u16::from_be_bytes([self.byte(at)?, self.byte(at + 1)?]))
    }

    /// Consecutive bytes, all of them either copied or not.
    pub fn slice(self, at: u32, size: u32) -> Result<&'a [u8], Error> {
        let part = match (at as usize) < self.copy.len() {
            true => self.copy,
            false => self.bytes,
        };
        let bytes = part.get(at as usize..).and_then(|b| b.get(..size as usize));
        bytes.ok_or(ErrorKind::End.at(at.max(part.len() as u32)))
    }
}

/// Where the header places the parts of a story (S 11), and the rules for packed addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub version: u8,
    /// The length in the header in bytes, or the file size when that is 0.
    pub length: u32,
    /// The first instruction.
    pub initial_pc: u32,
    pub high: u32,
    pub static_base: u32,
    pub dictionary: u32,
    pub objects: u32,
    pub globals: u32,
    pub abbreviations: u32,
    /// The alphabet table, or 0.
    pub alphabet: u32,
    /// The Unicode translation table, or 0.
    pub unicode: u32,
    scale: u32,
    routines: u32,
    strings: u32,
}

/// The size of the header.
pub(crate) const HEADER: u32 = 64;

impl Layout {
    pub(crate) fn new(bytes: &[u8]) -> Result<Layout, Error> {
        let file = Memory { copy: &[], bytes };
        let version = file.byte(0)?;
        // The units of packed addresses (S 1.2.3) and of the length (S 11.1.6).
        let (scale, unit) = match version {
            3 => (2, 2),
            4 | 5 => (4, 4),
            6 | 7 => (4, 8),
            8 => (8, 8),
            _ => return Err(ErrorKind::Version(version).at(0)),
        };
        file.slice(0, HEADER)?;
        let word = |at| file.word(at).map(u32::from);
        let size = u32::try_from(bytes.len()).map_err(|_| ErrorKind::Length.at(0x1a))?;
        let length = match word(0x1a)? * unit {
            0 => size,
            n if (HEADER..=size).contains(&n) => n,
            _ => return Err(ErrorKind::Length.at(0x1a)),
        };
        let offset = |at| match version {
            6 | 7 => Ok(8 * word(at)?),
            _ => Ok(0),
        };
        let mut layout = Layout {
            version,
            length,
            initial_pc: word(0x06)?,
            high: word(0x04)?,
            static_base: word(0x0e)?,
            dictionary: word(0x08)?,
            objects: word(0x0a)?,
            globals: word(0x0c)?,
            abbreviations: word(0x18)?,
            alphabet: 0,
            unicode: 0,
            scale,
            routines: offset(0x28)?,
            strings: offset(0x2a)?,
        };
        if version == 6 {
            layout.initial_pc = layout.routine(layout.initial_pc as u16) + 1;
        }
        if version >= 5 {
            layout.alphabet = word(0x34)?;
            let extension = word(0x36)?;
            if extension != 0 && word(extension)? >= 3 {
                layout.unicode = word(extension + 6)?;
            }
        }
        Ok(layout)
    }

    /// The address of a routine (S 1.2.3).
    pub fn routine(&self, packed: u16) -> u32 {
        self.scale * u32::from(packed) + self.routines
    }

    /// The unit of packed addresses and the address of the routine 0.
    pub(crate) fn routine_terms(&self) -> (u32, u32) {
        (self.scale, self.routines)
    }

    /// The address of a string (S 1.2.3).
    pub fn string(&self, packed: u16) -> u32 {
        self.scale * u32::from(packed) + self.strings
    }

    /// The bytes between packed addresses.
    pub(crate) fn unit(&self) -> u32 {
        self.scale
    }

    fn packed(&self, address: u32, base: u32) -> Option<u16> {
        let offset = address.checked_sub(base)?;
        let packed = u16::try_from(offset / self.scale).ok()?;
        (offset % self.scale == 0).then_some(packed)
    }

    pub(crate) fn packed_routine(&self, address: u32) -> Option<u16> {
        self.packed(address, self.routines)
    }

    pub(crate) fn packed_string(&self, address: u32) -> Option<u16> {
        self.packed(address, self.strings)
    }

    /// The first address from `start` that a packed address names as a string, and that packed
    /// address.
    pub(crate) fn string_from(&self, start: u32) -> Option<(u32, u16)> {
        let packed = start.saturating_sub(self.strings).div_ceil(self.scale);
        let packed = u16::try_from(packed).ok()?;
        Some((self.string(packed), packed))
    }

    /// The addresses from `start` that a packed address other than 0 names as a routine.
    pub(crate) fn routines_from(&self, start: u32) -> impl Iterator<Item = u32> + use<> {
        let first = start.saturating_sub(self.routines).div_ceil(self.scale);
        let layout = *self;
        (first.max(1)..=0xffff).map(move |packed| layout.routine(packed as u16))
    }

    /// The first instruction and the number of locals of the routine at an address (S 5.2).
    pub(crate) fn header(&self, memory: Memory, address: u32) -> Result<(u32, u32), Error> {
        let locals = u32::from(memory.byte(address)?);
        if locals > 15 {
            return Err(ErrorKind::Locals.at(address));
        }
        let values = if self.version < 5 { 2 * locals } else { 0 };
        memory.byte(address + values)?;
        Ok((address + 1 + values, locals))
    }

    /// The initial values of the locals of a routine (S 5.2.1).
    pub(crate) fn locals(&self, memory: Memory, address: u32) -> Result<Vec<u16>, Error> {
        let (entry, count) = self.header(memory, address)?;
        let stored = entry > address + 1;
        let value = |n| match stored {
            true => memory.word(address + 1 + 2 * n),
            false => Ok(0),
        };
        (0..count).map(value).collect()
    }
}
