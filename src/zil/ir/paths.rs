//! Shared call contexts for command and interpreter callback effects.
use super::{Body, Builder, Call, Dispatch, Effect, Guard, Instruction, Phase, code};
use crate::{
    Layout, Op, Target,
    idioms::flow::{self, Origin, Origins, State},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize)]
pub struct EffectPaths {
    pub roots: Vec<CommandRoot>,
    pub callbacks: Vec<CallbackRoot>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub queues: Vec<super::Queue>,
    pub contexts: Vec<Context>,
}

impl EffectPaths {
    pub(super) fn is_empty(&self) -> bool {
        self.contexts.is_empty() && self.queues.is_empty()
    }
}

#[derive(Debug, Serialize)]
pub struct CommandRoot {
    pub stage: u32,
    pub read: u32,
    pub action: Option<u16>,
    pub receiver: Option<u16>,
    pub context: usize,
}

#[derive(Debug, Serialize)]
pub struct CallbackRoot {
    pub routine: u32,
    pub pc: u32,
    pub context: usize,
}

#[derive(Debug, Serialize)]
pub struct Context {
    pub routine: u32,
    /// Supplied local values. Omitted locals use the story header defaults.
    pub arguments: Vec<Option<u16>>,
    pub sites: Vec<EffectSite>,
}

#[derive(Debug, Serialize)]
pub struct EffectSite {
    pub pc: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<Guard>,
    /// Constants shared by every incoming path, in encoded operand order.
    pub operands: Vec<Option<u16>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub callees: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property_call: Option<PropertyCall>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unresolved: bool,
    /// A possible call to dispatch.perform starts a new command.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub redispatch: bool,
}

/// Conditional on the receiver and the original property value at the read.
#[derive(Debug, Serialize)]
pub struct PropertyCall {
    pub read: u32,
    pub property: u16,
    pub candidates: Vec<ReceiverCall>,
}

#[derive(Debug, Serialize)]
pub struct ReceiverCall {
    pub receiver: u16,
    pub context: usize,
}

fn sole(values: &Origins) -> Option<Origin> {
    (values.len() == 1).then(|| *values.first().unwrap())
}

fn constants(values: &[Origins]) -> Vec<Option<u16>> {
    values
        .iter()
        .map(|v| match sole(v) {
            Some(Origin::Constant(n)) => Some(n),
            _ => None,
        })
        .collect()
}

pub(super) fn index(body: &Body, pc: u32) -> Option<usize> {
    body.instructions
        .binary_search_by_key(&pc, |i| i.insn.pc)
        .ok()
}

/// Solve before emitting edges. A later predecessor may invalidate a
/// tentative target, argument or branch outcome.
pub(super) fn states(
    body: &Body,
    initial: State,
    merge: fn(&mut State, &State) -> bool,
) -> Vec<Option<State>> {
    let mut before = vec![None; body.instructions.len()];
    let Some(entry) = index(body, body.entry) else {
        return before;
    };
    before[entry] = Some(initial);
    let mut work = BTreeSet::from([entry]);
    while let Some(i) = work.pop_first() {
        let ins = &body.instructions[i];
        let mut after = before[i].clone().unwrap();
        let values = code::step(&mut after, ins);
        let decided = ins.insn.branch.and_then(|b| {
            let yes = flow::predicate(ins.insn.op, &constants(&values))?;
            Some(if yes == b.when {
                b.to
            } else {
                Target::Address(ins.insn.next)
            })
        });
        for &pc in &ins.successors {
            if decided.is_some_and(|to| to != Target::Address(pc)) {
                continue;
            }
            let Some(next) = index(body, pc) else {
                continue;
            };
            if let Some(known) = &mut before[next] {
                if !merge(known, &after) {
                    continue;
                }
            } else {
                before[next] = Some(after.clone());
            }
            work.insert(next);
        }
    }
    before
}

