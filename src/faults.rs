//! Provider faults, injected at the model client: where a fault proxy would sit between the
//! Worker and the model host. A fault is active for calls that *start* in `[at, at + dur)`.

use crate::rng::Rng;
use crate::shrink::Simplify;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// An error status (429, 500 or 503) after a short delay.
    Http(u16),
    /// This many extra milliseconds.
    Slow(u64),
    /// The call takes about 35 seconds (the Kev README's scale-to-zero figure).
    ColdStart,
    /// The answer arrives cut off and cannot be parsed.
    Truncate,
    /// The answer parses but names a value that is not on the menu.
    OutOfMenu,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JevFault {
    pub at: u64,
    pub dur: u64,
    pub kind: FaultKind,
}

impl JevFault {
    pub fn active(&self, t: u64) -> bool {
        t >= self.at && t - self.at < self.dur
    }

    /// For reports: "slow +8130 ms for 250 ms from t=391608 ms".
    pub fn describe(&self) -> String {
        let kind = match self.kind {
            FaultKind::Http(c) => format!("http {c}"),
            FaultKind::Slow(x) => format!("slow +{x} ms"),
            FaultKind::ColdStart => "cold start".into(),
            FaultKind::Truncate => "truncated answer".into(),
            FaultKind::OutOfMenu => "out-of-menu answer".into(),
        };
        format!("{kind} for {} ms from t={} ms", self.dur, self.at)
    }
}

impl fmt::Display for JevFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            FaultKind::Http(c) => format!("http-{c}"),
            FaultKind::Slow(x) => format!("slow-{x}"),
            FaultKind::ColdStart => "cold-start".into(),
            FaultKind::Truncate => "truncate".into(),
            FaultKind::OutOfMenu => "out-of-menu".into(),
        };
        write!(f, "at={},dur={},kind={kind}", self.at, self.dur)
    }
}

/// Smallest duration a shrunk fault is reduced to.
const MIN_DUR: u64 = 250;

impl Simplify for JevFault {
    /// Shorter, earlier, weaker. A window shrinks keeping its start or keeping its end, so it can
    /// close in on a call that starts late in it. Every candidate strictly lowers
    /// `(dur, slow amount, at)`, which is what guarantees the shrinker terminates.
    fn simpler(&self) -> Vec<Self> {
        let mut out = Vec::new();
        let half = (self.dur / 2).max(MIN_DUR);
        let durs: &[u64] = match self.dur {
            d if d <= MIN_DUR => &[],
            _ if half == MIN_DUR => &[MIN_DUR],
            _ => &[MIN_DUR, half],
        };
        for &dur in durs {
            out.push(JevFault {
                dur,
                ..self.clone()
            });
            out.push(JevFault {
                at: self.at + (self.dur - dur),
                dur,
                ..self.clone()
            });
        }
        if self.at > 0 {
            out.push(JevFault {
                at: self.at / 2,
                ..self.clone()
            });
        }
        if let FaultKind::Slow(x @ 1001..) = self.kind {
            out.push(JevFault {
                kind: FaultKind::Slow(x / 2),
                ..self.clone()
            });
        }
        out
    }
}

/// Which fault classes a campaign draws from: every class, or one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mix {
    All,
    Http,
    Slow,
    Cold,
    Truncate,
    OutOfMenu,
}

impl Mix {
    pub const ALL: [Mix; 6] = [
        Mix::All,
        Mix::Http,
        Mix::Slow,
        Mix::Cold,
        Mix::Truncate,
        Mix::OutOfMenu,
    ];

    pub fn parse(s: &str) -> Option<Mix> {
        let s = if s == "out-of-menu" { "menu" } else { s };
        Mix::ALL.into_iter().find(|m| m.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Mix::All => "all",
            Mix::Http => "http",
            Mix::Slow => "slow",
            Mix::Cold => "cold",
            Mix::Truncate => "truncate",
            Mix::OutOfMenu => "menu",
        }
    }
}

/// `n` faults with start times spread over `horizon` milliseconds.
pub fn generate(rng: &mut Rng, n: usize, horizon: u64, mix: Mix) -> Vec<JevFault> {
    (0..n)
        .map(|_| {
            let class = if mix == Mix::All {
                rng.below(5)
            } else {
                mix as u64 - 1
            };
            let kind = match class {
                0 => FaultKind::Http(*rng.pick(&[429, 503, 500])),
                1 => FaultKind::Slow(2000 + rng.below(20_000)),
                2 => FaultKind::ColdStart,
                3 => FaultKind::Truncate,
                _ => FaultKind::OutOfMenu,
            };
            let at = rng.below(horizon.max(1));
            JevFault {
                at,
                dur: 1000 + rng.below(15_000),
                kind,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(at: u64, dur: u64, kind: FaultKind) -> JevFault {
        JevFault { at, dur, kind }
    }

    #[test]
    fn window_is_half_open() {
        let f = fault(100, 50, FaultKind::Truncate);
        assert!(!f.active(99) && f.active(100) && f.active(149) && !f.active(150));
    }

    #[test]
    fn simpler_strictly_shrinks_and_terminates() {
        let measure = |f: &JevFault| {
            (
                f.dur,
                if let FaultKind::Slow(x) = f.kind {
                    x
                } else {
                    0
                },
                f.at,
            )
        };
        let mut f = fault(9000, 12_000, FaultKind::Slow(20_000));
        for c in f.simpler() {
            assert!(measure(&c) < measure(&f), "{c} does not shrink {f}");
        }
        // Repeatedly taking the first candidate must terminate.
        for _ in 0..200 {
            match f.simpler().into_iter().next() {
                Some(next) => f = next,
                None => return,
            }
        }
        panic!("simplification did not terminate: {f}");
    }

    #[test]
    fn a_window_can_shrink_onto_its_last_moment() {
        // Only t = 9999 matters: the only way down is to keep the window's end.
        let mut f = fault(0, 10_000, FaultKind::Truncate);
        while let Some(next) = f.simpler().into_iter().find(|f| f.active(9999)) {
            f = next;
        }
        assert_eq!(f.dur, MIN_DUR, "{f}");
        assert!(f.active(9999));
        assert_eq!(
            fault(0, MIN_DUR, FaultKind::Http(503)).simpler(),
            Vec::new()
        );
    }

    #[test]
    fn generation_is_deterministic_and_respects_mix() {
        let a = generate(&mut Rng::new(5), 6, 100_000, Mix::All);
        assert_eq!(a, generate(&mut Rng::new(5), 6, 100_000, Mix::All));
        let only = generate(&mut Rng::new(5), 10, 100_000, Mix::Http);
        assert!(only.iter().all(|f| matches!(f.kind, FaultKind::Http(_))));
        assert_eq!(Mix::parse("out-of-menu"), Some(Mix::OutOfMenu));
    }

    #[test]
    fn display_is_stable() {
        assert_eq!(
            fault(1, 2, FaultKind::Http(503)).to_string(),
            "at=1,dur=2,kind=http-503"
        );
        assert_eq!(
            fault(1, 2, FaultKind::Slow(9)).describe(),
            "slow +9 ms for 2 ms from t=1 ms"
        );
    }
}
