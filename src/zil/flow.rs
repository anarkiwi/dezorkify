//! Dominator-tree translation (Ramsey, "Beyond Relooper"). A forward join is
//! a named PROG exit, a backward destination is a REPEAT activation.
use super::{metrics::Metrics, planner::Plan};
use crate::{Op, Routine, Target};
use std::collections::BTreeMap;

/// Bind the MLIR function to the original encodings, including shared tails.
pub(super) fn routine(
    original: &Routine,
    graph: &[Vec<u32>],
    lines: &BTreeMap<u32, (&crate::Line, usize)>,
    shared: &mut usize,
) -> Result<Routine, String> {
    if graph.first().map(|row| row[0]) != Some(original.entry) {
        return Err(format!("wrong MLIR entry at {:x}", original.entry));
    }
    let mut result = Routine {
        code: Vec::with_capacity(graph.len()),
        address: original.address,
        entry: original.entry,
        locals: original.locals.clone(),
        basis: original.basis,
        ground: original.ground,
    };
    for row in graph {
        let pc = row[0];
        let &(line, locals) = lines
            .get(&pc)
            .ok_or_else(|| format!("missing target {pc:x}"))?;
        if line.successors != row[2..] {
            return Err(format!("MLIR successors differ at {pc:x}"));
        }
        if original
            .code
            .binary_search_by_key(&pc, |l| l.insn.pc)
            .is_err()
        {
            *shared += 1;
            result.locals.resize(result.locals.len().max(locals), 0);
        }
        result.code.push(line.clone());
    }
    result.code.sort_unstable_by_key(|l| l.insn.pc);
    Ok(result)
}

#[derive(Default)]
struct Node {
    incoming: Vec<usize>,
    joins: Vec<usize>,
    repeat: bool,
    named: bool,
    continues: usize,
    terminates: bool,
}

struct Graph {
    // Both the nodes and their edges use reverse postorder numbers.
    nodes: Vec<Node>,
    order: Vec<usize>,
    edges: Vec<Vec<usize>>,
    dispatch: Vec<usize>,
    stack_selector: bool,
}

impl Graph {
    fn new(r: &Routine, graph: &[Vec<u32>], irreducible: bool) -> Result<Self, String> {
        let index = |pc| {
            r.code
                .binary_search_by_key(&pc, |l| l.insn.pc)
                .map_err(|_| format!("missing target {pc:x}"))
        };
        let order = graph
            .iter()
            .map(|row| index(row[0]))
            .collect::<Result<Vec<_>, _>>()?;
        let mut rank = vec![0; r.code.len()];
        let mut nodes = Vec::new();
        for (i, &line) in order.iter().enumerate() {
            rank[line] = i;
            nodes.push(Node::default());
        }
        let mut edges = vec![vec![]; order.len()];
        for (i, &line) in order.iter().enumerate() {
            let l = &r.code[line];
            if l.insn.op == Op::Jump && l.successors.is_empty() {
                return Err(format!("variable jump at {:x}", l.insn.pc));
            }
            for &pc in &graph[i][2..] {
                let j = rank[index(pc)?];
                edges[i].push(j);
                if j <= i {
                    nodes[j].repeat = true;
                } else {
                    nodes[j].incoming.push(i);
                }
            }
        }

        let mut parent = Vec::with_capacity(graph.len());
        for (i, row) in graph.iter().enumerate() {
            let owner = rank[index(row[1])?];
            if i != 0 && owner >= i {
                return Err(format!("invalid MLIR dominator at {:x}", row[0]));
            }
            parent.push(owner);
        }
        let mut dispatch = Vec::new();
        if irreducible {
            // Route back edges through a single loop at entry. Each additional
            // entry edge must participate in dominance and join placement.
            nodes[0].repeat = true;
            dispatch.push(0);
            for (j, node) in nodes.iter_mut().enumerate().skip(1) {
                if node.repeat {
                    node.repeat = false;
                    node.named = true;
                    node.incoming.push(0);
                    dispatch.push(j);
                }
            }
            if dispatch.len() > 1 << 16 {
                return Err("too many loop destinations".into());
            }
            parent = Self::routed_dominators(&nodes);
        }
        for i in 1..nodes.len() {
            if nodes[i].incoming.len() > 1 {
                nodes[parent[i]].joins.push(i);
            }
        }
        // A subtree terminates if every reachable forward join belongs to it.
        // The earliest join owner lies on the path to the subtree root or below.
        let mut owner = vec![nodes.len(); nodes.len()];
        for i in (0..nodes.len()).rev() {
            for &j in &edges[i] {
                if j > i {
                    owner[i] = owner[i].min(parent[j]).min(owner[j]);
                }
            }
            nodes[i].terminates = owner[i] >= i;
        }
        Ok(Self {
            nodes,
            order,
            edges,
            stack_selector: !dispatch.is_empty() && (r.address.is_none() || r.locals.len() == 15),
            dispatch,
        })
    }

    fn routed_dominators(nodes: &[Node]) -> Vec<usize> {
        // Without back edges the graph is acyclic. The immediate dominator
        // is the common ancestor of the forward predecessors.
        let mut parent = vec![0; nodes.len()];
        for i in 1..nodes.len() {
            let mut d = nodes[i].incoming[0];
            for &p in &nodes[i].incoming[1..] {
                let mut q = p;
                while d != q {
                    if d > q {
                        d = parent[d];
                    } else {
                        q = parent[q];
                    }
                }
            }
            parent[i] = d;
        }
        parent
    }