struct Graph<'a> {
    layout: &'a Layout,
    perform: Option<u32>,
    bodies: BTreeMap<u32, &'a Body>,
    fields: &'a BTreeMap<u16, Vec<(u16, u32)>>,
    keys: BTreeMap<(u32, Vec<Option<u16>>), usize>,
    paths: EffectPaths,
}

impl Graph<'_> {
    fn expand(&mut self, mut i: usize) {
        while i < self.paths.contexts.len() {
            let ctx = &self.paths.contexts[i];
            let body = self.bodies[&ctx.routine];
            let arguments = ctx.arguments.clone();
            self.paths.contexts[i].sites = self.sites(body, &arguments);
            i += 1;
        }
    }

    fn intern(&mut self, routine: u32, args: &[Option<u16>]) -> Option<usize> {
        let body = self.bodies.get(&routine)?;
        let arguments = args[..args.len().min(body.locals.len())].to_vec();
        let id = self.paths.contexts.len();
        Some(
            *self
                .keys
                .entry((routine, arguments.clone()))
                .or_insert_with(|| {
                    self.paths.contexts.push(Context {
                        routine,
                        arguments,
                        sites: vec![],
                    });
                    id
                }),
        )
    }

    fn property(
        &mut self,
        body: &Body,
        before: &[Option<State>],
        target: &Origins,
        targets: Option<&[u32]>,
        args: &[Option<u16>],
    ) -> Option<PropertyCall> {
        let Origin::Result(read) = sole(target)? else {
            return None;
        };
        let i = index(body, read)?;
        let ins = &body.instructions[i].insn;
        if ins.op != Op::GetProp {
            return None;
        }
        let values = constants(&before[i].clone()?.operands(ins));
        let [receiver, Some(property)] = values[..] else {
            return None;
        };
        let mut candidates = vec![];
        for &(object, routine) in self.fields.get(&property)? {
            if targets.is_none_or(|t| t.contains(&routine))
                && receiver.is_none_or(|n| n == object)
                && let Some(context) = self.intern(routine, args)
            {
                candidates.push(ReceiverCall {
                    receiver: object,
                    context,
                });
            }
        }
        Some(PropertyCall {
            read,
            property,
            candidates,
        })
    }

    fn link(
        &mut self,
        body: &Body,
        before: &[Option<State>],
        call: &Call,
        target: &Origins,
        site: &mut EffectSite,
    ) {
        let args = &site.operands[1..];
        let direct;
        let targets = match site.operands[0] {
            Some(0) => return,
            Some(packed) => {
                direct = self.layout.routine(packed);
                std::slice::from_ref(&direct)
            }
            None => {
                let known = call.targets.as_deref();
                site.unresolved = known.is_none();
                site.property_call = self.property(body, before, target, known, args);
                known.unwrap_or_default()
            }
        };
        let conditional: BTreeSet<_> = site
            .property_call
            .iter()
            .flat_map(|p| p.candidates.iter().map(|c| c.context))
            .collect();
        for &routine in targets {
            if Some(routine) == self.perform {
                site.redispatch = true;
                continue;
            }
            match self.intern(routine, args) {
                Some(id) if !conditional.contains(&id) => site.callees.push(id),
                None => site.unresolved = true,
                _ => {}
            }
        }
    }

    fn sites(&mut self, body: &Body, arguments: &[Option<u16>]) -> Vec<EffectSite> {
        let before = states(body, State::arguments(&body.locals, arguments), State::meet);
        let mut sites = vec![];
        for (ins, state) in body.instructions.iter().zip(&before) {
            if !relevant(ins) {
                continue;
            }
            let Some(mut state) = state.clone() else {
                continue;
            };
            let values = state.operands(&ins.insn);
            let operands = constants(&values);
            let mut site = EffectSite {
                pc: ins.insn.pc,
                guards: ins.guards.clone(),
                operands,
                callees: vec![],
                property_call: None,
                unresolved: false,
                redispatch: false,
            };
            if let Some(call) = &ins.call {
                if call.callback {
                    site.unresolved = call.targets.is_none();
                } else {
                    self.link(body, &before, call, &values[0], &mut site);
                }
            }
            sites.push(site);
        }
        sites
    }
}

