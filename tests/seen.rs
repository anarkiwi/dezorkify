//! The set of states that a search has met.
#[path = "common/play.rs"]
mod play;
use dezorkify::*;
use play::*;
use std::sync::Arc;

/// States of a small search, many of them equal.
fn states(p: &Arc<Program>) -> Vec<Snapshot> {
    let mut m = Machine::new(p.clone(), Config::default());
    m.run(&mut (), BUDGET);
    let mut all = vec![m.snapshot()];
    for _ in 0..3 {
        let next = |from| {
            ["c", "r", "m", "xx"].map(|text| Job {
                input: Some(Input::Line(text.into())),
                ..Job::new(from)
            })
        };
        let jobs: Vec<Job> = all.iter().flat_map(next).collect();
        let found = run_batch::<()>(p, &Config::default(), &jobs, BUDGET);
        all.extend(found.into_iter().map(|o| o.unwrap().snapshot));
    }
    all
}

/// Whether each differs from all before it, by comparing every pair.
fn by_pairs(all: &[Snapshot], mask: &Mask) -> Vec<bool> {
    let new = |n: usize| !all[..n].iter().any(|s| s.same_without(&all[n], mask));
    (0..all.len()).map(new).collect()
}

fn on<T: Send>(threads: usize, work: impl FnOnce() -> T + Send) -> T {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
    pool.build().unwrap().install(work)
}

#[test]
fn equality_decides_whatever_the_hash() {
    type Hash = fn(&Snapshot, &Mask) -> u64;
    let hashes: [Hash; 4] = [
        Snapshot::hash_without,
        |_, _| 7,
        |s, mask| s.hash_without(mask) % 3,
        |s, mask| s.hash_without(mask) << 62,
    ];
    let p = program(compile("play", 5));
    let all = states(&p);
    let changed = all[1].changes(&all[0]);
    for mask in [
        Mask::new(&[], false),
        Mask::new(&[], true),
        Mask::new(&changed, true),
    ] {
        let expected = by_pairs(&all, &mask);
        let count = expected.iter().filter(|&&new| new).count();
        assert!(1 < count && count < all.len());
        for hash in hashes {
            for threads in [1, 2, 5] {
                for size in [1, 7, all.len()] {
                    let mut seen = Seen::with_hash(mask.clone(), hash);
                    assert!(seen.is_empty());
                    let parts = all.chunks(size);
                    let new = on(threads, || {
                        parts.flat_map(|s| seen.add(s)).collect::<Vec<_>>()
                    });
                    assert_eq!(new, expected);
                    assert_eq!(seen.len(), count);
                    assert!(!seen.add(&all).contains(&true));
                }
            }
        }
        let places = (0..all.len()).filter(|&n| expected[n]);
        assert_eq!(unique(&all, &mask), places.collect::<Vec<_>>());
    }
}
