//! Runs p-code in step with a machine. The meaning of each operation is stated here again, from the
//! Standard, and only what is outside of p-code is taken from the machine: input, random numbers and
//! the results of `z.sys`.
#![allow(dead_code)]
#[path = "facts.rs"]
pub mod facts;
use super::play::seeded;
use dezorkify::{Branch, Input, Insn, Machine, Observer, Program, Stop, Story, disassemble, lift};
use facts::DATA;
use facts::{Fact, Facts, Known};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// An operation by its text: the values, numbers and words in it, in order.
struct Operation {
    name: String,
    results: Vec<usize>,
    operands: Vec<usize>,
    numbers: Vec<i64>,
    words: Vec<String>,
    /// Labels with their arguments.
    targets: Vec<(String, Vec<usize>)>,
    pc: u32,
    /// The places of the stack that are slots before the instruction.
    depth: usize,
    /// What the analysis found of it.
    fact: Fact,
}

#[derive(Default)]
struct Function {
    name: String,
    address: u32,
    /// Why it keeps the stack, and for `name` its locals too.
    explicit: Option<String>,
    parameters: Vec<usize>,
    /// The number of each value by its name.
    values: HashMap<String, usize>,
    operations: Vec<Operation>,
    /// Where each block starts, and its parameters.
    blocks: HashMap<String, (usize, Vec<usize>)>,
    /// The instructions that have operations.
    pcs: HashSet<u32>,
    /// The slots of locals and of the stack by their numbers.
    slots: [HashMap<usize, usize>; 2],
}

impl Function {
    fn value(&mut self, name: &str) -> usize {
        let next = self.values.len();
        *self.values.entry(name.into()).or_insert(next)
    }

    fn operation(&mut self, line: &str) {
        let (line, location) = line
            .rsplit_once(" loc(\"story\":")
            .unwrap_or((line, "0:0)"));
        let (pc, depth) = location.trim_end_matches(')').split_once(':').unwrap();
        let (results, text) = match line.split_once(" = ") {
            Some((results, text)) if results.starts_with('%') => (results, text),
            _ => ("", line),
        };
        let results = results.split(", ").filter(|r| !r.is_empty());
        let results = results.map(|r| self.value(r)).collect();
        let (name, mut rest) = text.split_once(' ').unwrap_or((text, ""));
        let mut operation = Operation {
            name: name.into(),
            results,
            operands: Vec::new(),
            numbers: Vec::new(),
            words: Vec::new(),
            targets: Vec::new(),
            pc: pc.parse().unwrap(),
            depth: depth.parse().unwrap(),
            fact: Fact::default(),
        };
        let mut of_label = false;
        while let Some(first) = rest.chars().next() {
            let part = |c: char| c.is_alphanumeric() || "_.@%^\"-".contains(c);
            let size = rest.find(|c| !part(c)).unwrap_or(rest.len());
            let (token, after) = rest.split_at(size.max(1));
            rest = after;
            match first {
                '%' => {
                    let value = self.value(token);
                    match operation.targets.last_mut().filter(|_| of_label) {
                        Some((_, arguments)) => arguments.push(value),
                        None => operation.operands.push(value),
                    }
                }
                '^' => {
                    of_label = rest.starts_with('(');
                    operation.targets.push((token.into(), Vec::new()));
                }
                ')' => of_label = false,
                _ if size == 0 => {}
                _ => match token.parse() {
                    Ok(number) => operation.numbers.push(number),
                    Err(_) => operation.words.push(token.trim_matches(['"', '@']).into()),
                },
            }
        }
        self.pcs.insert(operation.pc);
        self.operations.push(operation);
    }
}

/// The addresses that a base was computed from, as `Known::Numbers` has them but without a sign. None
/// if they are not known.
type Origin = Option<Vec<u32>>;

/// Where parts of memory start, and their sizes.
type Areas = Vec<(u32, u32)>;

fn origins(from: &Known) -> Origin {
    let Known::Numbers(all) = from else {
        return None;
    };
    let unsigned = |&n: &i32| if n < 0 { n + (1 << 16) } else { n } as u32;
    Some(all.iter().map(unsigned).collect())
}

pub struct Module {
    version: u8,
    entry: usize,
    functions: Vec<Function>,
    names: HashMap<String, usize>,
    addresses: HashMap<u32, usize>,
    pub text: String,
    /// The globals that facts are about, by their addresses, and the routines that a dispatch can go
    /// to with `REFERRED`.
    globals: HashSet<u32>,
    referred: HashSet<u32>,
    /// The bytes of the object tables that facts are about: what `z.prop` reads, and the layout. Each
    /// has the address that its place starts at.
    objects: HashMap<u32, u32>,
    /// The bytes that facts say something of because they are in a table, with the addresses that
    /// each of the bases comes from which they are read through.
    tables: HashMap<u32, Vec<Origin>>,
    /// The data of the properties with each number: where it starts and its size.
    data: HashMap<u32, Vec<(u32, u32)>>,
    /// The last object, if there are facts.
    last: Option<u16>,
}

impl Module {
    /// The p-code of a story with the routines at the addresses.
    pub fn new(story: &Story, routines: &[u32], sweep: bool) -> Module {
        let mut text = Vec::new();
        lift(story, &disassemble(story, routines, sweep), &mut text).unwrap();
        Module::read(story, String::from_utf8(text).unwrap())
    }

    pub fn read(story: &Story, text: String) -> Module {
        let mut lines = text.lines();
        let head = lines.next().unwrap();
        let field = |head: &str, name: &str| {
            let (_, rest) = head.split_once(&format!("z.{name} = "))?;
            Some(rest.split([' ', ',', '}']).next().unwrap().to_owned())
        };
        let bytes = field(head, "bytes").unwrap();
        let bytes = bytes
            .trim_start_matches("dense<\"0x")
            .trim_end_matches("\">");
        let expected = &story.bytes()[..story.layout().length as usize];
        let expected: String = expected.iter().map(|b| format!("{b:02X}")).collect();
        assert!(bytes == expected, "the module has other bytes");
        let mut module = Module {
            version: field(head, "version").unwrap().parse().unwrap(),
            entry: 0,
            functions: Vec::new(),
            names: HashMap::new(),
            addresses: HashMap::new(),
            text: String::new(),
            globals: HashSet::new(),
            referred: HashSet::new(),
            tables: HashMap::new(),
            last: None,
            data: HashMap::new(),
            objects: HashMap::new(),
        };
        for line in lines {
            if let Some(line) = line.strip_prefix("func.func @") {
                let (name, rest) = line.split_once('(').unwrap();
                let mut function = Function {
                    name: name.into(),
                    explicit: field(line, "explicit").map(|cause| cause.replace('"', "")),
                    ..Function::default()
                };
                let (parameters, _) = rest.split_once(')').unwrap();
                let parameters = parameters.split(", ").filter_map(|p| p.split_once(':'));
                function.parameters = parameters.map(|(p, _)| function.value(p)).collect();
                let number = module.functions.len();
                if let Some(address) = field(line, "address") {
                    function.address = address.parse().unwrap();
                    module.addresses.insert(function.address, number);
                }
                module.names.insert(name.into(), number);
                module.functions.push(function);
                continue;
            }
            let Some(function) = module.functions.last_mut() else {
                continue;
            };
            if line.starts_with('^') {
                let (label, rest) = line.split_once(['(', ':']).unwrap();
                let parameter = rest.split_once(':').filter(|(p, _)| p.starts_with('%'));
                let parameters = parameter.map(|(p, _)| function.value(p));
                let start = (function.operations.len(), parameters.into_iter().collect());
                function.blocks.insert(label.into(), start);
            } else if let Some((slot, _)) = line.trim_start().split_once(" = memref.alloca") {
                let (kind, number) = slot.split_at(2);
                let value = function.value(slot);
                let slots = &mut function.slots[usize::from(kind == "%s")];
                slots.insert(number.parse().unwrap(), value);
            } else if line.starts_with(' ') {
                function.operation(line.trim_start());
            }
        }
        if let Some(entry) = field(head, "entry") {
            module.entry = module.names[&entry[1..]];
        }
        module.text = text;
        module
    }

