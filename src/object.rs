//! The object table (S 12).
use crate::{FaultKind, Machine, Observer, Story, layout::Error, machine::Step};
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

/// The bytes of an object table.
pub(crate) struct ObjectTable {
    /// The defaults and the entries.
    pub entries: (u32, u32),
    /// The table of each object with its short name and properties.
    pub properties: Vec<(u32, u32)>,
}

impl Story {
    /// Where the objects are.
    pub(crate) fn object_table(&self, objects: &[Object]) -> Result<ObjectTable, Error> {
        let start = self.layout.objects;
        let (defaults, size) = match self.layout.version {
            3 => (62, 9),
            _ => (126, 14),
        };
        let entry = |n: usize| start + defaults + n as u32 * size;
        let table = |(n, object): (usize, &Object)| {
            let from = u32::from(self.memory().word(entry(n + 1) - 2)?);
            let last = object.properties.last();
            let end = match last {
                Some(p) => p.address + p.data.len() as u32,
                None => from + 1 + 2 * u32::from(self.memory().byte(from)?),
            };
            Ok((from, end + 1))
        };
        Ok(ObjectTable {
            entries: (start, entry(objects.len())),
            properties: objects
                .iter()
                .enumerate()
                .map(table)
                .collect::<Result<_, _>>()?,
        })
    }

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

/// The places of relatives in an object entry.
#[derive(Clone, Copy)]
pub(crate) enum Relative {
    Parent,
    Sibling,
    Child,
}

/// Objects as instructions use them. The relatives of object 0 are 0, and it has no attributes and
/// no properties. Attributes out of range are never set.
impl Machine {
    /// The address of a byte of an object entry. It wraps like that of other tables, as a published
    /// story asks for a property of what is no object (docs/vm.md, rule 12).
    #[inline(always)]
    fn entry(&self, object: u16, place: u32) -> u16 {
        let (defaults, size) = match self.layout.version {
            3 => (62, 9),
            _ => (126, 14),
        };
        (self.layout.objects + defaults + u32::from(object) * size - size + place) as u16
    }

    /// The address of a relative of an object.
    #[inline(always)]
    fn relative_place(&self, object: u16, which: Relative) -> u16 {
        match self.layout.version {
            3 => self.entry(object, 4 + which as u32),
            _ => self.entry(object, 6 + 2 * which as u32),
        }
    }

    #[inline(always)]
    pub(crate) fn relative<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        which: Relative,
    ) -> Step<u16> {
        if object == 0 {
            return Ok(0);
        }
        let at = self.relative_place(object, which);
        match self.layout.version {
            3 => Ok(self.byte(o, at)?.into()),
            _ => self.word(o, at),
        }
    }

