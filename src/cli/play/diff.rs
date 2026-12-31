//! Compare consecutive input boundaries, including the stop after the last input.
use super::{Report, Snapshot};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, Write};

#[derive(Default)]
pub(super) struct Trace {
    previous: Option<Snapshot>,
    number: usize,
}

fn change<T: Serialize + PartialEq + ?Sized>(state: &mut Value, key: &str, before: &T, after: &T) {
    if before != after {
        state[key] = json!({"before": before, "after": after});
    }
}

#[derive(Serialize)]
struct MemoryChange {
    address: u32,
    before: Vec<u8>,
    after: Vec<u8>,
}

#[derive(Serialize)]
struct Move<'a> {
    #[serde(flatten)]
    report: Report,
    r#move: usize,
    input: &'a str,
    memory: Vec<MemoryChange>,
    state: Value,
}

impl Trace {
    pub fn stop(
        &mut self,
        current: Snapshot,
        input: &str,
        report: Report,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let Some(previous) = &self.previous else {
            self.previous = Some(current);
            return Ok(());
        };
        self.number += 1;
        let memory: Vec<_> = previous
            .changes(&current)
            .into_iter()
            .map(|range| MemoryChange {
                address: range.start,
                before: previous.bytes(range.clone()),
                after: current.bytes(range),
            })
            .collect();
        let (a, b) = (&previous.0, &current.0);
        let mut state = json!({});
        change(&mut state, "pc", &a.play.pc, &b.play.pc);
        change(&mut state, "stack", &a.play.stack, &b.play.stack);
        change(&mut state, "calls", &a.play.calls, &b.play.calls);
        change(&mut state, "random", &a.random, &b.random);
        change(&mut state, "pending", &a.state.pending, &b.state.pending);
        change(
            &mut state,
            "interrupted",
            &a.state.interrupted,
            &b.state.interrupted,
        );
        change(&mut state, "line", &a.state.line, &b.state.line);
        change(&mut state, "tables", &a.state.tables, &b.state.tables);
        change(&mut state, "screen", &a.state.screen, &b.state.screen);
        change(&mut state, "upper", a.upper.cells(), b.upper.cells());
        if !previous.same_undo(&current) {
            change(
                &mut state,
                "undo",
                &previous.undo_hash(),
                &current.undo_hash(),
            );
        }
        let row = Move {
            report,
            r#move: self.number,
            input,
            memory,
            state,
        };
        serde_json::to_writer(&mut *out, &row)?;
        self.previous = Some(current);
        writeln!(out)
    }
}