    fn terminates(&self, step: &Step) -> bool {
        match step {
            Step::Tree(i, _) => self.nodes[*i].terminates,
            Step::Form(_) | Step::Again(_) => true,
            _ => false,
        }
    }

    fn branch(&mut self, from: usize, to: usize, next: usize) -> Step {
        if to <= from {
            if self.dispatch.is_empty() {
                self.nodes[to].continues += 1;
                Step::Again(to)
            } else {
                let selector = self.dispatch.binary_search(&to).unwrap() as i16;
                let set = if self.stack_selector {
                    "PUSH"
                } else {
                    "SET ROUTE"
                };
                Step::Form(format!("<{set} {selector}> <AGAIN .LOOP-0>"))
            }
        } else if to == next {
            Step::Skip
        } else if self.nodes[to].incoming.len() > 1 {
            self.nodes[to].named = true;
            Step::Form(format!("<RETURN 0 .JOIN-{to}>"))
        } else {
            Step::Tree(to, next)
        }
    }
}

enum Step {
    Tree(usize, usize),
    Form(String),
    Again(usize),
    Resume(usize),
    Skip,
}

enum Stmt<'a> {
    Form(String),
    Source(u32, &'a str),
    Again(usize),
    Loop(usize, &'static str, usize, Option<usize>),
    Join(usize, usize),
    Cond {
        pc: u32,
        tests: Vec<(bool, String, Option<u32>)>,
        invert: bool,
        yes: usize,
        no: Option<usize>,
    },
}

// Index blocks to keep both traversal and destruction off the call stack.
#[derive(Default)]
struct Tree<'a> {
    blocks: Vec<Vec<Stmt<'a>>>,
    idiomatic: bool,
    trace: bool,
}

enum Line {
    Origin(u32),
    Block(usize),
    Join(usize, bool),
    Open(String),
    Form(String),
    Close(&'static str),
    Arm(String),
}

/// Only branch tests consume truth alone. Keep a zero test on literal
/// operands, whose compile-time truth can differ from a runtime word.
fn predicate(mut form: &str, mut negative: bool, idiomatic: bool) -> (&str, Option<&'static str>) {
    let mut wrapper = "NOT";
    if idiomatic {
        while let Some(inner) = form.strip_suffix('>') {
            if let Some(arg) = inner.strip_prefix("<NOT ") {
                form = arg;
            } else if let Some(arg) = inner.strip_prefix("<ZERO? ")
                && arg.starts_with(['.', ',', '<'])
            {
                form = arg;
                wrapper = "ZERO?";
            } else {
                break;
            }
            negative = !negative;
        }
    }
    (form, negative.then_some(wrapper))
}

fn condition(
    tests: Vec<(bool, String, Option<u32>)>,
    invert: bool,
    idiomatic: bool,
    conjunction: bool,
) -> String {
    let many = tests.len() > 1;
    let group = many && !(idiomatic && conjunction && invert);
    let mut out = String::new();
    if group {
        out.push_str(if invert { "<AND" } else { "<OR" });
    }
    for (when, form, _) in tests {
        if !out.is_empty() {
            out.push(' ');
        }
        let (term, wrapper) = predicate(&form, when == invert, idiomatic);
        if let Some(op) = wrapper {
            out.push('<');
            out.push_str(op);
            out.push(' ');
            out.push_str(term);
            out.push('>');
        } else {
            out.push_str(term);
        }
    }
    if group {
        out.push('>');
    }
    out
}

/// A conditional subtree can share its first COND with its parent exactly
/// when it is the sole statement in an arm. Nesting sums over source tests.
#[derive(Default, Clone, Copy)]
struct Shape {
    tests: usize,
    wrappers: usize,
    nesting: usize,
    ladder_inversions: usize,
    predicate_forms: usize,
    single: bool,
    guard: bool,
}

impl Shape {
    fn add(&mut self, child: Self) {
        self.tests += child.tests;
        self.wrappers += child.wrappers;
        self.nesting += child.nesting;
        self.ladder_inversions += child.ladder_inversions;
        self.predicate_forms += child.predicate_forms;
    }

    fn condition(count: usize, forms: usize, negated: usize, yes: Self, no: Option<Self>) -> Self {
        let mut shape = Self {
            tests: count,
            wrappers: 1,
            nesting: count,
            // When either child can extend the ladder, preserve edge polarity
            // before considering local expression savings.
            ladder_inversions: if yes.single && no.is_some_and(|arm| arm.single) {
                negated
            } else {
                0
            },
            predicate_forms: forms,
            ..Default::default()
        };
        for (child, merged) in [
            (yes, no.is_none() && yes.guard),
            (no.unwrap_or_default(), no.is_some_and(|arm| arm.single)),
        ] {
            shape.add(child);
            if merged {
                shape.wrappers -= 1;
            } else {
                shape.nesting += child.tests;
            }
        }
        shape
    }

    fn cost(self) -> [usize; 4] {
        [
            self.wrappers,
            self.nesting,
            self.ladder_inversions,
            self.predicate_forms,
        ]
    }
}

impl<'a> Tree<'a> {
    fn block(&mut self) -> usize {
        self.blocks.push(Vec::new());
        self.blocks.len() - 1
    }

    fn single_cond(&self, id: usize) -> bool {
        matches!(self.blocks[id].as_slice(), [Stmt::Cond { .. }])
    }

