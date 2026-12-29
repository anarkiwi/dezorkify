//! Address-sensitive runtime checks.
use crate::{Facts, Story};
use std::collections::BTreeSet;

/// Verify the packed bases in an SSA region classifier against this layout.
pub(super) fn string_bounds(
    story: &Story,
    facts: &Facts,
    strings: &BTreeSet<u16>,
) -> BTreeSet<u32> {
    let layout = story.layout();
    let start = layout.packed_routine(layout.high);
    facts
        .string_bounds
        .iter()
        .filter_map(|&[pc, text, routine]| {
            let value = u16::try_from(text).ok()?;
            (Some(u16::try_from(routine).ok()?) == start
                && strings.contains(&value)
                && layout.string(value) >= layout.high)
                .then_some(pc)
        })
        .collect()
}