    /// Take the facts of all operations, which are at the same places of their instructions if slots
    /// and constants do not count.
    pub fn attach(&mut self, story: &Story, mut facts: Facts) {
        let layout = story.layout();
        let bytes = story.bytes();
        for object in story.objects().iter().flatten() {
            // The search for a property ends at a lesser number.
            let mut before = u32::MAX;
            for property in &object.properties {
                let (number, size) = (u32::from(property.id), property.data.len() as u32);
                if number < before {
                    let all = self.data.entry(number).or_default();
                    all.push((property.address, size));
                    before = number;
                }
            }
        }
        // The words before all routines are data, but for what else the objects have.
        let entries = if self.version == 3 {
            (62, 9)
        } else {
            (126, 14)
        };
        let mut other = HashSet::new();
        for object in story.objects().iter().flatten() {
            let end = layout.objects + entries.0 + u32::from(object.id) * entries.1;
            other.extend(end - entries.1..end);
            let table = word(bytes, end as usize - 2).into();
            let last = object.properties.last();
            let last = last.map_or(table + 1 + 2 * u32::from(bytes[table as usize]), |p| {
                p.address + p.data.len() as u32
            });
            let data = object.properties.iter();
            let data = data.flat_map(|p| p.address..p.address + p.data.len() as u32);
            let data: HashSet<_> = data.collect();
            other.extend((table..=last).filter(|at| !data.contains(at)));
        }
        let first = self.addresses.keys().min().unwrap_or(&u32::MAX);
        let end = layout.length.min(1 << 16).min(*first) as usize;
        let is_data = |&at: &usize| [at, at + 1].iter().all(|&at| !other.contains(&(at as u32)));
        let words = (0..end - 1).filter(is_data);
        let mut named: HashSet<u16> = words.map(|at| word(bytes, at)).collect();
        let mut variables = HashSet::new();
        let (mut properties, mut shaped) = (HashSet::new(), false);
        let mut sets_properties = false;
        for number in 0..self.functions.len() {
            let function = &mut self.functions[number];
            let routine = Some(function.address).filter(|&address| address != 0);
            let (mut places, mut constants) = (HashMap::new(), Vec::new());
            for operation in &mut function.operations {
                if operation.name == "arith.constant" {
                    constants.extend(operation.numbers.first().map(|&n| n as u16));
                } else if !operation.name.starts_with("memref.") {
                    let place = places.entry(operation.pc).or_default();
                    let fact = facts.all.remove(&(routine, operation.pc, *place)).unwrap();
                    *place += 1;
                    let name = operation.name.trim_start_matches("func.");
                    assert_eq!(fact.name.trim_start_matches("func."), name);
                    // A constant is reached if what follows it is.
                    let reached = constants.drain(..).filter(|_| !fact.never);
                    named.extend(reached);
                    operation.fact = fact;
                }
            }
            let operations = self.functions[number].operations.iter();
            for (operation, fact) in operations.map(|o| (o, &o.fact)) {
                if fact.never || fact.name.is_empty() {
                    continue;
                }
                let of_property = ["z.prop", "z.propaddr"].contains(&fact.name.as_str());
                if of_property && !fact.assumes.is_empty() {
                    shaped = true;
                    if let ("z.prop", Some(Known::Numbers(numbers))) =
                        (fact.name.as_str(), fact.operands.get(1))
                    {
                        properties.extend(numbers.iter().map(|&n| n as u32));
                    }
                }
                sets_properties |= fact.name == "z.setprop";
                let cells = self.read_by(fact, layout.static_base);
                if fact.assumes.iter().any(|a| a == "TABLES") && !cells.is_empty() {
                    shaped = true;
                    let numbers = self.numbers(story);
                    properties.extend(cells.iter().filter_map(|(at, _)| numbers.get(at)));
                }
                for (at, origin) in cells {
                    let all = self.tables.entry(at).or_default();
                    if !all.contains(&origin) {
                        all.push(origin);
                    }
                }
                match (fact.name.as_str(), fact.operands.first()) {
                    ("z.get", _) => _ = variables.insert(operation.numbers[0] as u16),
                    ("z.getvar", Some(Known::Numbers(numbers))) => {
                        variables.extend(numbers.iter().map(|&n| n as u16 % 256));
                    }
                    _ => {}
                }
            }
        }
        assert!(facts.all.is_empty(), "there are more operations");
        let variables = variables.into_iter().filter(|&n| n >= 16);
        self.globals = variables
            .map(|n| layout.globals + 2 * (u32::from(n) - 16))
            .collect();
        // `z.setprop` writes to no table as long as the objects are laid out as they were.
        if shaped || sets_properties && !self.tables.is_empty() {
            self.objects = self.watched(story, &properties);
        }
        self.last = story.objects().ok().map(|all| all.len() as u16);
        self.referred = named.into_iter().map(|n| layout.routine(n)).collect();
    }

    /// The bytes that an operation reads of which its facts say something, with the origin of each.
    fn read_by(&self, fact: &Fact, end: u32) -> Vec<(u32, Origin)> {
        let mut all = Vec::new();
        let operand = |n: usize| fact.operands.get(n).unwrap_or(&Known::Any);
        for (place, from) in fact.from.iter().enumerate() {
            let base = operand(place);
            if *from == Known::Any {
                continue;
            }
            // Other operations read the first byte of a buffer.
            let (indices, width) = match fact.name.as_str() {
                "z.loadw" => (operand(1).values(), 2),
                "z.loadb" => (operand(1).values(), 1),
                "z.copy" => {
                    let sizes = operand(2).values().into_iter();
                    let most = sizes.map(|n| (n as i16).unsigned_abs()).max();
                    ((0..most.unwrap()).collect(), 1)
                }
                _ => (vec![0], 1),
            };
            let of_data = self.within(fact, place, 0, &fact.from).is_some();
            if of_data && !matches!(base, Known::Numbers(_)) {
                let areas = self.all_within(fact, from);
                let bytes = areas.into_iter().flat_map(|(at, size)| at..at + size);
                all.extend(bytes.map(|at| (at, origins(from))));
                continue;
            }
            for value in base.values() {
                let origin = self.origin(base, value, from);
                if of_data {
                    let areas = self.within(fact, place, value, &fact.from).unwrap();
                    let bytes = areas.into_iter().flat_map(|(at, size)| at..at + size);
                    let whole = indices.len() == 1 << 16;
                    let read = |at: &u32| {
                        whole
                            || indices.iter().any(|index| {
                                let from = value.wrapping_add(index.wrapping_mul(width));
                                (*at as u16).wrapping_sub(from) < width
                            })
                    };
                    all.extend(bytes.filter(read).map(|at| (at, origin.clone())));
                    continue;
                }
                for &index in &indices {
                    let at = value.wrapping_add(index.wrapping_mul(width));
                    let bytes = (0..width).map(|n| u32::from(at.wrapping_add(n)));
                    let bytes = bytes.filter(|at| (64..end).contains(at));
                    all.extend(bytes.map(|at| (at, origin.clone())));
                }
            }
        }
        all.sort();
        all.dedup();
        all
    }

    /// Where one of the numbers that a base can be comes from. If it is an address that the base comes
    /// from, or that of some data, it is that of its own table.
    fn origin(&self, base: &Known, value: u16, from: &Known) -> Origin {
        let all = origins(from)?;
        let value = u32::from(value);
        let few = matches!(base, Known::Numbers(numbers) if numbers.len() <= 16);
        let own = all.contains(&value) || self.starting(value, &all).is_some();
        Some(if few && own { vec![value] } else { all })
    }

    /// The data that starts at an address, if a base comes from it.
    fn starting(&self, at: u32, from: &[u32]) -> Option<(u32, u32)> {
        let all = from
            .iter()
            .filter_map(|n| self.data.get(&n.checked_sub(DATA)?));
        all.flatten().copied().find(|data| data.0 == at)
    }

    /// The table that an access through a base stays in: the one that the base is in, or else all that
    /// the base comes from. None if nothing is assumed of that. `all` has where the operands come from.
    fn within(&self, fact: &Fact, place: usize, value: u16, all: &[Known]) -> Option<Areas> {
        let value = u32::from(value);
        if let Some(table) = fact.ends.iter().find(|t| (t.start..t.end).contains(&value)) {
            return Some(vec![(table.start, table.end - table.start)]);
        }
        let from = all.get(place).unwrap_or(&Known::Any);
        let data = origins(from).filter(|all| all.iter().all(|&n| n >= DATA));
        if fact.ends.is_empty() && (data.is_none() || !fact.assumes.iter().any(|a| a == "BOUNDS")) {
            return None;
        }
        let known = matches!(fact.operands.get(place), Some(Known::Numbers(_)));
        match self.starting(value, &data.unwrap_or_default()) {
            Some(own) if known && fact.ends.is_empty() => Some(vec![own]),
            _ => Some(self.all_within(fact, from)),
        }
    }

