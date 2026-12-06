//! Invariants over a history of the Jev/Kev request path. They read only the [`History`], never
//! the system that produced it, and take deadline and cap from its `meta` lines, so they work on
//! a simulated run, a recorded run or a file written by anything. [`check`] hands them events in
//! time order.
//!
//! | Id | Says |
//! |----|------|
//! | I1 | Every plan admitted to the reader is on the menu. |
//! | I2 | Every request ends exactly once, within the deadline, and a failure keeps the reader's text. |
//! | I3 | Every cache hit equals the latest model answer for its key before it. |
//! | I4 | Explicit words in a request are honoured: slow is not fast, silent is not loud. |
//! | I5 | No request makes more provider calls than the cap. |
//! | I7 | (policy, opt-in) Every request is answered with a plan, even when the provider fails. |
//!
//! I6 (nothing lost, nothing accepted twice) belongs to the Fanout target, not to this one.

use crate::history::{Event, History};
use crate::text::{expectations, normalize, Plan, WPM};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Inv {
    I1,
    I2,
    I3,
    I4,
    I5,
    I7,
}

impl Inv {
    pub const ALL: [Inv; 6] = [Inv::I1, Inv::I2, Inv::I3, Inv::I4, Inv::I5, Inv::I7];

    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn parse(id: &str) -> Option<Inv> {
        Inv::ALL.into_iter().find(|i| i.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Inv::I1 => "admitted-plans-valid",
            Inv::I2 => "answer-or-visible-error",
            Inv::I3 => "cache-never-degraded",
            Inv::I4 => "explicit-words-honoured",
            Inv::I5 => "retry-cap",
            Inv::I7 => "always-a-plan",
        }
    }

    fn check(self, h: &History) -> Vec<Violation> {
        match self {
            Inv::I1 => plans_on_menu(h),
            Inv::I2 => answer_or_visible_error(h),
            Inv::I3 => cache_never_degraded(h),
            Inv::I4 => explicit_words_honoured(h),
            Inv::I5 => retry_cap(h),
            Inv::I7 => always_a_plan(h),
        }
    }
}

/// I1 to I5, plus the I7 policy when a preset floor is required.
pub fn default_set(require_floor: bool) -> Vec<Inv> {
    Inv::ALL
        .into_iter()
        .filter(|i| require_floor || *i != Inv::I7)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// What broke: usually a request id.
    pub subject: String,
    /// Time of the offending event, in milliseconds.
    pub at: u64,
    pub detail: String,
}

fn v(subject: &str, at: u64, detail: impl Into<String>) -> Violation {
    Violation {
        subject: subject.to_string(),
        at,
        detail: detail.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub results: Vec<(Inv, Vec<Violation>)>,
}

/// How many violations are printed per invariant before the rest are summarised.
pub const SHOWN: usize = 5;

impl Report {
    pub fn passed(&self) -> bool {
        self.results.iter().all(|(_, v)| v.is_empty())
    }

    /// The invariants that failed, in check order.
    pub fn failing(&self) -> Vec<Inv> {
        self.results
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(i, _)| *i)
            .collect()
    }

    pub fn violations_of(&self, inv: Inv) -> &[Violation] {
        self.results
            .iter()
            .find(|(i, _)| *i == inv)
            .map_or(&[], |(_, v)| v.as_slice())
    }

    /// One line per invariant, then up to `shown` of its violations.
    pub fn render(&self, shown: usize) -> String {
        let mut out = String::new();
        for (inv, vs) in &self.results {
            let verdict = if vs.is_empty() {
                "PASS".into()
            } else {
                format!("FAIL ({})", vs.len())
            };
            out += &format!("{:<4}{:<28}{verdict}\n", inv.id(), inv.name());
            for v in vs.iter().take(shown) {
                out += &format!("      {} @{}ms  {}\n", v.subject, v.at, v.detail);
            }
            if vs.len() > shown {
                out += &format!("      ...and {} more\n", vs.len() - shown);
            }
        }
        out + if self.passed() {
            "verdict: PASS\n"
        } else {
            "verdict: FAIL\n"
        }
    }
}

