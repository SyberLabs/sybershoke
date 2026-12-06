//! The request path, in virtual milliseconds: cache, provider call, retry, deadline, keyword
//! override, and optionally a preset floor. Every branch writes events; nothing here decides
//! whether the run was correct. That is the checker's job. Each seeded [`Bug`] removes or breaks
//! one safeguard, so the harness can be shown to catch it.

use crate::check::Inv;
use crate::faults::{self, JevFault, Mix};
use crate::history::{Event, History};
use crate::provider::{preset_floor, Answer, Profile, Provider};
use crate::rng::{mix, Rng};
use crate::text::{normalize, requests_night_drive, NightDrive, Plan};
use crate::workload::{self, Request};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bug {
    /// The night-drive override matches bare words such as `drift` and `neon`.
    BareKeywordOverride,
    /// Answers are not checked against the menu before being admitted.
    NoValidation,
    /// Failed calls are retried immediately, with no cap.
    RetryStorm,
    /// No client-side deadline: the Worker waits for the provider however long it takes.
    NoDeadline,
    /// A fallback plan is stored in the decision cache as if the model had produced it.
    CacheFallback,
    /// When a request fails, the request text is dropped along with the error.
    LoseRequestOnError,
}

impl Bug {
    pub const ALL: [Bug; 6] = [
        Bug::BareKeywordOverride,
        Bug::NoValidation,
        Bug::RetryStorm,
        Bug::NoDeadline,
        Bug::CacheFallback,
        Bug::LoseRequestOnError,
    ];

    /// Name, the invariant that should catch it, and what goes wrong.
    fn info(self) -> (&'static str, Inv, &'static str) {
        match self {
            Bug::BareKeywordOverride => (
                "bare-keyword-override",
                Inv::I4,
                "night-drive override fires on bare words, so \"drift off to sleep\" gets 300 wpm",
            ),
            Bug::NoValidation => (
                "no-validation",
                Inv::I1,
                "an out-of-menu answer is admitted as the plan",
            ),
            Bug::RetryStorm => (
                "retry-storm",
                Inv::I5,
                "a failing provider is retried without a cap or a pause",
            ),
            Bug::NoDeadline => (
                "no-deadline",
                Inv::I2,
                "the Worker waits for a slow provider instead of giving up at the deadline",
            ),
            Bug::CacheFallback => (
                "cache-fallback",
                Inv::I3,
                "a fallback plan is cached, so it outlives the outage that caused it",
            ),
            Bug::LoseRequestOnError => (
                "lose-request-on-error",
                Inv::I2,
                "a failed request loses the reader's text",
            ),
        }
    }

    pub fn name(self) -> &'static str {
        self.info().0
    }

    pub fn target(self) -> Inv {
        self.info().1
    }

    pub fn describe(self) -> &'static str {
        self.info().2
    }

    pub fn parse(s: &str) -> Option<Bug> {
        Bug::ALL.into_iter().find(|b| b.name() == s)
    }
}

/// Provider calls a retry storm may make per request.
const STORM_CALLS: u32 = 40;

#[derive(Clone, Debug)]
pub struct Config {
    pub profile: Profile,
    /// Client-side deadline, measured from the request's arrival.
    pub deadline_ms: u64,
    /// Provider calls allowed per request, first try included.
    pub max_calls: u32,
    /// Whether a preset floor answers when the provider fails.
    pub floor: bool,
    pub bugs: BTreeSet<Bug>,
}

impl Config {
    pub fn new(profile: Profile) -> Config {
        Config {
            profile,
            deadline_ms: 8000,
            max_calls: 2,
            floor: false,
            bugs: BTreeSet::new(),
        }
    }

    /// Jev with one seeded bug. `cache-fallback` gets a floor, or there is no fallback to cache.
    pub fn with_bug(bug: Bug) -> Config {
        Config {
            floor: bug == Bug::CacheFallback,
            bugs: BTreeSet::from([bug]),
            ..Config::new(Profile::Jev)
        }
    }

    pub fn has(&self, bug: Bug) -> bool {
        self.bugs.contains(&bug)
    }

    pub fn bug_names(&self) -> String {
        let names: Vec<&str> = self.bugs.iter().map(|b| b.name()).collect();
        if names.is_empty() {
            "none".into()
        } else {
            names.join(",")
        }
    }
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub seed: u64,
    pub requests: Vec<Request>,
    pub faults: Vec<JevFault>,
}

/// Faults draw from their own stream, so changing the fault count never changes the traffic.
const FAULT_STREAM: u64 = 0xFA17_5EED;