    /// All tables that an access can stay in: those with an end, or the data of properties.
    fn all_within(&self, fact: &Fact, from: &Known) -> Areas {
        if !fact.ends.is_empty() {
            return fact
                .ends
                .iter()
                .map(|t| (t.start, t.end - t.start))
                .collect();
        }
        let from = origins(from).unwrap_or_default();
        let all = from.iter().filter_map(|n| self.data.get(&(n - DATA)));
        all.flatten().copied().collect()
    }

    /// Whether two addresses that bases come from are of one table.
    fn same(&self, a: u32, b: u32) -> bool {
        let inside = |at: u32, data: u32| {
            let all = data.checked_sub(DATA).and_then(|n| self.data.get(&n));
            all.is_some_and(|all| all.iter().any(|d| (d.0..d.0 + d.1).contains(&at)))
        };
        a == b || inside(a, b) || inside(b, a)
    }

    /// The number of the property whose data starts at an address, for all objects and defaults.
    fn numbers(&self, story: &Story) -> HashMap<u32, u32> {
        let defaults = if self.version == 3 { 31 } else { 63 };
        let base = story.layout().objects;
        let mut all: HashMap<_, _> = (1..=defaults).map(|n| (base + 2 * n - 2, n)).collect();
        for object in story.objects().unwrap() {
            let properties = object.properties.iter();
            all.extend(properties.map(|p| (p.address, u32::from(p.id))));
        }
        all
    }

    /// Where the global or the place in the object tables starts that a byte is of, if facts are
    /// about it.
    fn place(&self, at: u32) -> Option<u32> {
        let global = [Some(at), at.checked_sub(1)].into_iter().flatten();
        let mut global = global.filter(|at| self.globals.contains(at));
        global.next().or_else(|| self.objects.get(&at).copied())
    }

    /// Whether a write through a base that comes from some addresses is assumed to miss a byte.
    fn misses(&self, at: u32, origin: &Origin) -> bool {
        let shares = |other: &Origin| match (other, origin) {
            (None, _) => true,
            (_, None) => false,
            (Some(a), Some(b)) => a.iter().any(|&n| b.iter().any(|&m| self.same(n, m))),
        };
        let read = self.tables.get(&at);
        read.is_some_and(|all| origin.is_none() || !all.iter().any(shares))
    }

    /// The first word of all properties with these numbers, their defaults, and the bytes that say how
    /// the tables are laid out (S 12).
    fn watched(&self, story: &Story, numbers: &HashSet<u32>) -> HashMap<u32, u32> {
        let (defaults, size) = if self.version == 3 { (31, 9) } else { (63, 14) };
        let base = story.layout().objects;
        let place = |at: u32, size: u32| (at..at + size).map(move |byte| (byte, at));
        let mut all: HashMap<u32, u32> = numbers
            .iter()
            .flat_map(|n| place(base + 2 * n - 2, 2))
            .collect();
        for object in story.objects().unwrap() {
            let name = base + 2 * defaults + u32::from(object.id) * size - 2;
            let table = u32::from(word(story.bytes(), name as usize));
            let mut at = table + 1 + 2 * u32::from(story.bytes()[table as usize]);
            all.extend(place(name, 2).chain(place(table, 1)));
            for property in &object.properties {
                // One or two bytes have the number and the size.
                all.extend(place(at, property.address - at));
                let length = property.data.len() as u32;
                if numbers.contains(&property.id.into()) {
                    all.extend(place(property.address, length.min(2)));
                }
                at = property.address + length;
            }
            all.insert(at, at);
        }
        all
    }

    /// How many routines there are, and how many keep variables, by the cause.
    pub fn count(&self) -> (usize, usize, usize) {
        let cause = |name| {
            self.text
                .matches(&format!("z.explicit = \"{name}\""))
                .count()
        };
        (self.functions.len(), cause("depth"), cause("name"))
    }
}

#[derive(Clone)]
struct Frame {
    function: usize,
    /// The next operation.
    at: usize,
    /// The instruction that it is in.
    pc: u32,
    /// Whether the next operation starts an instruction although the address is the same.
    again: bool,
    values: Vec<Option<u16>>,
    /// The variables of a routine that keeps them.
    locals: [u16; 16],
    stack: Vec<u16>,
    given: usize,
    /// Whether the interpreter called it.
    interrupt: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Write(u32, u8, u16),
    Call(u32, Vec<u16>),
    Random(i16, u16),
    Reset,
}

/// What a run of p-code depends on.
#[derive(Clone)]
pub struct State {
    pub memory: Vec<u8>,
    frames: Vec<Frame>,
    /// The states that `save_undo` kept.
    undo: Vec<(Vec<u8>, Vec<Frame>)>,
    /// The instruction that the machine runs, and what it has done.
    now: Option<u32>,
    events: Vec<Event>,
    /// Whether it branched, and the values that routines returned with the number of events before.
    taken: bool,
    left: VecDeque<(u16, usize)>,
    /// What was printed. None if it is not known or not asked for.
    pub printed: Option<String>,
    /// The instructions that opened the tables for what is printed, with what is assumed of each.
    streams: Vec<(u32, bool, Option<Origin>)>,
    /// The instruction that last named a routine for the interpreter to call.
    caller: u32,
}

pub struct Shadow<'a> {
    module: &'a Module,
    story: &'a Story,
    pub state: State,
    /// The instructions that agreed.
    pub agreed: u64,
    /// The events of the instruction that have been seen.
    seen: usize,
    /// Why the rest cannot be compared.
    pub lost: Option<Lost>,
    /// How often a value was in a fact that does not have all numbers.
    pub held: u64,
    first_accesses: HashSet<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lost {
    /// A jump by a value.
    Jump,
    /// Code that the story can change.
    Dynamic,
    /// A call of a routine that the module does not have.
    Routine(u32),
    /// What the facts assume of an instruction does not hold.
    Broken(u32),
    /// An instruction for an object that there is not. All facts assume that there is none.
    Object,
}

impl Observer for Shadow<'_> {
    const STEPS: bool = true;
    const MEMORY: bool = true;
    const FLOW: bool = true;

    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        self.follow(machine, pc);
        self.state.now = Some(pc);
        self.lost.is_none()
    }

    fn write(&mut self, _: u32, address: u32, size: u8, _: u16, new: u16) {
        self.state.events.push(Event::Write(address, size, new));
    }

    fn reset(&mut self, _: u32) {
        self.state.events.push(Event::Reset);
    }

    fn call(&mut self, _: u32, routine: u32, arguments: &[u16]) {
        self.state
            .events
            .push(Event::Call(routine, arguments.into()));
    }

    fn leave(&mut self, _: u32, _: u32, value: Option<u16>) {
        let before = self.state.events.len();
        self.state.left.extend(value.map(|value| (value, before)));
    }

    fn branch(&mut self, _: u32, taken: bool) {
        self.state.taken = taken;
    }

    fn random(&mut self, _: u32, range: i16, value: u16) {
        self.state.events.push(Event::Random(range, value));
    }
}

/// The table of objects (S 12), read and written as bytes.
struct Objects {
    base: usize,
    old: bool,
}

const PARENT: usize = 0;
const SIBLING: usize = 1;
const CHILD: usize = 2;

type Bytes = BTreeMap<usize, u8>;

fn word(memory: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([memory[at], memory[at + 1]])
}

impl Objects {
    /// The address of a byte of an entry, modulo 65536.
    fn entry(&self, object: u16, place: usize) -> usize {
        let (defaults, size) = if self.old { (31, 9) } else { (63, 14) };
        (self.base + 2 * defaults + (usize::from(object) - 1) * size + place) % (1 << 16)
    }

    fn link(&self, memory: &[u8], object: u16, which: usize) -> u16 {
        match (object, self.old) {
            (0, _) => 0,
            (_, true) => memory[self.entry(object, 4 + which)].into(),
            _ => word(memory, self.entry(object, 6 + 2 * which)),
        }
    }

