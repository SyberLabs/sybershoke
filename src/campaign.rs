//! Many seeds at once: how often is each invariant broken, and what is the smallest set of faults
//! that breaks it? Sweeping one fault class at a time shows which class finds which bug: a bug can
//! pass every campaign that injects faults together and still be real.

use crate::check::{check, Inv};
use crate::faults::{JevFault, Mix};
use crate::shrink::{shrink, Shrunk};
use crate::sim::{simulate, Config, Scenario};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct SweepOpts {
    pub start: u64,
    pub seeds: u64,
    pub requests: usize,
    pub faults: usize,
    pub mix: Mix,
}

/// Per failing invariant: on how many seeds it failed, and the first (lowest) such seed.
#[derive(Clone, Debug, Default)]
pub struct SweepResult(pub BTreeMap<Inv, (u64, u64)>);

impl SweepResult {
    pub fn count(&self, inv: Inv) -> u64 {
        self.0.get(&inv).map_or(0, |r| r.0)
    }

    pub fn first_seed(&self, inv: Inv) -> Option<u64> {
        self.0.get(&inv).map(|r| r.1)
    }
}

pub fn sweep(cfg: &Config, opts: &SweepOpts, invariants: &[Inv]) -> SweepResult {
    let mut result = SweepResult::default();
    // Exactly `opts.seeds` seeds, even near the top of the range: never fewer than reported.
    for seed in (0..opts.seeds).map(|i| opts.start.wrapping_add(i)) {
        let sc = Scenario::generate(seed, opts.requests, opts.faults, opts.mix);
        for inv in check(invariants, &simulate(cfg, &sc)).failing() {
            result.0.entry(inv).or_insert((0, seed)).0 += 1;
        }
    }
    result
}

/// The smallest fault list, and shortest windows, that still break `inv`.
pub fn minimal(cfg: &Config, scenario: &Scenario, inv: Inv, max_runs: u32) -> Shrunk<JevFault> {
    shrink(scenario.faults.clone(), max_runs, |faults| {
        !check(
            &[inv],
            &simulate(cfg, &scenario.with_faults(faults.to_vec())),
        )
        .passed()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::default_set;
    use crate::provider::Profile;
    use crate::sim::Bug;

    const OPTS: SweepOpts = SweepOpts {
        start: 0,
        seeds: 40,
        requests: 60,
        faults: 2,
        mix: Mix::All,
    };

    #[test]
    fn a_correct_pipeline_passes_every_seed() {
        let cfg = Config {
            floor: true,
            ..Config::new(Profile::Jev)
        };
        let r = sweep(&cfg, &OPTS, &default_set(true));
        assert!(r.0.is_empty(), "{:?}", r.0);
    }

    #[test]
    fn each_seeded_bug_is_caught_by_its_target_invariant() {
        for bug in Bug::ALL {
            let r = sweep(&Config::with_bug(bug), &OPTS, &default_set(false));
            assert!(
                r.count(bug.target()) > 0,
                "{} was not caught by {:?}: {:?}",
                bug.name(),
                bug.target(),
                r.0
            );
        }
    }

    #[test]
    fn a_fault_free_bug_shrinks_to_no_faults() {
        let sc = Scenario::generate(1, 60, 3, Mix::All);
        let out = minimal(
            &Config::with_bug(Bug::BareKeywordOverride),
            &sc,
            Inv::I4,
            200,
        );
        assert!(out.reproduced);
        assert!(out.faults.is_empty(), "{:?}", out.faults);
    }

    #[test]
    fn a_fault_dependent_bug_shrinks_to_a_small_fault_set() {
        let cfg = Config::with_bug(Bug::RetryStorm);
        let first = sweep(
            &cfg,
            &SweepOpts {
                mix: Mix::Http,
                ..OPTS
            },
            &default_set(false),
        );
        let seed = first
            .first_seed(Inv::I5)
            .expect("retry storm is caught by http faults");
        let sc = Scenario::generate(seed, 60, 2, Mix::Http);
        let out = minimal(&cfg, &sc, Inv::I5, 500);
        assert!(out.reproduced);
        assert_eq!(out.faults.len(), 1, "{:?}", out.faults);
        assert!(out.faults[0].dur <= sc.faults.iter().map(|f| f.dur).max().unwrap());
    }
}
