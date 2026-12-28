//! Dominator-tree translation (Ramsey, "Beyond Relooper"). A forward join is
//! a named PROG exit, a backward destination is a REPEAT activation.
use super::metrics::Metrics;
use crate::{Op, Routine, Target};

#[derive(Default)]
struct Node {
    incoming: Vec<usize>,
    joins: Vec<usize>,
    repeat: bool,
    named: bool,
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
    fn new(r: &Routine) -> Result<Self, String> {
        let index = |pc| {
            r.code
                .binary_search_by_key(&pc, |l| l.insn.pc)
                .map_err(|_| format!("missing target {pc:x}"))
        };
        let mut order = Vec::new();
        let mut visited = vec![false; r.code.len()];
        let mut stack = vec![(index(r.entry)?, false)];
        while let Some((i, done)) = stack.pop() {
            if done {
                order.push(i);
            } else if !visited[i] {
                visited[i] = true;
                stack.push((i, true));
                for &pc in &r.code[i].successors {
                    stack.push((index(pc)?, false));
                }
            }
        }
        order.reverse();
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
            for &pc in &l.successors {
                let j = rank[index(pc)?];
                edges[i].push(j);
                if j <= i {
                    nodes[j].repeat = true;
                } else {
                    nodes[j].incoming.push(i);
                }
            }
        }