    fn set_link(&self, memory: &mut [u8], done: &mut Bytes, object: u16, which: usize, to: u16) {
        let (at, bytes) = match self.old {
            true => (self.entry(object, 4 + which), vec![to as u8]),
            false => (self.entry(object, 6 + 2 * which), to.to_be_bytes().into()),
        };
        for (at, byte) in (at..).zip(bytes) {
            memory[at] = byte;
            done.insert(at, byte);
        }
    }

    fn remove(&self, memory: &mut [u8], done: &mut Bytes, object: u16) {
        let parent = self.link(memory, object, PARENT);
        if parent == 0 {
            return;
        }
        let after = self.link(memory, object, SIBLING);
        let (mut holder, mut which) = (parent, CHILD);
        while holder != 0 && self.link(memory, holder, which) != object {
            (holder, which) = (self.link(memory, holder, which), SIBLING);
        }
        if holder != 0 {
            self.set_link(memory, done, holder, which, after);
        }
        self.set_link(memory, done, object, PARENT, 0);
        self.set_link(memory, done, object, SIBLING, 0);
    }

    /// The byte and the mask of an attribute, if there is such a one.
    fn attribute(&self, object: u16, number: u16) -> Option<(usize, u8)> {
        let there = object != 0 && number < if self.old { 32 } else { 48 };
        let at = || self.entry(object, usize::from(number / 8));
        there.then(|| (at(), 1 << (7 - number % 8)))
    }

    /// The number of the property whose first size byte is at an address, and where its data is.
    fn property(&self, memory: &[u8], at: usize) -> (u16, usize, usize) {
        let first = usize::from(memory[at]);
        match (self.old, first >> 6) {
            (true, _) => (first as u16 % 32, at + 1, first / 32 + 1),
            (_, bits @ (0 | 1)) => (first as u16 % 64, at + 1, bits + 1),
            _ => {
                let size = usize::from(memory[at + 1]) % 64;
                (first as u16 % 64, at + 2, if size == 0 { 64 } else { size })
            }
        }
    }

    fn name(&self, memory: &[u8], object: u16) -> usize {
        word(memory, self.entry(object, if self.old { 7 } else { 12 })).into()
    }

    /// The first property whose number is not greater than one, with the address and the size of its
    /// data. The numbers of a table descend, and 0 ends it (S 12.4).
    fn find(&self, memory: &[u8], object: u16, number: u16) -> (u16, usize, usize) {
        let table = self.name(memory, object);
        let first = table + 1 + 2 * usize::from(memory[table]);
        let mut property = self.property(memory, first);
        while property.0 > number {
            property = self.property(memory, property.1 + property.2);
        }
        property
    }
}

/// Look whether values are in their facts. Returns how many facts say something.
fn hold(op: &Operation, what: &str, facts: &[Known], values: &[u16]) -> u64 {
    for (known, &value) in facts.iter().zip(values) {
        let (pc, name) = (op.pc, &op.name);
        assert!(
            known.has(value),
            "{pc}: {what} of {name} is {value} and not in {known:?}"
        );
    }
    let all = facts.iter().zip(values);
    all.filter(|(known, _)| **known != Known::Any).count() as u64
}

/// Run a story and its p-code with random budgets, inputs and returns to old states, and with
/// changes of memory if they are asked for. Returns how many instructions agreed and how many facts
/// held.
pub fn agree_with(
    module: &Module,
    story: &Story,
    seed: u64,
    steps: u64,
    lines: &[&str],
    changes: bool,
) -> Result<(u64, u64), Lost> {
    let mut rng = StdRng::seed_from_u64(seed);
    let program = Program::interpreted(Story::new(story.bytes().to_vec()).unwrap());
    let mut machine = Machine::new(program, seeded(seed as u32));
    let mut shadow = Shadow::new(module, story, &machine);
    shadow.state.printed = None;
    let mut old: Vec<(_, State)> = vec![(machine.snapshot(), shadow.state.clone())];
    let mut returns = 0;
    while machine.steps() < steps && returns < 1000 {
        let stop = shadow.run(&mut machine, rng.random_range(1..400));
        let input = match (shadow.lost, stop) {
            (Some(lost @ (Lost::Routine(_) | Lost::Broken(_))), _) => return Err(lost),
            (None, Stop::Line { timer: Some(_), .. } | Stop::Key { timer: Some(_) })
                if rng.random_range(0..2) == 0 =>
            {
                Input::Timeout
            }
            (None, Stop::Line { room, .. }) => {
                let line = lines[rng.random_range(0..lines.len())];
                Input::Line(line.chars().take(room.into()).collect())
            }
            (None, Stop::Key { .. }) => Input::Key(rng.random_range(b' '..127)),
            (None, Stop::Budget) if shadow.depth() < 200 && rng.random_range(0..32) > 0 => {
                if rng.random_range(0..8) == 0 && old.len() < 32 {
                    old.push((machine.snapshot(), shadow.state.clone()));
                }
                continue;
            }
            _ => {
                let (snapshot, state) = &old[rng.random_range(0..old.len())];
                machine.restore(snapshot).unwrap();
                (shadow.state, shadow.lost) = (state.clone(), None);
                if changes {
                    let end = snapshot.memory().len();
                    let (at, value) = (rng.random_range(0x40..end), rng.random_range(0..32));
                    machine.poke(at as u32, &[value]).unwrap();
                    shadow.state.memory[at] = value;
                }
                returns += 1;
                continue;
            }
        };
        machine.give(&input).unwrap();
    }
    Ok((shadow.agreed, shadow.held))
}

impl<'a> Shadow<'a> {
    pub fn new(module: &'a Module, story: &'a Story, machine: &Machine) -> Self {
        let mut shadow = Shadow {
            module,
            story,
            state: State {
                memory: machine.memory().to_vec(),
                frames: Vec::new(),
                undo: Vec::new(),
                now: None,
                events: Vec::new(),
                taken: false,
                left: VecDeque::new(),
                printed: Some(String::new()),
                streams: Vec::new(),
                caller: 0,
            },
            agreed: 0,
            seen: 0,
            lost: None,
            held: 0,
            first_accesses: HashSet::new(),
        };
        shadow.begin(machine);
        shadow
    }

    /// Call the first routine.
    fn begin(&mut self, machine: &Machine) {
        let locals = vec![0; self.module.functions[self.module.entry].parameters.len()];
        self.state.frames.clear();
        self.enter(self.module.entry, locals, 0, false);
        self.work(machine);
    }

    /// Run the machine, and compare all instructions that are complete.
    pub fn run(&mut self, machine: &mut Machine, budget: u64) -> Stop {
        let stop = machine.run(self, budget);
        if stop == Stop::Budget && self.lost.is_none() {
            self.follow(machine, machine.pc());
            self.state.now = None;
        }
        if self.lost.is_none() && self.state.now.is_none() {
            assert!(self.state.memory == machine.memory(), "memory differs");
        }
        stop
    }

    pub fn depth(&self) -> usize {
        self.state.frames.len()
    }

    /// Do what the machine has just done, and compare the state before the next instruction.
    fn follow(&mut self, machine: &Machine, next: u32) {
        if self.lost.is_some() {
            return;
        }
        if next < self.story.layout().static_base {
            self.lost = Some(Lost::Dynamic);
            return;
        }
        if let Some(pc) = self.state.now {
            let frame = self.state.frames.last_mut().unwrap();
            let function = &self.module.functions[frame.function];
            if function.operations[frame.at].pc == pc {
                (frame.pc, frame.again) = (pc, false);
                self.work(machine);
            } else {
                assert!(!function.pcs.contains(&pc), "{pc:x} was not reached");
            }
            if self.lost.is_some() {
                return;
            }
            assert!(self.state.left.is_empty(), "{pc:x} also returned");
            let rest = &self.state.events[self.seen..];
            assert!(rest.is_empty(), "{pc:x} also did {rest:x?}");
        }
        self.state.events.clear();
        self.seen = 0;
        self.compare(machine, next);
        self.agreed += 1;
    }