pub(super) fn relevant(ins: &Instruction) -> bool {
    ins.call.is_some()
        || ins.effects.iter().any(|e| match e {
            Effect::Result { variable } => *variable >= flow::GLOBAL,
            Effect::Variable { variable, .. } | Effect::Adjust { variable, .. } => variable
                .constant()
                .is_none_or(|v| v >= u16::from(flow::GLOBAL)),
            Effect::Table { value, .. } | Effect::Property { value, .. } => value.is_some(),
            _ => true,
        })
}

pub(super) fn build(layout: &Layout, builder: &Builder, dispatch: &Dispatch) -> EffectPaths {
    let mut fields = BTreeMap::<_, Vec<_>>::new();
    for entity in &builder.objects {
        for field in &entity.fields {
            if let Some(routine) = field.candidate_routine {
                fields
                    .entry(u16::from(field.property))
                    .or_default()
                    .push((entity.object.id, routine));
            }
        }
    }
    let mut g = Graph {
        layout,
        perform: dispatch.perform,
        bodies: builder.routines.iter().map(|b| (b.id, b)).collect(),
        fields: &fields,
        keys: BTreeMap::new(),
        paths: EffectPaths::default(),
    };
    if let Some(d) = dispatch
        .candidates
        .iter()
        .find(|d| Some(d.routine) == dispatch.perform)
    {
        let body = g.bodies[&d.routine];
        for stage in &d.stages {
            let ins = &body.instructions[index(body, stage.pc).unwrap()];
            let call = ins.call.as_ref().unwrap();
            for source in &stage.sources {
                let mut choices = BTreeSet::new();
                match source.phase {
                    Phase::Default | Phase::Preaction => {
                        if let Some(syntax) = &builder.syntax {
                            for row in &syntax.alternatives {
                                let handler = if source.phase == Phase::Default {
                                    row.handler
                                } else {
                                    row.preaction
                                };
                                if let Some(address) = handler.address {
                                    choices.insert((Some(row.action), None, address));
                                }
                            }
                        }
                    }
                    Phase::Unknown => continue,
                    _ => {
                        if let Some(fields) = source.property.and_then(|p| g.fields.get(&p)) {
                            choices.extend(fields.iter().map(|&(id, r)| (None, Some(id), r)));
                        }
                    }
                }
                for (action, receiver, routine) in choices {
                    let mut args: Vec<_> = call.arguments.iter().map(|x| x.constant()).collect();
                    let targets = if let Some(arg) = source.argument {
                        args[arg - 1] = layout.packed_routine(routine);
                        call.targets.as_deref().unwrap_or_default()
                    } else {
                        if call
                            .targets
                            .as_ref()
                            .is_some_and(|targets| !targets.contains(&routine))
                        {
                            continue;
                        }
                        std::slice::from_ref(&routine)
                    };
                    for &target in targets {
                        if let Some(context) = g.intern(target, &args) {
                            g.paths.roots.push(CommandRoot {
                                stage: stage.pc,
                                read: source.read,
                                action,
                                receiver,
                                context,
                            });
                        }
                    }
                }
            }
        }
    }
    for body in &builder.routines {
        for ins in &body.instructions {
            if let Some(call) = &ins.call
                && call.callback
            {
                for &target in call.targets.iter().flatten() {
                    if let Some(context) = g.intern(target, &[]) {
                        g.paths.callbacks.push(CallbackRoot {
                            routine: body.id,
                            pc: ins.insn.pc,
                            context,
                        });
                    }
                }
            }
        }
    }
    g.expand(0);
    let start = g.paths.contexts.len();
    let mut queues = super::queue::build(builder);
    for q in &mut queues {
        for r in &mut q.registrations {
            if let Some(packed) = r.packed.filter(|&p| p != 0) {
                r.context = g.intern(layout.routine(packed), &[]);
            }
        }
    }
    g.paths.queues = queues;
    g.expand(start);
    g.paths
}
