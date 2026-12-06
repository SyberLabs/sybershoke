//! An oracle the checker does not share. `golden/phrases.tsv` is labelled by hand; these tests
//! grade both the checker's rules and the "correct" pipeline against it, which is what breaks the
//! circularity of I4 using the same function the model uses.

#![allow(clippy::unwrap_used)] // tests may panic

use std::path::PathBuf;
use sybershoke::check::{check, default_set};
use sybershoke::provider::Profile;
use sybershoke::sim::{simulate, Config, Scenario};
use sybershoke::text::{expectations, Expect, Plan, AMBIENT};
use sybershoke::workload::Request;

/// Phrases where the checker demands less than a person would. Safe (no false violation), but a
/// pipeline that ignores these words passes I4. Kept by name so the gap stays visible.
const KNOWN_GAPS: &[&str] = &["quick nap before bed"];

fn labels() -> Vec<(String, Vec<String>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/phrases.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let rows = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty());
    rows.map(|l| {
        let (text, labels) = l.split_once('\t').expect("text<TAB>labels");
        (
            text.to_string(),
            labels
                .split(',')
                .filter(|s| *s != "-")
                .map(str::to_string)
                .collect(),
        )
    })
    .collect()
}

fn label_of(e: Expect) -> &'static str {
    match e {
        Expect::WpmAtLeast(_) => "fast",
        Expect::WpmAtMost(_) => "slow",
        Expect::LoudnessAtMost(0) => "silent",
        Expect::LoudnessAtMost(_) => "quiet",
        Expect::LoudnessAtLeast(_) => "loud",
        Expect::VisualOff => "novisuals",
    }
}

fn satisfies(label: &str, p: Plan) -> bool {
    match label {
        "fast" => p.wpm >= 250,
        "slow" => p.wpm <= 200,
        "silent" => p.sound == 0,
        "quiet" => p.sound <= 1,
        "loud" => p.sound >= AMBIENT,
        "novisuals" => p.visual == 0,
        other => panic!("unknown label {other}"),
    }
}

#[test]
fn the_checker_never_demands_what_a_person_would_not() {
    for (text, want) in labels() {
        for got in expectations(&text).into_iter().map(label_of) {
            assert!(
                want.iter().any(|w| w == got),
                "{text:?}: checker demands {got}, labels say {want:?}"
            );
        }
    }
}

#[test]
fn the_checker_demands_everything_a_person_would_except_the_named_gaps() {
    for (text, want) in labels() {
        let got: Vec<&str> = expectations(&text).into_iter().map(label_of).collect();
        let missing: Vec<&String> = want.iter().filter(|w| !got.contains(&w.as_str())).collect();
        let known = KNOWN_GAPS.contains(&text.as_str());
        assert_eq!(
            missing.is_empty(),
            !known,
            "{text:?}: missing {missing:?} (known gap: {known})"
        );
    }
}

#[test]
fn the_correct_pipeline_honours_the_hand_labels() {
    for (text, want) in labels() {
        let requests = vec![Request {
            id: "r1".into(),
            at: 500,
            text: text.clone(),
        }];
        let sc = Scenario {
            seed: 1,
            requests,
            faults: Vec::new(),
        };
        let h = simulate(
            &Config {
                floor: true,
                ..Config::new(Profile::Jev)
            },
            &sc,
        );
        assert!(check(&default_set(true), &h).passed(), "{text:?}");
        let d = h.of_kind("decision").next().expect("one decision");
        let n = |k: &str| d.get(k).unwrap().parse::<u32>().unwrap();
        let small = |k: &str| u8::try_from(n(k)).unwrap();
        let plan = Plan {
            wpm: n("wpm"),
            sound: small("sound"),
            visual: small("visual"),
            book: small("book"),
        };
        for w in &want {
            assert!(
                satisfies(w, plan),
                "{text:?}: plan {plan:?} breaks the hand label {w}"
            );
        }
    }
}
