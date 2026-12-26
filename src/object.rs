//! The object table (S 12).
use crate::{Story, layout::Error};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Object {
    pub id: u16,
    pub name: String,
    pub parent: u16,
    pub sibling: u16,
    pub child: u16,
    pub attributes: Vec<u8>,
    pub properties: Vec<Property>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Property {
    pub id: u8,
    /// The address of the data.
    pub address: u32,
    pub data: Vec<u8>,
}

impl Story {
    /// The objects. Entries end where the lowest property table begins, or static memory.
    pub fn objects(&self) -> Result<Vec<Object>, Error> {
        let memory = self.memory();
        // The words of defaults, the bytes of attributes and the bytes of an object number.
        let (defaults, flags, link) = match self.layout.version {
            3 => (31, 4, 1),
            _ => (63, 6, 2),
        };
        let size = flags + 3 * link + 2;
        let mut at = self.layout.objects + 2 * defaults;
        let mut end = self.layout.static_base;
        let mut objects = Vec::new();
        while at + size <= end {
            let table = u32::from(memory.word(at + size - 2)?);
            end = end.min(table);
            if at + size > end {
                break;
            }
            let relative = |n| match link {
                1 => memory.byte(at + flags + n).map(u16::from),
                _ => memory.word(at + flags + 2 * n),
            };
            let bits = memory.slice(at, flags)?;
            let set = |&n: &u8| bits[usize::from(n / 8)] & 0x80 >> (n % 8) != 0;
            let (name, properties) = self.properties(table)?;
            objects.push(Object {
                id: objects.len() as u16 + 1,
                name,
                parent: relative(0)?,
                sibling: relative(1)?,
                child: relative(2)?,
                attributes: (0..8 * flags as u8).filter(set).collect(),
                properties,
            });
            at += size;
        }
        Ok(objects)
    }

    /// The short name and the properties in the table at an address (S 12.4). Numbers descend, so
    /// a list ends at the first that does not, as it does at 0.
    fn properties(&self, table: u32) -> Result<(String, Vec<Property>), Error> {
        let memory = self.memory();
        let mut at = table + 1 + 2 * u32::from(memory.byte(table)?);
        let name = match at - table {
            1 => String::new(),
            _ => self.text_in(memory.until(at), table + 1)?.0,
        };
        let mut properties: Vec<Property> = Vec::new();
        loop {
            let first = memory.byte(at)?;
            let id = first & if self.layout.version == 3 { 31 } else { 63 };
            if id == 0 || properties.last().is_some_and(|p| p.id <= id) {
                return Ok((name, properties));
            }
            let (size, head) = match (self.layout.version, first >> 6) {
                (3, _) => ((first >> 5) + 1, 1),
                (_, bits @ (0 | 1)) => (bits + 1, 1),
                _ => match memory.byte(at + 1)? & 63 {
                    0 => (64, 2),
                    size => (size, 2),
                },
            };
            let address = at + head;
            let data = memory.slice(address, size.into())?.to_vec();
            properties.push(Property { id, address, data });
            at = address + u32::from(size);
        }
    }
}
