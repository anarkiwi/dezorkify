//! Compare relocation choices at original word addresses.
use super::{Symbols, quote, symbol};
use crate::{Disassembly, Facts, Initializer, Needs, Role, Story};
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct Site<'a> {
    init: &'a Initializer,
    needs: Option<&'a Needs>,
    original: Option<String>,
    candidate: Option<String>,
    proven: bool,
}

impl Site<'_> {
    fn form(&self, story: &Story, found: &Symbols<'_>, key: &str) -> Option<String> {
        let n = self.init.word;
        match key {
            "original" => self.original.clone(),
            "numeric" => Some(n.to_string()),
            "routine" if n != 0 => symbol(story, found, n).filter(|s| s.starts_with('R')),
            "text" if n != 0 && found.strings.contains(&n) => story
                .text(story.layout().string(n))
                .ok()
                .map(|(s, _)| quote(&s)),
            "table" if found.tables.contains(&u32::from(n)) => Some(format!("T{n:X}")),
            _ => None,
        }
    }
}

pub(super) struct Evidence<'a> {
    sites: BTreeMap<u32, Site<'a>>,
    uncovered: usize,
    overrides: &'a BTreeMap<u32, String>,
    pub arity: BTreeMap<u32, usize>,
}

impl<'a> Evidence<'a> {
    pub fn new(
        facts: &'a Facts,
        found: &Disassembly,
        overrides: &'a BTreeMap<u32, String>,
    ) -> Result<Self, String> {
        let arity = facts.checked_arities(found)?;
        let mut sites = BTreeMap::new();
        for (init, needs) in facts.initializers() {
            sites.insert(
                init.address,
                Site {
                    init,
                    needs,
                    original: None,
                    candidate: None,
                    proven: needs.is_some() && facts.proven(needs),
                },
            );
        }
        for &at in overrides.keys() {
            if !sites.contains_key(&at) {
                return Err(format!("unknown initializer at {at:x}"));
            }
            if overrides.contains_key(&(at + 1)) {
                return Err(format!("overlapping initializer choices at {at:x}"));
            }
        }
        Ok(Self {
            sites,
            overrides,
            arity,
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
        site.original = Some(original.clone());
        let key = match site.init.role {
            Role::Routine => "routine",
            Role::Text => "text",
            Role::Table => "table",
            Role::Conflict => "",
        };
        site.candidate = site.form(story, found, key);
        if let Some(key) = self.overrides.get(&address) {
            return site.form(story, found, key).unwrap_or(original);
        }
        if site.proven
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

    pub fn report(&self, story: &Story, found: &Symbols<'_>) -> Result<Value, String> {
        let mut reasons = BTreeMap::<&str, usize>::new();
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
            for reason in &site.init.reasons {
                *reasons.entry(reason).or_default() += 1;
            }
            let address = site.init.address;
            let mut forms = BTreeMap::new();
            if site.original.is_some() {
                for key in ["original", "numeric", "routine", "text", "table"] {
                    if let Some(form) = site.form(story, found, key) {
                        forms.insert(key, form);
                    }
                }
            }
            let selected =
                if let Some(key) = self.overrides.get(&address) {
                    Some(forms.get(key.as_str()).ok_or_else(|| {
                        format!("unavailable initializer form {key} at {address:x}")
                    })?)
                } else if site.proven && site.candidate.is_some() {
                    site.candidate.as_ref()
                } else {
                    site.original.as_ref()
                };
            if site.original.is_some()
                && site.candidate.is_some()
                && site.original != site.candidate
            {
                *counts.entry("disagreements").or_default() += 1;
            }
            if selected != site.original.as_ref() {
                *counts.entry("changed").or_default() += 1;
            }
            let authority = selected.map(|_| {
                if self.overrides.contains_key(&address) {
                    "override"
                } else if site.proven && site.candidate.is_some() {
                    "mlir"
                } else {
                    "fallback"
                }
            });
            if let Some(key) = authority {
                *counts.entry(key).or_default() += 1;
            }
            let selected = selected.map(|text| {
                forms
                    .iter()
                    .find(|(key, value)| **key != "original" && *value == text)
                    .map_or("original", |(&key, _)| key)
            });
            sites.push(json!({
                "address": address, "word": site.init.word, "role": site.init.role,
                "sources": site.init.sources, "reasons": site.init.reasons,
                "needs": site.needs, "status": status, "authority":authority,
                "original": site.original, "candidate": site.candidate,
                "forms": forms, "selected": selected
            }));
        }
        counts.insert("uncovered", self.uncovered);
        counts.insert("indirect_signatures", self.arity.len());
        Ok(json!({"counts":counts,"reason_counts":reasons,"sites":sites,"arity":self.arity}))
    }
}