    fn compare(&self, machine: &Machine, pc: u32) {
        let frames = machine.frames();
        assert_eq!(self.state.frames.len(), frames.len(), "{pc:x}: calls");
        let (frame, theirs) = (self.state.frames.last().unwrap(), frames.last().unwrap());
        let function = &self.module.functions[frame.function];
        // The first routine can have an address that the machine does not know of.
        let same = frames.len() == 1 || function.address == theirs.routine;
        assert!(same, "{pc:x}: routine");
        assert_eq!(
            frame.given,
            usize::from(theirs.arguments),
            "{pc:x}: arguments"
        );
        let operation = &function.operations[frame.at];
        if operation.pc != pc {
            let next = operation.pc;
            assert!(
                !function.pcs.contains(&pc),
                "{pc:x} and not {next:x} is next"
            );
            return;
        }
        let [locals, places] = &function.slots;
        let slot = |of: &HashMap<_, usize>, n: usize| of.get(&n).map(|&slot| frame.values[slot]);
        let by_name = function.explicit.as_deref() == Some("name");
        for (n, &value) in (1..).zip(&theirs.locals) {
            let ours = match by_name {
                true => Some(Some(frame.locals[n])),
                false => slot(locals, n),
            };
            // A local that the code does not name has no slot.
            let same = ours.is_none_or(|ours| ours == Some(value));
            assert!(same, "{pc:x}: local {n} is {ours:x?} and not {value:x}");
        }
        if function.explicit.is_some() {
            assert_eq!(frame.stack, theirs.stack, "{pc:x}: stack");
            return;
        }
        for (n, &value) in (0..operation.depth).rev().zip(theirs.stack.iter().rev()) {
            // No path from here takes a place without a slot.
            if let Some(ours) = slot(places, n) {
                assert_eq!(ours, Some(value), "{pc:x}: place {n} of the stack");
            }
        }
    }

    fn enter(&mut self, function: usize, arguments: Vec<u16>, given: usize, interrupt: bool) {
        let callee = &self.module.functions[function];
        let mut values = vec![None; callee.values.len()];
        for (&parameter, value) in callee.parameters.iter().zip(arguments) {
            values[parameter] = Some(value);
        }
        self.state.frames.push(Frame {
            function,
            at: 0,
            pc: callee.address,
            again: false,
            values,
            locals: [0; 16],
            stack: Vec::new(),
            given,
            interrupt,
        });
    }

    /// Do all operations up to the start of the next instruction.
    fn work(&mut self, machine: &Machine) {
        while self.lost.is_none() {
            let Some(frame) = self.state.frames.last_mut() else {
                return;
            };
            let module = self.module;
            let operation = &module.functions[frame.function].operations[frame.at];
            if frame.again || operation.pc != frame.pc {
                return;
            }
            frame.at += 1;
            self.execute(machine, operation);
        }
    }

    fn event(&mut self) -> Option<&Event> {
        self.seen += 1;
        self.state.events.get(self.seen - 1)
    }

    /// The writes that come next in the machine.
    fn writes(&mut self) -> Bytes {
        self.writes_before(self.state.events.len())
    }

    fn writes_before(&mut self, end: usize) -> Bytes {
        let rest = self.state.events[self.seen..end].iter();
        let writes = rest.map_while(|e| match *e {
            Event::Write(at, size, value) => {
                let bytes = value.to_be_bytes()[2 - usize::from(size)..].to_vec();
                Some((at as usize..).zip(bytes))
            }
            _ => None,
        });
        let writes: Vec<_> = writes.collect();
        self.seen += writes.len();
        writes.into_iter().flatten().collect()
    }

    /// Write as the machine does next.
    fn write(&mut self, at: u16, size: u8, value: u16) {
        let expected = Event::Write(at.into(), size, value);
        assert_eq!(self.event(), Some(&expected), "a write");
        let bytes = &value.to_be_bytes()[2 - usize::from(size)..];
        self.state.memory[usize::from(at)..][..bytes.len()].copy_from_slice(bytes);
    }

    /// Compare all that an operation has written with what the machine wrote, in any order.
    fn written(&mut self, mut ours: Bytes) {
        let theirs = self.writes();
        for &at in theirs.keys() {
            ours.entry(at).or_insert(self.state.memory[at]);
        }
        assert_eq!(ours, theirs, "writes");
        for (at, byte) in ours {
            self.state.memory[at] = byte;
        }
    }

    /// Take the writes of what is outside of p-code, except for that of the result. Returns the
    /// result.
    fn outside(&mut self, machine: &Machine, insn: &Insn, writes: bool) -> u16 {
        let global = insn.store.filter(|&v| v >= 16);
        let result = global.and_then(|_| self.state.events.pop());
        let done = self.writes();
        assert!(writes || done.is_empty(), "{:x} writes {done:x?}", insn.pc);
        for (at, byte) in done {
            self.state.memory[at] = byte;
        }
        self.state.events.extend(result.clone());
        let frames = machine.frames();
        let frame = frames.last().unwrap();
        match (result, insn.store, insn.branch) {
            (Some(Event::Write(_, _, value)), ..) => value,
            (_, Some(0), _) => *frame.stack.last().unwrap(),
            (_, Some(local), _) => frame.locals[usize::from(local) - 1],
            (_, _, Some(Branch { when, .. })) => (self.state.taken == when).into(),
            _ => 0,
        }
    }

    fn objects(&self) -> Objects {
        Objects {
            base: self.story.layout().objects as usize,
            old: self.module.version == 3,
        }
    }

    fn call(&mut self, function: usize, given: &[u16], arguments: Vec<u16>) {
        let address = self.module.functions[function].address;
        let expected = Event::Call(address, given.into());
        assert_eq!(self.event(), Some(&expected), "a call");
        self.enter(function, arguments, given.len(), false);
    }

    /// Return from the innermost routine.
    fn leave(&mut self, value: u16) {
        let left = self.state.left.pop_front().map(|(value, _)| value);
        assert_eq!(left, Some(value), "the value of a routine");
        let frame = self.state.frames.pop().unwrap();
        let caller = self.state.frames.last_mut().unwrap();
        if !frame.interrupt {
            let call = &self.module.functions[caller.function].operations[caller.at - 1];
            caller.values[call.results[0]] = Some(value);
            self.held += hold(call, "the result", &call.fact.results, &[value]);
        }
    }

    /// The number of events before the routine returns, which `print_ret` does, and its value is
    /// stored.
    fn end_of_print(&self) -> usize {
        let Some(&(_, before)) = self.state.left.front() else {
            return self.state.events.len();
        };
        let [.., caller, frame] = &self.state.frames[..] else {
            return before;
        };
        let stored = self.story.decode(caller.pc).unwrap().store;
        before - usize::from(!frame.interrupt && stored.is_some_and(|v| v >= 16))
    }

    fn text(&mut self, text: Option<String>) {
        self.state.printed = self.state.printed.take().zip(text).map(|(a, b)| a + &b);
    }

    fn character(code: u16) -> Option<String> {
        match code {
            0 => Some(String::new()),
            13 => Some("\n".into()),
            32..=126 => Some(char::from(code as u8).into()),
            _ => None,
        }
    }

    /// The rows of a table of characters.
    fn rows(&self, table: [u16; 4]) -> Option<String> {
        let [at, width, height, skip] = table.map(usize::from);
        let row = |n: usize| {
            let start = at + n * (width + skip);
            let row = self.state.memory.get(start..start + width)?;
            row.iter().map(|&c| Self::character(c.into())).collect()
        };
        let rows: Option<Vec<String>> = (0..height).map(row).collect();
        Some(rows?.join("\n"))
    }

    fn print(&mut self, kind: &str, x: &[u16], at: Option<u32>) {
        if self.state.printed.is_none() {
            return;
        }
        // Text can be in dynamic memory.
        let memory = &self.state.memory;
        let bytes = [memory, &self.story.bytes()[memory.len()..]].concat();
        let story = &Story::new(bytes).unwrap();
        let decoded = |at: u32| Some(story.text(at).ok()?.0);
        let text = match kind {
            "text" => decoded(at.unwrap()),
            "line" => Some("\n".into()),
            "char" => Self::character(x[0]),
            "num" => Some((x[0] as i16).to_string()),
            "unicode" => char::from_u32(x[0].into()).map(String::from),
            "address" => decoded(x[0].into()),
            "string" => decoded(story.layout().string(x[0])),
            "object" if x[0] == 0 => Some(String::new()),
            "object" => {
                let table = self.objects().name(&self.state.memory, x[0]);
                match self.state.memory[table] {
                    0 => Some(String::new()),
                    _ => decoded(table as u32 + 1),
                }
            }
            "table" => self.rows([x[0], x[1], x[2], x[3]]),
            "form" => {
                let mut at = usize::from(x[0]);
                let mut rows = Some(String::new());
                while rows.is_some() && word(&self.state.memory, at) != 0 {
                    let width = word(&self.state.memory, at);
                    let row = self.rows([at as u16 + 2, width, 1, 0]);
                    rows = rows.zip(row).map(|(a, b)| a + &b + "\n");
                    at += 2 + usize::from(width);
                }
                rows
            }
            _ => panic!("{kind} is printed"),
        };
        self.text(text);
    }