    /// Unnamed joins have no incoming transfers. Inline them in allocation
    /// order, before considering adjacent guards across their boundaries.
    fn terminal_ladders(&mut self, exits: Vec<usize>, m: &mut Metrics) {
        if exits.is_empty() {
            return;
        }
        let mut terminal = vec![false; self.blocks.len()];
        for yes in exits {
            terminal[yes] = true;
        }
        for id in 0..self.blocks.len() {
            if self.blocks[id].iter().any(|s| matches!(s, Stmt::Join(..))) {
                let mut pending = std::mem::take(&mut self.blocks[id]);
                pending.reverse();
                while let Some(stmt) = pending.pop() {
                    if let Stmt::Join(_, child) = stmt {
                        pending.extend(self.blocks[child].drain(..).rev());
                    } else {
                        self.blocks[id].push(stmt);
                    }
                }
            }
        }
        // A sole nested guard shares the failure continuation. The inner
        // success edge determines whether the combined test exits.
        for id in 0..self.blocks.len() {
            let mut block = std::mem::take(&mut self.blocks[id]);
            for stmt in &mut block {
                let Stmt::Cond {
                    tests,
                    invert,
                    yes,
                    no: None,
                    ..
                } = stmt
                else {
                    continue;
                };
                while (*invert || tests.len() == 1)
                    && matches!(
                        self.blocks[*yes].as_slice(),
                        [Stmt::Cond {tests, invert, no: None, ..}] if *invert || tests.len() == 1
                    )
                {
                    let Some(Stmt::Cond {
                        tests: mut next,
                        invert: inner,
                        yes: child,
                        ..
                    }) = self.blocks[*yes].pop()
                    else {
                        unreachable!()
                    };
                    if !*invert {
                        tests[0].0 = !tests[0].0;
                        *invert = true;
                    }
                    if !inner {
                        next[0].0 = !next[0].0;
                    }
                    if tests.len() == 1 && next.len() == 1 {
                        m.cognitive += 1;
                    }
                    tests.append(&mut next);
                    *yes = child;
                }
            }
            self.blocks[id] = block;
        }
        for id in (0..self.blocks.len()).rev() {
            let mut tail = Vec::new();
            for (at, mut stmt) in std::mem::take(&mut self.blocks[id])
                .into_iter()
                .enumerate()
                .rev()
            {
                if let Stmt::Cond { yes, no, .. } = &mut stmt
                    && terminal[*yes]
                    && !tail.is_empty()
                {
                    // An exiting arm skips the following test. Keep a shared
                    // default outside the ladder unless nesting would hide it.
                    let other = if matches!(tail.last(), Some(Stmt::Cond { .. })) {
                        Some(vec![tail.pop().unwrap()])
                    } else if self.single_cond(*yes) || (terminal[id] && at == 0) {
                        tail.reverse();
                        Some(std::mem::take(&mut tail))
                    } else {
                        None
                    };
                    if let Some(other) = other {
                        *no = Some(self.blocks.len());
                        self.blocks.push(other);
                    }
                }
                tail.push(stmt);
            }
            tail.reverse();
            self.blocks[id] = tail;
        }
    }

    /// Normalize loop exits before costing their enclosed decisions. The
    /// explicit order handles suffix blocks created during normalization.
    fn plan(&mut self, g: &Graph, plan: &mut Plan) {
        let mut order = vec![0];
        let mut index = 0;
        while let Some(&id) = order.get(index) {
            index += 1;
            let mut statements = std::mem::take(&mut self.blocks[id]);
            for stmt in &mut statements {
                match stmt {
                    Stmt::Loop(i, _, body, after) => {
                        if g.nodes[*i].continues == 1 {
                            *after = self.guarded_loop(*body, *i);
                        }
                        order.push(*body);
                        order.extend(*after);
                    }
                    Stmt::Join(_, body) => order.push(*body),
                    Stmt::Cond { yes, no, .. } => {
                        order.push(*yes);
                        order.extend(*no);
                    }
                    _ => {}
                }
            }
            self.blocks[id] = statements;
        }

        // A parent's contribution depends only on the child test count and
        // whether its root can merge. Both are invariant under arm exchange.
        let mut best = vec![Shape::default(); self.blocks.len()];
        for &id in order.iter().rev() {
            let mut shape = Shape {
                single: self.single_cond(id),
                guard: matches!(self.blocks[id].as_slice(), [Stmt::Cond { no: None, .. }]),
                ..Default::default()
            };
            for stmt in &mut self.blocks[id] {
                match stmt {
                    Stmt::Loop(_, _, body, after) => {
                        shape.add(best[*body]);
                        if let Some(tail) = *after {
                            shape.add(best[tail]);
                        }
                    }
                    Stmt::Join(_, body) => shape.add(best[*body]),
                    Stmt::Cond {
                        pc,
                        tests,
                        invert,
                        yes,
                        no,
                    } => {
                        let count = tests.len();
                        let negated = tests.iter().filter(|(when, _, _)| when == invert).count();
                        let forms = tests
                            .iter()
                            .filter(|(when, form, _)| {
                                predicate(form, when == invert, self.idiomatic).1.is_some()
                            })
                            .count();
                        let a = best[*yes];
                        let b = no.map(|other| best[other]);
                        let direct = Shape::condition(count, forms, negated, a, b);
                        if let Some(other) = no
                            && (self.idiomatic || a.single || best[*other].single)
                        {
                            let b = best[*other];
                            let reverse =
                                Shape::condition(count, count - forms, count - negated, b, Some(a));
                            if plan.choose(
                                *pc,
                                "branch",
                                serde_json::json!({
                                    "tests":count,"negated":negated,"predicate_forms":forms,
                                    "yes_single":a.single,"no_single":b.single,
                                    "yes_tests":a.tests,"no_tests":b.tests,
                                }),
                                [("forward", direct.cost()), ("inverted", reverse.cost())],
                            ) {
                                *invert = !*invert;
                                std::mem::swap(yes, other);
                                shape.add(reverse);
                                continue;
                            }
                        }
                        shape.add(direct);
                    }
                    _ => {}
                }
            }
            best[id] = shape;
        }
    }

