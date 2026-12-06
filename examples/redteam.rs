//! Red-team probes behind the numbers in docs/REDTEAM.md:
//! `cargo run --release --example redteam -- texts|lying|shrink|tight|adv FILE`.

use std::collections::BTreeSet;
use sybershoke::campaign::minimal;
use sybershoke::check::{check, default_set, Inv, Report};
use sybershoke::faults::{JevFault, Mix};
use sybershoke::provider::Profile;
use sybershoke::rng::Rng;
use sybershoke::sim::{simulate, Bug, Config, Scenario};
use sybershoke::text::{expectations, normalize, requests_night_drive, NightDrive};
use sybershoke::workload::{self, Request};

fn rules(text: &str) -> String {
    expectations(text)
        .iter()
        .map(|e| format!("{e:?}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Every distinct workload text, its rules and whether it is night drive (input to worker-oracle.mjs).
fn texts() {
    let seen: BTreeSet<String> = (0..3000)
        .flat_map(|seed| workload::generate(&mut Rng::new(seed), 60))
        .map(|r| normalize(&r.text))
        .collect();
    for k in seen {
        println!(
            "{k}\t{}\t{}",
            rules(&k),
            requests_night_drive(&k, NightDrive::Narrow)
        );
    }
}

/// `cache-fallback` with the cache entry labelled the way a real Worker would label it.
fn lying() {
    let cfg = Config::with_bug(Bug::CacheFallback);
    let caught = |h: &_| {
        !check(&default_set(false), h)
            .violations_of(Inv::I3)
            .is_empty()
    };
    let (mut honest, mut lying) = (0, 0);
    for seed in 0..200 {
        let mut h = simulate(&cfg, &Scenario::generate(seed, 60, 2, Mix::All));
        honest += u32::from(caught(&h));
        for f in h
            .events
            .iter_mut()
            .flat_map(|e| e.fields.iter_mut())
            .filter(|f| f.0 == "origin")
        {
            f.1 = "model".into();
        }
        lying += u32::from(caught(&h));
    }
    println!(
        "cache-fallback caught by I3: honest label {honest}/200, label says model {lying}/200"
    );
}

fn subjects(r: &Report, bug: Bug) -> Vec<String> {
    r.violations_of(bug.target())
        .iter()
        .map(|v| v.subject.clone())
        .collect()
}

/// Shrink the first failing seeds of every bug under every mix; show who fails before and after.
fn shrink() {
    for (bug, mix) in Bug::ALL.into_iter().flat_map(|b| Mix::ALL.map(|m| (b, m))) {
        let (cfg, invs) = (Config::with_bug(bug), default_set(false));
        for seed in 0..12 {
            let sc = Scenario::generate(seed, 60, 2, mix);
            let before = check(&invs, &simulate(&cfg, &sc));
            if before.violations_of(bug.target()).is_empty() {
                continue;
            }
            let out = minimal(&cfg, &sc, bug.target(), 500);
            let after = check(&invs, &simulate(&cfg, &sc.with_faults(out.faults.clone())));
            let f: Vec<String> = out.faults.iter().map(ToString::to_string).collect();
            let (b, a) = (subjects(&before, bug), subjects(&after, bug));
            println!(
                "{} {} seed={seed} runs={} {f:?} before={b:?} after={a:?}",
                bug.name(),
                mix.name(),
                out.runs
            );
        }
    }
}

/// For each stalled shrink result: does a 250 ms window at one failing call still fail?
fn tight() {
    let cases = [
        (Bug::RetryStorm, Mix::Http, 4u64),
        (Bug::RetryStorm, Mix::All, 5),
        (Bug::NoValidation, Mix::All, 5),
        (Bug::NoDeadline, Mix::All, 0),
        (Bug::LoseRequestOnError, Mix::Http, 5),
    ];
    for (bug, mix, seed) in cases {
        let cfg = Config::with_bug(bug);
        let sc = Scenario::generate(seed, 60, 2, mix);
        let shrunk = minimal(&cfg, &sc, bug.target(), 500).faults;
        let f = shrunk[0].clone();
        let h = simulate(&cfg, &sc.with_faults(shrunk));
        let fails = |t: &JevFault| {
            !check(
                &[bug.target()],
                &simulate(&cfg, &sc.with_faults(vec![t.clone()])),
            )
            .passed()
        };
        let tighter = h
            .of_kind("call")
            .filter(|c| f.active(c.t))
            .map(|c| JevFault {
                at: c.t,
                dur: 250,
                kind: f.kind,
            });
        let best = tighter
            .into_iter()
            .find(fails)
            .map_or("none found".into(), |b| b.to_string());
        println!(
            "{} {} seed {seed}: shrinker says {f} ; tighter that still fails: {best}",
            bug.name(),
            mix.name()
        );
    }
}

/// Adversarial phrases: one request each, through the CORRECT pipeline (floor on), check I4.
fn adv(path: &str) {
    let phrases = std::fs::read_to_string(path).expect("a phrase file");
    for p in phrases.lines().filter(|l| !l.is_empty()) {
        let requests = vec![Request {
            id: "r1".into(),
            at: 500,
            text: p.into(),
        }];
        let sc = Scenario {
            seed: 1,
            requests,
            faults: vec![],
        };
        let rep = check(
            &default_set(true),
            &simulate(
                &Config {
                    floor: true,
                    ..Config::new(Profile::Jev)
                },
                &sc,
            ),
        );
        let v: Vec<&str> = rep
            .violations_of(Inv::I4)
            .iter()
            .map(|v| v.detail.as_str())
            .collect();
        let verdict = if v.is_empty() {
            "PASS".into()
        } else {
            format!("FAIL {}", v.join(" | "))
        };
        println!(
            "{p}\t{}\t{}\t{verdict}",
            rules(p),
            requests_night_drive(p, NightDrive::Narrow)
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["texts"] => texts(),
        ["lying"] => lying(),
        ["shrink"] => shrink(),
        ["tight"] => tight(),
        [_, path] => adv(path),
        _ => eprintln!("usage: redteam texts|lying|shrink|tight|adv FILE"),
    }
}