        let mut parent = Self::dominators(&nodes);
        let mut dispatch = Vec::new();
        let irreducible = edges.iter().enumerate().any(|(i, targets)| {
            targets.iter().any(|&j| {
                let mut d = i;
                while d > j {
                    d = parent[d];
                }
                j <= i && d != j
            })
        });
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
            parent = Self::dominators(&nodes);
        }
        for i in 1..nodes.len() {
            if nodes[i].incoming.len() > 1 {
                nodes[parent[i]].joins.push(i);
            }
        }
        // A subtree that cannot reach a forward join needs no ELSE.
        for i in (0..nodes.len()).rev() {
            nodes[i].terminates = edges[i]
                .iter()
                .all(|&j| j <= i || (nodes[j].incoming.len() == 1 && nodes[j].terminates));
        }
        Ok(Self {
            nodes,
            order,
            edges,
            stack_selector: !dispatch.is_empty() && (r.address.is_none() || r.locals.len() == 15),
            dispatch,
        })
    }

    fn dominators(nodes: &[Node]) -> Vec<usize> {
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
            Step::Form(_) => true,
            _ => false,
        }
    }

    fn branch(&mut self, from: usize, to: usize, next: usize) -> Step {
        if to <= from {
            if self.dispatch.is_empty() {
                Step::Form(format!("<AGAIN .LOOP-{to}>"))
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
    CloseJoin(usize),
    Else,
    End(&'static str),
    Skip,
}

enum Line {
    Open(String),
    Form(String),
    Close(&'static str),
    Else,
    Join(usize, bool),
}

fn predicate(tests: Vec<(bool, &String)>, invert: bool) -> String {
    let many = tests.len() > 1;
    let mut out = String::new();
    if many {
        out.push_str(if invert { "<AND" } else { "<OR" });
    }
    for (when, form) in tests {
        if many {
            out.push(' ');
        }
        if when == invert {
            out.push_str("<NOT ");
            out.push_str(form);
            out.push('>');
        } else {
            out.push_str(form);
        }
    }
    if many {
        out.push('>');
    }
    out
}

pub(super) fn measure(r: &Routine, forms: &[String]) -> Result<(String, Metrics), String> {
    let mut g = Graph::new(r)?;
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
    let mut lines = Vec::new();
    let mut exit = false;
    while let Some(step) = steps.pop() {
        let (i, mut next) = match step {
            Step::Tree(i, next) => (i, next),
            Step::Skip => continue,
            Step::Form(s) => {
                if !s.is_empty() {
                    lines.push(Line::Form(s));
                }
                continue;
            }
            Step::CloseJoin(j) => {
                lines.push(Line::Join(j, false));
                continue;
            }
            Step::End(s) => {
                lines.push(Line::Close(s));
                continue;
            }
            Step::Else => {
                lines.push(Line::Else);
                continue;
            }
        };
        let line = g.order[i];
        let insn = r.code[line].insn;
        let form = &forms[line];
        if g.nodes[i].repeat {
            let bindings = if g.stack_selector {
                lines.push(Line::Form("<PUSH 0>".into()));
                "()"
            } else if !g.dispatch.is_empty() {
                m.added_variables += 1;
                "((ROUTE 0))"
            } else {
                "()"
            };
            lines.push(Line::Open(format!("<REPEAT LOOP-{i} {bindings}")));
            steps.push(Step::End(">"));
            next = i;
        }
        for &j in g.nodes[i].joins.iter().rev() {
            steps.push(Step::Tree(j, next));
            steps.push(Step::CloseJoin(j));
            // An exit is needed if an edge bypasses another join or loop.
            // Defer the opening form until the branch destinations are known.
            lines.push(Line::Join(j, true));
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
                lines.push(Line::Open(format!(
                    "<COND (<EQUAL? {selector} {}>",
                    id as i16
                )));
                if g.stack_selector && !last {
                    // ZILF elides an unused POP unless CLEAN-STACK? is set.
                    lines.push(Line::Form("<ZERO? <POP>>".into()));
                }
                lines.push(Line::Form(format!("<RETURN 0 .JOIN-{j}>")));
                lines.push(Line::Close(")>"));
                m.decisions += 1;
            }
        }
        let targets = &g.edges[i];
        if let Some(b) = insn.branch {
            let mut taken = match b.to {
                Target::Return(true) => Step::Form("<RTRUE>".into()),
                Target::Return(false) => Step::Form("<RFALSE>".into()),
                Target::Address(_) if targets.len() == 1 => {
                    steps.push(g.branch(i, targets[0], next));
                    steps.push(Step::Form(form.clone()));
                    continue;
                }
                Target::Address(_) => g.branch(i, targets[1], next),
            };
            let mut tests = vec![(b.when, form)];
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
                if branch.to != b.to || b.to == Target::Address(r.code[at].insn.next) {
                    break;
                }
                tests.push((branch.when, &forms[at]));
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
            let test = predicate(tests, invert);
            lines.push(Line::Open(format!("<COND ({test}")));
            if g.terminates(&taken) || matches!(other, Step::Skip) {
                steps.push(other);
                steps.push(Step::End(")>"));
            } else {
                steps.push(Step::End(")>"));
                steps.push(other);
                steps.push(Step::Else);
            }
            steps.push(taken);
        } else {
            if let Some(&j) = targets.first() {
                steps.push(g.branch(i, j, next));
            }
            if form.starts_with("<RETURN ") && form.ends_with('>') {
                exit = true;
                steps.push(Step::Form(format!("{} .DONE>", &form[..form.len() - 1])));
            } else {
                steps.push(Step::Form(form.clone()));
            }
        }
    }
    let mut output = String::new();
    let mut depth = usize::from(exit);
    let mut nesting = 0;
    m.forms += usize::from(exit);
    if exit {
        output.push_str("<PROG DONE ()");
    }
    for line in lines {
        match &line {
            Line::Open(_) => {
                nesting += 1;
                m.depth = m.depth.max(nesting);
                m.cognitive += nesting;
            }
            Line::Else => m.cognitive += 1,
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
            Line::Join(j, _) if !g.nodes[j].named => continue,
            Line::Join(j, true) => Line::Open(format!("<PROG JOIN-{j} ()")),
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
        let indent = depth - usize::from(matches!(line, Line::Else));
        // Bound whitespace for deeply nested conditionals.
        let indent = indent.min(32);
        output.push_str(&"  ".repeat(indent));
        match line {
            Line::Open(s) => {
                m.leaf(&s);
                output.push_str(&s);
                depth += 1;
            }
            Line::Form(s) => {
                m.leaf(&s);
                output.push_str(&s);
            }
            Line::Else => output.push_str(") (T"),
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
        let mut bytes = vec![0; 64];
        bytes[0] = 3;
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
        measure(
            &Routine {
                address: None,
                entry: 64,
                locals: Vec::new(),
                basis: Basis::Decoded,
                code: lines,
                ground: Ground::Reached,
            },
            &forms.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn diamond() {
        let result = body(
            &[0x90, 0, 0xc6, 0xbb, 0x8c, 0, 3, 0xbb, 0xb0],
            &["<ZERO? .X>", "<A>", "", "<B>", "<RTRUE>"],
        )
        .unwrap();
        assert_eq!(result, "<COND (<ZERO? .X>\n  <B>\n) (T\n  <A>)>\n<RTRUE>");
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
            "<PROG DONE ()\n  <REPEAT LOOP-0 ()\n    <COND (<ZERO? .X>\n      <AGAIN .LOOP-0>)>\n    <RETURN 4 .DONE>>>"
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
            "<COND (<A>\n  <RFALSE>)>\n<COND (<NOT <B>>\n  <RTRUE>)>\n<QUIT>"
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
            (4, 2, 6, 3)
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
