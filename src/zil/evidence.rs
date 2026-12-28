//! Compare relocation choices at original word addresses.
use super::{Symbols, quote, symbol};
use crate::{Disassembly, Facts, Initializer, Needs, Op, Role, Story};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

struct Site<'a> {
    init: &'a Initializer,
    needs: Option<&'a Needs>,
    original: Option<String>,
    candidate: Option<String>,
    proven: bool,
}

#[derive(Default)]
pub(super) struct Evidence<'a> {
    sites: BTreeMap<u32, Site<'a>>,
    apply: bool,
    uncovered: usize,
    pub arity: BTreeMap<u32, usize>,
}

impl<'a> Evidence<'a> {
    pub fn new(input: Option<(&'a Facts, bool)>, found: &Disassembly) -> Result<Self, String> {
        let Some((facts, apply)) = input else {
            return Ok(Self::default());
        };
        let routines: BTreeMap<_, _> = found.routines.iter().map(|r| (r.address, r)).collect();
        let lifted: BTreeSet<_> = facts.operations().map(|op| op.routine).collect();
        if facts.about.dezorkify != env!("CARGO_PKG_VERSION")
            || facts.about.story.sha256 != found.sha256
            || routines.keys().copied().ne(lifted)
        {
            return Err("facts do not match this lift".into());
        }
        let code = crate::pcode::instructions(found);
        let mut paths = BTreeMap::new();
        let mut sites = BTreeMap::new();
        let trusted = facts.about.unknown.is_empty() && facts.about.options.open.is_empty();
        let basic = |names: &[String]| {
            names
                .iter()
                .all(|a| matches!(a.as_str(), "LEGAL" | "FOUND"))
        };
        let proven = |n: &Needs| n.proven && n.others.is_empty() && basic(&n.assumptions);
        let mut arity = BTreeMap::<u32, usize>::new();
        for op in facts
            .operations()
            .filter(|op| op.name() == "z.dispatch" && !op.never())
        {
            let Some(targets) = op.targets() else {
                continue;
            };
            if !trusted
                || !op
                    .needs()
                    .map_or_else(|| basic(&facts.about.assumes), proven)
            {
                continue;
            }
            let reachable = paths
                .entry(op.routine)
                .or_insert_with(|| crate::pcode::reachable(&code, routines[&op.routine].entry));
            let Some(call) = code.get(&op.pc).filter(|_| reachable.contains(&op.pc)) else {
                return Err(format!("invalid dispatch at {:x}", op.pc));
            };
            // Timed input dispatches its interrupt routine without arguments.
            if call.routine_place() != Some(0) {
                continue;
            }
            let arguments = call.operands().len().saturating_sub(1);
            for &target in targets {
                if arguments > 0
                    && let Some(routine) = routines.get(&Some(target))
                    && routine.entry != found.initial_pc
                    && arguments > routine.locals.len()
                {
                    let count = arity.entry(target).or_default();
                    *count = (*count).max(arguments);
                }
            }
        }
        for (init, needs) in facts.initializers() {
            for src in &init.sources {
                let reachable = paths.entry(src.routine).or_insert_with(|| {
                    crate::pcode::reachable(&code, routines[&src.routine].entry)
                });
                if !reachable.contains(&src.pc)
                    || !matches!(
                        (src.name.as_str(), code.get(&src.pc).map(|i| i.op)),
                        (
                            "z.loadw",
                            Some(Op::Loadw | Op::Pull | Op::PushStack | Op::PopStack)
                        ) | ("z.prop", Some(Op::GetProp))
                            | ("z.get", Some(_))
                    )
                {
                    return Err(format!("invalid role source at {:x}", src.pc));
                }
            }
            sites.insert(
                init.address,
                Site {
                    init,
                    needs,
                    original: None,
                    candidate: None,
                    proven: trusted && needs.is_some_and(proven),
                },
            );
        }
        Ok(Self {
            sites,
            arity,
            apply,
            uncovered: 0,
        })
    }

    pub fn word(
        &mut self,
        story: &Story,
        found: &Symbols<'_>,
        address: u32,
        original: String,
    ) -> String {
        let Some(site) = self.sites.get_mut(&address) else {
            self.uncovered += 1;
            return original;
        };
        let n = site.init.word;
        let choice = match site.init.role {
            Role::Routine if n != 0 => symbol(story, found, n).filter(|s| s.starts_with('R')),
            Role::Text if n != 0 && found.strings.contains(&n) => story
                .text(story.layout().string(n))
                .ok()
                .map(|(s, _)| quote(&s)),
            Role::Table if found.tables.contains(&u32::from(n)) => Some(format!("T{n:X}")),
            _ => None,
        };
        site.original = Some(original.clone());
        site.candidate = choice;
        if self.apply
            && site.proven
            && let Some(ref name) = site.candidate
        {
            return name.clone();
        }
        original
    }

    /// A word vector can also satisfy the byte-string length convention.
    /// Keep every byte outside a justified relocation at its original offset.
    pub fn byte_table(
        &mut self,
        story: &Story,
        found: &Symbols<'_>,
        start: u32,
        bytes: &[u8],
    ) -> Option<String> {
        use std::fmt::Write;
        let end = start + bytes.len() as u32;
        let addresses: Vec<_> = self
            .sites
            .range(start..end - 1)
            .map(|(&at, _)| at)
            .collect();
        let mut next = start;
        let mut body = String::new();
        let raw = |out: &mut String, from: u32, to: u32| {
            for byte in &bytes[(from - start) as usize..(to - start) as usize] {
                write!(out, " <BYTE {byte}>").unwrap();
            }
        };
        for at in addresses {
            let offset = (at - start) as usize;
            let old = format!("{} {}", bytes[offset], bytes[offset + 1]);
            let name = self.word(story, found, at, old.clone());
            if name != old {
                raw(&mut body, next, at);
                write!(body, " {name}").unwrap();
                next = at + 2;
            }
        }
        if body.is_empty() {
            return None;
        }
        raw(&mut body, next, end);
        Some(body)
    }

    pub fn report(&self) -> Value {
        let mut counts = BTreeMap::<&str, usize>::new();
        let mut sites = vec![];
        for site in self.sites.values() {
            let status = if site.init.role == Role::Conflict {
                "conflict"
            } else if !site.proven {
                "conditional"
            } else if site.original.is_none() || site.candidate.is_none() {
                "unavailable"
            } else {
                "proven"
            };
            *counts.entry(status).or_default() += 1;
            let differs = site.original.is_some()
                && site.candidate.is_some()
                && site.original != site.candidate;
            if differs {
                *counts.entry("disagreements").or_default() += 1;
            }
            if differs && self.apply && site.proven {
                *counts.entry("changed").or_default() += 1;
            }
            sites.push(json!({"address":site.init.address,"word":site.init.word,"role":site.init.role,"sources":site.init.sources,"needs":site.needs,"status":status,"original":site.original,"candidate":site.candidate}));
        }
        counts.insert("uncovered", self.uncovered);
        counts.insert("indirect_signatures", self.arity.len());
        json!({"apply":self.apply,"counts":counts,"sites":sites,"arity":self.arity})
    }
}
