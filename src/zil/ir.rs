//! Original-story identities and semantic links from the ZIL writer.
mod code;
mod dependencies;
mod dispatch;
mod outcomes;
mod paths;
mod queue;
mod symbolic;
mod syntax;
mod totals;
mod writes;
pub use code::*;
pub use dependencies::*;
pub use dispatch::*;
pub use outcomes::*;
pub use paths::*;
pub use queue::*;
pub use symbolic::*;
pub use syntax::*;
pub use totals::*;
pub use writes::*;

use super::{Writer, planner};
use crate::{Disassembly, Facts, Identity, Object, Routine, Story, Word};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ops::Range};

/// Half-open UTF-8 byte range in the exact emitted file.
pub type Span = Range<usize>;

#[derive(Debug, Clone, Serialize)]
pub struct Options {
    pub sweep: bool,
    pub routines: Vec<u32>,
    pub experimental_inform: bool,
    /// Include the initial V3 byte-addressable memory image.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub initial_memory: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sweep: true,
            routines: vec![],
            experimental_inform: false,
            initial_memory: false,
        }
    }
}

/// Text and sidecar share one disassembly, analysis and emission.
pub struct Recovery {
    pub text: String,
    pub ir: Ir,
    pub metrics: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct Ir {
    pub schema: [u32; 2],
    pub producer: &'static str,
    pub revision: &'static str,
    pub story: Identity,
    pub version: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_memory: Option<InitialMemory>,
    pub options: Options,
    pub zil_sha256: String,
    pub dictionary: Vec<Word>,
    pub globals: Vec<Global>,
    pub attributes: Vec<Symbol>,
    pub properties: Vec<Symbol>,
    pub objects: Vec<Entity>,
    pub exits: crate::idioms::Exits,
    pub syntax: Option<Syntax>,
    pub dispatch: Dispatch,
    #[serde(skip_serializing_if = "EffectPaths::is_empty")]
    pub effect_paths: EffectPaths,
    pub outcomes: Option<Outcomes>,
    pub totals: Totals,
    pub dependencies: Dependencies,
    pub routines: Vec<Body>,
    pub synthetic: Vec<Span>,
}

/// Original V3 bytes before interpreter header updates or the first instruction.
#[derive(Debug, Serialize)]
pub struct InitialMemory {
    pub initial_pc: u32,
    pub globals: u32,
    pub objects: u32,
    pub static_base: u32,
    pub high: u32,
    pub bytes: Vec<u8>,
}

impl InitialMemory {
    fn new(story: &Story) -> Result<Self, String> {
        let layout = story.layout();
        if layout.version != 3 {
            return Err("initial memory requires a V3 story".into());
        }
        let end = layout.length.min(1 << 16) as usize;
        Ok(Self {
            initial_pc: layout.initial_pc,
            globals: layout.globals,
            objects: layout.objects,
            static_base: layout.static_base,
            high: layout.high,
            bytes: story.bytes()[..end].to_vec(),
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Symbol {
    pub id: u8,
    /// Address of the original default word for a property.
    pub offset: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<u16>,
    pub span: Option<Span>,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct Global {
    /// Zero-based G number, distinct from the raw VM variable.
    pub slot: u8,
    pub variable: u8,
    pub name: String,
    pub offset: u32,
    pub initial: u16,
    /// Candidate static word table at the initial address, excluding the count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counted_words: Option<Vec<u16>>,
    pub span: Option<Span>,
}

#[derive(Debug, Serialize)]
pub struct Entity {
    /// Original object number, display text, tree links, flags and raw properties.
    #[serde(flatten)]
    pub object: Object,
    pub symbol: String,
    pub offset: u32,
    pub span: Span,
    pub fields: Vec<Field>,
}

#[derive(Debug, Serialize)]
pub struct Field {
    pub property: u8,
    pub offset: u32,
    pub span: Span,
    /// A packed word that addresses emitted code. The handler role needs
    /// independent evidence, e.g. a dispatch stage reading this property.
    pub candidate_routine: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct Body {
    /// Original routine header address or the entry PC for headerless code.
    pub id: u32,
    pub entry: u32,
    pub name: String,
    pub locals: Vec<u16>,
    pub span: Span,
    pub forms: Vec<Form>,
    pub instructions: Vec<Instruction>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guard_expressions: Vec<Expression>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub traversals: Vec<Traversal>,
}

#[derive(Debug, Serialize)]
pub struct Form {
    pub span: Span,
    pub origins: Vec<Range<u32>>,
    pub synthetic: bool,
}

/// Recover a story's text and its typed source map.
pub fn recover(story: &Story, options: Options) -> Result<Recovery, String> {
    let found = crate::disassemble(story, &options.routines, options.sweep);
    from_disassembly(story, &found, options)
}

pub(crate) fn from_disassembly(
    story: &Story,
    found: &Disassembly,
    options: Options,
) -> Result<Recovery, String> {
    let initial_memory = options
        .initial_memory
        .then(|| InitialMemory::new(story))
        .transpose()?;
    let facts = super::analyze(story, found)?;
    let mut builder = Builder::default();
    let (text, metrics) = super::render(
        story,
        found,
        options.experimental_inform,
        &facts,
        &BTreeMap::new(),
        planner::Plan::default(),
        Some(&mut builder),
    )?;
    let dispatch = dispatch::build(
        &builder.routines,
        &facts,
        builder.syntax.as_ref(),
        builder.perform,
    );
    let exits = crate::idioms::exit_evidence(story, found, &facts).map_err(|e| e.to_string())?;
    let mut ir = Ir {
        schema: [1, 8],
        initial_memory,
        outcomes: None,
        dependencies: Dependencies::default(),
        totals: totals::build(&builder.routines),
        effect_paths: paths::build(story.layout(), &builder, &dispatch),
        producer: env!("CARGO_PKG_VERSION"),
        revision: env!("DEZORKIFY_REVISION"),
        version: found.version,
        story: facts.about.story.clone(),
        options,
        zil_sha256: Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        dictionary: story.dictionary().map_err(|e| e.to_string())?,
        globals: builder.globals,
        attributes: builder.attributes,
        properties: builder.properties,
        objects: builder.objects,
        exits,
        syntax: builder.syntax,
        dispatch,
        routines: builder.routines,
        synthetic: builder.synthetic,
    };
    ir.dependencies = dependencies::build(&ir, story.layout(), &facts);
    ir.outcomes = Some(outcomes::build(&ir));
    Ok(Recovery { text, ir, metrics })
}

#[derive(Default)]
pub(super) struct Builder {
    globals: Vec<Global>,
    attributes: Vec<Symbol>,
    properties: Vec<Symbol>,
    objects: Vec<Entity>,
    perform: Option<u32>,
    syntax: Option<Syntax>,
    routines: Vec<Body>,
    pub synthetic: Vec<Span>,
}

impl Builder {
    pub(super) fn declarations(
        &mut self,
        story: &Story,
        writer: &Writer<'_>,
        tree: &[Object],
        data: DataMap,
        syntax_start: usize,
    ) {
        let found = writer.found;
        self.perform = found.actions.perform;
        self.syntax = writer
            .grammar
            .as_ref()
            .map(|g| g.syntax_ir.export(syntax_start))
            .or_else(|| {
                found
                    .parser
                    .as_ref()
                    .map(|p| p.syntax_ir.export(data.base.unwrap()))
            });
        let v3 = story.layout().version == 3;
        let attributes = if v3 { 32 } else { 48 };
        self.attributes = (0..attributes)
            .map(|id| Symbol {
                id,
                name: format!("FLAG{id}"),
                offset: None,
                default: None,
                span: data.flags.get(&id).cloned(),
            })
            .collect();
        let memory = story.memory();
        self.properties = data
            .names
            .into_iter()
            .enumerate()
            .skip(1)
            .map(|(id, name)| {
                let offset = story.layout().objects + 2 * (id as u32 - 1);
                Symbol {
                    id: id as u8,
                    name,
                    offset: Some(offset),
                    default: memory.word(offset).ok(),
                    span: data.defaults.get(&(id as u8)).cloned(),
                }
            })
            .collect();
        for slot in 0..240u8 {
            let offset = story.layout().globals + 2 * u32::from(slot);
            let Ok(initial) = memory.word(offset) else {
                break;
            };
            let variable = slot + 16;
            self.globals.push(Global {
                slot,
                variable,
                name: writer
                    .grammar
                    .as_ref()
                    .and_then(|g| g.table(crate::Operand::Variable(variable)))
                    .map_or_else(|| found.global(variable), String::from),
                offset,
                initial,
                counted_words: None,
                span: data.globals.get(&slot).cloned(),
            });
        }
        super::data::initial_tables(story, found, &mut self.globals);
        for (index, object) in tree.iter().enumerate() {
            let fields = object
                .properties
                .iter()
                .map(|p| {
                    let candidate_routine = found.field_routine(story, p).map(Routine::start);
                    Field {
                        property: p.id,
                        offset: p.address,
                        span: data.fields[&(object.id, p.address)].clone(),
                        candidate_routine,
                    }
                })
                .collect();
            self.objects.push(Entity {
                symbol: writer.objects[index].clone(),
                offset: story.object_entry(object.id),
                span: data.objects[&object.id].clone(),
                object: object.clone(),
                fields,
            });
        }
    }

    pub(super) fn routine(
        &mut self,
        r: &Routine,
        facts: &Facts,
        layout: &crate::Layout,
        name: String,
        span: Span,
        forms: Vec<Form>,
    ) {
        let mut body = Body {
            id: r.start(),
            entry: r.entry,
            name,
            locals: r.locals.clone(),
            span,
            forms,
            instructions: code::instructions(r, facts, layout),
            guard_expressions: vec![],
            traversals: vec![],
        };
        symbolic::build(&mut body);
        self.routines.push(body);
    }
}

#[derive(Default)]
pub(super) struct DataMap {
    base: Option<usize>,
    globals: BTreeMap<u8, Span>,
    objects: BTreeMap<u16, Span>,
    fields: BTreeMap<(u16, u32), Span>,
    flags: BTreeMap<u8, Span>,
    defaults: BTreeMap<u8, Span>,
    pub names: Vec<String>,
}
impl DataMap {
    pub fn new(base: Option<usize>) -> Self {
        Self {
            base,
            ..Self::default()
        }
    }
    pub fn enabled(&self) -> bool {
        self.base.is_some()
    }
    pub fn global(&mut self, id: u8, span: Span) {
        if let Some(b) = self.base {
            self.globals.insert(id, b + span.start..b + span.end);
        }
    }
    pub fn object(&mut self, id: u16, span: Span) {
        if let Some(b) = self.base {
            self.objects.insert(id, b + span.start..b + span.end);
        }
    }
    pub fn flag(&mut self, id: u8, span: Span) {
        if let Some(b) = self.base {
            self.flags.insert(id, b + span.start..b + span.end);
        }
    }
    pub fn default_word(&mut self, id: u8, span: Span) {
        if let Some(b) = self.base {
            self.defaults.insert(id, b + span.start..b + span.end);
        }
    }
    pub fn property(&mut self, object: u16, offset: u32, span: Span) {
        if let Some(b) = self.base {
            self.fields
                .insert((object, offset), b + span.start..b + span.end);
        }
    }
}

#[derive(Default)]
pub(super) struct SourceMap {
    pub children: BTreeMap<u32, Vec<u32>>,
    lines: Vec<(Span, Vec<u32>)>,
}

impl SourceMap {
    pub fn line(&mut self, start: usize, text: &str, pcs: Vec<u32>) {
        let prefix = if text.starts_with("<COND (") {
            7
        } else if text.starts_with(") (") {
            3
        } else {
            0
        };
        self.lines.push((start + prefix..start + text.len(), pcs));
    }

    /// The routine writer indents each body line by two additional bytes.
    pub fn finish(self, r: &Routine, base: usize, body: &str) -> Vec<Form> {
        let mut newlines = body.match_indices('\n').peekable();
        let mut offset = base + 2;
        let mut forms = Vec::with_capacity(self.lines.len());
        for (span, mut pcs) in self.lines {
            while newlines.next_if(|(pos, _)| *pos < span.start).is_some() {
                offset += 2;
            }
            let start = offset + span.start;
            while newlines.next_if(|(pos, _)| *pos < span.end).is_some() {
                offset += 2;
            }
            let mut origins = Vec::new();
            while let Some(pc) = pcs.pop() {
                let i = r.code.binary_search_by_key(&pc, |l| l.insn.pc).unwrap();
                origins.push(pc..r.code[i].insn.next);
                if let Some(folded) = self.children.get(&pc) {
                    pcs.extend(folded);
                }
            }
            origins.sort_unstable_by_key(|range| range.start);
            forms.push(Form {
                span: start..offset + span.end,
                synthetic: origins.is_empty(),
                origins,
            });
        }
        forms
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn initial_memory_respects_v3_byte_address_limit() {
        let mut bytes = vec![0; 65538];
        bytes[0] = 3;
        bytes[65535] = 7;
        bytes[65536] = 9;
        let image = InitialMemory::new(&Story::new(bytes.clone()).unwrap()).unwrap();
        assert_eq!(image.bytes, bytes[..65536]);
        bytes[0] = 5;
        assert!(InitialMemory::new(&Story::new(bytes).unwrap()).is_err());
    }
}