    /// Do an operation, and look whether its facts and what they assume hold.
    fn execute(&mut self, machine: &Machine, op: &Operation) {
        let (first, interrupt) = (self.seen, self.state.frames.iter().any(|f| f.interrupt));
        assert!(!op.fact.never, "{:x}: {} is never reached", op.pc, op.name);
        for (variable, known) in (0..).zip(&op.fact.globals) {
            let at = self.story.layout().globals + 2 * variable;
            let value = word(&self.state.memory, at as usize);
            let known = std::slice::from_ref(known);
            self.held += hold(op, &format!("global {}", variable + 16), known, &[value]);
        }
        if !op.fact.operands.is_empty() {
            let frame = self.state.frames.last().unwrap();
            let values: Vec<u16> = op.operands.iter().map_while(|&n| frame.values[n]).collect();
            self.held += hold(op, "an operand", &op.fact.operands, &values);
        }
        let frame = self.state.frames.last().unwrap();
        let values: Vec<u16> = op.operands.iter().map_while(|&n| frame.values[n]).collect();
        // How far the interpreter writes to a buffer, whose first byte has its room.
        let room = |place: usize, part: usize| {
            let room = self.state.memory.get(usize::from(*values.get(place)?));
            Some(1 + part * usize::from(*room?))
        };
        let rooms = [room(0, 1), room(1, 4)];
        // Which data an access through an operand is assumed to stay in.
        let within = |place: usize, all: &[Known]| {
            let value = *values.get(place)?;
            self.module.within(&op.fact, place, value, all)
        };
        let is_in = |areas: &[(u32, u32)], at: u32, size: u32| {
            let holds = |&(start, length): &(u32, u32)| start <= at && at + size <= start + length;
            areas.iter().any(holds)
        };
        let is_store = op.name.starts_with("z.store");
        let (table, index) = (
            usize::from(is_store || op.name == "z.scan"),
            1 + usize::from(is_store),
        );
        // What an operation reads or writes from a base on: how far apart, how much, and how often.
        let (step, width, count) = match op.name.as_str() {
            "z.loadw" | "z.storew" => (2, 2, None),
            "z.loadb" | "z.storeb" => (1, 1, None),
            "z.scan" => (values[3] & 127, 1 + (values[3] >> 7 & 1), Some(values[2])),
            "z.copy" if values[1] == 0 => (0, 0, None),
            "z.copy" => (0, (values[2] as i16).unsigned_abs(), None),
            _ => (0, 1, None),
        };
        if let Some(expected) = op.fact.start_address
            && self.first_accesses.insert(op.pc)
        {
            let actual = values[table].wrapping_add(values[index].wrapping_mul(step));
            assert_eq!(actual, expected, "first address at {:#x}", op.pc);
        }
        for (place, value) in values.iter().enumerate() {
            if width == 0 || !op.fact.ends.is_empty() && place != table {
                continue;
            }
            let Some(areas) = within(place, &op.fact.from) else {
                continue;
            };
            let far = |n: u16| value.wrapping_add(n.wrapping_mul(step));
            let stays = match count {
                None if step == 0 => is_in(&areas, u32::from(*value), width.into()),
                None => is_in(&areas, far(values[index]).into(), width.into()),
                Some(count) => {
                    let memory = &self.state.memory;
                    let is_field = |at: u16| match width {
                        2 => word(memory, at.into()) == values[0],
                        _ => u16::from(memory[usize::from(at)]) == values[0],
                    };
                    let last = (0..count).find(|&n| is_field(far(n)));
                    let mut read = (0..count).take_while(|&n| last.is_none_or(|last| n <= last));
                    read.all(|n| is_in(&areas, far(n).into(), width.into()))
                }
            };
            if !stays {
                self.lost = Some(Lost::Broken(op.pc));
                return;
            }
        }
        // Where a write is in some data, the facts have it exactly.
        let of_data =
            |from: &Known| origins(from).is_some_and(|all| all.iter().all(|&n| n >= DATA));
        let confined: Vec<_> = (0..op.fact.apart.len())
            .map(|place| within(place, &op.fact.apart).filter(|_| of_data(&op.fact.apart[place])))
            .collect();
        self.perform(machine, op);

        let assumes = |what: &str| op.fact.assumes.iter().any(|a| a == what);
        let sys = |name: &str| op.name == "z.sys" && op.words[0] == name;
        // Where what an operation writes through its operand comes from, if it can go too far.
        let apart = |place: usize| match op.fact.apart.get(place)? {
            Known::Any => None,
            from => {
                let base = op.fact.operands.get(place).unwrap_or(&Known::Any);
                Some(self.module.origin(base, values[place], from))
            }
        };
        let mut stream = self.state.streams.last().cloned();
        if sys("output_stream") {
            match values[0] as i16 {
                3 => {
                    let assumes = !op.fact.assumes.is_empty();
                    self.state.streams.push((op.pc, assumes, apart(1)));
                }
                -3 => _ = self.state.streams.pop(),
                _ => {}
            }
        } else if op.name != "z.print" {
            stream = None;
        }
        if assumes("INTERRUPT") {
            self.state.caller = op.pc;
        }
        // The operands that a write can be through, with what each comes from.
        let places = |at: u32| -> Vec<usize> {
            let into = |place: usize| {
                let far = (at as u16).wrapping_sub(values[place]);
                match op.name.as_str() {
                    "z.line" => rooms[place].is_some_and(|n| usize::from(far) <= n),
                    "z.copy" => (place == 1) == (values[1] != 0),
                    _ => true,
                }
            };
            (0..op.fact.apart.len())
                .filter(|&n| apart(n).is_some() && into(n))
                .collect()
        };
        let through =
            |at: u32| -> Vec<Origin> { places(at).into_iter().filter_map(&apart).collect() };
        // Whether a write is one that is assumed to stay in some data, and whether it does.
        let stays = |at: u32, size: u32| {
            // One that is in its tables is in the facts, unless its address has no range.
            if is_store && !op.fact.ends.is_empty() && apart(table).is_none() {
                return Some(true);
            }
            let mut all = places(at).into_iter().filter_map(|n| confined[n].as_ref());
            let areas = all.next().filter(|_| !sys("output_stream"))?;
            Some(is_in(areas, at, size))
        };
        let end = self.seen.min(self.state.events.len());
        for event in self.state.events.get(first..end).unwrap_or_default() {
            if let Event::Write(at, size, _) = *event
                && stream.is_none()
                && let Some(stays) = stays(at, size.into())
            {
                if stays {
                    continue;
                }
                self.lost = Some(Lost::Broken(op.pc));
                return;
            }
            let broken = match *event {
                Event::Write(at, size, _) => {
                    // `z.setprop` writes to a property that it names.
                    let watched = |at: &u32| {
                        let place = self.module.place(*at)?;
                        let object = self.module.objects.contains_key(at);
                        (op.name != "z.setprop" || !object).then_some(place)
                    };
                    let hit: Vec<u32> = (at..at + u32::from(size))
                        .filter_map(|at| watched(&at))
                        .collect();
                    // A base that comes from a place can write there.
                    let own = |place: &u32| {
                        through(at).iter().flatten().flatten().any(|&from| {
                            match from.checked_sub(DATA) {
                                Some(_) => self.module.same(from, *place),
                                None => self.module.place(from) == Some(*place),
                            }
                        })
                    };
                    match op.name.as_str() {
                        _ if hit.is_empty() => None,
                        _ if interrupt && self.state.caller != 0 => Some(self.state.caller),
                        _ if stream.as_ref().is_some_and(|s| s.1) => stream.as_ref().map(|s| s.0),
                        _ if hit.iter().all(own) => None,
                        _ => ["TABLES", "BOUNDS", "NAMED"]
                            .map(assumes)
                            .contains(&true)
                            .then_some(op.pc),
                    }
                }
                Event::Call(routine, _) => {
                    let open = op.name == "z.dispatch" && assumes("REFERRED");
                    (open && !self.module.referred.contains(&routine)).then_some(op.pc)
                }
                _ => None,
            };
            let table = match (event, &stream) {
                (&Event::Write(at, size, _), Some((pc, _, Some(from)))) => {
                    let missed = (at..at + u32::from(size)).any(|at| self.module.misses(at, from));
                    missed.then_some(*pc)
                }
                (&Event::Write(at, size, _), None) => {
                    let missed = through(at).iter().any(|from| {
                        (at..at + u32::from(size)).any(|at| self.module.misses(at, from))
                    });
                    missed.then_some(op.pc)
                }
                _ => None,
            };
            if let Some(pc) = broken.or(table) {
                self.lost = Some(Lost::Broken(pc));
                return;
            }
        }
    }