    pub(crate) fn relate<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        which: Relative,
        other: u16,
    ) -> Step<()> {
        let at = self.relative_place(object, which);
        match self.layout.version {
            3 => self.set_byte(o, at, other as u8),
            _ => self.set_word(o, at, other),
        }
    }

    /// Take an object from its parent.
    pub(crate) fn remove<O: Observer>(&mut self, o: &mut O, object: u16) -> Step<()> {
        let parent = self.relative(o, object, Relative::Parent)?;
        if parent == 0 {
            return Ok(());
        }
        let next = self.relative(o, object, Relative::Sibling)?;
        let mut other = self.relative(o, parent, Relative::Child)?;
        if other == object {
            self.relate(o, parent, Relative::Child, next)?;
        } else {
            // There are fewer objects than numbers, so a longer list is a loop.
            for _ in 0..=u16::MAX {
                let after = self.relative(o, other, Relative::Sibling)?;
                if after == object {
                    self.relate(o, other, Relative::Sibling, next)?;
                }
                other = after;
                if other == object || other == 0 {
                    break;
                }
            }
            if other != object && other != 0 {
                return Err(self.fault(FaultKind::Tree));
            }
        }
        self.relate(o, object, Relative::Parent, 0)?;
        self.relate(o, object, Relative::Sibling, 0)
    }

    /// Whether there is such an object and such an attribute.
    #[inline(always)]
    fn has_attributes(&self, object: u16, attribute: u16) -> bool {
        object != 0 && attribute < if self.layout.version == 3 { 32 } else { 48 }
    }

    /// The address and the bit of an attribute.
    #[inline(always)]
    fn attribute_place(&self, object: u16, attribute: u16) -> (u16, u8) {
        let at = self.entry(object, u32::from(attribute / 8));
        (at, 0x80 >> (attribute % 8))
    }

    #[inline(always)]
    pub(crate) fn attribute<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
    ) -> Step<bool> {
        if !self.has_attributes(object, number) {
            return Ok(false);
        }
        let (at, bit) = self.attribute_place(object, number);
        Ok(self.byte(o, at)? & bit != 0)
    }

    pub(crate) fn set_attribute<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
        on: bool,
    ) -> Step<()> {
        if !self.has_attributes(object, number) {
            return Ok(());
        }
        let (at, bit) = self.attribute_place(object, number);
        let old = self.byte(o, at)?;
        self.set_byte(o, at, if on { old | bit } else { old & !bit })
    }

    /// The address of the property table of an object.
    #[inline(always)]
    pub(crate) fn properties_of<O: Observer>(&mut self, o: &mut O, object: u16) -> Step<u16> {
        let place = if self.layout.version == 3 { 7 } else { 12 };
        self.word(o, self.entry(object, place))
    }

    /// The number of the property at an address, the address of its data and their size.
    #[inline(always)]
    fn property_at<O: Observer>(&mut self, o: &mut O, at: u16) -> Step<(u16, u16, u16)> {
        let first = u16::from(self.byte(o, at)?);
        let data = at.wrapping_add(1);
        Ok(match self.layout.version {
            3 => (first & 31, data, (first >> 5) + 1),
            _ if first & 0x80 == 0 => (first & 63, data, (first >> 6) + 1),
            _ => {
                let size = long_size(self.byte(o, data)?);
                (first & 63, at.wrapping_add(2), size)
            }
        })
    }

    /// The address and the size of the data of a property, or the number that is in its place.
    #[inline(always)]
    fn search<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
    ) -> Step<Result<(u16, u16), u16>> {
        let table = self.properties_of(o, object)?;
        let name = u32::from(self.byte(o, table)?);
        let mut at = self.address(u32::from(table) + 1 + 2 * name)?;
        loop {
            let (found, data, size) = self.property_at(o, at)?;
            // Numbers descend and 0 ends the list.
            if found <= number {
                return Ok(match found == number && found != 0 {
                    true => Ok((data, size)),
                    false => Err(found),
                });
            }
            at = self.address(u32::from(data) + u32::from(size))?;
        }
    }

    /// The address and the size of the data of a property.
    #[inline(always)]
    pub(crate) fn property<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
    ) -> Step<Option<(u16, u16)>> {
        match object {
            0 => Ok(None),
            _ => Ok(self.search(o, object, number)?.ok()),
        }
    }

    #[inline(always)]
    pub(crate) fn property_value<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
    ) -> Step<u16> {
        match self.property(o, object, number)? {
            Some((at, 1)) => Ok(self.byte(o, at)?.into()),
            Some((at, _)) => self.word(o, at),
            None if object == 0 => Ok(0),
            None => {
                let end = self.layout.objects + 2 * u32::from(number);
                let at = self.address(end.wrapping_sub(2))?;
                self.word(o, at)
            }
        }
    }

    pub(crate) fn next_property<O: Observer>(
        &mut self,
        o: &mut O,
        object: u16,
        number: u16,
    ) -> Step<u16> {
        match (object, number) {
            (0, _) => Ok(0),
            // No number is as large, so the first is in its place.
            (_, 0) => Ok(self.search(o, object, u16::MAX)?.err().unwrap_or(0)),
            _ => {
                let found = self.search(o, object, number)?;
                let (at, size) = self.check(found.ok(), FaultKind::Property)?;
                let next = self.address(u32::from(at) + u32::from(size))?;
                Ok(self.property_at(o, next)?.0)
            }
        }
    }

    /// The size of the property with its data at an address, and 0 for address 0.
    pub(crate) fn property_size<O: Observer>(&mut self, o: &mut O, data: u16) -> Step<u16> {
        if data == 0 {
            return Ok(0);
        }
        let before = self.byte(o, data - 1)?;
        Ok(match self.layout.version {
            3 => u16::from(before >> 5) + 1,
            _ if before & 0x80 == 0 => u16::from(before >> 6) + 1,
            _ => long_size(before),
        })
    }
}

/// The size in the second byte before a property (S 12.4.2.1).
fn long_size(byte: u8) -> u16 {
    match byte & 63 {
        0 => 64,
        size => size.into(),
    }
}