/// A verdict must not depend on line order, so invariants always see events sorted by time.
pub fn check(invariants: &[Inv], history: &History) -> Report {
    let h = if history.events.is_sorted_by_key(|e| e.t) {
        Cow::Borrowed(history)
    } else {
        let mut h = history.clone();
        h.sort();
        Cow::Owned(h)
    };
    Report {
        results: invariants.iter().map(|&i| (i, i.check(&h))).collect(),
    }
}

/// The one value a history gives for `key`. A key given twice with different values is an error:
/// the file sets its own bar, so it must set it once.
fn meta_once<'h>(h: &'h History, key: &str) -> Result<Option<&'h str>, String> {
    let mut values = h
        .meta
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.as_str());
    let first = values.next();
    match (first, values.find(|v| Some(*v) != first)) {
        (Some(a), Some(b)) => Err(format!("meta {key} is given twice: `{a}` and `{b}`")),
        _ => Ok(first),
    }
}

/// The `(deadline_ms, max_calls)` a history declares, defaulting to `(8000, 2)`. A value that does
/// not parse is an error: an unreadable bar must never quietly become the default.
///
/// # Errors
/// A value that does not parse, or a key given twice with different values.
pub fn limits(h: &History) -> Result<(u64, u64), String> {
    let one = |key: &str, default: u64| match meta_once(h, key)? {
        None => Ok(default),
        Some(v) => v
            .parse()
            .map_err(|_| format!("meta {key}=`{v}` is not a whole number of the right unit")),
    };
    Ok((one("deadline_ms", 8000)?, one("max_calls", 2)?))
}

/// What the deadline times: the whole request from arrival to its end (the default), or each
/// provider `call` to its `resp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadlineScope {
    Request,
    Call,
}

/// # Errors
/// A `deadline_scope` that is neither `request` nor `call`, or given twice.
pub fn deadline_scope(h: &History) -> Result<DeadlineScope, String> {
    match meta_once(h, "deadline_scope")? {
        None | Some("request") => Ok(DeadlineScope::Request),
        Some("call") => Ok(DeadlineScope::Call),
        Some(v) => Err(format!(
            "meta deadline_scope=`{v}` is neither `request` nor `call`"
        )),
    }
}

fn plan_of(e: &Event) -> Option<Plan> {
    Some(Plan {
        wpm: e.get("wpm")?.parse().ok()?,
        sound: e.get("sound")?.parse().ok()?,
        visual: e.get("visual")?.parse().ok()?,
        book: e.get("book")?.parse().ok()?,
    })
}

fn req_of(e: &Event) -> &str {
    e.get("req").unwrap_or("?")
}

/// Each decision with the text of the latest request of its id before it.
fn decisions_with_text(h: &History) -> Vec<(&Event, Option<&str>)> {
    let mut text: HashMap<&str, &str> = HashMap::new();
    let mut out = Vec::new();
    for e in &h.events {
        if let (Some(id), Some(t)) = (e.get("id").filter(|_| e.kind == "req"), e.get("text")) {
            text.insert(id, t);
        } else if e.kind == "decision" {
            out.push((e, text.get(req_of(e)).copied()));
        }
    }
    out
}

fn plans_on_menu(h: &History) -> Vec<Violation> {
    // A real system declares its own pace menu (`meta menu_wpm=100,150,...`).
    let menu: Vec<u32> = match h.meta("menu_wpm").map(|l| {
        (
            l,
            l.split(',')
                .map(str::parse)
                .collect::<Result<Vec<u32>, _>>(),
        )
    }) {
        None => WPM.to_vec(),
        Some((_, Ok(menu))) => menu,
        Some((list, Err(_))) => {
            return vec![v(
                "meta",
                0,
                format!("meta menu_wpm=`{list}` is not a list"),
            )]
        }
    };
    let problems = |e: &Event| match plan_of(e) {
        None => vec!["decision has missing or non-numeric fields".to_string()],
        Some(p) => p.problems(&menu),
    };
    h.of_kind("decision")
        .flat_map(|e| problems(e).into_iter().map(|d| v(req_of(e), e.t, d)))
        .collect()
}

