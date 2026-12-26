//! The dictionary (S 13).
use crate::{
    Story,
    layout::{Error, ErrorKind},
};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Word {
    pub address: u32,
    pub text: String,
    pub data: Vec<u8>,
}

impl Story {
    /// The words in the order of the file. A negative count marks entries that are not sorted.
    pub fn dictionary(&self) -> Result<Vec<Word>, Error> {
        let memory = self.memory();
        let start = self.layout.dictionary;
        let at = start + 1 + u32::from(memory.byte(start)?);
        let size = u32::from(memory.byte(at)?);
        let count = u32::from((memory.word(at + 1)? as i16).unsigned_abs());
        let encoded = if self.layout.version == 3 { 4 } else { 6 };
        if count > 0 && size < encoded {
            return Err(ErrorKind::Entry.at(at));
        }
        memory.slice(at + 3, count * size)?;
        let word = |n| {
            let address = at + 3 + n * size;
            let end = address + encoded;
            Ok(Word {
                address,
                text: self.text_in(memory.until(end), address)?.0,
                data: memory.slice(end, size - encoded)?.to_vec(),
            })
        };
        (0..count).map(word).collect()
    }
}