impl Scenario {
    pub fn generate(seed: u64, n_requests: usize, n_faults: usize, fault_mix: Mix) -> Scenario {
        let requests = workload::generate(&mut Rng::new(seed), n_requests);
        let horizon = requests.last().map_or(0, |r| r.at) + 10_000;
        let faults = faults::generate(
            &mut Rng::new(seed ^ FAULT_STREAM),
            n_faults,
            horizon,
            fault_mix,
        );
        Scenario {
            seed,
            requests,
            faults,
        }
    }

    #[must_use]
    pub fn with_faults(&self, faults: Vec<JevFault>) -> Scenario {
        Scenario {
            faults,
            ..self.clone()
        }
    }
}

/// A plan was admitted at `t`: by the model, from the cache, or by the floor. A cache hit says it
/// came from the model; a real cache keeps no other label.
fn decision(t: u64, id: &str, source: &str, p: Plan) -> Event {
    let e = Event::new(t, "decision")
        .with("req", id)
        .with("source", source);
    let e = if source == "cache" {
        e.with("origin", "model")
    } else {
        e
    };
    e.with("wpm", p.wpm)
        .with("sound", p.sound)
        .with("visual", p.visual)
        .with("book", p.book)
}

struct Run<'a> {
    cfg: &'a Config,
    seed: u64,
    provider: Provider,
    /// Key -> (ready at, plan).
    cache: HashMap<String, (u64, Plan)>,
    h: History,
}

pub fn simulate(cfg: &Config, sc: &Scenario) -> History {
    let mut h = History::default();
    let meta = [
        ("target", "jev-pipeline-model".to_string()),
        ("seed", sc.seed.to_string()),
        ("profile", cfg.profile.name().to_string()),
        ("requests", sc.requests.len().to_string()),
        ("deadline_ms", cfg.deadline_ms.to_string()),
        ("max_calls", cfg.max_calls.to_string()),
        ("floor", cfg.floor.to_string()),
        ("bugs", cfg.bug_names()),
    ];
    for (k, v) in meta {
        h.add_meta(k, v);
    }
    for f in &sc.faults {
        h.add_meta("fault", f);
    }
    let provider = Provider::new(cfg.profile, sc.faults.clone());
    let mut run = Run {
        cfg,
        seed: sc.seed,
        provider,
        cache: HashMap::new(),
        h,
    };
    for (idx, rq) in (0u64..).zip(&sc.requests) {
        run.request(idx, rq);
    }
    run.h.sort();
    run.h
}

