//! The model host, as the Worker sees it, behind the fault proxy: a call takes some time and
//! returns a plan, an error, or something unusable.

use crate::faults::{FaultKind, JevFault};
use crate::rng::Rng;
use crate::text::{
    expectations, normalize, requests_night_drive, NightDrive, Plan, AMBIENT, BOOKS, FRACTAL,
};

/// Kev's documented scale-to-zero cold start (Kev README, via the local-GPU report).
pub const COLD_START_MS: u64 = 35_000;
/// **Assumption.** How long a scale-to-zero host sits idle before it is torn down. The project
/// docs give the cold-start cost but not this threshold. Change it here and rerun the report.
pub const IDLE_COLD_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Jev through a hosted API: steady, slower per call.
    Jev,
    /// Kev on a warm GPU: fast per call.
    KevWarm,
    /// Kev on scale-to-zero: fast when warm, ~35 s on the first call after idle.
    KevScaleToZero,
}

impl Profile {
    pub fn parse(s: &str) -> Option<Profile> {
        match s {
            "jev" => Some(Profile::Jev),
            "kev-warm" => Some(Profile::KevWarm),
            "kev-cold" | "kev-scale-to-zero" => Some(Profile::KevScaleToZero),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Jev => "jev",
            Profile::KevWarm => "kev-warm",
            Profile::KevScaleToZero => "kev-cold",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok(Plan),
    Http(u16),
    Truncated,
    OutOfMenu(Plan),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    pub latency: u64,
    pub answer: Answer,
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Understands the night-drive reference and honours explicit words.
fn plan_for(text: &str, book: u8) -> Plan {
    let base = Plan {
        wpm: 200,
        sound: AMBIENT,
        visual: FRACTAL,
        book,
    };
    let mut p = if requests_night_drive(text, NightDrive::Narrow) {
        base.night_drive()
    } else {
        base
    };
    for e in expectations(text) {
        e.apply(&mut p);
    }
    p
}

/// A well-behaved model.
pub fn model_answer(text: &str) -> Plan {
    plan_for(
        text,
        u8::try_from(fnv(&normalize(text)) % u64::from(BOOKS)).unwrap_or(0),
    )
}

/// The preset floor: a keyword-to-preset mapper that needs no model. It picks book 0 and
/// otherwise follows the same explicit words (the recommended floor in the local-GPU report).
pub fn preset_floor(text: &str) -> Plan {
    plan_for(text, 0)
}

fn corrupt(mut p: Plan, rng: &mut Rng) -> Plan {
    match rng.below(4) {
        0 => p.wpm = 999,
        1 => p.sound = 9,
        2 => p.visual = 7,
        _ => p.book = 40,
    }
    p
}

/// The model host behind the fault proxy. It starts warm at t=0: starting cold would make
/// request 1 of every run hit the cold start and drown out the effect worth measuring, idle gaps.
/// A scale-to-zero host goes cold after [`IDLE_COLD_MS`] without a call, and a call that arrives
/// while it boots waits for the boot to finish.
#[derive(Clone, Debug)]
pub struct Provider {
    pub profile: Profile,
    /// Active for calls that *start* inside their window.
    pub faults: Vec<JevFault>,
    last_call: u64,
    ready_at: u64,
}

impl Provider {
    pub fn new(profile: Profile, faults: Vec<JevFault>) -> Provider {
        Provider {
            profile,
            faults,
            last_call: 0,
            ready_at: 0,
        }
    }

    /// One provider call starting at `at`.
    pub fn call(&mut self, text: &str, at: u64, rng: &mut Rng) -> Response {
        let mut latency = match self.profile {
            Profile::Jev => 600 + rng.below(1900),
            Profile::KevWarm | Profile::KevScaleToZero => 60 + rng.below(340),
        };
        if self.profile == Profile::KevScaleToZero && at < self.ready_at {
            latency += self.ready_at - at;
        } else if self.profile == Profile::KevScaleToZero
            && at.saturating_sub(self.last_call) > IDLE_COLD_MS
        {
            latency = COLD_START_MS + rng.below(3000);
            self.ready_at = at + latency;
        }
        self.last_call = at;
        let mut answer = Answer::Ok(model_answer(text));
        for f in self.faults.iter().filter(|f| f.active(at)) {
            match f.kind {
                FaultKind::Http(code) => {
                    return Response {
                        latency: 30 + rng.below(70),
                        answer: Answer::Http(code),
                    }
                }
                FaultKind::Slow(extra) => latency += extra,
                FaultKind::ColdStart => latency = latency.max(COLD_START_MS + rng.below(3000)),
                FaultKind::Truncate => answer = Answer::Truncated,
                FaultKind::OutOfMenu => {
                    answer = Answer::OutOfMenu(corrupt(model_answer(text), rng));
                }
            }
        }
        Response { latency, answer }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{NEON, SYNTH, WPM};

    fn kev(at: u64, p: &mut Provider) -> u64 {
        p.call("x", at, &mut Rng::new(1)).latency
    }

    #[test]
    fn model_and_floor_answers_are_valid_and_honour_the_request() {
        let texts = [
            "tokyo drift",
            "drift off to sleep",
            "slow and quiet",
            "just read, no visuals",
            "fast and loud",
        ];
        for t in texts
            .into_iter()
            .chain(["silent reading", "fast", "silent", "no visuals"])
        {
            for p in [model_answer(t), preset_floor(t)] {
                assert!(p.problems(&WPM).is_empty(), "{t}: {p:?}");
                for rule in expectations(t) {
                    assert!(rule.satisfied_by(&p), "{t}: {}", rule.explain(&p));
                }
            }
        }
    }

    #[test]
    fn tokyo_drift_gets_the_night_drive_look() {
        let p = model_answer("tokyo drift");
        assert_eq!((p.wpm, p.sound, p.visual), (300, SYNTH, NEON));
    }

    #[test]
    fn http_fault_fails_fast() {
        let mut p = Provider::new(
            Profile::Jev,
            vec![JevFault {
                at: 0,
                dur: 1000,
                kind: FaultKind::Http(503),
            }],
        );
        let r = p.call("x", 10, &mut Rng::new(1));
        assert_eq!(r.answer, Answer::Http(503));
        assert!(r.latency < 200);
        // Outside the window the call succeeds.
        assert!(matches!(
            p.call("x", 5000, &mut Rng::new(1)).answer,
            Answer::Ok(_)
        ));
    }

    #[test]
    fn scale_to_zero_goes_cold_after_idle_only() {
        let mut p = Provider::new(Profile::KevScaleToZero, Vec::new());
        assert!(kev(1000, &mut p) < 1000, "warm at the start");
        let cold = 1000 + IDLE_COLD_MS + 1;
        assert!(kev(cold, &mut p) >= COLD_START_MS, "cold after idle");
        assert!(
            kev(cold + 44_000, &mut p) < 1000,
            "once booted, the next call is warm"
        );
        assert!(
            kev(cold + 44_000 + IDLE_COLD_MS + 1, &mut p) >= COLD_START_MS,
            "cold again"
        );
    }

    #[test]
    fn a_call_during_a_cold_start_waits_for_it() {
        let mut p = Provider::new(Profile::KevScaleToZero, Vec::new());
        let at = IDLE_COLD_MS + 10_000;
        let first = kev(at, &mut p);
        assert!(first >= COLD_START_MS);
        // 1.6 s later the host is still booting: the answer cannot come before it is ready.
        assert!(at + 1600 + p.call("y", at + 1600, &mut Rng::new(2)).latency >= at + first);
    }

    #[test]
    fn out_of_menu_answers_are_invalid() {
        let mut p = Provider::new(
            Profile::Jev,
            vec![JevFault {
                at: 0,
                dur: 1000,
                kind: FaultKind::OutOfMenu,
            }],
        );
        let Answer::OutOfMenu(plan) = p.call("x", 1, &mut Rng::new(3)).answer else {
            panic!("expected an out-of-menu answer");
        };
        assert_ne!(plan.problems(&WPM), Vec::<String>::new());
    }
}
