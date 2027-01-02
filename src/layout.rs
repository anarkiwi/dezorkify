//! The header, packed addresses and checked reads.
use retrochipmap::{ZVersion, zmachine};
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
    #[error("an abbreviation contains itself")]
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
pub(crate) const HEADER: u32 = zmachine::HEADER_BYTES;

/// The first version whose header has a field at an address (S 11.1).
const fn since(at: u32) -> u8 {
    let mut n = 0;
    while n < zmachine::HEADER_FIELDS.len() {
        let (_, address, _, first) = zmachine::HEADER_FIELDS[n];
        if address == at {
            return first;
        }
        n += 1;
    }
    panic!("the header has no such field")
}

/// The word of a field of the header, which is 0 in a version without the field.
pub(crate) fn field(memory: Memory, version: u8, at: u32) -> Result<u32, Error> {
    match version >= since(at) {
        true => memory.word(at).map(u32::from),
        false => Ok(0),
    }
}

impl Layout {
    pub(crate) fn new(bytes: &[u8]) -> Result<Layout, Error> {
        let file = Memory { copy: &[], bytes };
        let version = file.byte(0)?;
        let Some(form) = zmachine::version(version) else {
            return Err(ErrorKind::Version(version).at(0));
        };
        file.slice(0, HEADER)?;
        let word = |at| field(file, version, at);
        let at = zmachine::HEADER_LENGTH;
        let size = u32::try_from(bytes.len()).map_err(|_| ErrorKind::Length.at(at))?;
        let length = match word(at)? * u32::from(form.length_scale) {
            0 => size,
            n if (HEADER..=size).contains(&n) => n,
            _ => return Err(ErrorKind::Length.at(at)),
        };
        let offset = |at| match form.packed_offsets {
            true => Ok(8 * word(at)?),
            false => Ok(0),
        };
        let mut layout = Layout {
            version,
            length,
            initial_pc: word(zmachine::HEADER_INITIAL_PC)?,
            high: word(zmachine::HEADER_HIGH_MEMORY)?,
            static_base: word(zmachine::HEADER_STATIC_MEMORY)?,
            dictionary: word(zmachine::HEADER_DICTIONARY)?,
            objects: word(zmachine::HEADER_OBJECTS)?,
            globals: word(zmachine::HEADER_GLOBALS)?,
            abbreviations: word(zmachine::HEADER_ABBREVIATIONS)?,
            alphabet: 0,
            unicode: 0,
            scale: form.packed_scale.into(),
            routines: offset(zmachine::HEADER_ROUTINES_OFFSET)?,
            strings: offset(zmachine::HEADER_STRINGS_OFFSET)?,
        };
        if form.packed_main {
            layout.initial_pc = layout.routine(layout.initial_pc as u16) + 1;
        }
        if form.own_tables {
            layout.alphabet = word(zmachine::HEADER_ALPHABET)?;
            let extension = word(zmachine::HEADER_EXTENSION)?;
            let table = zmachine::EXTENSION_UNICODE;
            let entry = |at| file.word(at).map(u32::from);
            if extension != 0 && entry(extension)? >= table {
                layout.unicode = entry(extension + 2 * table)?;
            }
        }
        Ok(layout)
    }

    /// What the version fixes of the format.
    pub(crate) fn format(&self) -> ZVersion {
        zmachine::VERSIONS[usize::from(self.version) - 1]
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
        if locals > zmachine::ROUTINE_LOCALS.into() {
            return Err(ErrorKind::Locals.at(address));
        }
        let values = if self.format().local_values {
            2 * locals
        } else {
            0
        };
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