impl Run<'_> {
    fn request(&mut self, idx: u64, rq: &Request) {
        self.h.events.push(
            Event::new(rq.at, "req")
                .with("id", &rq.id)
                .with("text", &rq.text),
        );
        let key = normalize(&rq.text);
        if let Some(&(_, plan)) = self.cache.get(&key).filter(|(ready, _)| *ready <= rq.at) {
            self.h
                .events
                .push(decision(rq.at + 2, &rq.id, "cache", plan));
            return;
        }
        let mode = if self.cfg.has(Bug::BareKeywordOverride) {
            NightDrive::Bare
        } else {
            NightDrive::Narrow
        };
        match self.ask(idx, rq) {
            Ok((t, plan)) => {
                let plan = if requests_night_drive(&rq.text, mode) {
                    plan.night_drive()
                } else {
                    plan
                };
                self.h.events.push(decision(t, &rq.id, "model", plan));
                self.cache.insert(key, (t, plan));
            }
            Err((t, _)) if self.cfg.floor => {
                let plan = preset_floor(&rq.text);
                self.h.events.push(decision(t, &rq.id, "fallback", plan));
                if self.cfg.has(Bug::CacheFallback) {
                    self.cache.insert(key, (t, plan));
                }
            }
            Err((t, reason)) => {
                let e = Event::new(t, "error")
                    .with("req", &rq.id)
                    .with("reason", reason)
                    .with("visible", true);
                self.h
                    .events
                    .push(e.with("preserved", !self.cfg.has(Bug::LoseRequestOnError)));
            }
        }
    }

    /// Call the provider, retrying within the cap and the deadline. The plan, or why it failed,
    /// with the time it was known.
    fn ask(&mut self, idx: u64, rq: &Request) -> Result<(u64, Plan), (u64, String)> {
        let storm = self.cfg.has(Bug::RetryStorm);
        let (cap, pause) = if storm {
            (STORM_CALLS, 0)
        } else {
            (self.cfg.max_calls, 250)
        };
        let deadline = (!self.cfg.has(Bug::NoDeadline)).then_some(rq.at + self.cfg.deadline_ms);
        let mut t = rq.at + 3;
        for n in 1.. {
            self.h
                .events
                .push(Event::new(t, "call").with("req", &rq.id).with("n", n));
            let resp = self.provider.call(
                &rq.text,
                t,
                &mut Rng::new(mix(self.seed, idx, u64::from(n))),
            );
            let (end, result) = match (deadline, resp.answer) {
                (Some(d), _) if t + resp.latency > d => (d, Err("timeout".to_string())),
                (_, Answer::Ok(p)) => (t + resp.latency, Ok(p)),
                (_, Answer::OutOfMenu(p)) if self.cfg.has(Bug::NoValidation) => {
                    (t + resp.latency, Ok(p))
                }
                (_, Answer::OutOfMenu(_)) => (t + resp.latency, Err("out_of_menu".into())),
                (_, Answer::Http(code)) => (t + resp.latency, Err(format!("http_{code}"))),
                (_, Answer::Truncated) => (t + resp.latency, Err("truncated".into())),
            };
            let status = result.as_ref().map_or_else(String::as_str, |_| "ok");
            self.h.events.push(
                Event::new(end, "resp")
                    .with("req", &rq.id)
                    .with("n", n)
                    .with("status", status),
            );
            let next = end + pause;
            match result {
                Ok(p) => return Ok((end, p)),
                Err(r) if r == "timeout" || n >= cap || deadline.is_some_and(|d| next >= d) => {
                    return Err((end, r))
                }
                Err(_) => t = next,
            }
        }
        unreachable!("the retry cap ends the loop")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(seed: u64) -> Scenario {
        Scenario::generate(seed, 40, 2, Mix::All)
    }

    #[test]
    fn same_seed_gives_identical_time_ordered_history_text() {
        let cfg = Config::new(Profile::Jev);
        let h = simulate(&cfg, &scenario(11));
        assert_eq!(h.to_text(), simulate(&cfg, &scenario(11)).to_text());
        assert!(h.events.windows(2).all(|w| w[0].t <= w[1].t));
    }

    #[test]
    fn every_request_gets_exactly_one_terminal_event_in_a_clean_run() {
        let h = simulate(
            &Config::new(Profile::Jev),
            &Scenario::generate(3, 60, 0, Mix::All),
        );
        assert_eq!(h.of_kind("req").count(), 60);
        assert_eq!(
            h.of_kind("decision").count() + h.of_kind("error").count(),
            60
        );
    }

    #[test]
    fn scale_to_zero_is_warm_at_start_and_cold_only_after_an_idle_gap() {
        let sc = Scenario::generate(3, 80, 0, Mix::All);
        let h = simulate(&Config::new(Profile::KevScaleToZero), &sc);
        let first_end = h
            .of_kind("decision")
            .find(|e| e.get("req") == Some("r1"))
            .expect("r1 is answered");
        assert!(first_end.t < 5000, "first request must not be cold");
        let has_gap = sc.requests.windows(2).any(|w| w[1].at - w[0].at > 120_000);
        // A cache hit after a gap never calls the provider, so a gap does not force an error;
        // but with no gap there must be none.
        assert!(
            h.of_kind("error").count() == 0 || has_gap,
            "errors need an idle gap"
        );
        assert!(h
            .of_kind("error")
            .all(|e| e.get("reason") == Some("timeout")));
    }

    #[test]
    fn traffic_does_not_depend_on_the_fault_count() {
        assert_eq!(
            Scenario::generate(8, 30, 0, Mix::All).requests,
            Scenario::generate(8, 30, 5, Mix::All).requests
        );
    }

    #[test]
    fn meta_records_the_configuration() {
        let mut cfg = Config::new(Profile::KevScaleToZero);
        cfg.floor = true;
        cfg.bugs.insert(Bug::RetryStorm);
        let h = simulate(&cfg, &scenario(1));
        assert_eq!(h.meta("profile"), Some("kev-cold"));
        assert_eq!(h.meta("floor"), Some("true"));
        assert_eq!(h.meta("bugs"), Some("retry-storm"));
        assert_eq!(h.meta("deadline_ms"), Some("8000"));
    }

    #[test]
    fn a_cached_fallback_is_labelled_as_a_model_answer() {
        // The seeded bug must not confess: I3 has to find it from the plans alone.
        for seed in 0..40 {
            let h = simulate(&Config::with_bug(Bug::CacheFallback), &scenario(seed));
            assert!(h
                .events
                .iter()
                .all(|e| e.get("origin").is_none_or(|o| o == "model")));
        }
    }

    #[test]
    fn bug_names_round_trip() {
        for b in Bug::ALL {
            assert_eq!(Bug::parse(b.name()), Some(b));
        }
        assert_eq!(Bug::parse("nope"), None);
    }
}