    fn ladder(&mut self, mut stmt: Stmt<'a>, lines: &mut Vec<Line>, m: &mut Metrics) {
        let start = lines.len();
        while let Stmt::Cond {
            tests,
            invert,
            mut yes,
            no,
            ..
        } = stmt
        {
            let conjunction = no.is_none()
                && matches!(self.blocks[yes].as_slice(), [Stmt::Cond { no: None, .. }]);
            let first = lines.len() == start;
            if self.trace {
                lines.extend(tests.iter().filter_map(|t| t.2.map(Line::Origin)));
            }
            let mut test = condition(tests, invert, self.idiomatic, conjunction);
            if no.is_none() {
                // With no fallback both failed tests have the same continuation.
                let mut chain = String::new();
                while let [Stmt::Cond { no: None, .. }] = self.blocks[yes].as_slice() {
                    let Some(Stmt::Cond {
                        tests,
                        invert,
                        yes: inner,
                        ..
                    }) = self.blocks[yes].pop()
                    else {
                        unreachable!()
                    };
                    if self.trace {
                        lines.extend(tests.iter().filter_map(|t| t.2.map(Line::Origin)));
                    }
                    chain.push(' ');
                    chain.push_str(&condition(tests, invert, self.idiomatic, true));
                    yes = inner;
                }
                if !chain.is_empty() {
                    test = format!("<AND {test}{chain}>");
                    m.cognitive += 1;
                }
            }
            lines.push(if first {
                Line::Open(format!("<COND ({test}"))
            } else {
                Line::Arm(format!(") ({test}"))
            });
            lines.push(Line::Block(yes));
            let Some(other) = no else { break };
            if !self.single_cond(other) {
                lines.push(Line::Arm(") (T".into()));
                lines.push(Line::Block(other));
                break;
            }
            stmt = self.blocks[other].pop().unwrap();
        }
        lines.push(Line::Close(")>"));
        lines[start..].reverse();
    }

    // If the only back edge ends a guarded body, the remaining statements
    // cannot reach this loop again. Move them after its exit.
    fn guarded_loop(&mut self, id: usize, header: usize) -> Option<usize> {
        let guard = self.blocks[id].iter().position(|stmt| {
            matches!(stmt, Stmt::Cond { yes, no: None, .. }
                if matches!(self.blocks[*yes].last(), Some(Stmt::Again(j)) if *j == header))
        })?;
        let suffix = self.blocks[id].split_off(guard + 1);
        let Stmt::Cond { invert, yes, .. } = &mut self.blocks[id][guard] else {
            unreachable!()
        };
        *invert = !*invert;
        let then = *yes;
        let body = std::mem::replace(&mut self.blocks[then], vec![Stmt::Form("<RETURN>".into())]);
        self.blocks[id].extend(body);
        self.blocks.push(suffix);
        Some(self.blocks.len() - 1)
    }