    fn perform(&mut self, machine: &Machine, op: &Operation) {
        let objects = self.objects();
        let frame = self.state.frames.last_mut().unwrap();
        let slot = |n: usize| frame.values[op.operands[n]];
        let name = op.name.as_str();
        // Slots can be empty, but no operation uses what an empty one gives.
        match name {
            "memref.load" => return frame.values[op.results[0]] = slot(0),
            "memref.store" => return frame.values[op.operands[1]] = slot(0),
            _ => {}
        }
        let unset = || panic!("{:x}: {name} has an operand that nothing set", op.pc);
        let x: Vec<u16> = (0..op.operands.len())
            .map(|n| slot(n).unwrap_or_else(unset))
            .collect();
        let objects_of = match name {
            "z.insert" => 2,
            "z.attr" | "z.setattr" | "z.parent" | "z.sibling" | "z.child" | "z.remove"
            | "z.prop" | "z.propaddr" | "z.propnext" | "z.setprop" => 1,
            _ => 0,
        };
        if self
            .module
            .last
            .is_some_and(|last| x[..objects_of].iter().any(|&n| n > last))
        {
            self.lost = Some(Lost::Object);
            return;
        }
        let signed = |n: usize| x[n] as i16;
        let number = |n: usize| op.numbers[n];
        let word_of = |n: usize| op.words[n].as_str();
        let story = self.story;
        let globals = story.layout().globals as u16;
        let global = |variable: u16| globals + 2 * (variable - 16);
        let mut jump = None;
        let mut result = None;
        match name {
            "arith.constant" => {
                result = Some(match op.numbers.first() {
                    Some(&n) => n as u16,
                    None => (word_of(0) == "true").into(),
                });
            }
            "arith.addi" => result = Some(x[0].wrapping_add(x[1])),
            "arith.subi" => result = Some(x[0].wrapping_sub(x[1])),
            "arith.muli" => result = Some(x[0].wrapping_mul(x[1])),
            "arith.andi" => result = Some(x[0] & x[1]),
            "arith.ori" => result = Some(x[0] | x[1]),
            "arith.xori" => result = Some(x[0] ^ x[1]),
            "arith.cmpi" => {
                let holds = match word_of(0) {
                    "eq" => x[0] == x[1],
                    "ne" => x[0] != x[1],
                    "slt" => signed(0) < signed(1),
                    "sgt" => signed(0) > signed(1),
                    "ule" => x[0] <= x[1],
                    other => panic!("{other} is no comparison"),
                };
                result = Some(holds.into());
            }
            "cf.br" => jump = Some(&op.targets[0]),
            "cf.cond_br" => jump = Some(&op.targets[usize::from(x[0] == 0)]),
            "z.div" => result = Some((i32::from(signed(0)) / i32::from(signed(1))) as u16),
            "z.rem" => result = Some((i32::from(signed(0)) % i32::from(signed(1))) as u16),
            "z.lsh" | "z.ash" => {
                let value = match name {
                    "z.lsh" => i64::from(x[0]),
                    _ => i64::from(signed(0)),
                };
                let places = i64::from(signed(1));
                result = Some(match places {
                    0.. => value.checked_mul(1 << places.min(16)).unwrap() as u16,
                    _ => value.div_euclid(1 << (-places).min(16)) as u16,
                });
            }
            "z.loadb" => {
                let at = usize::from(x[0].wrapping_add(x[1]));
                result = Some(self.state.memory[at].into());
            }
            "z.loadw" => {
                let at = x[0].wrapping_add(x[1].wrapping_mul(2));
                result = Some(word(&self.state.memory, at.into()));
            }
            "z.storeb" => self.write(x[1].wrapping_add(x[2]), 1, x[0] % 256),
            "z.storew" => self.write(x[1].wrapping_add(x[2].wrapping_mul(2)), 2, x[0]),
            "z.scan" => {
                let (size, words) = (x[3] % 128, x[3] >= 128 && x[3] & 128 != 0);
                let mut fields = (0..x[2]).map(|n| x[1].wrapping_add(n.wrapping_mul(size)));
                let memory = &self.state.memory;
                let found = fields.find(|&at| match words {
                    true => word(memory, at.into()) == x[0],
                    false => u16::from(memory[usize::from(at)]) == x[0],
                });
                result = Some(found.unwrap_or(0));
            }
            "z.copy" => {
                let count = usize::from(signed(2).unsigned_abs());
                let place = |base: u16, n: usize| usize::from(base.wrapping_add(n as u16));
                let mut memory = self.state.memory.clone();
                let mut done = Bytes::new();
                for n in 0..count {
                    let from = match signed(2) {
                        0.. => &self.state.memory,
                        _ => &memory,
                    };
                    let (to, byte) = match x[1] {
                        0 => (place(x[0], n), 0),
                        _ => (place(x[1], n), from[place(x[0], n)]),
                    };
                    memory[to] = byte;
                    done.insert(to, byte);
                }
                self.written(done);
            }
            "z.get" => {
                let at = global(number(0) as u16);
                result = Some(word(&self.state.memory, at.into()));
            }
            "z.set" => self.write(global(number(0) as u16), 2, x[0]),
            "z.push" => frame.stack.push(x[0]),
            "z.pop" => result = Some(frame.stack.pop().unwrap()),
            "z.getvar" => {
                result = Some(match x[0] % 256 {
                    0 => *frame.stack.last().unwrap(),
                    n @ 1..16 => frame.locals[usize::from(n)],
                    n => word(&self.state.memory, global(n).into()),
                });
            }
            "z.setvar" => match x[0] % 256 {
                0 => *frame.stack.last_mut().unwrap() = x[1],
                n @ 1..16 => frame.locals[usize::from(n)] = x[1],
                n => self.write(global(n), 2, x[1]),
            },
            "z.attr" => {
                let place = objects.attribute(x[0], x[1]);
                let has = place.is_some_and(|(at, bit)| self.state.memory[at] & bit != 0);
                result = Some(has.into());
            }
            "z.setattr" => {
                if let Some((at, bit)) = objects.attribute(x[0], x[1]) {
                    let others = self.state.memory[at] & !bit;
                    let new = if word_of(0) == "true" {
                        others | bit
                    } else {
                        others
                    };
                    self.write(at as u16, 1, new.into());
                }
            }
            "z.parent" => result = Some(objects.link(&self.state.memory, x[0], PARENT)),
            "z.sibling" => result = Some(objects.link(&self.state.memory, x[0], SIBLING)),
            "z.child" => result = Some(objects.link(&self.state.memory, x[0], CHILD)),
            "z.insert" | "z.remove" => {
                let (mut memory, mut done) = (self.state.memory.clone(), Bytes::new());
                if x.iter().all(|&object| object != 0) {
                    objects.remove(&mut memory, &mut done, x[0]);
                    if let Some(&parent) = x.get(1) {
                        let next = objects.link(&memory, parent, CHILD);
                        objects.set_link(&mut memory, &mut done, x[0], SIBLING, next);
                        objects.set_link(&mut memory, &mut done, x[0], PARENT, parent);
                        objects.set_link(&mut memory, &mut done, parent, CHILD, x[0]);
                    }
                }
                self.written(done);
            }
            "z.propnext" if x[0] == 0 => result = Some(0),
            "z.propnext" => {
                let memory = &self.state.memory;
                let number = if x[1] == 0 { u16::MAX } else { x[1] };
                let (found, at, size) = objects.find(memory, x[0], number);
                result = Some(match x[1] {
                    0 => found,
                    wanted => {
                        assert_eq!(found, wanted, "a property that is not there");
                        objects.property(memory, at + size).0
                    }
                });
            }
            "z.prop" | "z.propaddr" | "z.setprop" => {
                let memory = &self.state.memory;
                let found = (x[0] != 0).then(|| objects.find(memory, x[0], x[1]));
                let found = found.filter(|p| p.0 == x[1] && p.0 != 0);
                let found = found.map(|(_, at, size)| (at as u16, size));
                match (name, found) {
                    ("z.propaddr", _) => result = Some(found.map_or(0, |(at, _)| at)),
                    ("z.prop", Some((at, 1))) => result = Some(memory[usize::from(at)].into()),
                    ("z.prop", Some((at, _))) => result = Some(word(memory, at.into())),
                    ("z.prop", None) if x[0] == 0 => result = Some(0),
                    ("z.prop", None) => {
                        let at = objects.base + 2 * usize::from(x[1]) - 2;
                        result = Some(word(memory, at));
                    }
                    (_, Some((at, 1))) => self.write(at, 1, x[2] % 256),
                    (_, Some((at, _))) => self.write(at, 2, x[2]),
                    (_, None) => assert_eq!(x[0], 0, "a property that is not there"),
                }
            }
            "z.proplen" => {
                // The byte before the data is the only size byte, or the second of two, which has
                // bit 7 set as the first has.
                result = Some(match x[0] {
                    0 => 0,
                    data => {
                        let before = u16::from(self.state.memory[usize::from(data) - 1]);
                        match (objects.old, before & 0x80) {
                            (true, _) => before / 32 + 1,
                            (_, 0) => before / 64 + 1,
                            _ if before % 64 == 0 => 64,
                            _ => before % 64,
                        }
                    }
                });
            }
            "func.call" => {
                let given = op.numbers.first().map_or(x.len(), |&n| n as usize);
                let Some(Event::Call(_, theirs)) = self.state.events.get(self.seen) else {
                    panic!("{:x}: the machine makes no call", op.pc);
                };
                // Arguments without a local are not in the text.
                let mut all = x.clone();
                all.truncate(given);
                all.extend(theirs.iter().skip(all.len()));
                self.call(self.module.names[word_of(0)], &all, x);
                assert_eq!(given, all.len(), "arguments");
            }
            "z.dispatch" if x[0] == 0 => result = Some(0),
            "z.dispatch" => {
                let address = story.layout().routine(x[0]);
                let function = self.module.addresses.get(&address);
                if let Some(targets) = &op.fact.targets {
                    let found = op.fact.assumes.iter().any(|a| a == "FOUND");
                    let held = function.map_or(found, |&function| {
                        targets.contains(&self.module.functions[function].address)
                    });
                    assert!(held, "{}: {address} is no target", op.pc);
                    self.held += 1;
                }
                let Some(&function) = function else {
                    self.lost = Some(Lost::Routine(address));
                    return;
                };
                let parameters = self.module.functions[function].parameters.len();
                let initial = |n: usize| match self.module.version {
                    ..5 => word(story.bytes(), address as usize + 1 + 2 * n),
                    _ => 0,
                };
                let given = |n: usize| x.get(n + 1).copied();
                let all = (0..parameters).map(|n| given(n).unwrap_or_else(|| initial(n)));
                self.call(function, &x[1..], all.collect());
            }
            "z.arguments" => result = Some(frame.given as u16),
            "z.catch" => result = Some(self.state.frames.len() as u16),
            "return" => return self.leave(x[0]),
            "z.throw" => {
                self.state.frames.truncate(x[1].into());
                return self.leave(x[0]);
            }
            "z.random" => {
                let Some(&Event::Random(range, value)) = self.event() else {
                    panic!("{:x}: the machine draws no number", op.pc);
                };
                assert_eq!(range, signed(0), "the range of a random number");
                let right = if range > 0 { 1..=range as u16 } else { 0..=0 };
                assert!(right.contains(&value));
                result = Some(value);
            }
            "z.line" | "z.key" => {
                let [time, stop] = [x[x.len() - 2], x[x.len() - 1]];
                let late = matches!(self.state.events.get(self.seen), Some(Event::Call(..)));
                assert!(!late || time != 0 && stop == 0, "{:x}: a timer", op.pc);
                let key = match late {
                    true => 0,
                    false => {
                        let insn = story.decode(op.pc).unwrap();
                        self.outside(machine, &insn, name == "z.line")
                    }
                };
                assert!(key < 256 && (stop == 0 || key == 0), "{:x}: a key", op.pc);
                let frame = self.state.frames.last_mut().unwrap();
                frame.values[op.results[1]] = Some(late.into());
                result = Some(key);
            }
            "z.print" => {
                for (at, byte) in self.writes_before(self.end_of_print()) {
                    self.state.memory[at] = byte;
                }
                // A new line can call a routine, and the rest is printed after that.
                if let Some(Event::Call(address, _)) = self.state.events.get(self.seen) {
                    let address = *address;
                    self.seen += 1;
                    self.state.printed = None;
                    self.state.frames.last_mut().unwrap().at -= 1;
                    let Some(&function) = self.module.addresses.get(&address) else {
                        self.lost = Some(Lost::Routine(address));
                        return;
                    };
                    let parameters = self.module.functions[function].parameters.len();
                    return self.enter(function, vec![0; parameters], 0, true);
                }
                let at = op.numbers.first().map(|&n| n as u32);
                self.print(word_of(0), &x, at);
            }
            "z.sys" => {
                let insn = story.decode(op.pc).unwrap();
                assert_eq!(insn.op.name(), word_of(0), "{:x}: the name", op.pc);
                if self.state.events.get(self.seen) == Some(&Event::Reset) {
                    self.seen += 1;
                    assert_eq!(word_of(0), "restore_undo");
                    let (memory, frames) = self.state.undo.pop().unwrap();
                    (self.state.memory, self.state.frames) = (memory, frames);
                    self.header(machine);
                    return;
                }
                let writes = op.words.iter().skip(1).any(|w| w == "writes");
                let value = self.outside(machine, &insn, writes);
                let frame = self.state.frames.last_mut().unwrap();
                if let Some(&place) = op.results.first() {
                    if word_of(0) == "save_undo" && value == 1 {
                        frame.values[place] = Some(2);
                        let kept = (self.state.memory.clone(), self.state.frames.clone());
                        self.state.undo.push(kept);
                    }
                    result = Some(value);
                }
            }
            "z.stop" => match word_of(0) {
                "restart" => {
                    assert_eq!(self.event(), Some(&Event::Reset));
                    let size = self.state.memory.len();
                    self.state.memory.copy_from_slice(&story.bytes()[..size]);
                    self.header(machine);
                    return self.begin(machine);
                }
                other => panic!("{:x}: the machine goes on after {other}", op.pc),
            },
            "z.jump" => {
                let to = number(0) + i64::from(signed(0));
                assert_eq!(to as u32, machine.pc(), "{:x}: a jump", op.pc);
                self.lost = Some(Lost::Jump);
            }
            other => panic!("{:x}: {other} has no meaning here", op.pc),
        }
        let frame = self.state.frames.last_mut().unwrap();
        if let Some(value) = result {
            frame.values[op.results[0]] = Some(value);
            self.held += hold(op, "the result", &op.fact.results, &[value]);
        }
        if let Some((label, arguments)) = jump {
            let (at, parameters) = &self.module.functions[frame.function].blocks[label];
            let given: Vec<_> = arguments.iter().map(|&a| frame.values[a]).collect();
            for (&parameter, value) in parameters.iter().zip(given) {
                frame.values[parameter] = value;
            }
            frame.at = *at;
            frame.again = label.starts_with("^i");
        }
    }

    /// Take the header of the machine, as a restored state has that of the interpreter (S 11).
    fn header(&mut self, machine: &Machine) {
        let size = 64.min(self.state.memory.len());
        self.state.memory[..size].copy_from_slice(&machine.memory()[..size]);
    }
}
