//! Reduce a failing fault list to a minimal one, driven by a predicate that re-runs the scenario:
//!
//! 1. **Remove.** Delta debugging (ddmin) drops chunks of faults, then single faults, until every
//!    remaining fault is needed.
//! 2. **Simplify.** Each survivor is offered its `simpler()` variants (shorter, earlier, weaker)
//!    and keeps any that still fail. This is the time-aware step: a 29 000 ms stall may fail just
//!    as well at 250 ms.
//!
//! `simpler()` must strictly reduce some measure, or pass 2 would not terminate. `max_runs`
//! bounds the total work regardless.

pub trait Simplify: Sized + Clone {
    /// Strictly simpler variants of `self`, most aggressive first. Empty when `self` is minimal.
    fn simpler(&self) -> Vec<Self>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shrunk<F> {
    pub faults: Vec<F>,
    /// How many times the predicate was called.
    pub runs: u32,
    /// False when the input did not fail to begin with; `faults` is then returned unchanged.
    pub reproduced: bool,
}

/// Counts predicate calls against the `max_runs` budget.
struct Budget<P> {
    fails: P,
    runs: u32,
    max_runs: u32,
}

impl<P> Budget<P> {
    fn fails<F>(&mut self, candidate: &[F]) -> bool
    where
        P: FnMut(&[F]) -> bool,
    {
        self.runs += 1;
        (self.fails)(candidate)
    }

    fn left(&self) -> bool {
        self.runs < self.max_runs
    }
}

pub fn shrink<F: Simplify>(
    faults: Vec<F>,
    max_runs: u32,
    fails: impl FnMut(&[F]) -> bool,
) -> Shrunk<F> {
    let mut b = Budget {
        fails,
        runs: 0,
        max_runs,
    };
    if !b.fails(&faults) {
        return Shrunk {
            faults,
            runs: b.runs,
            reproduced: false,
        };
    }
    let faults = if !faults.is_empty() && b.fails(&[]) {
        Vec::new()
    } else {
        simplify(remove(faults, &mut b), &mut b)
    };
    Shrunk {
        faults,
        runs: b.runs,
        reproduced: true,
    }
}

/// Pass 1: ddmin, trying `faults` without each of `n` chunks.
fn remove<F: Clone>(mut faults: Vec<F>, b: &mut Budget<impl FnMut(&[F]) -> bool>) -> Vec<F> {
    let mut n = 2usize;
    while faults.len() >= 2 && b.left() {
        let len = faults.len();
        match without_a_chunk(&faults, len.div_ceil(n), b) {
            Some(rest) => (faults, n) = (rest, n.saturating_sub(1).max(2)),
            None if n >= len => break,
            None => n = (n * 2).min(len),
        }
    }
    faults
}

fn without_a_chunk<F: Clone>(
    faults: &[F],
    chunk: usize,
    b: &mut Budget<impl FnMut(&[F]) -> bool>,
) -> Option<Vec<F>> {
    for start in (0..faults.len()).step_by(chunk) {
        if !b.left() {
            return None;
        }
        let rest: Vec<F> = faults[..start]
            .iter()
            .chain(&faults[(start + chunk).min(faults.len())..])
            .cloned()
            .collect();
        if !rest.is_empty() && b.fails(&rest) {
            return Some(rest);
        }
    }
    None
}

/// Pass 2: replace each survivor by its first simpler form that still fails, until nothing changes.
fn simplify<F: Simplify>(mut faults: Vec<F>, b: &mut Budget<impl FnMut(&[F]) -> bool>) -> Vec<F> {
    let mut changed = true;
    while changed && b.left() {
        changed = false;
        for i in 0..faults.len() {
            if let Some(better) = simpler_at(&faults, i, b) {
                (faults, changed) = (better, true);
            }
        }
    }
    faults
}

fn simpler_at<F: Simplify>(
    faults: &[F],
    i: usize,
    b: &mut Budget<impl FnMut(&[F]) -> bool>,
) -> Option<Vec<F>> {
    for candidate in faults[i].simpler() {
        if !b.left() {
            return None;
        }
        let mut trial = faults.to_vec();
        trial[i] = candidate;
        if b.fails(&trial) {
            return Some(trial);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct F {
        id: u32,
        dur: u64,
    }

    impl Simplify for F {
        fn simpler(&self) -> Vec<F> {
            (self.dur > 100)
                .then(|| F {
                    id: self.id,
                    dur: (self.dur / 2).max(100),
                })
                .into_iter()
                .collect()
        }
    }

    fn many(n: u32, dur: u64) -> Vec<F> {
        (0..n).map(|id| F { id, dur }).collect()
    }

    #[test]
    fn finds_the_single_culprit() {
        let out = shrink(many(20, 1000), 1000, |c| c.iter().any(|x| x.id == 13));
        assert!(out.reproduced);
        assert_eq!(
            out.faults.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![13]
        );
    }

    #[test]
    fn finds_a_needed_pair() {
        let out = shrink(many(16, 1000), 1000, |c| {
            c.iter().any(|x| x.id == 3) && c.iter().any(|x| x.id == 11)
        });
        assert_eq!(
            out.faults.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![3, 11]
        );
    }

    #[test]
    fn shortens_durations_down_to_the_threshold() {
        // Fails only while some fault lasts at least 400 ms.
        let input = vec![F { id: 1, dur: 29_000 }, F { id: 2, dur: 500 }];
        let out = shrink(input, 1000, |c| c.iter().any(|x| x.dur >= 400));
        assert_eq!(out.faults.len(), 1);
        assert!(out.faults[0].dur >= 400 && out.faults[0].dur < 800);
    }

    #[test]
    fn empty_set_is_returned_when_faults_do_not_matter() {
        let out = shrink(many(2, 1000), 100, |_| true);
        assert!(out.faults.is_empty() && out.reproduced);
    }

    #[test]
    fn non_reproducing_input_is_returned_unchanged() {
        let out = shrink(many(1, 1000), 100, |_| false);
        assert!(!out.reproduced);
        assert_eq!((out.faults, out.runs), (many(1, 1000), 1));
    }

    #[test]
    fn respects_the_run_budget() {
        let out = shrink(many(64, 1_000_000), 10, |c| c.iter().any(|x| x.id == 40));
        assert!(out.runs <= 12, "runs = {}", out.runs);
    }
}
