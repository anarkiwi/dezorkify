//! The object table (S 12).
use crate::{
    FaultKind, InputError, Machine, Observer, Program, Snapshot, Story,
    layout::{Error, Memory},
    machine::Step,
    program::WINDOW,
    text::Text,
};
use retrochipmap::{ZVersion, zmachine};
use serde::Serialize;
use std::borrow::Cow;

/// The sizes of the object table of a version (S 12): the defaults, an entry, its attributes and
/// one of its links.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    pub defaults: u32,
    pub entry: u32,
    pub flags: u32,
    pub link: u32,
}

impl Shape {
    const SMALL: Shape = Shape::new(zmachine::VERSIONS[2]);
    const LARGE: Shape = Shape::new(zmachine::VERSIONS[3]);

    const fn new(form: ZVersion) -> Shape {
        Shape {
            defaults: form.defaults_bytes() as u32,
            entry: form.entry_bytes() as u32,
            flags: form.attribute_bytes as u32,
            link: form.link_bytes as u32,
        }
    }

    /// That of a supported version.
    #[inline(always)]
    pub const fn of(version: u8) -> Shape {
        match version {
            ..=3 => Shape::SMALL,
            _ => Shape::LARGE,
        }
    }
}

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
        let table = Table::new(self, self.memory());
        let bytes = |object: &Object| {
            let end = match object.properties.last() {
                Some(p) => p.address + p.data.len() as u32,
                None => table.first(object.id)?,
            };
            Ok((table.properties(object.id)?, end + 1))
        };
        Ok(ObjectTable {
            entries: (self.layout.objects, table.entry(objects.len() as u16 + 1)),
            properties: objects.iter().map(bytes).collect::<Result<_, _>>()?,
        })
    }

    /// The objects. Entries end where the lowest property table begins, or static memory.
    pub fn objects(&self) -> Result<Vec<Object>, Error> {
        let table = Table::new(self, self.memory());
        (1..=table.count()?).map(|id| table.object(id)).collect()
    }
}

/// The object table in a memory.
#[derive(Clone, Copy)]
struct Table<'a> {
    text: Text<'a>,
    shape: Shape,
    /// The bytes of attributes and of an object number.
    flags: u32,
    link: u32,
}

impl<'a> Table<'a> {
    fn new(story: &'a Story, memory: Memory<'a>) -> Self {
        let layout = &story.layout;
        let shape = Shape::of(layout.version);
        let text = Text { memory, layout };
        Table {
            text,
            shape,
            flags: shape.flags,
            link: shape.link,
        }
    }

    /// The bytes of an entry.
    fn size(self) -> u32 {
        self.shape.entry
    }

    /// The address of the entry of an object from 1.
    fn entry(self, id: u16) -> u32 {
        self.text.layout.objects + self.shape.defaults + (u32::from(id) - 1) * self.size()
    }

    fn count(self) -> Result<u16, Error> {
        let mut end = self.text.layout.static_base;
        let mut count = 0;
        while self.entry(count + 1) + self.size() <= end {
            end = end.min(self.properties(count + 1)?);
            count += u16::from(self.entry(count + 1) + self.size() <= end);
        }
        Ok(count)
    }

    fn relative(self, id: u16, which: Relative) -> Result<u16, Error> {
        let at = self.entry(id) + self.flags + self.link * which as u32;
        match self.link {
            1 => self.text.memory.byte(at).map(u16::from),
            _ => self.text.memory.word(at),
        }
    }

    fn attributes(self, id: u16) -> Result<&'a [u8], Error> {
        self.text.memory.slice(self.entry(id), self.flags)
    }

    /// The address of the table with the short name and the properties.
    fn properties(self, id: u16) -> Result<u32, Error> {
        let at = self.entry(id) + self.size() - 2;
        self.text.memory.word(at).map(u32::from)
    }

    /// The address of the first property (S 12.4).
    fn first(self, id: u16) -> Result<u32, Error> {
        let table = self.properties(id)?;
        Ok(table + 1 + 2 * u32::from(self.text.memory.byte(table)?))
    }

    fn name(self, id: u16) -> Result<String, Error> {
        let (from, end) = (self.properties(id)? + 1, self.first(id)?);
        let mut name = String::new();
        if from != end {
            let bound = self.text.memory.until(end);
            self.text.expand(bound, from, u32::MAX, &mut name)?;
        }
        Ok(name)
    }

    /// The number of the property at an address and its data. The number 0 ends a list.
    fn property(self, at: u32) -> Result<(u8, u32, &'a [u8]), Error> {
        let memory = self.text.memory;
        let first = memory.byte(at)?;
        let (id, size, head) = match (self.link, first >> 6) {
            (1, _) => (first & 31, (first >> 5) + 1, 1),
            (_, bits @ (0 | 1)) => (first & 63, bits + 1, 1),
            _ if first & 63 == 0 => (0, 0, 1),
            _ => match memory.byte(at + 1)? & 63 {
                0 => (first & 63, 64, 2),
                size => (first & 63, size, 2),
            },
        };
        let size = if id == 0 { 0 } else { size };
        Ok((id, at + head, memory.slice(at + head, size.into())?))
    }

    /// Lookup returns the first duplicate and scans past the others for lower IDs.
    fn object(self, id: u16) -> Result<Object, Error> {
        let bits = self.attributes(id)?;
        let set = |&n: &u8| bits[usize::from(n / 8)] & 0x80 >> (n % 8) != 0;
        let mut properties: Vec<Property> = Vec::new();
        let mut at = self.first(id)?;
        loop {
            let (number, address, data) = self.property(at)?;
            if number == 0 || properties.last().is_some_and(|p| p.id < number) {
                break;
            }
            at = address + data.len() as u32;
            if properties.last().is_some_and(|p| p.id == number) {
                continue;
            }
            properties.push(Property {
                id: number,
                address,
                data: data.to_vec(),
            });
        }
        Ok(Object {
            id,
            name: self.name(id)?,
            parent: self.relative(id, Relative::Parent)?,
            sibling: self.relative(id, Relative::Sibling)?,
            child: self.relative(id, Relative::Child)?,
            attributes: (0..8 * self.flags as u8).filter(set).collect(),
            properties,
        })
    }
}