fn answer_or_visible_error(h: &History) -> Vec<Violation> {
    let (deadline, scope) = match limits(h).and_then(|(d, _)| Ok((d, deadline_scope(h)?))) {
        Ok(x) => x,
        Err(e) => return vec![v("meta", 0, e)],
    };
    let mut out = Vec::new();
    let mut arrivals: HashSet<&str> = HashSet::new();
    for rq in h
        .of_kind("req")
        .filter(|rq| !arrivals.insert(rq.get("id").unwrap_or("?")))
    {
        out.push(v(
            rq.get("id").unwrap_or("?"),
            rq.t,
            "request id is used by more than one request",
        ));
    }
    let mut ends: HashMap<&str, Vec<&Event>> = HashMap::new();
    for e in &h.events {
        let kind = e.kind.as_str();
        if matches!(kind, "decision" | "error" | "call" | "resp") && !arrivals.contains(req_of(e)) {
            out.push(v(
                req_of(e),
                e.t,
                format!("`{kind}` names a request that never arrived"),
            ));
        }
        if matches!(kind, "decision" | "error") {
            ends.entry(req_of(e)).or_default().push(e);
        }
    }
    let request_deadline = (scope == DeadlineScope::Request).then_some(deadline);
    for rq in h.of_kind("req") {
        let id = rq.get("id").unwrap_or("?");
        out.extend(request_end(
            rq,
            id,
            ends.get(id).map_or(&[], Vec::as_slice),
            request_deadline,
        ));
    }
    if scope == DeadlineScope::Call {
        out.extend(late_calls(h, deadline));
    }
    out
}

/// What is wrong with how one request ended. `deadline` is `None` under `deadline_scope=call`.
fn request_end(rq: &Event, id: &str, ends: &[&Event], deadline: Option<u64>) -> Vec<Violation> {
    let Some(end) = ends.first() else {
        return vec![v(id, rq.t, "request never got a plan or an error")];
    };
    let took = end.t.saturating_sub(rq.t);
    let mut out = Vec::new();
    if let Some(second) = ends.get(1) {
        out.push(v(
            id,
            second.t,
            format!("request ended {} times", ends.len()),
        ));
    }
    if end.t < rq.t {
        out.push(v(
            id,
            end.t,
            format!("ended {} ms before the request arrived", rq.t - end.t),
        ));
    }
    if let Some(d) = deadline.filter(|d| took > *d) {
        out.push(v(
            id,
            end.t,
            format!("answered after {took} ms, deadline is {d} ms"),
        ));
    }
    let error_checks = [
        ("visible", "error was not shown to the reader"),
        ("preserved", "error dropped the reader's request text"),
    ];
    for (field, detail) in error_checks {
        if end.kind == "error" && end.get(field) != Some("true") {
            out.push(v(id, end.t, detail));
        }
    }
    out
}

/// Under `deadline_scope=call`: every provider call must get its `resp` (same `req` and `n`)
/// within the deadline. A call that never gets one is not known to have met it.
fn late_calls(h: &History, deadline: u64) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut open: HashMap<(&str, &str), &Event> = HashMap::new();
    for e in &h.events {
        let key = (req_of(e), e.get("n").unwrap_or("?"));
        let call = match e.kind.as_str() {
            "call" => {
                open.insert(key, e);
                continue;
            }
            "resp" => open.remove(&key),
            _ => None,
        };
        let Some(call) = call else { continue };
        let took = e.t.saturating_sub(call.t);
        if took > deadline {
            let detail = format!(
                "provider call {} answered after {took} ms, deadline is {deadline} ms",
                key.1
            );
            out.push(v(key.0, e.t, detail));
        }
    }
    let mut unanswered: Vec<&Event> = open.into_values().collect();
    // Ties broken by id: iteration order of a HashMap must never reach the output.
    unanswered.sort_by_key(|c| (c.t, req_of(c), c.get("n")));
    let never = |c: &Event| {
        format!(
            "provider call {} never got a response",
            c.get("n").unwrap_or("?")
        )
    };
    out.extend(unanswered.into_iter().map(|c| v(req_of(c), c.t, never(c))));
    out
}