    fn expand(&mut self, id: usize, lines: &mut Vec<Line>, g: &Graph, exit: bool, m: &mut Metrics) {
        for stmt in std::mem::take(&mut self.blocks[id]).into_iter().rev() {
            match stmt {
                Stmt::Form(text) => lines.push(Line::Form(text)),
                Stmt::Source(pc, text) => {
                    let text = if exit && text.starts_with("<RETURN ") && text.ends_with('>') {
                        format!("{} .DONE>", &text[..text.len() - 1])
                    } else {
                        text.into()
                    };
                    lines.push(Line::Form(text));
                    if self.trace {
                        lines.push(Line::Origin(pc));
                    }
                }
                Stmt::Again(i) => lines.push(Line::Form(format!("<AGAIN .LOOP-{i}>"))),
                Stmt::Join(i, body) if g.nodes[i].named => {
                    lines.push(Line::Join(i, false));
                    lines.push(Line::Block(body));
                    lines.push(Line::Join(i, true));
                }
                Stmt::Join(_, body) => lines.push(Line::Block(body)),
                Stmt::Loop(i, bindings, body, after) => {
                    if let Some(after) = after {
                        lines.push(Line::Block(after));
                    }
                    let inner = &mut self.blocks[body];
                    let implicit =
                        inner.len() > 1 && matches!(inner.last(), Some(Stmt::Again(j)) if *j == i);
                    if implicit {
                        inner.pop();
                    }
                    let label = if implicit && g.nodes[i].continues == 1 {
                        String::new()
                    } else {
                        format!(" LOOP-{i}")
                    };
                    lines.push(Line::Close(">"));
                    lines.push(Line::Block(body));
                    lines.push(Line::Open(format!("<REPEAT{label} {bindings}")));
                }
                Stmt::Cond { .. } => self.ladder(stmt, lines, m),
            }
        }
    }
}

pub(super) fn measure(
    r: &Routine,
    forms: &[String],
    graph: &[Vec<u32>],
    irreducible: bool,
    terminal_ladders: bool,
    plan: &mut Plan,
) -> Result<(String, Metrics), String> {
    let mut g = Graph::new(r, graph, irreducible)?;
    let mut m = Metrics {
        entry: r.entry,
        instructions: g.order.len(),
        branches: g
            .order
            .iter()
            .filter(|&&i| r.code[i].insn.branch.is_some())
            .count(),
        cognitive: usize::from(
            r.address.is_some() && g.order.iter().any(|&i| r.code[i].call == r.address),
        ),
        ..Default::default()
    };
    let mut steps = vec![Step::Tree(0, g.order.len())];
    let mut tree = Tree {
        idiomatic: terminal_ladders,
        trace: plan.source.is_some(),
        ..Default::default()
    };
    let mut exits = Vec::new();
    let mut block = tree.block();
    let mut exit = false;
    while let Some(step) = steps.pop() {
        let (i, mut next) = match step {
            Step::Tree(i, next) => (i, next),
            Step::Skip => continue,
            Step::Resume(parent) => {
                block = parent;
                continue;
            }
            Step::Again(j) => {
                tree.blocks[block].push(Stmt::Again(j));
                continue;
            }
            Step::Form(s) => {
                if !s.is_empty() {
                    tree.blocks[block].push(Stmt::Form(s));
                }
                continue;
            }
        };
        let line = g.order[i];
        let insn = r.code[line].insn;
        let form = &forms[line];
        if g.nodes[i].repeat {
            let bindings = if g.stack_selector {
                tree.blocks[block].push(Stmt::Form("<PUSH 0>".into()));
                "()"
            } else if !g.dispatch.is_empty() {
                m.added_variables += 1;
                "((ROUTE 0))"
            } else {
                "()"
            };
            let body = tree.block();
            tree.blocks[block].push(Stmt::Loop(i, bindings, body, None));
            steps.push(Step::Resume(block));
            block = body;
            next = i;
        }
        for &j in g.nodes[i].joins.iter().rev() {
            let body = tree.block();
            tree.blocks[block].push(Stmt::Join(j, body));
            steps.push(Step::Tree(j, next));
            steps.push(Step::Resume(block));
            block = body;
            next = j;
        }
        if i == 0 {
            for (id, j) in g.dispatch.iter().enumerate().skip(1) {
                let last = id + 1 == g.dispatch.len();
                let selector = match (g.stack_selector, last) {
                    (false, _) => ".ROUTE",
                    (true, false) => "<VALUE 0>",
                    (true, true) => "<POP>",
                };
                let yes = tree.block();
                tree.blocks[block].push(Stmt::Cond {
                    pc: insn.pc,
                    tests: vec![(true, format!("<EQUAL? {selector} {}>", id as i16), None)],
                    invert: false,
                    yes,
                    no: None,
                });
                if g.stack_selector && !last {
                    // ZILF elides an unused POP unless CLEAN-STACK? is set.
                    tree.blocks[yes].push(Stmt::Form("<ZERO? <POP>>".into()));
                }
                tree.blocks[yes].push(Stmt::Form(format!("<RETURN 0 .JOIN-{j}>")));
                m.decisions += 1;
            }
        }
        let targets = &g.edges[i];
        if let Some(b) = insn.branch {
            if let Some(&join) = plan.selections.get(&(r.entry, insn.pc)) {
                if next >= g.order.len() || r.code[g.order[next]].insn.pc != join {
                    return Err(format!("invalid value join at {:x}", insn.pc));
                }
                m.decisions += 1;
                continue;
            }
            let mut taken = match b.to {
                Target::Return(true) => Step::Form("<RTRUE>".into()),
                Target::Return(false) => Step::Form("<RFALSE>".into()),
                Target::Address(_) if targets.len() == 1 => {
                    steps.push(g.branch(i, targets[0], next));
                    if !form.is_empty() {
                        tree.blocks[block].push(Stmt::Source(insn.pc, form));
                    }
                    continue;
                }
                Target::Address(_) => g.branch(i, targets[1], next),
            };
            let mut tests = vec![(b.when, form.clone(), Some(insn.pc))];
            let mut last = i;
            let mut fall = g.edges[i][0];
            // Tests with a common exit short-circuit in evaluation order.
            while fall > last
                && !g.nodes[fall].repeat
                && g.nodes[fall].incoming.len() == 1
                && g.nodes[fall].joins.is_empty()
            {
                let at = g.order[fall];
                let Some(branch) = r.code[at].insn.branch else {
                    break;
                };
                if forms[at].is_empty()
                    || branch.to != b.to
                    || b.to == Target::Address(r.code[at].insn.next)
                {
                    break;
                }
                tests.push((branch.when, forms[at].clone(), Some(r.code[at].insn.pc)));
                last = fall;
                fall = g.edges[last][0];
            }
            let mut other = g.branch(last, fall, next);
            let invert = matches!(taken, Step::Skip)
                || (matches!(taken, Step::Tree(..))
                    && g.terminates(&other)
                    && (!g.terminates(&taken) || !b.when));
            if invert {
                std::mem::swap(&mut taken, &mut other);
            }
            m.decisions += tests.len();
            m.cognitive += usize::from(tests.len() > 1);
            let yes = tree.block();
            if terminal_ladders && g.terminates(&taken) {
                exits.push(yes);
            }
            let no = if g.terminates(&taken) || matches!(other, Step::Skip) {
                steps.push(other);
                steps.push(Step::Resume(block));
                None
            } else {
                let no = tree.block();
                steps.push(Step::Resume(block));
                steps.push(other);
                steps.push(Step::Resume(no));
                Some(no)
            };
            tree.blocks[block].push(Stmt::Cond {
                pc: insn.pc,
                tests,
                invert,
                yes,
                no,
            });
            block = yes;
            steps.push(taken);
        } else {
            if let Some(&j) = targets.first() {
                steps.push(g.branch(i, j, next));
            }
            if form.starts_with("<RETURN ") && form.ends_with('>') {
                exit = true;
            }
            if !form.is_empty() {
                tree.blocks[block].push(Stmt::Source(insn.pc, form));
            }
        }
    }
    if !exits.is_empty() && !g.nodes.iter().any(|node| node.named || node.repeat) {
        tree.terminal_ladders(exits, &mut m);
    }
    tree.plan(&g, plan);
    exit &= g.nodes.iter().any(|n| n.repeat || n.named);
    let mut output = String::new();
    let mut depth = usize::from(exit);
    let mut nesting = 0;
    m.forms += usize::from(exit);
    if exit {
        output.push_str("<PROG DONE ()");
    }
    let mut lines = vec![Line::Block(0)];
    let mut origins = Vec::new();
    while let Some(line) = lines.pop() {
        if let Line::Origin(pc) = line {
            origins.push(pc);
            continue;
        }
        if let Line::Block(id) = line {
            tree.expand(id, &mut lines, &g, exit, &mut m);
            continue;
        }
        match &line {
            Line::Open(_) => {
                nesting += 1;
                m.depth = m.depth.max(nesting);
                m.cognitive += nesting;
            }
            Line::Arm(_) => m.cognitive += 1,
            Line::Close(_) => nesting -= 1,
            Line::Form(s)
                if s.starts_with("<AGAIN ")
                    || s.ends_with(" <AGAIN .LOOP-0>")
                    || s.starts_with("<RETURN 0 .JOIN-") =>
            {
                m.cognitive += 1
            }
            _ => (),
        }
        let line = match line {
            Line::Join(i, true) => Line::Open(format!("<PROG JOIN-{i} ()")),
            Line::Join(_, false) => Line::Close(">"),
            line => line,
        };
        if let Line::Close(s) = line {
            depth -= 1;
            output.push_str(s);
            continue;
        }
        if !output.is_empty() {
            output.push('\n');
        }
        let indent = depth - usize::from(matches!(line, Line::Arm(_)));
        // Bound whitespace for deeply nested conditionals.
        let indent = indent.min(32);
        output.push_str(&"  ".repeat(indent));
        if let Some(map) = &mut plan.source {
            let (Line::Open(s) | Line::Arm(s) | Line::Form(s)) = &line else {
                unreachable!()
            };
            map.line(output.len(), s, std::mem::take(&mut origins));
        }
        match line {
            Line::Open(s) => {
                m.leaf(&s);
                output.push_str(&s);
                depth += 1;
            }
            Line::Form(s) | Line::Arm(s) => {
                m.leaf(&s);
                output.push_str(&s);
            }
            _ => unreachable!(),
        }
    }
    if exit {
        output.push('>');
    }
    m.finish();
    Ok((output, m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Basis, Ground, Story};

    fn body(code: &[u8], forms: &[&str]) -> Result<String, String> {
        measured(code, forms).map(|(text, _)| text)
    }

    fn measured(code: &[u8], forms: &[&str]) -> Result<(String, Metrics), String> {
        render(code, forms, true)
    }

    fn render(
        code: &[u8],
        forms: &[&str],
        terminal_ladders: bool,
    ) -> Result<(String, Metrics), String> {
        let mut bytes = vec![0; 64];
        bytes[0] = 3;
        bytes[7] = 64;
        bytes.extend(code);
        let story = Story::new(bytes).unwrap();
        let mut pc = 64;
        let mut lines = Vec::new();
        while pc < story.layout().length {
            let insn = story.decode(pc).unwrap();
            lines.push(crate::Line {
                insn,
                text: None,
                call: None,
                successors: insn.successors().collect(),
            });
            pc = insn.next;
        }
        assert_eq!(lines.len(), forms.len());
        let mut found = crate::disassemble(&story, &[], false);
        found.routines = vec![Routine {
            address: None,
            entry: 64,
            locals: Vec::new(),
            basis: Basis::Decoded,
            code: lines,
            ground: Ground::Reached,
        }];
        let facts = crate::mlir::recover(&story, &found)?;
        measure(
            &found.routines[0],
            &forms.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &facts.flow[&None],
            facts.frames[&None].irreducible,
            terminal_ladders,
            &mut Plan::default(),
        )
    }

    #[test]
    fn ladder_plan_matches_all_rendered_orientations() {
        let graph = Graph {
            nodes: vec![],
            edges: vec![],
            order: vec![],
            dispatch: vec![],
            stack_selector: false,
        };
        let tree = |flipped: usize| {
            let blocks = (0..9)
                .map(|id| {
                    if id >= 4 {
                        return vec![Stmt::Form(format!("<LEAF-{id}>"))];
                    }
                    let invert = flipped & (1 << id) != 0;
                    let left = 2 * id + 1;
                    let (yes, no) = if invert {
                        (left + 1, left)
                    } else {
                        (left, left + 1)
                    };
                    vec![Stmt::Cond {
                        pc: id as u32,
                        tests: vec![(true, format!("<TEST-{id}>"), None)],
                        invert,
                        yes,
                        no: Some(no),
                    }]
                })
                .collect();
            Tree {
                blocks,
                idiomatic: true,
                trace: false,
            }
        };
        let score = |mut tree: Tree<'_>| {
            let mut lines = vec![Line::Block(0)];
            let mut depth = 0;
            let mut score = [0; 4];
            while let Some(line) = lines.pop() {
                match line {
                    Line::Block(id) => {
                        tree.expand(id, &mut lines, &graph, false, &mut Metrics::default())
                    }
                    Line::Close(_) => depth -= 1,
                    Line::Open(test) | Line::Arm(test) => {
                        if test.starts_with("<COND") {
                            depth += 1;
                            score[0] += 1;
                        }
                        score[1] += depth * test.matches("<TEST-").count();
                        score[2] += usize::from(test.contains("<NOT <TEST-0>"));
                        score[3] += test.matches("<NOT ").count();
                    }
                    _ => {}
                }
            }
            score
        };
        let mut chosen = tree(0);
        let mut plan = Plan::default();
        chosen.plan(&graph, &mut plan);
        let report = plan.report().unwrap();
        let best = (0..16).map(|bits| score(tree(bits))).min().unwrap();
        assert_eq!(score(chosen), best);
        assert!(score(tree(0)) > best);
        let root = report["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["pc"] == 0)
            .unwrap();
        assert_eq!(root["selected"], "inverted");
        assert_eq!(root["alternatives"]["inverted"], serde_json::json!(best));
    }

    #[test]
    fn truth_tests_preserve_evaluation_order() {
        let tests = [
            (true, "<ZERO? ,PRSO>"),
            (true, "<ZERO? <SET L1 <POP>>>"),
            (true, "<NOT <G? .L1 0>>"),
            (false, "<ZERO? 0>"),
        ];
        let terms = || {
            tests
                .map(|(when, expr)| (when, expr.to_owned(), None))
                .to_vec()
        };
        assert_eq!(
            condition(terms(), true, true, false),
            "<AND ,PRSO <SET L1 <POP>> <G? .L1 0> <ZERO? 0>>"
        );
        assert_eq!(
            condition(terms(), false, true, true),
            "<OR <ZERO? ,PRSO> <ZERO? <SET L1 <POP>>> <NOT <G? .L1 0>> <NOT <ZERO? 0>>>"
        );
        assert_eq!(
            condition(terms(), true, true, true),
            ",PRSO <SET L1 <POP>> <G? .L1 0> <ZERO? 0>"
        );
        assert_eq!(
            condition(terms(), true, false, true),
            "<AND <NOT <ZERO? ,PRSO>> <NOT <ZERO? <SET L1 <POP>>>> <NOT <NOT <G? .L1 0>>> <ZERO? 0>>"
        );
    }

    #[test]
    fn diamond() {
        let result = body(
            &[0x90, 0, 0xc6, 0xbb, 0x8c, 0, 3, 0xbb, 0xb0],
            &["<ZERO? .X>", "<A>", "", "<B>", "<RTRUE>"],
        )
        .unwrap();
        assert_eq!(result, "<COND (.X\n  <A>\n) (T\n  <B>)>\n<RTRUE>");
    }

    #[test]
    fn loop_return() {
        let result = body(
            &[0x90, 0, 0x45, 0x8c, 0xff, 0xfc, 0x9b, 4],
            &["<ZERO? .X>", "", "<RETURN 4>"],
        )
        .unwrap();
        assert_eq!(
            result,
            "<PROG DONE ()\n  <REPEAT ()\n    <COND (.X\n      <RETURN>)>>\n  <RETURN 4 .DONE>>"
        );
    }

    #[test]
    fn separate_guards_preserve_inform_control_layout() {
        let (result, _) = render(
            &[0x90, 0, 0xc0, 0x90, 0, 0x41, 0xba],
            &["<A>", "<B>", "<QUIT>"],
            false,
        )
        .unwrap();
        assert_eq!(
            result,
            "<COND (<A>\n  <RFALSE>)>\n<COND (<NOT <B>>\n  <RTRUE>)>\n<QUIT>"
        );
    }

    #[test]
    fn early_exits() {
        let result = body(
            &[0x90, 0, 0xc0, 0x90, 0, 0x41, 0xba],
            &["<A>", "<B>", "<QUIT>"],
        )
        .unwrap();
        assert_eq!(
            result,
            "<COND (<A>\n  <RFALSE>\n) (<NOT <B>>\n  <RTRUE>)>\n<QUIT>"
        );
    }

    #[test]
    fn bypass_join() {
        let result = body(
            &[0x90, 0, 0xc8, 0x90, 0, 0xc6, 0x8c, 0, 2, 0xbb, 0xb0],
            &["<A>", "<B>", "", "<C>", "<RTRUE>"],
        )
        .unwrap();
        assert!(result.contains("<PROG JOIN-"));
        assert!(result.contains("<RETURN 0 .JOIN-"));
        assert_eq!(result.matches("<RTRUE>").count(), 1);
    }

    #[test]
    fn short_circuit() {
        let result = body(
            &[0x90, 0, 0xc1, 0x90, 0, 0x41, 0xb1],
            &["<A>", "<B>", "<RFALSE>"],
        )
        .unwrap();
        assert_eq!(result, "<COND (<OR <A> <NOT <B>>>\n  <RTRUE>)>\n<RFALSE>");
        let result = body(
            &[0x90, 0, 0x46, 0x90, 0, 0x43, 0xbb, 0xb0],
            &["<A>", "<B>", "<C>", "<RTRUE>"],
        )
        .unwrap();
        assert_eq!(result, "<COND (<AND <A> <B>>\n  <C>)>\n<RTRUE>");
    }

    #[test]
    fn guards_with_shared_failure_form_a_positive_ladder() {
        let text = body(
            &[0x90, 0, 0xc5, 0x90, 0, 0x43, 0xb1, 0x90, 0, 0xc1, 0x9b, 7],
            &["<A>", "<B>", "<RFALSE>", "<C>", "<RETURN 7>"],
        )
        .unwrap();
        assert_eq!(
            text,
            "<COND (<OR <A> <B>>\n  <RFALSE>\n) (<C>\n  <RTRUE>\n) (T\n  <RETURN 7>)>"
        );
    }

    #[test]
    fn mixed_predicates() {
        let (text, m) = measured(
            &[
                0x90, 0, 0x4b, 0x90, 0, 0xc1, 0x90, 0, 0x41, 0x8c, 0, 2, 0xb1,
            ],
            &["<A>", "<B>", "<C>", "", "<RFALSE>"],
        )
        .unwrap();
        assert_eq!(
            text,
            "<COND (<AND <A> <OR <B> <NOT <C>>>>\n  <RTRUE>)>\n<RFALSE>"
        );
        assert_eq!((m.depth, m.cognitive, m.decisions), (1, 3, 3));
    }

    #[test]
    fn costs() {
        let (_, m) = measured(
            &[0x90, 0, 0xc1, 0x90, 0, 0x41, 0xb1],
            &["<A>", "<B>", "<RFALSE>"],
        )
        .unwrap();
        assert_eq!((m.decisions, m.branches, m.cyclomatic), (2, 2, 3));
        assert_eq!(
            (m.cognitive, m.depth, m.forms, m.instructions),
            (2, 1, 7, 3)
        );
        let (_, m) = measured(
            &[0x90, 0, 0x45, 0x8c, 0xff, 0xfc, 0x9b, 4],
            &["<ZERO? .X>", "", "<RETURN 4>"],
        )
        .unwrap();
        assert_eq!(
            (m.cognitive, m.depth, m.forms, m.instructions),
            (3, 2, 5, 3)
        );
    }

    #[test]
    fn ladders() {
        for (branch, first) in [(0x46, "<A>"), (0xc6, "<NOT <A>>")] {
            let (result, m) = measured(
                &[
                    0x90, 0, branch, 0xbb, 0x8c, 0, 10, 0x90, 0, 0x46, 0xbb, 0x8c, 0, 3, 0xbb, 0xb0,
                ],
                &["<A>", "<X>", "", "<B>", "<Y>", "", "<Z>", "<RTRUE>"],
            )
            .unwrap();
            assert_eq!(
                result,
                format!("<COND ({first}\n  <X>\n) (<B>\n  <Y>\n) (T\n  <Z>)>\n<RTRUE>")
            );
            assert_eq!((m.depth, m.cognitive, m.decisions), (1, 3, 2));
        }
    }

    #[test]
    fn internal_joins_terminate() {
        let text = body(
            &[
                0x90, 0, 0xc7, 0x90, 0, 0xc3, 0xbb, 0xb0, 0x90, 0, 0xc3, 0xbb, 0xb1,
            ],
            &["<A>", "<B>", "<P>", "<RTRUE>", "<C>", "<Q>", "<RFALSE>"],
        )
        .unwrap();
        assert_eq!(
            text,
            "<COND (<A>\n  <COND (<NOT <C>>\n    <Q>)>\n  <RFALSE>\n) (<NOT <B>>\n  <P>)>\n<RTRUE>"
        );
    }

    #[test]
    fn guarded_body() {
        let text = body(
            &[0x90, 0, 0x46, 0xbb, 0x8c, 0xff, 0xfb, 0xbb, 0xb0],
            &["<TEST>", "<BODY>", "", "<AFTER>", "<RTRUE>"],
        )
        .unwrap();
        assert_eq!(
            text,
            "<REPEAT ()\n  <COND (<NOT <TEST>>\n    <RETURN>)>\n  <BODY>>\n<AFTER>\n<RTRUE>"
        );
    }

    #[test]
    fn simple_exits() {
        assert_eq!(body(&[0x9b, 4], &["<RETURN 4>"]).unwrap(), "<RETURN 4>");
        assert_eq!(
            body(&[0xbb, 0x8c, 0xff, 0xfe], &["<CRLF>", ""]).unwrap(),
            "<REPEAT ()\n  <CRLF>>"
        );
    }

    #[test]
    fn bad_edges() {
        assert!(
            body(&[0xac, 1], &[""])
                .unwrap_err()
                .contains("variable jump")
        );
        assert!(
            body(&[0x8c, 0, 3], &[""])
                .unwrap_err()
                .contains("missing target")
        );
    }

    #[test]
    fn multiple_entries() {
        let (text, metrics) = measured(
            &[0x90, 0, 0xc5, 0x8c, 0, 2, 0x8c, 0xff, 0xfc],
            &["<A>", "", ""],
        )
        .unwrap();
        assert_eq!(metrics.instructions, 3);
        assert_eq!(text.matches("<A>").count(), 1);
        assert!(text.contains("<PUSH 1> <AGAIN .LOOP-0>"));
        assert!(text.contains("<RETURN 0 .JOIN-2>"));
    }
}