/// The objects of a state of play. What is no object has no relatives, attributes, properties or
/// name, and neither has one whose tables have been overwritten.
pub struct Objects<'a> {
    story: &'a Story,
    /// Dynamic and static memory, as far as 16-bit addresses reach.
    memory: Cow<'a, [u8]>,
    count: u16,
}

impl<'a> Objects<'a> {
    fn new(story: &'a Story, memory: Cow<'a, [u8]>) -> Self {
        let count = Table::new(story, story.memory()).count().unwrap_or(0);
        Objects {
            story,
            memory,
            count,
        }
    }

    /// The number of objects that the story file has. They are numbered from 1.
    pub fn count(&self) -> u16 {
        self.count
    }

    /// The table, if it has such an object.
    fn table(&self, id: u16) -> Option<Table<'_>> {
        let memory = self.story.memory().with(&self.memory);
        let exists = (1..=self.count).contains(&id);
        exists.then(|| Table::new(self.story, memory))
    }

    fn relative(&self, id: u16, which: Relative) -> u16 {
        let table = self.table(id);
        table.and_then(|t| t.relative(id, which).ok()).unwrap_or(0)
    }

    pub fn parent(&self, id: u16) -> u16 {
        self.relative(id, Relative::Parent)
    }

    pub fn sibling(&self, id: u16) -> u16 {
        self.relative(id, Relative::Sibling)
    }

    pub fn child(&self, id: u16) -> u16 {
        self.relative(id, Relative::Child)
    }

    pub fn attribute(&self, id: u16, number: u16) -> bool {
        let byte = self.attributes(id).get(usize::from(number / 8));
        byte.is_some_and(|byte| byte & 0x80 >> (number % 8) != 0)
    }

    /// The bytes of the attributes, with attribute 0 in the highest bit of the first.
    pub fn attributes(&self, id: u16) -> &[u8] {
        let table = self.table(id);
        table.and_then(|t| t.attributes(id).ok()).unwrap_or(&[])
    }

    /// The data of a property that the object itself has, as `get_prop_addr` finds it.
    pub fn property(&self, id: u16, number: u8) -> Option<&[u8]> {
        let table = self.table(id)?;
        let mut at = table.first(id).ok()?;
        loop {
            let (found, address, data) = table.property(at).ok()?;
            if found <= number {
                return (found == number && found != 0).then_some(data);
            }
            at = address + data.len() as u32;
        }
    }

    /// The short name.
    pub fn name(&self, id: u16) -> String {
        let table = self.table(id);
        table.and_then(|t| t.name(id).ok()).unwrap_or_default()
    }

    /// All of an object.
    pub fn get(&self, id: u16) -> Option<Object> {
        self.table(id)?.object(id).ok()
    }
}

impl Machine {
    /// The objects as they are now.
    pub fn objects(&self) -> Objects<'_> {
        Objects::new(self.program.story(), self.memory().into())
    }
}

impl Snapshot {
    /// The objects of this state. Refuses the program of another story.
    pub fn objects<'a>(&self, program: &'a Program) -> Result<Objects<'a>, InputError> {
        if self.0.story != program.hash {
            return Err(InputError::Story);
        }
        let story = program.story();
        let mut memory = self.memory();
        let end = WINDOW.min(story.layout.length as usize);
        memory.extend_from_slice(&story.bytes()[memory.len()..end]);
        Ok(Objects::new(story, memory.into()))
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
        let Shape {
            defaults,
            entry: size,
            ..
        } = Shape::of(self.layout.version);
        (self.layout.objects + defaults + u32::from(object) * size - size + place) as u16
    }

    /// The address of a relative of an object.
    #[inline(always)]
    fn relative_place(&self, object: u16, which: Relative) -> u16 {
        let Shape { flags, link, .. } = Shape::of(self.layout.version);
        self.entry(object, flags + link * which as u32)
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
            ..=3 => Ok(self.byte(o, at)?.into()),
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
            ..=3 => self.set_byte(o, at, other as u8),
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
        object != 0 && attribute < 8 * Shape::of(self.layout.version).flags as u16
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
        let place = Shape::of(self.layout.version).entry - 2;
        self.word(o, self.entry(object, place))
    }

    /// The number of the property at an address, the address of its data and their size.
    #[inline(always)]
    fn property_at<O: Observer>(&mut self, o: &mut O, at: u16) -> Step<(u16, u16, u16)> {
        let first = u16::from(self.byte(o, at)?);
        let data = at.wrapping_add(1);
        Ok(match self.layout.version {
            ..=3 => (first & 31, data, (first >> 5) + 1),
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
            ..=3 => u16::from(before >> 5) + 1,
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