/// Provenance comes from the plans, never from the `origin` label: a cache that stored a fallback
/// records it as an ordinary entry. So a history must start with an empty cache.
fn cache_never_degraded(h: &History) -> Vec<Violation> {
    let mut model_plan: HashMap<String, Plan> = HashMap::new();
    let mut out = Vec::new();
    for (e, text) in decisions_with_text(h) {
        // The system's own cache key when it records one, otherwise the normalized request text.
        let key = e
            .get("key")
            .map(str::to_string)
            .or_else(|| text.map(normalize));
        let (Some(key), Some(plan)) = (key, plan_of(e)) else {
            continue;
        };
        if e.get("source") == Some("model") {
            model_plan.insert(key, plan);
            continue;
        }
        let problem = match model_plan.get(&key) {
            _ if e.get("source") != Some("cache") => None,
            None => Some("cache hit with no earlier model answer for its key".to_string()),
            Some(prev) if *prev != plan => {
                Some("cache served a plan that differs from the latest model answer".into())
            }
            Some(_) => e
                .get("origin")
                .filter(|o| *o != "model")
                .map(|o| format!("cache says it served a {o} plan")),
        };
        out.extend(problem.map(|d| v(req_of(e), e.t, d)));
    }
    out
}

fn explicit_words_honoured(h: &History) -> Vec<Violation> {
    let mut out = Vec::new();
    for (e, text) in decisions_with_text(h) {
        let (Some(text), Some(plan)) = (text, plan_of(e)) else {
            continue;
        };
        for rule in expectations(text)
            .into_iter()
            .filter(|r| !r.satisfied_by(&plan))
        {
            let source = e.get("source").unwrap_or("?");
            let detail = format!(
                "{} (request {text:?}, source {source})",
                rule.explain(&plan)
            );
            out.push(v(req_of(e), e.t, detail));
        }
    }
    out
}

fn retry_cap(h: &History) -> Vec<Violation> {
    let cap = match limits(h) {
        Ok((_, cap)) => cap,
        Err(e) => return vec![v("meta", 0, e)],
    };
    // A call without a known request is reported by I2, not counted here.
    let known: HashSet<&str> = h.of_kind("req").filter_map(|e| e.get("id")).collect();
    let mut calls: HashMap<&str, (u64, u64)> = HashMap::new();
    for e in h.of_kind("call").filter(|e| known.contains(req_of(e))) {
        let entry = calls.entry(req_of(e)).or_insert((0, e.t));
        *entry = (entry.0 + 1, e.t);
    }
    let mut over: Vec<_> = calls.into_iter().filter(|(_, (n, _))| *n > cap).collect();
    // Ties broken by id: iteration order of a HashMap must never reach the output.
    over.sort_by_key(|(id, (_, last))| (*last, *id));
    over.into_iter()
        .map(|(id, (n, last))| v(id, last, format!("{n} provider calls, cap is {cap}")))
        .collect()
}

fn always_a_plan(h: &History) -> Vec<Violation> {
    let detail = |e: &Event| {
        format!(
            "no plan delivered ({})",
            e.get("reason").unwrap_or("unknown reason")
        )
    };
    h.of_kind("error")
        .map(|e| v(req_of(e), e.t, detail(e)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Inv::{I1, I2, I3, I4, I5, I7};

    fn req(t: u64, id: &str, text: &str) -> Event {
        Event::new(t, "req").with("id", id).with("text", text)
    }

    fn dec(t: u64, id: &str, source: &str, wpm: u32) -> Event {
        let e = Event::new(t, "decision")
            .with("req", id)
            .with("source", source)
            .with("wpm", wpm);
        e.with("sound", 2).with("visual", 1).with("book", 0)
    }

    fn call(t: u64, id: &str, n: u64) -> Event {
        Event::new(t, "call").with("req", id).with("n", n)
    }

    fn resp(t: u64, id: &str, n: u64) -> Event {
        Event::new(t, "resp").with("req", id).with("n", n)
    }

    fn error(t: u64, id: &str, preserved: bool) -> Event {
        let e = Event::new(t, "error")
            .with("req", id)
            .with("reason", "timeout");
        e.with("visible", true).with("preserved", preserved)
    }

    fn history(events: Vec<Event>) -> History {
        let mut h = History::default();
        h.add_meta("deadline_ms", 8000);
        h.add_meta("max_calls", 2);
        h.events = events;
        h
    }

    fn call_scoped(events: Vec<Event>) -> History {
        let mut h = history(events);
        h.add_meta("deadline_scope", "call");
        h
    }

    fn failing(h: &History, floor: bool) -> Vec<Inv> {
        check(&default_set(floor), h).failing()
    }

    #[test]
    fn a_clean_history_passes_and_says_so() {
        let quiet = Event::new(900, "decision")
            .with("req", "r1")
            .with("source", "model")
            .with("wpm", 150);
        let quiet = quiet.with("sound", 1).with("visual", 1).with("book", 0);
        let h = history(vec![req(0, "r1", "slow and quiet"), quiet]);
        let r = check(&default_set(true), &h);
        assert!(r.passed() && r.failing().is_empty());
        assert!(r.render(SHOWN).contains("verdict: PASS"));
    }

    #[test]
    fn invariants_see_events_in_time_order_whatever_the_file_order() {
        let h = history(vec![
            dec(500, "r1", "model", 300),
            req(0, "r1", "drift off to sleep"),
        ]);
        let r = check(&default_set(false), &h);
        assert_eq!(r.failing(), vec![I4]);
        assert_eq!(r.violations_of(I4)[0].subject, "r1");
        assert!(r.render(SHOWN).contains("r1 @500ms"));
    }

    #[test]
    fn long_lists_are_summarised() {
        let h = history(
            (0..8)
                .flat_map(|i| {
                    [
                        req(i, &format!("r{i}"), "x"),
                        error(i, &format!("r{i}"), true),
                    ]
                })
                .collect(),
        );
        let r = check(&default_set(true), &h);
        assert!(r.render(SHOWN).contains("...and 3 more"));
        assert!(!r.render(usize::MAX).contains("more"));
        assert!(r.render(usize::MAX).contains("r7 @7ms"));
    }

    #[test]
    fn i1_catches_an_out_of_menu_plan() {
        let h = history(vec![req(0, "r1", "x"), dec(500, "r1", "model", 999)]);
        assert_eq!(failing(&h, false), vec![I1]);
    }

    #[test]
    fn i2_catches_late_missing_and_lossy_answers() {
        let late = history(vec![req(0, "r1", "x"), dec(12_000, "r1", "model", 200)]);
        assert_eq!(failing(&late, false), vec![I2]);
        assert_eq!(failing(&history(vec![req(0, "r1", "x")]), false), vec![I2]);
        let lossy = history(vec![req(0, "r1", "x"), error(100, "r1", false)]);
        assert_eq!(failing(&lossy, false), vec![I2]);
    }

    #[test]
    fn i2_accepts_a_visible_preserved_error() {
        let h = history(vec![req(0, "r1", "x"), error(8000, "r1", true)]);
        assert_eq!(failing(&h, false), Vec::<Inv>::new());
    }

    #[test]
    fn i3_catches_a_cached_fallback() {
        let h = history(vec![
            req(0, "r1", "Hello"),
            dec(100, "r1", "fallback", 200),
            req(9000, "r2", "hello"),
            dec(9000, "r2", "cache", 200).with("origin", "fallback"),
        ]);
        assert_eq!(failing(&h, false), vec![I3]);
    }

    #[test]
    fn i3_catches_a_cache_hit_that_differs_from_the_model() {
        let h = history(vec![
            req(0, "r1", "hello"),
            dec(100, "r1", "model", 200),
            req(9000, "r2", "HELLO"),
            dec(9002, "r2", "cache", 300).with("origin", "model"),
        ]);
        assert_eq!(failing(&h, false), vec![I3]);
    }

    #[test]
    fn i4_catches_a_fast_plan_for_sleep() {
        let h = history(vec![
            req(0, "r1", "drift off to sleep"),
            dec(500, "r1", "model", 300),
        ]);
        assert_eq!(failing(&h, false), vec![I4]);
    }

    #[test]
    fn i5_catches_a_retry_storm() {
        let mut events = vec![req(0, "r1", "x")];
        events.extend((1..=5).map(|n| call(n * 10, "r1", n)));
        events.push(dec(100, "r1", "model", 200));
        assert_eq!(failing(&history(events), false), vec![I5]);
    }

    #[test]
    fn i7_is_policy_and_off_by_default() {
        let h = history(vec![req(0, "r1", "x"), error(8000, "r1", true)]);
        assert_eq!(failing(&h, false), Vec::<Inv>::new());
        assert_eq!(failing(&h, true), vec![I7]);
    }

    #[test]
    fn unreadable_or_conflicting_limits_are_errors_not_defaults() {
        let mut h = History::default();
        assert_eq!(limits(&h), Ok((8000, 2)), "absent means default");
        h.add_meta("deadline_ms", "8s");
        assert!(limits(&h).is_err());
        let mut h = History::default();
        h.add_meta("deadline_ms", 99_999_999);
        h.add_meta("deadline_ms", 8000);
        assert!(
            limits(&h).is_err(),
            "first-wins would let a file pick its bar"
        );
        h.events = vec![req(0, "r1", "x"), dec(60_000, "r1", "model", 200)];
        assert_eq!(failing(&h, false), vec![I2, I5]);
    }

    #[test]
    fn i5_output_order_is_the_same_every_time() {
        let ids = ["ra", "rb", "rc", "rd", "re", "rf"];
        let h = history(
            ids.iter()
                .flat_map(|id| {
                    [
                        req(0, id, "x"),
                        call(5, id, 1),
                        call(10, id, 2),
                        call(15, id, 3),
                    ]
                })
                .collect(),
        );
        let first = check(&default_set(false), &h).render(SHOWN);
        for _ in 0..20 {
            assert_eq!(check(&default_set(false), &h).render(SHOWN), first);
        }
    }

    #[test]
    fn a_history_can_declare_its_own_pace_menu() {
        let mut h = history(vec![req(0, "r1", "x"), dec(500, "r1", "model", 100)]);
        assert_eq!(failing(&h, false), vec![I1], "100 is off the model's menu");
        h.add_meta("menu_wpm", "100,150,200");
        assert_eq!(failing(&h, false), Vec::<Inv>::new());
        h.meta.retain(|(k, _)| k != "menu_wpm");
        h.add_meta("menu_wpm", "fast");
        assert_eq!(failing(&h, false), vec![I1]);
    }

    #[test]
    fn deadline_and_cap_come_from_the_file() {
        let mut h = History::default();
        h.add_meta("deadline_ms", 100);
        h.events = vec![req(0, "r1", "x"), dec(500, "r1", "model", 200)];
        assert_eq!(failing(&h, false), vec![I2]);
    }

    #[test]
    fn call_scope_passes_a_call_answered_at_the_deadline() {
        let h = call_scoped(vec![
            req(0, "r1", "x"),
            call(1, "r1", 1),
            resp(8001, "r1", 1),
            error(8001, "r1", true),
        ]);
        assert_eq!(failing(&h, false), Vec::<Inv>::new());
    }

    #[test]
    fn call_scope_fails_a_call_answered_1_ms_past_the_deadline() {
        let h = call_scoped(vec![
            req(0, "r1", "x"),
            call(1, "r1", 1),
            resp(8002, "r1", 1),
            error(8002, "r1", true),
        ]);
        let report = check(&default_set(false), &h);
        assert_eq!(report.failing(), vec![I2]);
        assert!(
            report.violations_of(I2)[0].detail.contains("8001 ms"),
            "{}",
            report.render(SHOWN)
        );
    }

    #[test]
    fn call_scope_does_not_count_time_before_the_call() {
        // 500 ms of work, then a call that takes the whole 8 s: late for the request, not the call.
        let events = vec![
            req(0, "r1", "x"),
            call(500, "r1", 1),
            resp(8500, "r1", 1),
            dec(8500, "r1", "model", 200),
        ];
        assert_eq!(failing(&history(events.clone()), false), vec![I2]);
        assert_eq!(failing(&call_scoped(events), false), Vec::<Inv>::new());
    }

    #[test]
    fn call_scope_matches_each_call_to_its_own_response() {
        // Two calls for r1: n=1 on time, n=2 late. Two requests each with n=1: only r2 is late.
        let h = call_scoped(vec![
            req(0, "r1", "x"),
            call(1, "r1", 1),
            resp(100, "r1", 1),
            call(101, "r1", 2),
            req(200, "r2", "y"),
            call(201, "r2", 1),
            resp(300, "r2", 1),
            dec(300, "r2", "model", 200),
            resp(9000, "r1", 2),
            error(9000, "r1", true),
        ]);
        let report = check(&default_set(false), &h);
        let subjects: Vec<&str> = report
            .violations_of(I2)
            .iter()
            .map(|v| v.subject.as_str())
            .collect();
        assert_eq!(subjects, vec!["r1"], "{}", report.render(SHOWN));
    }

    #[test]
    fn call_scope_fails_a_call_that_never_returns() {
        let h = call_scoped(vec![
            req(0, "r1", "x"),
            call(1, "r1", 1),
            error(8001, "r1", true),
        ]);
        assert_eq!(failing(&h, false), vec![I2]);
    }

    #[test]
    fn call_scope_keeps_the_other_i2_checks() {
        // A cache hit with no call has no deadline, but must still end, and after it arrived.
        let hit = call_scoped(vec![req(0, "r1", "x"), dec(60_000, "r1", "model", 200)]);
        assert_eq!(failing(&hit, false), Vec::<Inv>::new());
        let early = call_scoped(vec![req(500, "r1", "x"), dec(100, "r1", "model", 200)]);
        assert_eq!(failing(&early, false), vec![I2]);
        assert_eq!(
            failing(&call_scoped(vec![req(0, "r1", "x")]), false),
            vec![I2]
        );
    }

    #[test]
    fn unknown_or_conflicting_deadline_scope_is_an_error() {
        let mut h = History::default();
        assert_eq!(deadline_scope(&h), Ok(DeadlineScope::Request));
        h.add_meta("deadline_scope", "call");
        assert_eq!(deadline_scope(&h), Ok(DeadlineScope::Call));
        h.add_meta("deadline_scope", "request");
        assert!(deadline_scope(&h).is_err(), "given twice");
        let mut h = History::default();
        h.add_meta("deadline_scope", "provider");
        assert!(deadline_scope(&h).is_err());
        h.events = vec![req(0, "r1", "x"), dec(100, "r1", "model", 200)];
        let report = check(&default_set(false), &h);
        assert_eq!(report.failing(), vec![I2]);
        assert_eq!(report.violations_of(I2)[0].subject, "meta");
    }
}
